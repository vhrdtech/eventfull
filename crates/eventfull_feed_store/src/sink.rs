//! What a feed brings, into a run of a store.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::task::{Context, Poll};

use eventfull_core::{FeedStretchOwned, ItemRef, LeftOut, RunId, TRACK_ORIGIN_ROWS_MAX, TrackId};
use eventfull_feed::{EventRef, FeedSample, FormError, TrackForm, TrackShape, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Input, Late};
use eventfull_store::describe::{clock_from_tape, segment_from_tape, track_def_id};
use eventfull_store::{CloseAs, EventsOptions, EventsWriter, Refused, RunClosed, SeriesChain, SeriesWriter, StoreError, StoreWriter};
use eventfull_time::{Clock, ClockMap, MapError, Tick};
use shrink_wrap::prelude::*;
use ww_tape::{
    ClockDefOwned, ClockMapOwned, ClockNum, DescribeOwned, ItemNum, Magnitude, OwnerId, Ratio64, SeriesGrid, TrackDefOwned, TrackNum,
};

use crate::numbers::{FEED_DIMENSION, LEFT_OUT_MAX, SHIFTS_MAX, StoredItem, Stretches, add_left_out, kept_cause, list_def};

/// The row of a track's origin that says how many of its items came too late, where some did.
const LATE_ROW: &str = "late";

/// Writes the items of a feed into a run of a store, which numbers clocks and tracks its own way.
///
/// Tracks of a feed may come from different runs. Where two runs bring the same track, by key and dimensions, each needs a
/// sink of its own: the second is refused ([TrackRefused::OtherRun]). So is another run under the number of a track that
/// the sink has ([TrackRefused::Restarted]).
///
/// Equal clocks of the feed are one clock of the run, so between two of them there is one map. A map that differs from the
/// one given for equal clocks under other numbers is refused ([ClockRefused::OtherMap]). So a feed of two runs that are
/// still written and share both clocks stops with that refusal when one of them refines its map. Give each a sink of its
/// own where that can happen.
///
/// The run is begun by the caller, whose record says what made it. The store numbers the items it holds: after a [Gap]
/// their numbers are not those of the feed. [stored_item](Self::stored_item) says which item a feed's number is, and
/// [FeedNumbers](crate::FeedNumbers) says it later, from the run.
///
/// The store places a stretch of samples at whole ticks. With a period near or below one tick, samples that go on after a
/// gap of one sample can be refused ([GridTooClose](ww_tape::SeriesError::GridTooClose)).
pub struct StoreSink {
    writer: StoreWriter,
    /// Where the items come from, stated for each track
    origin: Vec<(String, String)>,
    /// The runs that a track may come from beside this one
    input_runs: BTreeSet<RunId>,
    /// The tracks that are copied under the numbers of an input
    copied: BTreeMap<TrackNum, Input>,
    /// Each clock with its number in the run; equal clocks have one
    clocks: BTreeMap<ClockNum, (u32, Clock)>,
    /// The last map between two clocks, by their numbers in the run
    maps: BTreeMap<(u32, u32), HeldMap>,
    tracks: BTreeMap<TrackNum, SinkTrack>,
    /// Bundles and tracks taken, to know one that comes again
    defined: Vec<DescribeOwned>,
    /// Why the first track that did not finish did not
    failed: Option<String>,
}

/// A map of the run, between two of its clocks.
struct HeldMap {
    map: ClockMap,
    /// From which clock to which it leads by the numbers of the feed: more than one pair where equal clocks have one number
    given_as: BTreeSet<(ClockNum, ClockNum)>,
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
    /// The start of the last item of the list
    listed: Option<Tick>,
    /// How much of [SHIFTS_MAX] the list takes
    told: usize,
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
    /// The grid of the feed that [grid](Self::grid) follows, by the numbers of the feed; None before the first sample and
    /// after a gap
    given: Option<SeriesGrid>,
    /// The grid of the feed asked for, from the next sample on
    wanted: Option<SeriesGrid>,
    period: Ratio64,
    /// Numbers of one sample, 1 and up
    lanes: u32,
}

impl Series {
    fn tick(&self, item: Option<ItemNum>) -> Option<Tick> {
        self.grid.tick(self.period, item?).map(Tick)
    }

