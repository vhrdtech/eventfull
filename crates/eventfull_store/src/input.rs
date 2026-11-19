//! Inputs a producer reads through its run's writer, and the lineage the run keeps of them as it goes.
//!
//! A producer opens each source track it reads with [RunWriter::open_input](crate::RunWriter::open_input): an
//! [InputReader] hands out the source's items in order of ordinal, up to the source's final items
//! ([TrackSnapshot::stable_items](crate::TrackSnapshot::stable_items)), whose ordinals never change. Reading past them
//! is an option ([InputOptions::past_stable]), refused for a run whose tracks keep relation values pointing into
//! that source: a reference is exact or absent.
//!
//! The run keeps its lineage ([RunOptions::lineage](crate::RunOptions::lineage), on by default): the store-owned
//! events track [LINEAGE_TRACK] gets an [InputCheckpoint] per input with something new, at every piece cut of the
//! run's shared chain (so each piece carries the lineage of what it holds), after
//! [LineageOptions::checkpoint_chunks] source chunks read whole, after [LineageOptions::checkpoint_interval] of the
//! writer's clock, and at the finish. A checkpoint names the source's chunks read whole since the input's last
//! checkpoint, `first..end`, and their range hash from `TrackHash::START`: ww_tape's `TapeReader::range_hash`, folded
//! from the unit hashes the source's index entries state, a chunk whose entry states none read and hashed. It is
//! written only from a fold that skipped no bytes and met no piece without its head (D6), so `end` may stay behind the
//! items read: the rest goes into a later checkpoint. The hash is the source writer's statement, which only a verify
//! read of the source proves.
//!
//! A reader past the final items also records how many items it read past the hashed range and the start of the last
//! one ([OpenRead]). When a later checkpoint hashes that stretch, the items of the source from the old end that start
//! at or before that start are counted: more than were read means late items went in among them, recorded as
//! [InputCheckpoint::late]. Fewer can't come from a writer that keeps its rules; a verification of the lineage finds
//! either from the checkpoints and the source.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use eventfull_core::{InputCheckpoint, OpenRead, RunId, TrackId};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate};
use exact_units::Magnitude;
use shrink_wrap::prelude::*;
use ww_tape::piece::TrackHash;
use ww_tape::{EventsDef, TapeReader, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use crate::error::{Refused, StoreError};
use crate::events::{EventTrack, EventsWriter};
use crate::live::{ChunkCache, ChunkLoc, LiveRun, OpenChunk, TrackSnapshot};
use crate::livelog::LiveClock;
use crate::read::{EventItem, TARGET_RUN_LEN};
use crate::sources::OpenFiles;
use crate::write::{Core, Shared};

/// The number of the lineage track of a run: owned by the store, refused as a producer's track number.
pub const LINEAGE_TRACK: u32 = u32::MAX - 1;
/// The key of the lineage track's clock: nanoseconds of the writer's [LiveClock], refused as a producer's clock key.
pub const LINEAGE_CLOCK: ClockKey = ClockKey(u64::MAX - 1);
/// Path of [InputCheckpoint] in `eventfull_core`'s bundle: the item type of the lineage track.
const CHECKPOINT_PATH: &str = "InputCheckpoint";
/// Default of [LineageOptions::checkpoint_chunks].
pub const CHECKPOINT_CHUNKS_DEFAULT: u32 = 64;
/// Largest [LineageOptions::checkpoint_chunks]: a crash loses the lineage of at most that many chunks per input.
pub const CHECKPOINT_CHUNKS_MAX: u32 = 1 << 16;
/// Default of [LineageOptions::checkpoint_interval].
pub const CHECKPOINT_INTERVAL_DEFAULT: Duration = Duration::from_secs(10);
/// Longest [LineageOptions::checkpoint_interval].
pub const CHECKPOINT_INTERVAL_MAX: Duration = Duration::from_secs(3600);
/// Most inputs a run opens: each gives a checkpoint at every piece cut.
pub const INPUTS_MAX: usize = 1024;

/// How a run keeps its lineage ([RunOptions::lineage](crate::RunOptions::lineage)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageOptions {
    /// Source chunks read whole after which an input gets a checkpoint, 1 to [CHECKPOINT_CHUNKS_MAX].
    pub checkpoint_chunks: u32,
    /// Time of `clock` after which an input with something new gets a checkpoint, at most
    /// [CHECKPOINT_INTERVAL_MAX]; None: only by chunks, at piece cuts and at the finish.
    pub checkpoint_interval: Option<Duration>,
    /// The clock of the checkpoints' ticks and of the interval.
    pub clock: LiveClock,
}

