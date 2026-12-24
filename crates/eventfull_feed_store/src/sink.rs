//! What a feed brings, into a run of a store.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::task::{Context, Poll};

use eventfull_core::{FeedStretchOwned, ItemRef, LeftOut, RunId, TrackId};
use eventfull_feed::{EventRef, FeedSample, FormError, TrackForm, TrackShape, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Input, Late};
use eventfull_store::describe::{clock_from_tape, segment_from_tape, track_def_id};
use eventfull_store::{CloseAs, EventsOptions, EventsWriter, RunClosed, SeriesChain, SeriesWriter, StoreError, StoreWriter};
use eventfull_time::{Clock, ClockMap, MapError, Tick};
use shrink_wrap::prelude::*;
use ww_tape::{ClockNum, DescribeOwned, ItemNum, Magnitude, OwnerId, Ratio64, SeriesGrid, TrackDefOwned, TrackNum};

use crate::numbers::{FEED_DIMENSION, LEFT_OUT_MAX, StoredItem, Stretches, add_left_out, kept_cause, list_def};

/// Writes the items of a feed into a run of a store, which numbers clocks and tracks its own way.
///
/// The run is begun by the caller, whose record says what made it. The store numbers the items it holds: after a [Gap]
/// their numbers are not those of the feed. [stored_item](Self::stored_item) says which item a feed's number is, and
/// [FeedNumbers](crate::FeedNumbers) says it later, from the run.
pub struct StoreSink {
    writer: StoreWriter,
    /// Where the items come from, stated for each track
    origin: Vec<(String, String)>,
    inputs: BTreeMap<TrackNum, Input>,
    /// Each clock with its number in the run
    clocks: BTreeMap<ClockNum, (u32, Clock)>,
    tracks: BTreeMap<TrackNum, SinkTrack>,
    /// Definitions taken, to know one that comes again
    defined: Vec<DescribeOwned>,
    /// Why a track did not finish
    failed: Option<String>,
}

struct SinkTrack {
    /// Its clock in the feed
    clock: ClockNum,
    /// Its definition in the run
    def: TrackDefOwned,
    id: TrackId,
    /// The run whose items the feed numbers
    source: RunId,
    /// None once it ended
    items: Option<Items>,
    numbers: Stretches,
    /// The next item begins a stretch: items before it were left out
    shifted: bool,
    /// What was left out since the last stretch, at most [LEFT_OUT_MAX] entries
    left_out: Vec<LeftOut>,
    /// Its list of numbers, from the first shift on
    list: Option<EventsWriter>,
    /// The start of the last item
    last: Option<Tick>,
    /// Its items before it are written
    mark: Option<Tick>,
    /// Items the other side says came too late for it
    late: u64,
}

enum Items {
    Events(EventsWriter),
    Series(Box<Series>),
}

struct Series {
    writer: SeriesWriter,
    /// The time grid the next sample is on, by the numbers of the run
    grid: SeriesGrid,
    period: Ratio64,
    /// Numbers of one sample, 1 and up
    lanes: u32,
}

impl Series {
    fn tick(&self, item: Option<ItemNum>) -> Option<Tick> {
        self.grid.tick(self.period, item?).map(Tick)
    }
}

/// A feed gives the items of a track in order, so each is final at once.
fn in_order() -> EventsOptions {
    EventsOptions { window: Some(0), ..EventsOptions::default() }
}

impl SinkTrack {
    /// Where the next item can start at the earliest.
    fn reached(&self) -> Option<Tick> {
        self.last.max(self.mark)
    }

    /// Writes down where the numbers go on after items left out, for the next item at `at`.
    fn begin_stretch(&mut self, writer: &mut StoreWriter, origin: &[(String, String)], at: Tick) -> Result<(), SinkError> {
        // the list never speaks of items that a reader of the files does not find
        match &mut self.items {
            Some(Items::Events(items)) => items.seal()?,
            Some(Items::Series(series)) => series.writer.seal()?,
            None => {}
        }
        let mut list = if let Some(list) = self.list.take() {
            list
        } else {
            let def = list_def(&self.def, writer.id(), TrackNum::new(writer.next_track_number()?));
            let list = writer.add_feed_numbers_track(&def, self.id)?;
            state_origin(writer, track_def_id(&def), origin)?;
            list
        };
        let item = ItemRef {
            run: self.source,
            track: self.id,
            ordinal: self.numbers.feed().get(),
        };
        let stretch = FeedStretchOwned { item, left_out: std::mem::take(&mut self.left_out) };
        let payload = stretch.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        list.push_related(at, at, 0, &payload, &[self.numbers.stored().get()])?;
        // in the file before any item it is about, so no crash leaves items whose numbers nobody knows
        list.seal()?;
        self.list = Some(list);
        self.numbers.begin();
        self.shifted = false;
        Ok(())
    }