    /// Puts the run's next sample `stored`, the feed's `feed` at `at`, on the grid that was asked for.
    fn take_grid(&mut self, feed: ItemNum, stored: ItemNum, at: Tick) -> Result<(), StoreError> {
        let Some(wanted) = self.wanted else {
            return Ok(());
        };
        // Compared in the feed: the run's own grid begins at a whole tick, so its times can be less than one tick before.
        if let Some(given) = self.given.filter(|given| given.tick(self.period, feed) == Some(at.0)) {
            // no break in time, which a restart needs: at most the scale is another
            if given.scale != wanted.scale {
                self.writer.rescale(wanted.scale)?;
                self.grid = self.grid.rescaled(wanted.scale);
            }
            // the first grid stays, else small differences would add up
            self.given = Some(given.rescaled(wanted.scale));
        } else {
            self.writer.restart(at, wanted.scale)?;
            self.grid = SeriesGrid::start(stored.get(), at.0, wanted.scale);
            self.given = Some(wanted);
        }
        self.wanted = None;
        Ok(())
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

    /// The time before which every item of it is written; None without a mark.
    fn covered(&self) -> Option<Tick> {
        match &self.items {
            // the next sample can lie one tick before its time in the feed
            Some(Items::Series(series)) if series.period.parts().1 > 1 => self.mark.map(|m| Tick(m.0.saturating_sub(1))),
            _ => self.mark,
        }
    }

    /// Adds a stretch to the list, not sealed yet: what was left out, and where the numbers go on, at `at`.
    fn note_stretch(&mut self, writer: &mut StoreWriter, origin: &[(String, String)], at: Tick) -> Result<(), SinkError> {
        // the list never speaks of items that a reader of the files does not find
        match &mut self.items {
            Some(Items::Events(items)) => items.seal()?,
            Some(Items::Series(series)) => series.writer.seal()?,
            None => {}
        }
        let list = match &mut self.list {
            Some(list) => list,
            none => {
                let def = list_def(&self.def, writer.id(), TrackNum::new(writer.next_track_number()?));
                let list = none.insert(writer.add_feed_numbers_track(&def, self.id)?);
                state_origin(writer, track_def_id(&def), origin)?;
                list
            }
        };
        let item = ItemRef {
            run: self.source,
            track: self.id,
            ordinal: self.numbers.feed().get(),
        };
        let stretch = FeedStretchOwned { item, left_out: self.left_out.clone() };
        let payload = stretch.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        // never before the last one of the list, which can stand at an item that the store refused
        let at = self.listed.map_or(at, |listed| listed.max(at));
        list.push_related(at, at, 0, &payload, &[self.numbers.stored().get()])?;
        self.listed = Some(at);
        self.told = self.told.saturating_add(self.left_out.len().max(1));
        self.left_out.clear();
        self.numbers.begin();
        Ok(())
    }

    /// Writes down where the numbers go on after items left out, for the next item at `at`.
    fn begin_stretch(&mut self, writer: &mut StoreWriter, origin: &[(String, String)], at: Tick) -> Result<(), SinkError> {
        self.note_stretch(writer, origin, at)?;
        // in the file before any item it is about, so no crash leaves items whose numbers nobody knows
        if let Some(list) = &mut self.list {
            list.seal()?;
        }
        self.shifted = false;
        Ok(())
    }

    /// Writes down what was left out after the last item, where no item follows, and how many items came too late.
    fn settle(&mut self, writer: &mut StoreWriter, origin: &[(String, String)]) -> Result<(), SinkError> {
        if self.shifted {
            // a track that has no time at all still says how many items it lacks
            let at = self.reached().unwrap_or(Tick(0));
            if let Some(Items::Events(items)) = &mut self.items {
                items.gap(at)?;
            }
            self.begin_stretch(writer, origin, at)?;
        }
        if self.late > 0 && origin.len() < TRACK_ORIGIN_ROWS_MAX {
            let rows = [origin, &[(LATE_ROW.to_owned(), self.late.to_string())]].concat();
            state_origin(writer, self.id, &rows)?;
        }
        Ok(())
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
    /// A clock, or a map from it, is refused.
    Clock {
        /// The clock.
        clock: ClockNum,
        /// Why.
        why: ClockRefused,
    },
    /// The clock map is refused.
    Map(MapError),
    /// A definition that a feed does not carry.
    Definition,
    /// The definition of a track is not one of a feed.
    Form(FormError),
    /// The definition of a track does not go with this sink.
    Track {
        /// The track.
        track: TrackNum,
        /// Why.
        why: TrackRefused,
    },
    /// The track was not defined, has ended, or is of the other kind.
    NoTrack(TrackNum),
    /// An item, or a gap that begins at it, is refused.
    Item {
        /// The track.
        track: TrackNum,
        /// The feed's number of the item.
        item: ItemNum,
        /// Why.
        why: ItemRefused,
    },
    /// The list of numbers of this track, in the run, is not whole, contradicts itself, or is longer than a sink writes.
    Shifts(TrackId),
}

/// Why a [StoreSink] refuses a clock or its map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClockRefused {
    /// It was not defined before.
    Unknown,
    /// Another clock has its number in the feed, or its key in the run.
    Other,
    /// A segment of its map is refused.
    Segment,
    /// Its map leads to the clock itself.
    ToItself,
    /// Equal clocks, under other numbers of the feed, have another map: with one of the two, items of the other would lie
    /// at wrong times.
    OtherMap,
}

/// Why a [StoreSink] refuses the definition of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrackRefused {
    /// Its number is defined already, otherwise, or the same track is under another number.
    Twice,
    /// The owner in its definition is not a run.
    Owner,
    /// The owner in its definition is neither the run of the sink nor a run among its inputs.
    NotAnInput { run: RunId },
    /// The sink has the same track from another run: each of the two runs needs a sink of its own.
    OtherRun {
        /// Its run.
        run: RunId,
        /// The number of the track that the sink has.
        first: TrackNum,
        /// The run of that track.
        of: RunId,
    },
    /// Its run is over for the feed, and another one is to follow under its number, which needs a sink of its own.
    Restarted {
        /// The run whose items the sink has.
        of: RunId,
    },
}

