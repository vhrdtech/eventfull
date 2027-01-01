//! What a feed brings, into a run of a store.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::task::{Context, Poll};

use eventfull_core::{FeedStretchOwned, ItemRef, LeftOut, RunId, TRACK_ORIGIN_ROWS_MAX, TrackId};
use eventfull_feed::{EventRef, FeedSample, FormError, LevelsBatch, TrackForm, TrackShape, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Input, Late};
use eventfull_look::{LookError, RunLookOwned, is_run_look};
use eventfull_store::describe::{clock_from_tape, segment_from_tape, track_def_id};
use eventfull_store::{CloseAs, EventsOptions, EventsWriter, Refused, RunClosed, SeriesChain, SeriesWriter, StoreError, StoreWriter};
use eventfull_time::{Clock, ClockKey, ClockMap, MapError, Tick};
use exact_units::Bytes;
use shrink_wrap::prelude::*;
use ww_tape::{
    ClockDefOwned, ClockMapOwned, ClockNum, DescribeOwned, ItemNum, Magnitude, OwnerId, Ratio64, SeriesGrid, TrackDefOwned, TrackNum,
    TypedItemOwned,
};

use crate::bank_sink::SinkBank;
use crate::numbers::{
    FEED_DIMENSION, LEFT_OUT_MAX, SHIFTS_MAX, SOURCE_ROW, StoredItem, Stretches, add_left_out, kept_cause, list_def, source_row,
};

/// The row of a track's origin that says how many of its items came too late, where some did.
const LATE_ROW: &str = "late";

/// The row of a track's origin that says how many of its items were left out on the way, where some were.
const LEFT_OUT_ROW: &str = "left_out";

/// The names of the rows that the sink writes itself: those above for a track, the source for its list.
const OWN_ROWS: [&str; 3] = [LATE_ROW, LEFT_OUT_ROW, SOURCE_ROW];

/// Most rows of the origin that the caller gives, so that the two of a track and the one of its list always have a place.
pub const ORIGIN_ROWS_MAX: usize = TRACK_ORIGIN_ROWS_MAX - 2;

/// Most bytes that a module's output brings into its run unless the app says otherwise: 64 GiB.
///
/// An hour of 4 million complex samples per second of 16 bits each part is 58 GB, so an honest output of that size fits.
/// One that never stops ends before it fills a usual disk.
pub const OUTPUT_BYTES_MAX: Bytes<u64> = Bytes::new(64 << 30);

/// Most clocks of a run that a module makes.
///
/// A module has a clock for each device or stream that it decodes, beside those of its inputs. Every clock of every run is
/// looked at when a view names them, in the time of a frame.
pub const MODULE_CLOCKS_MAX: usize = 256;

/// Bytes counted for an item beside its payload and relations, so that empty items count: its start, its end, its flags
/// and where its payload lies.
const ITEM_BYTES: u64 = 32;

/// Bytes counted for each break in a track: the item of its list, the head of the block that ends early and its places in
/// the index.
const STRETCH_BYTES: u64 = 256;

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
    /// The banks of digital signals
    banks: BTreeMap<TrackNum, SinkBank>,
    /// Bundles and tracks taken, to know one that comes again
    defined: Vec<DescribeOwned>,
    /// Why the first track that did not finish did not
    failed: Option<String>,
    /// Whether the run is marked as made by a module
    by_module: bool,
    brought: Brought,
}

/// How much a feed brought, and how much it may.
struct Brought {
    bytes: u64,
    max: Bytes<u64>,
    /// It would have brought more: nothing is taken since
    over: bool,
}

impl Brought {
    /// Counts `bytes` more before they are written; refused once they would pass the limit, and from then on.
    fn take(&mut self, bytes: u64) -> Result<(), SinkError> {
        let all = self.bytes.checked_add(bytes).filter(|all| !self.over && *all <= self.max.get());
        self.over = all.is_none();
        self.bytes = all.ok_or(SinkError::Full { max: self.max })?;
        Ok(())
    }
}