    /// Writes down what was left out after the last item, where no item follows.
    fn settle(&mut self, writer: &mut StoreWriter, origin: &[(String, String)]) -> Result<(), SinkError> {
        if !self.shifted {
            return Ok(());
        }
        // a track that has no time at all still says how many items it lacks
        let at = self.reached().unwrap_or(Tick(0));
        if let Some(Items::Events(items)) = &mut self.items {
            items.gap(at)?;
        }
        self.begin_stretch(writer, origin, at)
    }
}

fn state_origin(writer: &StoreWriter, track: TrackId, origin: &[(String, String)]) -> Result<(), StoreError> {
    if origin.is_empty() {
        return Ok(());
    }
    writer.origin(track, origin)
}

/// How the feed into a [StoreSink] ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FeedEnd<'a> {
    /// The other side said that nothing follows.
    Finished,
    /// It stopped before that.
    Stopped {
        /// Why, for the record of the run.
        why: &'a str,
    },
}

/// Why a store cannot take what a feed brings.
#[derive(Debug)]
pub enum SinkError {
    /// The store refused it.
    Store(StoreError),
    /// Clock `0` was not defined before.
    NoClock(ClockNum),
    /// The track was not defined, has ended, or is of the other kind.
    NoTrack(TrackNum),
    /// The clock map is refused.
    Map(MapError),
    /// A segment of the map of this clock is refused.
    Segment(ClockNum),
    /// A definition that a feed does not carry.
    Definition,
    /// The definition of a track is not one of a feed.
    Form(FormError),
    /// The track is defined already, otherwise.
    Twice(TrackNum),
    /// The owner in the definition of the track is not a run.
    Owner(TrackNum),
    /// Item `item` of the track does not follow the one before, or it is in a row of gaps before the first item that
    /// changes its cause more often than a list of numbers holds at one place.
    Numbers {
        /// The track.
        track: TrackNum,
        /// The feed's number of the item.
        item: ItemNum,
    },
    /// Item `item` of the track starts before the one before it, or before the time up to which the track is complete.
    Order {
        /// The track.
        track: TrackNum,
        /// The feed's number of the item.
        item: ItemNum,
    },
    /// The list of numbers of this track, in the run, is not whole or contradicts itself.
    Shifts(TrackId),
}

impl fmt::Display for SinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(_) => f.write_str("the store refused what the feed brought"),
            Self::NoClock(c) => write!(f, "clock {}: not defined", c.get()),
            Self::NoTrack(t) => write!(f, "track {}: not defined, ended or of the other kind", t.get()),
            Self::Map(_) => f.write_str("the clock map is refused"),
            Self::Segment(c) => write!(f, "clock {}: a segment of its map is refused", c.get()),
            Self::Definition => f.write_str("a definition that a feed does not carry"),
            Self::Form(_) => f.write_str("the definition of a track is not one of a feed"),
            Self::Twice(t) => write!(f, "track {}: defined twice", t.get()),
            Self::Owner(t) => write!(f, "track {}: its owner is not a run", t.get()),
            Self::Numbers { track, item } => write!(f, "track {}, item {}: does not follow the one before", track.get(), item.get()),
            Self::Order { track, item } => write!(f, "track {}, item {}: starts too early", track.get(), item.get()),
            Self::Shifts(t) => write!(f, "track {:016x}: its list of numbers is not whole", t.0),
        }
    }
}

impl Error for SinkError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Map(e) => Some(e),
            Self::Form(e) => Some(e),
            Self::NoClock(_)
            | Self::NoTrack(_)
            | Self::Segment(_)
            | Self::Definition
            | Self::Twice(_)
            | Self::Owner(_)
            | Self::Numbers { .. }
            | Self::Order { .. }
            | Self::Shifts(_) => None,
        }
    }
}