/// Why a [StoreSink] refuses an item or a gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ItemRefused {
    /// It does not follow the item before, or no number is left.
    Number,
    /// It starts before the item before it, or before the time up to which the track is complete.
    Order,
    /// A sample without a time grid: none was given before the first sample, or since the last gap.
    NoGrid,
    /// The track was interrupted more often, or for more changing causes, than a run keeps.
    Shifts,
}

/// A run id as text.
struct RunText<'a>(&'a RunId);

impl fmt::Display for RunText<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.record.iter().try_for_each(|b| write!(f, "{b:02x}"))?;
        write!(f, "-{:x}", self.0.nonce)
    }
}

impl fmt::Display for ClockRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Unknown => "not defined",
            Self::Other => "another clock has its number or its key",
            Self::Segment => "a segment of its map is refused",
            Self::ToItself => "its map leads to itself",
            Self::OtherMap => "equal clocks under other numbers have another map",
        })
    }
}

impl fmt::Display for TrackRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Twice => f.write_str("defined twice"),
            Self::Owner => f.write_str("its owner is not a run"),
            Self::NotAnInput { run } => write!(f, "it says that it comes from run {}, which is not an input", RunText(run)),
            Self::OtherRun { run, first, of } => write!(
                f,
                "it comes from run {}, and the same track from run {}, as track {}: each run needs a sink of its own",
                RunText(run),
                RunText(of),
                first.get()
            ),
            Self::Restarted { of } => write!(f, "its run {} is over: another run needs a sink of its own", RunText(of)),
        }
    }
}

impl fmt::Display for ItemRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Number => "does not follow the one before",
            Self::Order => "starts too early",
            Self::NoGrid => "a sample without a time grid",
            Self::Shifts => "more interruptions than a run keeps",
        })
    }
}

impl fmt::Display for SinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(_) => f.write_str("the store refused what the feed brought"),
            Self::Clock { clock, why } => write!(f, "clock {}: {why}", clock.get()),
            Self::Map(_) => f.write_str("the clock map is refused"),
            Self::Definition => f.write_str("a definition that a feed does not carry"),
            Self::Form(_) => f.write_str("the definition of a track is not one of a feed"),
            Self::Track { track, why } => write!(f, "track {}: {why}", track.get()),
            Self::NoTrack(t) => write!(f, "track {}: not defined, ended or of the other kind", t.get()),
            Self::Item { track, item, why } => write!(f, "track {}, item {}: {why}", track.get(), item.get()),
            Self::Shifts(t) => write!(f, "track {:016x}: its list of numbers is not one that a sink wrote", t.0),
        }
    }
}