impl LineageOptions {
    /// The defaults on the system's monotonic clock: a checkpoint per 64 chunks or 10 s.
    pub fn live() -> Self {
        LineageOptions {
            checkpoint_chunks: CHECKPOINT_CHUNKS_DEFAULT,
            checkpoint_interval: Some(CHECKPOINT_INTERVAL_DEFAULT),
            clock: LiveClock::System,
        }
    }

    /// Same calls, same bytes: checkpoints by chunks only, every tick 0.
    pub fn deterministic() -> Self {
        LineageOptions {
            checkpoint_chunks: CHECKPOINT_CHUNKS_DEFAULT,
            checkpoint_interval: None,
            clock: LiveClock::Manual(Arc::default()),
        }
    }

    /// Refused past its maxima.
    pub(crate) fn check(&self) -> Result<(), StoreError> {
        let refused = |why| Err(StoreError::Refused(Refused::Input(why)));
        if !(1..=CHECKPOINT_CHUNKS_MAX).contains(&self.checkpoint_chunks) {
            return refused(InputRefused::CheckpointChunks { chunks: self.checkpoint_chunks, max: CHECKPOINT_CHUNKS_MAX });
        }
        if self.checkpoint_interval.is_some_and(|i| i > CHECKPOINT_INTERVAL_MAX) {
            return refused(InputRefused::CheckpointInterval { max: CHECKPOINT_INTERVAL_MAX });
        }
        Ok(())
    }
}

/// Why an input was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputRefused {
    /// [LineageOptions::checkpoint_chunks] is 0 or above `max`.
    CheckpointChunks { chunks: u32, max: u32 },
    /// [LineageOptions::checkpoint_interval] is above `max`.
    CheckpointInterval { max: Duration },
    /// The run opened [INPUTS_MAX] inputs.
    InputsAboveMax { max: usize },
    /// A read past the final items of `run`'s track `track`, by a run whose track `number` keeps relation values
    /// pointing into that run; or that track added while such a read is open.
    PastStable { run: RunId, track: TrackId, number: u32 },
    /// The source has no events track `track`.
    NoTrack { track: TrackId },
}

/// How an input is read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InputOptions {
    /// Read past the source's final items, whose ordinals may still change: for a producer that keeps no references
    /// into the source (a statistic, a detector writing times only). Its checkpoints carry [OpenRead].
    pub past_stable: bool,
}

/// A source run written in this process, as an input names it: its live run, whose sealed chunks name their pieces.
#[derive(Clone)]
pub struct InputSource {
    pub(crate) live: Arc<LiveRun>,
}

impl InputSource {
    /// The run written by the writer whose live run is `live` ([RunWriter::live](crate::RunWriter::live)).
    pub fn new(live: Arc<LiveRun>) -> Self {
        InputSource { live }
    }

    pub fn run(&self) -> RunId {
        self.live.run
    }
}

impl core::fmt::Debug for InputSource {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("InputSource").field("run", &self.run()).finish_non_exhaustive()
    }
}

/// What an input read since its last checkpoint, shared by its reader and the run's writer.
#[derive(Debug)]
pub(crate) struct InputState {
    pub run: RunId,
    pub track: TrackId,
    pub past_stable: bool,
    /// The first item of the next checkpoint's hashed range
    first: u64,
    /// The end of the whole chunks hashed
    end: u64,
    /// The range hash of `first..end`, from [TrackHash::START]
    hash: TrackHash,
    /// Chunks hashed since the last checkpoint
    chunks: u32,
    /// Items read past `end` and the start of the last of them; None when none was
    open: Option<OpenRead>,
    /// The open read the last checkpoint carried, past its `end`: counted again once hashed
    counted: Option<(u64, OpenRead)>,
    /// Late items found since the last checkpoint
    late: u64,
    /// Where the clock stood at the last checkpoint
    last_at: Duration,
}