/// The bytes of `values`, `size` each.
fn bytes_of(values: usize, size: usize) -> u64 {
    u64::try_from(values.saturating_mul(size)).unwrap_or(u64::MAX)
}

/// A map of the run, between two of its clocks.
struct HeldMap {
    map: ClockMap,
    /// From which clock to which it leads by the numbers of the feed: more than one pair where equal clocks have one number
    given_as: BTreeSet<(ClockNum, ClockNum)>,
}

struct SinkTrack {
    /// Its definition in the run
    def: TrackDefOwned,
    id: TrackId,
    /// The run whose items the feed numbers
    source: RunId,
    /// None once it ended
    items: Option<Items>,
    numbers: Stretches,
    /// The next item begins a stretch: it is the first, or items before it were left out
    shifted: bool,
    /// What was left out since the last stretch, at most [LEFT_OUT_MAX] entries
    left_out: Vec<LeftOut>,
    /// How many items were left out so far
    lacks: u64,
    /// Its list of numbers
    list: EventsWriter,
    /// The newest piece of a store in memory when the last stretch was written; None in a file
    piece: Option<u64>,
    /// The start of the last item of the list
    listed: Option<Tick>,
    /// How many entries of [SHIFTS_MAX] are in the list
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

    /// Whether items before the next one were left out, and the list does not say so yet.
    fn lacks_items(&self) -> bool {
        self.shifted && self.numbers.feed() > ItemNum::ZERO
    }

    /// Tells the store how far it is written. Nothing is said of any other track.
    fn cover(&self, writer: &StoreWriter) {
        if let Some(until) = self.covered() {
            writer.cover_track_to(self.id, until);
            // no later item of the list starts before it either
            writer.cover_track_to(self.list.id(), until);
        }
    }

    /// Adds a stretch to the list, not sealed yet: what was left out, and where the numbers go on, at `at`.
    fn note_stretch(&mut self, at: Tick) -> Result<(), SinkError> {
        // the list never speaks of items that a reader of the files does not find
        match &mut self.items {
            Some(Items::Events(items)) => items.seal()?,
            Some(Items::Series(series)) => series.writer.seal()?,
            None => {}
        }
        let item = ItemRef {
            run: self.source,
            track: self.id,
            ordinal: self.numbers.feed().get(),
        };
        let stretch = FeedStretchOwned { item, left_out: self.left_out.clone() };
        let payload = stretch.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        // never before the last one of the list, which can stand at an item that the store refused
        let at = self.listed.map_or(at, |listed| listed.max(at));
        self.list.push_related(at, at, 0, &payload, &[self.numbers.stored().get()])?;
        self.listed = Some(at);
        self.told = self.told.saturating_add(self.left_out.len());
        self.left_out.clear();
        self.numbers.begin();
        Ok(())
    }

    /// Writes down where the numbers go on, for the next item at `at`.
    fn begin_stretch(&mut self, writer: &StoreWriter, at: Tick) -> Result<(), SinkError> {
        self.note_stretch(at)?;
        // asked before the stretch is placed: one that opens a new piece is at worst said once more
        self.piece = writer.memory_newest_piece();
        // in the file before any item it is about, so no crash leaves items whose numbers nobody knows
        self.list.seal()?;
        self.shifted = false;
        Ok(())
    }

    /// Writes down where the numbers go on where that is needed before the next item, at `at`: at the first one, after
    /// items left out, and in each new piece of a store in memory, which drops the pieces before.
    fn number_next(&mut self, writer: &StoreWriter, at: Tick) -> Result<(), SinkError> {
        // a run in a file has no pieces to ask for
        if self.shifted || (self.piece.is_some() && writer.memory_newest_piece() != self.piece) {
            self.begin_stretch(writer, at)?;
        }
        Ok(())
    }