impl From<StoreError> for SinkError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl StoreSink {
    /// A sink into the run of `writer`.
    ///
    /// Each track is taken to start at item 0, of the run that its definition names as its owner, or of this run when it
    /// names none: so it is for what a module puts out.
    pub fn new(writer: StoreWriter) -> Self {
        Self {
            writer,
            origin: Vec::new(),
            inputs: BTreeMap::new(),
            clocks: BTreeMap::new(),
            tracks: BTreeMap::new(),
            defined: Vec::new(),
            failed: None,
        }
    }

    /// Says of which run and from which item on the tracks among `inputs` come, for tracks defined from now on.
    #[must_use]
    pub fn with_inputs(mut self, inputs: &[Input]) -> Self {
        self.inputs.extend(inputs.iter().map(|i| (i.track, *i)));
        self
    }

    /// States `rows`, name and value, as the origin of every track defined from now on.
    ///
    /// For the tracks of a module: `module`, `version`, `hash`, `settings` and `inputs`. A track is refused with rows
    /// past the limits of the store ([RunWriter::origin](eventfull_store::RunWriter::origin)); settings and inputs in full
    /// stand in the record of the run.
    #[must_use]
    pub fn with_origin(mut self, rows: Vec<(String, String)>) -> Self {
        self.origin = rows;
        self
    }

    /// The run's writer.
    pub fn writer(&self) -> &StoreWriter {
        &self.writer
    }

    /// How many items came too late for `track` where the feed comes from: this run lacks them. None before the track
    /// is defined.
    pub fn late_items(&self, track: TrackNum) -> Option<u64> {
        self.tracks.get(&track).map(|t| t.late)
    }

    /// What the run holds of the feed's `item` of `track`; None before the track is defined.
    ///
    /// The stretches between gaps are kept in memory up to a bound. An item before them is
    /// [Forgotten](StoredItem::Forgotten) here, and [FeedNumbers](crate::FeedNumbers) finds it in the run.
    pub fn stored_item(&self, track: TrackNum, item: ItemNum) -> Option<StoredItem> {
        self.tracks.get(&track).map(|t| t.numbers.find(item))
    }

    /// Closes the run: as whole when the feed and every track of it finished, else as aborted, and why.
    pub fn close(mut self, end: FeedEnd<'_>) -> Result<RunClosed, SinkError> {
        let mut halfway = None;
        let mut settled = Ok(());
        for t in self.tracks.values_mut().filter(|t| t.items.is_some()) {
            halfway = Some("the feed ended before its tracks did".to_owned());
            // the run is closed all the same
            settled = settled.and(t.settle(&mut self.writer, &self.origin));
        }
        self.tracks.clear();
        let stopped = match end {
            FeedEnd::Finished => None,
            FeedEnd::Stopped { why } => Some(why),
        };
        // what ended first is why the rest did
        let how = match self.failed.as_deref().or(stopped).or(halfway.as_deref()) {
            Some(why) => CloseAs::Aborted { why },
            None => CloseAs::Closed,
        };
        let closed = self.writer.close(how)?;
        settled.map(|()| closed)
    }

    fn clock(&self, clock: ClockNum) -> Result<&(u32, Clock), SinkError> {
        self.clocks.get(&clock).ok_or(SinkError::NoClock(clock))
    }

    /// Tells the store up to when each clock is covered: up to the mark of the slowest of its tracks.
    fn cover(&self, clock: ClockNum) -> Result<(), SinkError> {
        let going = self.tracks.values().filter(|t| t.clock == clock && t.items.is_some());
        // None, for a track without a mark, is before any
        if let Some(until) = going.map(|t| t.mark).min().flatten() {
            self.writer.cover_to(&self.clock(clock)?.1, until);
        }
        Ok(())
    }

    /// The run whose items the feed numbers in the track of `def`, and its first item in the feed.
    fn source(&self, def: &TrackDefOwned) -> Result<(RunId, ItemNum), SinkError> {
        if let Some(input) = self.inputs.get(&def.number) {
            let run = RunId { record: input.run.record, nonce: input.run.nonce };
            return Ok((run, input.first_item));
        }
        if def.owner == [0; 32] {
            return Ok((self.writer.id(), ItemNum::ZERO));
        }
        let run = RunId::from_tape(&OwnerId(def.owner)).ok_or(SinkError::Owner(def.number))?;
        Ok((run, ItemNum::ZERO))
    }