impl Error for SinkError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Map(e) => Some(e),
            Self::Form(e) => Some(e),
            Self::Clock { .. } | Self::Definition | Self::Track { .. } | Self::NoTrack(_) | Self::Item { .. } | Self::Shifts(_) => None,
        }
    }
}

impl From<StoreError> for SinkError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl StoreSink {
    /// A sink for what a module puts out, into the run of `writer`, which is marked as made by a module
    /// ([mark_by_module](eventfull_store::RunWriter::mark_by_module)).
    ///
    /// `inputs` are those of the module's attach. A track starts at item 0 of this run, or of the run among `inputs` that
    /// its definition names as its owner; another owner is refused ([TrackRefused::NotAnInput]).
    pub fn for_module(writer: StoreWriter, inputs: &[Input]) -> Result<Self, SinkError> {
        writer.mark_by_module()?;
        Ok(Self::of(writer, inputs, BTreeMap::new()))
    }

    /// A sink for what the app itself writes into the run of `writer`: a copy of a recording, or the output of its own code.
    ///
    /// `inputs` say of which run and from which item on the tracks under their numbers come. Of a track that they do not
    /// name, the same holds as [for a module](Self::for_module). The run is marked as made by a module when one of `inputs`
    /// is.
    pub fn for_app(writer: StoreWriter, inputs: &[Input]) -> Result<Self, SinkError> {
        if inputs.iter().any(|i| i.by_module) {
            writer.mark_by_module()?;
        }
        let copied = inputs.iter().map(|i| (i.track, *i)).collect();
        Ok(Self::of(writer, inputs, copied))
    }

    fn of(writer: StoreWriter, inputs: &[Input], copied: BTreeMap<TrackNum, Input>) -> Self {
        Self {
            writer,
            origin: Vec::new(),
            input_runs: inputs.iter().map(|i| run_of(i.run)).collect(),
            copied,
            clocks: BTreeMap::new(),
            maps: BTreeMap::new(),
            tracks: BTreeMap::new(),
            defined: Vec::new(),
            failed: None,
        }
    }

    /// States `rows`, name and value, as the origin of every track defined from now on.
    ///
    /// For the tracks of a module: `module`, `version`, `hash`, `settings` and `inputs`. A track is refused with rows
    /// past the limits of the store ([RunWriter::origin](eventfull_store::RunWriter::origin)); settings and inputs in full
    /// stand in the record of the run. The sink adds no row for the inputs of the feed, which only the app knows by name.
    ///
    /// A track that lacks items because they came too late gets a row `late` with their count at its end, where there is
    /// room for one more row.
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
    /// The sink knows every number of the feed, also where the run no longer holds the item or the list of numbers.
    pub fn stored_item(&self, track: TrackNum, item: ItemNum) -> Option<StoredItem> {
        self.tracks.get(&track).map(|t| t.numbers.find(item))
    }

    /// Closes the run: as whole when the feed and every track of it finished, else as aborted, and why.
    pub fn close(mut self, end: FeedEnd<'_>) -> Result<RunClosed, SinkError> {
        let mut halfway = None;
        let mut settled = Ok(());
        for t in self.tracks.values_mut().filter(|t| t.items.is_some()) {
            halfway = Some("the feed ended before its tracks did");
            // the run is closed all the same
            settled = settled.and(t.settle(&mut self.writer, &self.origin));
        }
        self.tracks.clear();
        let stopped = match end {
            FeedEnd::Finished => None,
            FeedEnd::Stopped { why } => Some(why),
        };
        // what ended first is why the rest did
        let how = match self.failed.as_deref().or(stopped).or(halfway) {
            Some(why) => CloseAs::Aborted { why },
            None => CloseAs::Closed,
        };
        let closed = self.writer.close(how)?;
        settled.map(|()| closed)
    }

    fn clock(&self, clock: ClockNum) -> Result<&(u32, Clock), SinkError> {
        self.clocks.get(&clock).ok_or(SinkError::Clock { clock, why: ClockRefused::Unknown })
    }

    /// Tells the store up to when the feed's `clock` is covered: up to the mark of the slowest of its tracks, those that
    /// name an equal clock included.
    fn cover(&self, clock: ClockNum) -> Result<(), SinkError> {
        let (number, clock) = self.clock(clock)?;
        let going = self.tracks.values().filter(|t| t.def.clock.get() == *number && t.items.is_some());
        // None, for a track without a mark, is before any
        if let Some(until) = going.map(SinkTrack::covered).min().flatten() {
            self.writer.cover_to(clock, until);
        }
        Ok(())
    }