impl InputState {
    /// The checkpoint of what is new since the last one, which it starts again from; None when nothing is.
    pub(crate) fn take(&mut self, now: Duration) -> Option<InputCheckpoint> {
        if self.end == self.first && self.open.is_none() && self.late == 0 {
            return None;
        }
        let c = InputCheckpoint {
            run: self.run,
            track: self.track,
            first: self.first,
            end: self.end,
            range_hash: self.hash.0,
            open: self.open,
            late: self.late,
        };
        // the oldest open read not counted yet stays: it holds the earliest items read before they were final
        let open = self.open.take().map(|o| (self.end, o));
        self.counted = self.counted.or(open);
        self.first = self.end;
        self.hash = TrackHash::START;
        self.chunks = 0;
        self.late = 0;
        self.last_at = now;
        Some(c)
    }
}

/// The lineage track of a run, kept under the run's shared lock, and the clock of its ticks.
pub(crate) struct LineageCore {
    pub track: Box<EventTrack>,
    pub clock: LiveClock,
}

impl LineageCore {
    /// Write the checkpoint of every input of `inputs` with something new into the lineage track, under the shared
    /// lock `core`: one item each, at the clock's tick, never before the last one written.
    pub(crate) fn write(&mut self, core: &mut Core, inputs: &[Arc<Mutex<InputState>>]) -> Result<(), StoreError> {
        let now = self.clock.now();
        // nanoseconds of a monotonic clock fit an i64 for 292 years
        let tick = i64::try_from(now.as_nanos())
            .expect("a clock under 292 years")
            .max(self.track.final_last.unwrap_or(i64::MIN));
        let mut batch = OpenChunk::default();
        for i in inputs {
            let Some(c) = lock(i).take(now) else { continue };
            let bytes = c.to_ww_bytes_owned().map_err(StoreError::Encode)?;
            batch.starts.push(tick);
            batch.ends.push(tick);
            batch.flags.push(0);
            batch.lengths.push(u32::try_from(bytes.len()).expect("a checkpoint is about 100 bytes"));
            batch.payload.extend_from_slice(&bytes);
        }
        if batch.is_empty() {
            return Ok(());
        }
        self.track.write_now(core, &batch)
    }
}

/// The first of `inputs` read past its final items whose run's record is among `targets`: a track pointing into it
/// may not be added.
pub(crate) fn past_stable_into(inputs: &[Arc<Mutex<InputState>>], targets: &[[u8; TARGET_RUN_LEN]]) -> Option<(RunId, TrackId)> {
    inputs
        .iter()
        .map(|i| lock(i))
        .find(|s| s.past_stable && targets.contains(&s.run.record))
        .map(|s| (s.run, s.track))
}

/// Open `source`'s events track `track` as an input of the run `shared` writes, see [RunWriter::open_input].
pub(crate) fn open(
    shared: &Arc<Shared>,
    source: &InputSource,
    track: TrackId,
    options: InputOptions,
    cache: &Arc<ChunkCache>,
) -> Result<InputReader, StoreError> {
    shared.check_open()?;
    let refused = |why| Err(StoreError::Refused(Refused::Input(why)));
    if source.live.track_snapshot(track).is_none() {
        return refused(InputRefused::NoTrack { track });
    }
    let run = source.run();
    {
        let core = shared.core();
        if options.past_stable
            && let Some((number, _)) = core.targets.iter().find(|(_, r)| *r == run.record)
        {
            return refused(InputRefused::PastStable { run, track, number: *number });
        }
        if core.inputs.len() >= INPUTS_MAX {
            return refused(InputRefused::InputsAboveMax { max: INPUTS_MAX });
        }
    }
    let lineage = shared.options.lineage.as_ref();
    let state = new_state(run, track, options, lineage.map_or(Duration::ZERO, |l| l.clock.now()));
    if let Some(l) = lineage
        && shared.core().lineage.is_none()
    {
        let clock = shared.add_clock(&lineage_clock())?;
        shared.core().adding_lineage = true;
        let added = EventsWriter::add(shared, &lineage_def(clock), None, 0);
        shared.core().adding_lineage = false;
        let track = added?.into_track();
        let mut core = shared.core();
        core.lineage = Some(LineageCore { track, clock: l.clock.clone() });
        // the track is known in the current piece before its first checkpoint, which a cut may write
        core.flush_describe()?;
    }
    shared.core().inputs.push(Arc::clone(&state));
    Ok(InputReader::new(Arc::clone(shared), source.clone(), track, state, Arc::clone(cache)))
}