    fn define_track(&mut self, definition: &DescribeOwned, def: &TrackDefOwned) -> Result<(), SinkError> {
        if self.tracks.contains_key(&def.number) {
            return Err(SinkError::Twice(def.number));
        }
        // a list of numbers is of one run: this one makes its own
        if def.dimensions.iter().any(|d| d.name == FEED_DIMENSION) {
            return Err(SinkError::Definition);
        }
        let record = definition.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        let form = TrackForm::read(&record).map_err(SinkError::Form)?;
        let (source, first) = self.source(def)?;
        let mut own = def.clone();
        own.number = TrackNum::new(self.writer.next_track_number()?);
        own.clock = ClockNum::new(self.clock(def.clock)?.0);
        // the run's
        own.owner = [0; 32];
        let items = match form.shape {
            TrackShape::Events { .. } => Items::Events(self.writer.add_events_track_with(&own, in_order())?),
            TrackShape::Series { shape, period } => Items::Series(Box::new(Series {
                lanes: shape.lanes().ok_or(SinkError::Form(FormError::Kind(def.number)))?,
                // the first stretch says the first tick
                writer: self.writer.add_series_track(&own, Tick(0), None, SeriesChain::Shared)?,
                grid: SeriesGrid::start(0, 0, Magnitude::ONE),
                period,
            })),
        };
        let id = track_def_id(&own);
        state_origin(&self.writer, id, &self.origin)?;
        let track = SinkTrack {
            clock: def.clock,
            def: own,
            id,
            source,
            items: Some(items),
            numbers: Stretches::starting(first),
            shifted: first != ItemNum::ZERO,
            left_out: Vec::new(),
            list: None,
            last: None,
            mark: None,
            late: 0,
        };
        self.tracks.insert(def.number, track);
        Ok(())
    }
}

/// Track `track`, unless it is not defined or has ended.
fn going(tracks: &mut BTreeMap<TrackNum, SinkTrack>, track: TrackNum) -> Result<&mut SinkTrack, SinkError> {
    tracks.get_mut(&track).filter(|t| t.items.is_some()).ok_or(SinkError::NoTrack(track))
}

impl WriteItems for StoreSink {
    type Error = SinkError;

    /// Always: a store takes items as they come.
    fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<Result<(), SinkError>> {
        Poll::Ready(Ok(()))
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), SinkError> {
        if self.defined.contains(definition) {
            return Ok(());
        }
        if let DescribeOwned::Map(map) = definition {
            let same = |d: &DescribeOwned| matches!(d, DescribeOwned::Map(m) if (m.from, m.to) == (map.from, map.to));
            self.defined.retain(|d| !same(d));
        }
        match definition {
            DescribeOwned::Clock(def) => {
                let clock = clock_from_tape(def)?;
                let number = self.writer.add_clock(&clock)?;
                self.clocks.insert(def.number, (number, clock));
            }
            DescribeOwned::Map(map) => {
                let segments: Option<Vec<_>> = map.segments.iter().map(segment_from_tape).collect();
                let segments = segments.ok_or(SinkError::Segment(map.from))?;
                let (from, to) = (self.clock(map.from)?.1.key(), self.clock(map.to)?.1.key());
                self.writer.add_map(&ClockMap::new(from, to, segments).map_err(SinkError::Map)?)?;
            }
            DescribeOwned::Bundle { hash, bytes } => self.writer.add_bundle(hash, bytes)?,
            DescribeOwned::Track(def) => self.define_track(definition, def)?,
            _ => return Err(SinkError::Definition),
        }
        self.defined.push(definition.clone());
        Ok(())
    }