    /// Writes down what was left out after the last item, where no item follows, and in the origin how many items were
    /// left out and how many came too late. The first error counts, and nothing is skipped for it.
    fn settle(&mut self, writer: &StoreWriter, origin: &[(String, String)]) -> Result<(), SinkError> {
        let listed = if self.lacks_items() { self.end_list(writer) } else { Ok(()) };
        let counts = [(LEFT_OUT_ROW, self.lacks), (LATE_ROW, self.late)];
        let counts: Vec<_> = counts.into_iter().filter(|(_, n)| *n > 0).collect();
        if counts.is_empty() {
            return listed;
        }
        let rows = counts.into_iter().map(|(name, n)| (name.to_owned(), n.to_string()));
        let rows: Vec<_> = origin.iter().cloned().chain(rows).collect();
        listed.and(state_origin(writer, self.id, &rows).map_err(SinkError::Store))
    }

    /// Writes the stretch after the last item.
    fn end_list(&mut self, writer: &StoreWriter) -> Result<(), SinkError> {
        // a track that has no time at all still says how many items it lacks
        let at = self.reached().unwrap_or(Tick(0));
        if let Some(Items::Events(items)) = &mut self.items {
            items.gap(at)?;
        }
        self.begin_stretch(writer, at)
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

impl<'a> FeedEnd<'a> {
    /// The end of the run of a job that ended `how`.
    pub(crate) fn of(how: &'a HowOwned) -> Self {
        match how {
            HowOwned::Finished => Self::Finished,
            HowOwned::Failed(why) => Self::Stopped { why },
            _ => Self::Stopped { why: "it was stopped" },
        }
    }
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
    /// A definition that a feed does not carry, and that is no look of this run's items.
    Definition,
    /// How the items of an output are shown cannot be used.
    Look(LookError),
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
    /// The list of numbers of this track, in the run, is not whole or contradicts itself, or its origin does not name the
    /// run it is from.
    Shifts(TrackId),
    /// The list of numbers of a track is past a limit that no sink passes, and nothing of it is taken.
    ListTooLarge {
        /// The track.
        track: TrackId,
        /// The limit.
        limit: ListLimit,
    },
    /// The feed would bring more than the run may take ([StoreSink::with_bytes_max]). Nothing of it is stored, and nothing
    /// after it is taken.
    Full {
        /// The limit.
        max: Bytes<u64>,
    },
}

/// What a list of numbers has too much of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ListLimit {
    /// Items in one view.
    Items,
    /// Bytes read at once.
    Bytes,
    /// Bytes of one item.
    StretchBytes,
    /// Causes in one item.
    Causes,
    /// Causes in the whole list.
    Shifts,
}

/// Why a [StoreSink] refuses a clock or its map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClockRefused {
    /// It was not defined before.
    Unknown,
    /// Another clock has its number in the feed, or its key in the run.
    Other,
    /// Its owner is neither the run of the sink nor a run among its inputs. Nobody shares a clock with every run.
    NotAnInput,
    /// An input has another clock under its key, no input has this one, and this run is made by a module.
    OtherInInput,
    /// The run is made by a module and has [MODULE_CLOCKS_MAX] clocks.
    TooMany,
    /// It counts places, not time: a feed carries tracks of time only.
    Places,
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
    /// Its number is defined already, otherwise, or the same track is under another number or in the run already.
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
            Self::NotAnInput => "its owner is neither this run nor a run among its inputs",
            Self::OtherInInput => "an input has another clock with its key",
            Self::TooMany => "a module's run has no more clocks than this one has",
            Self::Places => "it counts places, not time",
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

impl fmt::Display for ListLimit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Items => "items",
            Self::Bytes => "bytes",
            Self::StretchBytes => "bytes in one item",
            Self::Causes => "causes in one item",
            Self::Shifts => "causes",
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
            Self::Look(_) => f.write_str("how the items of an output are shown cannot be used"),
            Self::Form(_) => f.write_str("the definition of a track is not one of a feed"),
            Self::Track { track, why } => write!(f, "track {}: {why}", track.get()),
            Self::NoTrack(t) => write!(f, "track {}: not defined, ended or of the other kind", t.get()),
            Self::Item { track, item, why } => write!(f, "track {}, item {}: {why}", track.get(), item.get()),
            Self::Shifts(t) => write!(f, "track {:016x}: its list of numbers is not one that a sink wrote", t.0),
            Self::ListTooLarge { track, limit } => write!(f, "track {:016x}: its list of numbers has too many {limit}", track.0),
            Self::Full { max } => write!(f, "the feed brought more than {} bytes, the limit of this run", max.get()),
        }
    }
}