    fn define_clock(&mut self, def: &ClockDefOwned) -> Result<(), SinkError> {
        let other = SinkError::Clock { clock: def.number, why: ClockRefused::Other };
        let clock = clock_from_tape(def)?;
        if let Some((_, known)) = self.clocks.get(&def.number) {
            return if *known == clock { Ok(()) } else { Err(other) };
        }
        // equal clocks are one, also one that the app added to the run before
        let number = match self.writer.clock_number(&clock) {
            Some(number) => number,
            None => match self.writer.add_clock(&clock) {
                Err(StoreError::Refused(Refused::ClockTaken { .. })) => return Err(other),
                added => added?,
            },
        };
        self.clocks.insert(def.number, (number, clock));
        Ok(())
    }

    fn define_map(&mut self, map: &ClockMapOwned) -> Result<(), SinkError> {
        let refused = |why| SinkError::Clock { clock: map.from, why };
        let segments: Option<Vec<_>> = map.segments.iter().map(segment_from_tape).collect();
        let segments = segments.ok_or(refused(ClockRefused::Segment))?;
        let ((from, from_clock), (to, to_clock)) = (self.clock(map.from)?, self.clock(map.to)?);
        let between = (*from, *to);
        let given_as = (map.from, map.to);
        if from == to {
            return Err(refused(ClockRefused::ToItself));
        }
        let map = ClockMap::new(from_clock.key(), to_clock.key(), segments).map_err(SinkError::Map)?;
        match self.maps.get_mut(&between) {
            Some(held) if held.map == map => {
                held.given_as.insert(given_as);
            }
            Some(held) if held.given_as.iter().any(|other| *other != given_as) => return Err(refused(ClockRefused::OtherMap)),
            _ => {
                self.writer.add_map(&map)?;
                self.maps.insert(between, HeldMap { map, given_as: BTreeSet::from([given_as]) });
            }
        }
        Ok(())
    }

    /// The run whose items the feed numbers in the track of `def`, and its first item in the feed.
    fn source(&self, def: &TrackDefOwned) -> Result<(RunId, ItemNum), SinkError> {
        if let Some(input) = self.copied.get(&def.number) {
            return Ok((run_of(input.run), input.first_item));
        }
        if def.owner == [0; 32] {
            return Ok((self.writer.id(), ItemNum::ZERO));
        }
        let refused = |why| SinkError::Track { track: def.number, why };
        let run = RunId::from_tape(&OwnerId(def.owner)).ok_or(refused(TrackRefused::Owner))?;
        if run != self.writer.id() && !self.input_runs.contains(&run) {
            return Err(refused(TrackRefused::NotAnInput { run }));
        }
        Ok((run, ItemNum::ZERO))
    }

    fn define_track(&mut self, definition: &DescribeOwned, def: &TrackDefOwned) -> Result<(), SinkError> {
        if self.tracks.contains_key(&def.number) {
            return Err(SinkError::Track { track: def.number, why: TrackRefused::Twice });
        }
        // a list of numbers is of one run: this one makes its own
        if def.dimensions.iter().any(|d| d.name == FEED_DIMENSION) {
            return Err(SinkError::Definition);
        }
        let record = definition.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        let form = TrackForm::read(&record).map_err(SinkError::Form)?;
        let (source, first) = self.source(def)?;
        let id = track_def_id(def);
        // one that ended counts too: the run holds its items
        if let Some((first, t)) = self.tracks.iter().find(|(_, t)| t.id == id) {
            let why = if t.source == source {
                TrackRefused::Twice
            } else {
                TrackRefused::OtherRun { run: source, first: *first, of: t.source }
            };
            return Err(SinkError::Track { track: def.number, why });
        }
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
                given: None,
                wanted: None,
                period,
            })),
        };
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
            listed: None,
            told: 0,
            last: None,
            mark: None,
            late: 0,
        };
        self.tracks.insert(def.number, track);
        Ok(())
    }
}

fn run_of(run: eventfull_feed_api::RunId) -> RunId {
    RunId { record: run.record, nonce: run.nonce }
}