    /// The numbers of the feed go on: [stored_item](StoreSink::stored_item) says which items of the run they are.
    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, SinkError> {
        let t = going(&mut self.tracks, track)?;
        let begun = t.numbers.stored() > ItemNum::ZERO || t.list.is_some() || !t.left_out.is_empty();
        if !begun && first_item != t.numbers.feed() {
            t.numbers = Stretches::starting(first_item);
            t.shifted = first_item != ItemNum::ZERO;
        }
        Ok(t.numbers.feed())
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), SinkError> {
        let t = going(&mut self.tracks, track)?;
        let number = t.numbers.feed();
        if !t.numbers.has_room(1) {
            return Err(SinkError::Numbers { track, item: number });
        }
        // the store would keep it as late, in another run
        if t.reached().is_some_and(|reached| item.start < reached) {
            return Err(SinkError::Order { track, item: number });
        }
        if t.shifted {
            let Some(Items::Events(writer)) = &mut t.items else {
                return Err(SinkError::NoTrack(track));
            };
            writer.gap(item.start)?;
            t.begin_stretch(&mut self.writer, &self.origin, item.start)?;
        }
        let Some(Items::Events(writer)) = &mut t.items else {
            return Err(SinkError::NoTrack(track));
        };
        writer.push_related(item.start, item.end, item.flags, item.payload, item.relations)?;
        t.last = Some(item.start);
        t.numbers.add(1);
        Ok(())
    }

    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), SinkError> {
        let t = going(&mut self.tracks, track)?;
        let Some(Items::Series(series)) = &mut t.items else {
            return Err(SinkError::NoTrack(track));
        };
        let scale = grid.scale;
        let tick = grid.tick(series.period, t.numbers.feed()).map(Tick);
        let tick = tick.ok_or(SinkError::Numbers { track, item: t.numbers.feed() })?;
        let next = t.numbers.stored();
        if next > ItemNum::ZERO && !t.shifted && series.tick(Some(next)) == Some(tick) {
            // no break in time, which a restart needs: the scale alone is another
            series.writer.rescale(scale)?;
            series.grid = series.grid.rescaled(scale);
        } else {
            series.writer.restart(tick, scale)?;
            series.grid = SeriesGrid::start(next.get(), tick.0, scale);
        }
        Ok(())
    }

    fn push_samples<T: FeedSample>(&mut self, track: TrackNum, values: &[T]) -> Result<(), SinkError> {
        let t = going(&mut self.tracks, track)?;
        let Some(Items::Series(series)) = &t.items else {
            return Err(SinkError::NoTrack(track));
        };
        if values.is_empty() {
            return Ok(());
        }
        // the store refuses a part of a sample
        let count = u64::try_from(values.len()).unwrap_or(u64::MAX).checked_div(series.lanes.into()).unwrap_or(0);
        let refused = SinkError::Numbers { track, item: t.numbers.feed() };
        if !t.numbers.has_room(count) {
            return Err(refused);
        }
        if t.shifted {
            let Some(at) = series.tick(Some(t.numbers.stored())) else {
                return Err(refused);
            };
            t.begin_stretch(&mut self.writer, &self.origin, at)?;
        }
        let Some(Items::Series(series)) = &mut t.items else {
            return Err(SinkError::NoTrack(track));
        };
        series.writer.push_samples(values)?;
        t.numbers.add(count);
        t.last = series.tick(t.numbers.stored().checked_sub(1));
        Ok(())
    }

    fn gap(&mut self, gap: Gap) -> Result<(), SinkError> {
        let t = going(&mut self.tracks, gap.track)?;
        let refused = SinkError::Numbers { track: gap.track, item: gap.first_item };
        if gap.items == 0 || gap.first_item != t.numbers.feed() || !t.numbers.has_room(gap.items) {
            return Err(refused);
        }
        let cause = kept_cause(gap.cause);
        if t.left_out.len() >= LEFT_OUT_MAX && t.left_out.last().is_some_and(|l| l.cause != cause) {
            // a stretch without an item keeps the causes so far; before the first item it has no time to stand at
            let Some(at) = t.reached() else {
                return Err(refused);
            };
            t.begin_stretch(&mut self.writer, &self.origin, at)?;
        }
        add_left_out(&mut t.left_out, LeftOut { cause, items: gap.items });
        t.numbers.skip(gap.items);
        t.shifted = true;
        Ok(())
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), SinkError> {
        let t = going(&mut self.tracks, track)?;
        t.mark = t.mark.max(Some(until));
        let clock = t.clock;
        self.cover(clock)
    }

    fn late(&mut self, late: Late) -> Result<(), SinkError> {
        let t = going(&mut self.tracks, late.track)?;
        t.late = t.late.max(late.items);
        Ok(())
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), SinkError> {
        let t = going(&mut self.tracks, track)?;
        t.settle(&mut self.writer, &self.origin)?;
        t.items = None;
        t.list = None;
        match how {
            HowOwned::Finished => {}
            HowOwned::Failed(why) => self.failed = Some(why.clone()),
            _ => self.failed = Some("a track was stopped before its end".to_owned()),
        }
        let clock = t.clock;
        // it holds the others back no more
        self.cover(clock)
    }
}