impl Error for SinkError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Map(e) => Some(e),
            Self::Form(e) => Some(e),
            Self::Look(e) => Some(e),
            Self::Clock { .. }
            | Self::Definition
            | Self::Track { .. }
            | Self::NoTrack(_)
            | Self::Item { .. }
            | Self::Shifts(_)
            | Self::ListTooLarge { .. }
            | Self::Full { .. } => None,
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
    /// its definition names as its owner; another owner is refused ([TrackRefused::NotAnInput]). The output is at most
    /// [OUTPUT_BYTES_MAX] unless [with_bytes_max](Self::with_bytes_max) says otherwise.
    pub fn for_module(writer: StoreWriter, inputs: &[Input]) -> Result<Self, SinkError> {
        writer.mark_by_module()?;
        Ok(Self {
            by_module: true,
            ..Self::of(writer, inputs, BTreeMap::new()).with_bytes_max(OUTPUT_BYTES_MAX)
        })
    }

    /// A sink for what the app itself writes into the run of `writer`: a copy of a recording, or the output of its own code.
    ///
    /// `inputs` say of which run and from which item on the tracks under their numbers come. Of a track that they do not
    /// name, the same holds as [for a module](Self::for_module). The run is marked as made by a module when one of `inputs`
    /// is. It takes as much as comes: a recording is as long as it is.
    pub fn for_app(writer: StoreWriter, inputs: &[Input]) -> Result<Self, SinkError> {
        let by_module = inputs.iter().any(|i| i.by_module);
        if by_module {
            writer.mark_by_module()?;
        }
        let copied = inputs.iter().map(|i| (i.track, *i)).collect();
        Ok(Self { by_module, ..Self::of(writer, inputs, copied) })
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
            banks: BTreeMap::new(),
            defined: Vec::new(),
            failed: None,
            by_module: false,
            brought: Brought { bytes: 0, max: Bytes::new(u64::MAX), over: false },
        }
    }

    /// Lets the feed bring `max` bytes at most.
    ///
    /// Everything it brings counts, as it comes and not as the store packs it: payloads, samples, relations, definitions,
    /// a map that comes again too, and what the list of numbers takes. Each item counts a few bytes more, so empty ones
    /// fill a run as well. The write that would pass the limit is refused with [SinkError::Full], and so is every one
    /// after it. [close](Self::close) then leaves the run aborted for that reason.
    ///
    /// It says nothing about how much room the disk has.
    #[must_use]
    pub fn with_bytes_max(mut self, max: Bytes<u64>) -> Self {
        self.brought.max = max;
        self
    }

    /// States `rows`, name and value, as the origin of every track defined from now on.
    ///
    /// For the tracks of a module: `module`, `version`, `hash`, `settings` and `inputs`. A track is refused with rows
    /// past the limits of the store ([RunWriter::origin](eventfull_store::RunWriter::origin)), with more than
    /// [ORIGIN_ROWS_MAX], and with one that has the name of a row of the sink. Settings and inputs in full stand in the
    /// record of the run. The sink adds no row for the inputs of the feed, which only the app knows by name.
    ///
    /// When a track ends, or the run closes, the sink adds a row `left_out` with the number of items that the feed left
    /// out, and a row `late` with the number of those that came too late, each only where there are any. The list of
    /// numbers of a track has a row `source_run`.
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
    /// is defined. A bank of digital signals has none.
    pub fn late_items(&self, track: TrackNum) -> Option<u64> {
        self.tracks.get(&track).map(|t| t.late).or_else(|| self.banks.contains_key(&track).then_some(0))
    }

    /// What the run holds of the feed's `item` of `track`; None before the track is defined, and for a bank of digital signals,
    /// which goes on by its time.
    ///
    /// The sink knows every number of the feed, also where the run no longer holds the item or the list of numbers.
    pub fn stored_item(&self, track: TrackNum, item: ItemNum) -> Option<StoredItem> {
        self.tracks.get(&track).map(|t| t.numbers.find(item))
    }

    /// The track of the run that holds `track` of the feed, a bank too; None before it is defined.
    pub(crate) fn stored_track(&self, track: TrackNum) -> Option<TrackId> {
        self.tracks.get(&track).map(|t| t.id).or_else(|| self.banks.get(&track).map(SinkBank::id))
    }

    /// The number that the next item of `track` gets in the run; None before it is defined, and for a bank.
    pub(crate) fn next_stored(&self, track: TrackNum) -> Option<ItemNum> {
        self.tracks.get(&track).map(|t| t.numbers.stored())
    }

    /// The key of `clock` of the feed; None before it is defined.
    pub(crate) fn clock_key(&self, clock: ClockNum) -> Option<ClockKey> {
        self.clocks.get(&clock).map(|(_, clock)| clock.key())
    }

    /// Closes the run: as whole when the feed and every track of it finished, else as aborted, and why.
    ///
    /// A track that cannot be finished does not keep the run or another track from closing: the first error is given once
    /// the run is closed.
    pub fn close(mut self, end: FeedEnd<'_>) -> Result<RunClosed, SinkError> {
        let mut halfway = None;
        let mut settled = Ok(());
        for t in self.tracks.values_mut().filter(|t| t.items.is_some()) {
            halfway = Some("the feed ended before its tracks did");
            // the run is closed all the same
            settled = settled.and(t.settle(&self.writer, &self.origin));
        }
        for bank in self.banks.values_mut().filter(|b| !b.is_ended()) {
            halfway = Some("the feed ended before its tracks did");
            settled = settled.and(bank.end().map_err(SinkError::Store));
        }
        self.tracks.clear();
        self.banks.clear();
        let stopped = match end {
            FeedEnd::Finished => None,
            FeedEnd::Stopped { why } => Some(why),
        };
        let full = self.brought.over.then(|| SinkError::Full { max: self.brought.max }.to_string());
        // a full run ends everything else, and of the rest what ended first is why the others did
        let how = match full.as_deref().or(self.failed.as_deref()).or(stopped).or(halfway) {
            Some(why) => CloseAs::Aborted { why },
            None => CloseAs::Closed,
        };
        let closed = self.writer.close(how);
        settled.and(closed.map_err(SinkError::Store))
    }

    fn clock(&self, clock: ClockNum) -> Result<&(u32, Clock), SinkError> {
        self.clocks.get(&clock).ok_or(SinkError::Clock { clock, why: ClockRefused::Unknown })
    }

    fn define_clock(&mut self, def: &ClockDefOwned) -> Result<(), SinkError> {
        let other = SinkError::Clock { clock: def.number, why: ClockRefused::Other };
        // one that names no owner is the sending run's, as a track is
        let of = RunId::from_tape(&OwnerId(def.owner));
        if def.owner != [0; 32] && of.is_none_or(|run| run != self.writer.id() && !self.input_runs.contains(&run)) {
            return Err(SinkError::Clock { clock: def.number, why: ClockRefused::NotAnInput });
        }
        let clock = clock_from_tape(def)?;
        if !clock.counts_time() {
            return Err(SinkError::Clock { clock: def.number, why: ClockRefused::Places });
        }
        if let Some((_, known)) = self.clocks.get(&def.number) {
            return if *known == clock { Ok(()) } else { Err(other) };
        }
        // equal clocks are one, also one that the app added to the run before
        let number = if let Some(number) = self.writer.clock_number(&clock) {
            number
        } else {
            // the run's clocks are its own; a module that says a clock of its inputs says it as they do
            if self.by_module && self.writer.clock_differs(&clock, &self.input_runs) {
                return Err(SinkError::Clock { clock: def.number, why: ClockRefused::OtherInInput });
            }
            if self.by_module && self.writer.clocks_len() >= MODULE_CLOCKS_MAX {
                return Err(SinkError::Clock { clock: def.number, why: ClockRefused::TooMany });
            }
            match self.writer.add_clock(&clock) {
                Err(StoreError::Refused(Refused::ClockTaken { .. })) => return Err(other),
                added => added?,
            }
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

    /// Keeps `item`, how the items of an output are shown. Only the app writes one: a feed carries no typed item, so none
    /// comes from a module by itself.
    fn define_look(&self, item: &TypedItemOwned) -> Result<(), SinkError> {
        if !is_run_look(&item.ty.krate.crate_id, &item.ty.path, item.ty.wire) {
            return Err(SinkError::Definition);
        }
        let look = RunLookOwned::read(&item.value).map_err(SinkError::Look)?;
        let run = self.writer.id();
        if !look.is_of(&run.record, run.nonce) {
            return Err(SinkError::Definition);
        }
        Ok(self.writer.typed_item(item)?)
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
        if self.tracks.contains_key(&def.number) || self.banks.contains_key(&def.number) {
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
        if self.banks.values().any(|bank| bank.id() == id) {
            return Err(SinkError::Track { track: def.number, why: TrackRefused::Twice });
        }
        // before anything of it is written: a list beside a track of the app would say wrong numbers
        if self.writer.live().described()?.track_by_id(id).is_some() {
            return Err(SinkError::Track { track: def.number, why: TrackRefused::Twice });
        }
        let own_row = |(name, _): &(String, String)| OWN_ROWS.contains(&name.as_str());
        if self.origin.len() > ORIGIN_ROWS_MAX || self.origin.iter().any(own_row) {
            return Err(StoreError::Refused(Refused::BadOrigin { track: id }).into());
        }
        let mut own = def.clone();
        own.clock = ClockNum::new(self.clock(def.clock)?.0);
        // the run's
        own.owner = [0; 32];
        if let TrackShape::Levels(shape) = form.shape {
            own.number = TrackNum::new(self.writer.next_track_number()?);
            let bank = SinkBank::add(&mut self.writer, &own, shape, first)?;
            state_origin(&self.writer, id, &self.origin)?;
            self.banks.insert(def.number, bank);
            return Ok(());
        }
        // The list and its source are there before the track: nobody sees the track and takes its numbers for its own.
        let list = list_def(&own, self.writer.id(), TrackNum::new(self.writer.next_track_number()?));
        let list_origin = [self.origin.as_slice(), &[source_row(source)]].concat();
        self.writer.origin(track_def_id(&list), &list_origin)?;
        let list = self.writer.add_feed_numbers_track(&list, id)?;
        own.number = TrackNum::new(self.writer.next_track_number()?);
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
            // taken above
            TrackShape::Levels(_) => return Err(SinkError::Form(FormError::Kind(def.number))),
        };
        state_origin(&self.writer, id, &self.origin)?;
        let track = SinkTrack {
            def: own,
            id,
            source,
            items: Some(items),
            numbers: Stretches::starting(first),
            shifted: true,
            left_out: Vec::new(),
            lacks: 0,
            list,
            piece: None,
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

/// The bytes of a definition as the feed brings it.
fn encoded(definition: &DescribeOwned) -> Result<u64, StoreError> {
    let bytes = definition.to_ww_bytes_owned().map_err(StoreError::Encode)?;
    Ok(bytes_of(bytes.len(), 1))
}

/// Item `item` of `track` is refused.
pub(crate) fn refused(track: TrackNum, item: ItemNum, why: ItemRefused) -> SinkError {
    SinkError::Item { track, item, why }
}

/// Track `track`, unless it is not defined or has ended.
fn going(tracks: &mut BTreeMap<TrackNum, SinkTrack>, track: TrackNum) -> Result<&mut SinkTrack, SinkError> {
    tracks.get_mut(&track).filter(|t| t.items.is_some()).ok_or(SinkError::NoTrack(track))
}

/// Bank `track`, unless it is not defined or has ended.
fn bank_going(banks: &mut BTreeMap<TrackNum, SinkBank>, track: TrackNum) -> Result<&mut SinkBank, SinkError> {
    banks.get_mut(&track).filter(|b| !b.is_ended()).ok_or(SinkError::NoTrack(track))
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
        let bytes = match definition {
            DescribeOwned::Bundle { hash, bytes } => bytes_of(hash.len().saturating_add(bytes.len()), 1),
            // twice, for the list of numbers beside the track
            DescribeOwned::Track(_) => encoded(definition)?.saturating_mul(2).saturating_add(STRETCH_BYTES),
            DescribeOwned::Clock(_) | DescribeOwned::Map(_) | DescribeOwned::Item(_) => encoded(definition)?,
            _ => return Err(SinkError::Definition),
        };
        self.brought.take(bytes.saturating_add(ITEM_BYTES))?;
        match definition {
            DescribeOwned::Clock(def) => return self.define_clock(def),
            DescribeOwned::Map(map) => return self.define_map(map),
            DescribeOwned::Bundle { hash, bytes } => self.writer.add_bundle(hash, bytes)?,
            DescribeOwned::Track(def) => self.define_track(definition, def)?,
            DescribeOwned::Item(item) => self.define_look(item)?,
            _ => return Err(SinkError::Definition),
        }
        self.defined.push(definition.clone());
        Ok(())
    }

    /// Refused for a track that the sink has, one that ended included: the items of the other run would follow on its own.
    fn restart(&mut self, track: TrackNum) -> Result<(), SinkError> {
        match self.tracks.get(&track) {
            Some(t) => Err(SinkError::Track { track, why: TrackRefused::Restarted { of: t.source } }),
            None if self.banks.contains_key(&track) => Err(SinkError::Track { track, why: TrackRefused::Twice }),
            None => Ok(()),
        }
    }

    /// The numbers of the feed go on: [stored_item](StoreSink::stored_item) says which items of the run they are.
    fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, SinkError> {
        if self.banks.contains_key(&track) {
            return Ok(bank_going(&mut self.banks, track)?.begin(first_item));
        }
        let t = going(&mut self.tracks, track)?;
        let begun = t.numbers.stored() > ItemNum::ZERO || t.listed.is_some() || !t.left_out.is_empty();
        if !begun && first_item != t.numbers.feed() {
            t.numbers = Stretches::starting(first_item);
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
        let lacks = t.lacks_items();
        let Some(Items::Events(writer)) = &mut t.items else {
            return Err(SinkError::NoTrack(track));
        };
        let bytes = bytes_of(item.payload.len(), 1).saturating_add(bytes_of(item.relations.len(), size_of::<u64>()));
        self.brought.take(bytes.saturating_add(ITEM_BYTES))?;
        if lacks {
            writer.gap(item.start)?;
        }
        t.number_next(&self.writer, item.start)?;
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
        self.brought.take(STRETCH_BYTES)?;
        // written with the next sample: the store refuses a stretch without one
        series.wanted = Some(grid);
        Ok(())
    }

    fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), SinkError> {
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
        // refused whole, before anything says that they came
        let last = next.checked_add(count.saturating_sub(1)).and_then(|last| grid.tick(series.period, last));
        if last.is_none() {
            return Err(refused(track, next, ItemRefused::Number));
        }
        if t.mark.is_some_and(|mark| at < mark) {
            return Err(refused(track, next, ItemRefused::Order));
        }
        self.brought.take(bytes_of(values.len(), size_of::<T>()).saturating_add(ITEM_BYTES))?;
        series.take_grid(next, t.numbers.stored(), at)?;
        t.number_next(&self.writer, at)?;
        let Some(Items::Series(series)) = &mut t.items else {
            return Err(SinkError::NoTrack(track));
        };
        series.writer.push_flagged(values, flags)?;
        t.numbers.add(count);
        t.last = series.tick(t.numbers.stored().checked_sub(1));
        Ok(())
    }

    /// A bank is written by its time: the run's own bank numbers its changes.
    fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), SinkError> {
        let bank = bank_going(&mut self.banks, batch.track)?;
        // the levels at a break are written anew
        let bytes = if bank.breaks(batch) {
            bytes_of(batch.size(), 1).saturating_add(STRETCH_BYTES)
        } else {
            bytes_of(batch.changes_size(), 1)
        };
        self.brought.take(bytes.saturating_add(ITEM_BYTES))?;
        bank.push(batch)
    }

    fn gap(&mut self, gap: Gap) -> Result<(), SinkError> {
        if self.banks.contains_key(&gap.track) {
            return bank_going(&mut self.banks, gap.track)?.gap(&gap);
        }
        let t = going(&mut self.tracks, gap.track)?;
        let refused = |why| refused(gap.track, gap.first_item, why);
        if gap.items == 0 || gap.first_item != t.numbers.feed() || !t.numbers.has_room(gap.items) {
            return Err(refused(ItemRefused::Number));
        }
        // for the stretch after it, and for one that has to keep the causes so far
        self.brought.take(STRETCH_BYTES)?;
        let cause = kept_cause(gap.cause);
        if t.left_out.last().is_none_or(|l| l.cause != cause) {
            if t.told.saturating_add(t.left_out.len()) >= SHIFTS_MAX {
                return Err(refused(ItemRefused::Shifts));
            }
            if t.left_out.len() >= LEFT_OUT_MAX {
                // a stretch without an item keeps the causes so far; before the first item it has no time to stand at
                let at = t.reached().ok_or(refused(ItemRefused::Shifts))?;
                t.note_stretch(at)?;
            }
        }
        add_left_out(&mut t.left_out, LeftOut { cause, items: gap.items });
        t.numbers.skip(gap.items);
        t.lacks = t.lacks.saturating_add(gap.items);
        t.shifted = true;
        if let Some(Items::Series(series)) = &mut t.items {
            // the time after a gap is not known until the feed says it
            (series.given, series.wanted) = (None, None);
        }
        Ok(())
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), SinkError> {
        if self.banks.contains_key(&track) {
            return Ok(bank_going(&mut self.banks, track)?.mark(until)?);
        }
        let t = going(&mut self.tracks, track)?;
        t.mark = t.mark.max(Some(until));
        t.cover(&self.writer);
        Ok(())
    }

    fn late(&mut self, late: Late) -> Result<(), SinkError> {
        let t = going(&mut self.tracks, late.track)?;
        t.late = t.late.max(late.items);
        Ok(())
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), SinkError> {
        let (label, tracks) = if self.banks.contains_key(&track) {
            let bank = bank_going(&mut self.banks, track)?;
            bank.end()?;
            (bank.label(), vec![bank.id()])
        } else {
            let t = going(&mut self.tracks, track)?;
            t.settle(&self.writer, &self.origin)?;
            t.items = None;
            (t.def.label.as_str(), vec![t.id, t.list.id()])
        };
        let why = match how {
            HowOwned::Finished => None,
            HowOwned::Failed(why) => Some(why.as_str()),
            _ => Some("stopped before its end"),
        };
        // the first is what the others follow from
        if self.failed.is_none() {
            self.failed = why.map(|why| format!("{label}: {why}"));
        }
        // it holds the others back no more
        for track in tracks {
            self.writer.end_track(track);
        }
        Ok(())
    }
}