fn lock(s: &Mutex<InputState>) -> MutexGuard<'_, InputState> {
    s.lock().expect("no panic holds an input's state")
}

/// The lineage track's definition, on clock number `clock`.
pub(crate) fn lineage_def(clock: u32) -> TrackDefOwned {
    let krate = eventfull_core::crate_version().make_owned();
    TrackDefOwned {
        number: UNib32(LINEAGE_TRACK),
        key: ww_tape::track_key(0xef1e, &[ww_tape::Segment::Name("eventfull.lineage")]),
        clock: UNib32(clock),
        dimensions: Vec::new(),
        api: krate.clone(),
        bundle: eventfull_core::API_HASH.to_vec(),
        path: Vec::new(),
        keys: Vec::new(),
        item: Some(TypeRefOwned {
            bundle: eventfull_core::API_HASH.to_vec(),
            krate,
            path: CHECKPOINT_PATH.to_owned(),
        }),
        label: "eventfull.lineage".to_owned(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(EventsDef::INSTANTS),
        owner: [0; 32],
        relations: Vec::new(),
    }
}

/// The lineage track's clock: nanoseconds of the writer's [LiveClock], a counter with no known start.
pub(crate) fn lineage_clock() -> Clock {
    Clock::with_tick_resolution(LINEAGE_CLOCK, ClockOrigin::Free, Rate::new(Magnitude::pow10(9)), "eventfull.lineage".into())
        .expect("a clock of 1 GHz")
}

/// The reader of one input: the source's items in order of ordinal, see the [module docs](self).
pub struct InputReader {
    shared: Arc<Shared>,
    source: InputSource,
    track: TrackId,
    state: Arc<Mutex<InputState>>,
    cache: Arc<ChunkCache>,
    /// The next item to hand out
    next: u64,
}

impl core::fmt::Debug for InputReader {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("InputReader")
            .field("run", &self.source.run())
            .field("track", &self.track)
            .field("next", &self.next)
            .finish_non_exhaustive()
    }
}

impl InputReader {
    fn new(shared: Arc<Shared>, source: InputSource, track: TrackId, state: Arc<Mutex<InputState>>, cache: Arc<ChunkCache>) -> Self {
        InputReader { shared, source, track, state, cache, next: 0 }
    }

    /// The source run.
    pub fn run(&self) -> RunId {
        self.source.run()
    }

    /// The source track.
    pub fn track(&self) -> TrackId {
        self.track
    }

    /// The next item [Self::read] hands out.
    pub fn next_item(&self) -> u64 {
        self.next
    }

    /// Up to `max` items from [Self::next_item] on, in order of ordinal: as far as the source's final items, or its
    /// open items too for a reader past them. Empty when nothing new is there yet. Writes a checkpoint when one is
    /// due.
    pub fn read(&mut self, max: usize) -> Result<Vec<EventItem>, StoreError> {
        self.shared.check_open()?;
        let snap = self.snapshot()?;
        let past_stable = lock(&self.state).past_stable;
        let limit = if past_stable { snap.len() } else { snap.stable_items() };
        let to = limit.min(self.next.saturating_add(max as u64));
        let mut items = Vec::new();
        if to > self.next {
            let reads = snap.reads(Arc::clone(&self.cache))?;
            for i in reads.iter_items(self.next..to) {
                items.push(i?);
            }
            self.next = to;
        }
        self.fold(&snap, items.last().map(|i| i.start))?;
        if self.due() {
            self.shared.checkpoint()?;
        }
        Ok(items)
    }

    fn snapshot(&self) -> Result<TrackSnapshot, StoreError> {
        self.source
            .live
            .track_snapshot(self.track)
            .ok_or(StoreError::Refused(Refused::Input(InputRefused::NoTrack { track: self.track })))
    }