/// Item `item` of `track` is refused.
fn refused(track: TrackNum, item: ItemNum, why: ItemRefused) -> SinkError {
    SinkError::Item { track, item, why }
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
        match definition {
            DescribeOwned::Clock(def) => return self.define_clock(def),
            DescribeOwned::Map(map) => return self.define_map(map),
            DescribeOwned::Bundle { hash, bytes } => self.writer.add_bundle(hash, bytes)?,
            DescribeOwned::Track(def) => self.define_track(definition, def)?,
            _ => return Err(SinkError::Definition),
        }
        self.defined.push(definition.clone());
        Ok(())
    }

    /// Refused for a track that the sink has, one that ended included: the items of the other run would follow on its own.
    fn restart(&mut self, track: TrackNum) -> Result<(), SinkError> {
        match self.tracks.get(&track) {
            Some(t) => Err(SinkError::Track { track, why: TrackRefused::Restarted { of: t.source } }),
            None => Ok(()),
        }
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
            return Err(refused(track, number, ItemRefused::Number));
        }
        // the store would keep it as late, in another run
        if t.reached().is_some_and(|reached| item.start < reached) {
            return Err(refused(track, number, ItemRefused::Order));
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

    /// The grid counts by the numbers of the feed. A run begins each stretch at a whole tick: where one starts within a
    /// period that is no whole number of ticks, its times are less than one tick before those of the feed.
    fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), SinkError> {
        let t = going(&mut self.tracks, track)?;
        let Some(Items::Series(series)) = &mut t.items else {
            return Err(SinkError::NoTrack(track));
        };
        let next = t.numbers.feed();
        if grid.tick(series.period, next).is_none() {
            return Err(refused(track, next, ItemRefused::Number));
        }
        // written with the next sample: the store refuses a stretch without one
        series.wanted = Some(grid);
        Ok(())
    }

    fn push_samples<T: FeedSample>(&mut self, track: TrackNum, values: &[T]) -> Result<(), SinkError> {
        let t = going(&mut self.tracks, track)?;
        let Some(Items::Series(series)) = &mut t.items else {
            return Err(SinkError::NoTrack(track));
        };
        if values.is_empty() {
            return Ok(());
        }
        // the store refuses a part of a sample
        let count = u64::try_from(values.len()).unwrap_or(u64::MAX).checked_div(series.lanes.into()).unwrap_or(0);
        let next = t.numbers.feed();
        if !t.numbers.has_room(count) {
            return Err(refused(track, next, ItemRefused::Number));
        }
        let grid = series.wanted.or(series.given).ok_or(refused(track, next, ItemRefused::NoGrid))?;
        let at = grid.tick(series.period, next).map(Tick).ok_or(refused(track, next, ItemRefused::Number))?;
        if t.mark.is_some_and(|mark| at < mark) {
            return Err(refused(track, next, ItemRefused::Order));
        }
        series.take_grid(next, t.numbers.stored(), at)?;
        if t.shifted {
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
        let refused = |why| refused(gap.track, gap.first_item, why);
        if gap.items == 0 || gap.first_item != t.numbers.feed() || !t.numbers.has_room(gap.items) {
            return Err(refused(ItemRefused::Number));
        }
        let cause = kept_cause(gap.cause);
        if t.left_out.last().is_none_or(|l| l.cause != cause) {
            if t.told.saturating_add(t.left_out.len()) >= SHIFTS_MAX {
                return Err(refused(ItemRefused::Shifts));
            }
            if t.left_out.len() >= LEFT_OUT_MAX {
                // a stretch without an item keeps the causes so far; before the first item it has no time to stand at
                let at = t.reached().ok_or(refused(ItemRefused::Shifts))?;
                t.note_stretch(&mut self.writer, &self.origin, at)?;
            }
        }
        add_left_out(&mut t.left_out, LeftOut { cause, items: gap.items });
        t.numbers.skip(gap.items);
        t.shifted = true;
        if let Some(Items::Series(series)) = &mut t.items {
            // the time after a gap is not known until the feed says it
            (series.given, series.wanted) = (None, None);
        }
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
        let why = match how {
            HowOwned::Finished => None,
            HowOwned::Failed(why) => Some(why.as_str()),
            _ => Some("stopped before its end"),
        };
        // the first is what the others follow from
        if self.failed.is_none() {
            self.failed = why.map(|why| format!("{}: {why}", t.def.label));
        }
        let clock = t.clock;
        // it holds the others back no more
        self.cover(clock)
    }
}