    /// Fold the chunks read whole since the hashed range's end into it; the open read past it, the last item read
    /// starting at `last_start`.
    fn fold(&self, snap: &TrackSnapshot, last_start: Option<i64>) -> Result<(), StoreError> {
        let end = lock(&self.state).end;
        let whole: Vec<&ChunkLoc> = snap
            .sealed
            .iter()
            .filter(|c| c.first_item >= end && c.first_item.saturating_add(c.count) <= self.next)
            .collect();
        let folded = range_hash(&whole, self.track, self.cache.files(), lock(&self.state).hash)?;
        let mut s = lock(&self.state);
        if let Some((hash, to, chunks)) = folded {
            s.hash = hash;
            s.end = to;
            s.chunks = s.chunks.saturating_add(chunks);
            // the open read the last checkpoint carried, now hashed: items starting at or before its last start
            if let Some((from, o)) = s.counted.filter(|(from, o)| *from + o.count <= to) {
                let reads = snap.reads(Arc::clone(&self.cache))?;
                let at_or_before = reads.lower_bound(o.last_start.saturating_add(1))?.saturating_sub(from);
                s.late = s.late.saturating_add(at_or_before.saturating_sub(o.count));
                s.counted = None;
            }
        }
        if s.past_stable && self.next > s.end {
            s.open = Some(OpenRead {
                count: self.next - s.end,
                last_start: last_start.or(s.open.map(|o| o.last_start)).unwrap_or(i64::MIN),
            });
        } else {
            s.open = None;
        }
        Ok(())
    }

    /// Whether a checkpoint is due by chunks or by time.
    fn due(&self) -> bool {
        let Some(o) = self.shared.options.lineage.as_ref() else {
            return false;
        };
        let s = lock(&self.state);
        s.chunks >= o.checkpoint_chunks
            || o.checkpoint_interval
                .is_some_and(|i| s.end > s.first && o.clock.now().saturating_sub(s.last_at) >= i)
    }
}

/// The range hash of `chunks` (consecutive, in order) of track `track`, folded from `from` over their pieces as the
/// pieces' indexes state them: the hash, the end of the last chunk folded and how many. None when there are none,
/// and where a fold skipped bytes or met a piece without its head (D6): the chunks from there wait.
///
/// Each piece is opened again for its fold: a source chunk's stated unit hash is not kept with its place yet.
fn range_hash(
    chunks: &[&ChunkLoc],
    track: TrackId,
    files: &OpenFiles,
    from: TrackHash,
) -> Result<Option<(TrackHash, u64, u32)>, StoreError> {
    let mut hash = from;
    let mut done: Option<(u64, u32)> = None;
    let mut at = 0;
    while let Some(first) = chunks.get(at) {
        let same = chunks
            .iter()
            .skip(at)
            .take_while(|c| Arc::ptr_eq(&c.piece, &first.piece) || c.piece == first.piece)
            .count();
        let last = chunks.get(at + same - 1).expect("the chunks of one piece");
        let file = first.piece.open(files)?;
        let reader = TapeReader::open(&*file).map_err(crate::read::read_err)?;
        let items = first.first_item..last.first_item.saturating_add(last.count);
        let r = reader
            .range_hash(track.0, ww_tape::OwnerId([0; 32]), items.clone(), hash)
            .map_err(crate::read::read_err)?;
        if r.skipped != 0 || r.headless != 0 || r.items != items {
            break;
        }
        hash = r.hash;
        done = Some((items.end, done.map_or(0, |d| d.1).saturating_add(same as u32)));
        at += same;
    }
    Ok(done.map(|(end, n)| (hash, end, n)))
}

/// A new input's state, for `run`'s `track`.
fn new_state(run: RunId, track: TrackId, options: InputOptions, now: Duration) -> Arc<Mutex<InputState>> {
    Arc::new(Mutex::new(InputState {
        run,
        track,
        past_stable: options.past_stable,
        first: 0,
        end: 0,
        hash: TrackHash::START,
        chunks: 0,
        open: None,
        counted: None,
        late: 0,
        last_at: now,
    }))
}
