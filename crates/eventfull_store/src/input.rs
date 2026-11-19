//! Inputs a producer reads through its run's writer, and the lineage the run keeps of them as it goes.
//!
//! A producer opens each source track it reads with [RunWriter::open_input](crate::RunWriter::open_input): an
//! [InputReader] hands out the source's items in order of ordinal, up to the source's final items
//! ([TrackSnapshot::stable_items](crate::TrackSnapshot::stable_items)), whose ordinals never change. Reading past them
//! is an option ([InputOptions::past_stable]), refused for a run whose tracks keep relation values pointing into
//! that source (stored or for an index only: both name items by ordinal): a reference is exact or absent.
//!
//! The run keeps its lineage ([RunOptions::lineage](crate::RunOptions::lineage), on by default): the store-owned
//! events track [LINEAGE_TRACK] gets an [InputCheckpoint] per reader with something new at every piece cut of the
//! run's shared chain, after [LineageOptions::checkpoint_chunks] source chunks read whole (and at least
//! [CHECKPOINT_ITEMS_MIN] items), after [LineageOptions::checkpoint_interval] of the writer's clock, and at the finish,
//! whose checkpoint is marked [InputCheckpoint::at_finish]. A run that reads inputs without its lineage says so in its
//! files ([LineageOff]): its reads are unknown, never taken for none.
//!
//! A checkpoint states what was READ, never what the run's output was derived from: reading more than was used is
//! harmless. It names the source's chunks read whole since the reader's last checkpoint, `first..end`, and their range
//! hash from `TrackHash::START`, over the unit hashes the source's writer stated for its chunks at seal (kept with
//! each chunk's place, the writer's statement, which only a verify read proves), in memory. Where a chunk's unit hash
//! isn't known, ww_tape's `TapeReader::range_hash` folds the piece's index and reads the chunks it states none for;
//! how many of each, said ([RangeHashed]). Such a fold over a finished source piece that meets bytes it can't vouch
//! for gives a range without a hash and why; one over the source's piece still written stops there and waits.
//! The items read past `end`, final ones not hashed yet or open ones, are the checkpoint's tail. After a crash, the
//! run's output may rest on reads past its last checkpoint: [run_lineage] says how far each reader is covered and
//! that the rest is unknown.
//!
//! The fold runs when a checkpoint is due, never at a cut (under the run's shared lock, no file is read), so a cut's
//! checkpoint names in its tail what was read since. With the stated unit hashes in memory it reads no file and costs
//! the same per chunk however long the source is.
//!
//! A reader past the final items also records the start of the last item it read past the hashed range. When a later
//! fold hashes that stretch, the items of the source from the old end that start at or before that start are counted:
//! more than were read means late items went in among them ([InputCheckpoint::late]). Items the source's writer sent
//! to its backfill run, which no reader of the track sees, are counted in [InputCheckpoint::source_late].

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use eventfull_core::{InputCheckpoint, LineageOff, OpenRead, RangeHashed, RunId, TrackId, Unfolded};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate};
use exact_units::Magnitude;
use shrink_wrap::prelude::*;
use ww_tape::piece::TrackHash;
use ww_tape::{EventsDef, TapeReader, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use crate::error::{Refused, StoreError};
use crate::events::{EventTrack, EventsWriter};
use crate::live::{ChunkCache, ChunkLoc, LiveRun, OpenChunk, TrackSnapshot};
use crate::livelog::LiveClock;
use crate::read::{ChainReader, Damage, EventItem, TARGET_RUN_LEN};
use crate::sources::{OpenFiles, PieceSources};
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
/// Fewest source items a checkpoint by chunks covers: with small chunks a checkpoint per few items would cost more
/// than the items (about 100 bytes each).
pub const CHECKPOINT_ITEMS_MIN: u64 = 1024;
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
    /// The source's track `track` carries an owner (`owner`, a track of a ww_tape file of another kind): a checkpoint
    /// names a track by run and id alone, which wouldn't say which track it means.
    ForeignOwner { track: TrackId, owner: [u8; 32] },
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

/// A stretch of whole source chunks folded, not written yet.
#[derive(Debug, Clone, Copy)]
struct Folded {
    first: u64,
    end: u64,
    hash: RangeHashed,
}

/// What a reader read since its last checkpoint, shared by the reader and the run's writer.
pub(crate) struct InputState {
    pub run: RunId,
    pub track: TrackId,
    reader: u32,
    pub past_stable: bool,
    source: InputSource,
    cache: Arc<ChunkCache>,
    /// The next item the reader hands out, and the start of the last one handed out
    next: u64,
    last_start: Option<i64>,
    /// Stretches folded since the last checkpoint, in order; the last one may grow
    folded: Vec<Folded>,
    /// The end of the whole chunks folded, and how many chunks of the source's list that is
    end: u64,
    end_chunk: usize,
    /// The first item of the next checkpoint
    first: u64,
    /// The tail the last checkpoint carried past its `end`, for a reader past the final items: counted once folded
    counted: Option<(u64, OpenRead)>,
    /// Late items found since the last checkpoint
    late: u64,
    /// What the last checkpoint said of the tail and of the source's late items: one saying the same is not written
    /// again
    written: (Option<OpenRead>, u64),
    /// Where the clock stood at the last checkpoint
    last_at: Duration,
}

impl core::fmt::Debug for InputState {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("InputState")
            .field("run", &self.run)
            .field("track", &self.track)
            .field("reader", &self.reader)
            .field("next", &self.next)
            .field("end", &self.end)
            .finish_non_exhaustive()
    }
}

impl InputState {
    fn snapshot(&self) -> Result<TrackSnapshot, StoreError> {
        self.source
            .live
            .track_snapshot(self.track)
            .ok_or(StoreError::Refused(Refused::Input(InputRefused::NoTrack { track: self.track })))
    }

    /// The items read past the folded chunks; None when none was.
    fn tail(&self) -> Option<OpenRead> {
        (self.next > self.end).then(|| OpenRead {
            count: self.next - self.end,
            last_start: self.last_start.unwrap_or(i64::MIN),
        })
    }

    /// Source chunks read whole and not folded yet, and their items, from the source's list in `snap`.
    fn unfolded(&self, snap: &TrackSnapshot) -> (usize, u64) {
        let mut chunks = 0;
        let mut end = self.end;
        while let Some(c) = snap.sealed.get(self.end_chunk + chunks)
            && c.first_item.saturating_add(c.count) <= self.next
        {
            end = c.first_item.saturating_add(c.count);
            chunks += 1;
        }
        (chunks, end - self.end)
    }

    /// Fold the source chunks read whole since the last fold, piece by piece, see the [module docs](self).
    fn fold(&mut self) -> Result<(), StoreError> {
        let snap = self.snapshot()?;
        let (n, _) = self.unfolded(&snap);
        let whole: Vec<&ChunkLoc> = (self.end_chunk..self.end_chunk + n).filter_map(|i| snap.sealed.get(i)).collect();
        let mut at = 0;
        while let Some(first) = whole.get(at) {
            let same = whole.iter().skip(at).take_while(|c| c.piece == first.piece).count();
            let piece = whole.get(at..at + same).expect("the chunks of one piece");
            let end = piece.last().map_or(self.end, |c| c.first_item.saturating_add(c.count));
            // a stretch hashed whole goes on from the one before when that one is hashed too
            let from = match self.folded.last() {
                Some(Folded { end, hash: RangeHashed::Folded { hash, .. }, .. }) if *end == self.end => TrackHash(*hash),
                _ => TrackHash::START,
            };
            match range_hash(piece, self.track, self.cache.files(), from)? {
                PieceFold::Wait => break,
                PieceFold::Hashed { hash, stated, read } => match self.folded.last_mut() {
                    Some(Folded {
                        end: e,
                        hash: RangeHashed::Folded { hash: h, stated: s, read: r },
                        ..
                    }) if *e == self.end => {
                        (*h, *s, *r, *e) = (hash.0, *s + stated, *r + read, end);
                    }
                    _ => self.folded.push(Folded {
                        first: self.end,
                        end,
                        hash: RangeHashed::Folded { hash: hash.0, stated, read },
                    }),
                },
                PieceFold::Unfolded(why) => self.folded.push(Folded { first: self.end, end, hash: RangeHashed::NotFolded { why } }),
            }
            self.end = end;
            self.end_chunk += same;
            at += same;
        }
        // the tail the last checkpoint carried past the final items, now hashed: the source's items starting at or
        // before its last start, from where it began
        if let Some((from, o)) = self.counted.filter(|(from, o)| from.saturating_add(o.count) <= self.end) {
            let reads = snap.reads(Arc::clone(&self.cache))?;
            let at_or_before = reads.lower_bound(o.last_start.saturating_add(1))?.saturating_sub(from);
            self.late = self.late.saturating_add(at_or_before.saturating_sub(o.count));
            self.counted = None;
        }
        Ok(())
    }

    /// The checkpoints of what is new since the last one, which they start again from: one per stretch folded, the
    /// last with the tail; none when nothing is new, unless `at_finish`.
    fn take(&mut self, now: Duration, at_finish: bool) -> Vec<InputCheckpoint> {
        let tail = self.tail();
        let source_late = self.source.live.track_snapshot(self.track).map_or(0, |t| t.late_items());
        let mut stretches = std::mem::take(&mut self.folded);
        if stretches.is_empty() {
            // nothing hashed since: a checkpoint of the tail alone
            if !at_finish && (tail, source_late) == self.written && self.late == 0 {
                return Vec::new();
            }
            stretches.insert(0, Folded { first: self.first, end: self.first, hash: empty_hash() });
        }
        let last = stretches.len() - 1;
        let out = stretches
            .iter()
            .enumerate()
            .map(|(i, s)| InputCheckpoint {
                run: self.run,
                track: self.track,
                reader: self.reader,
                first: s.first,
                end: s.end,
                hash: s.hash,
                tail: if i == last { tail } else { None },
                past_final: self.past_stable,
                late: if i == last { self.late } else { 0 },
                source_late,
                at_finish: at_finish && i == last,
            })
            .collect();
        if self.past_stable
            && self.counted.is_none()
            && let Some(t) = tail
        {
            // the oldest tail not counted yet stays: it holds the earliest items read before they were final
            self.counted = Some((self.end, t));
        }
        self.first = self.end;
        self.late = 0;
        self.written = (tail, source_late);
        self.last_at = now;
        out
    }

    /// Whether a checkpoint is due by chunks (with [CHECKPOINT_ITEMS_MIN]) or by time under `o`.
    fn due(&self, o: &LineageOptions) -> Result<bool, StoreError> {
        let (chunks, items) = self.unfolded(&self.snapshot()?);
        let by_chunks = chunks >= o.checkpoint_chunks as usize && items >= CHECKPOINT_ITEMS_MIN;
        let new = items > 0 || self.tail() != self.written.0;
        Ok(by_chunks || o.checkpoint_interval.is_some_and(|i| new && o.clock.now().saturating_sub(self.last_at) >= i))
    }
}

/// The hash of no chunks: the start.
fn empty_hash() -> RangeHashed {
    RangeHashed::Folded { hash: TrackHash::START.0, stated: 0, read: 0 }
}

/// The lineage track of a run, kept under the run's shared lock, and the clock of its ticks.
pub(crate) struct LineageCore {
    pub track: Box<EventTrack>,
    pub clock: LiveClock,
}

impl LineageCore {
    /// Write the checkpoints of every input of `inputs` with something new into the lineage track, under the shared
    /// lock `core`, at the clock's tick, never before the last one written; every input's, `at_finish`.
    pub(crate) fn write(&mut self, core: &mut Core, inputs: &[Arc<Mutex<InputState>>], at_finish: bool) -> Result<(), StoreError> {
        let now = self.clock.now();
        // nanoseconds of a monotonic clock fit an i64 for 292 years
        let tick = i64::try_from(now.as_nanos())
            .expect("a clock under 292 years")
            .max(self.track.final_last.unwrap_or(i64::MIN));
        let mut batch = OpenChunk::default();
        for i in inputs {
            for c in lock(i).take(now, at_finish) {
                let bytes = c.to_ww_bytes_owned().map_err(StoreError::Encode)?;
                batch.starts.push(tick);
                batch.ends.push(tick);
                batch.flags.push(0);
                batch.lengths.push(u32::try_from(bytes.len()).expect("a checkpoint is about 100 bytes"));
                batch.payload.extend_from_slice(&bytes);
            }
        }
        if batch.is_empty() {
            return Ok(());
        }
        self.track.write_now(core, &batch)
    }
}

/// Fold what every input of `inputs` read whole: before the finish, outside the shared lock.
pub(crate) fn fold_all(inputs: &[Arc<Mutex<InputState>>]) -> Result<(), StoreError> {
    for i in inputs {
        lock(i).fold()?;
    }
    Ok(())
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
    let Some(def) = source.live.tracks().into_iter().find(|t| t.id == track) else {
        return refused(InputRefused::NoTrack { track });
    };
    if def.def.owner != [0; 32] {
        return refused(InputRefused::ForeignOwner { track, owner: def.def.owner });
    }
    let run = source.run();
    let reader = {
        let core = shared.core();
        if options.past_stable
            && let Some((number, _)) = core.targets.iter().find(|(_, r)| *r == run.record)
        {
            return refused(InputRefused::PastStable { run, track, number: *number });
        }
        if core.inputs.len() >= INPUTS_MAX {
            return refused(InputRefused::InputsAboveMax { max: INPUTS_MAX });
        }
        u32::try_from(core.inputs.len()).expect("at most INPUTS_MAX inputs")
    };
    let lineage = shared.options.lineage.as_ref();
    let state = Arc::new(Mutex::new(InputState {
        run,
        track,
        reader,
        past_stable: options.past_stable,
        source: source.clone(),
        cache: Arc::clone(cache),
        next: 0,
        last_start: None,
        folded: Vec::new(),
        end: 0,
        end_chunk: 0,
        first: 0,
        counted: None,
        late: 0,
        written: (None, 0),
        last_at: lineage.map_or(Duration::ZERO, |l| l.clock.now()),
    }));
    match lineage {
        Some(l) if shared.core().lineage.is_none() => {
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
        None if reader == 0 => {
            let mut core = shared.core();
            core.describe.add_lineage_off(&LineageOff { run, track })?;
            core.flush_describe()?;
        }
        _ => {}
    }
    shared.core().inputs.push(Arc::clone(&state));
    Ok(InputReader { shared: Arc::clone(shared), state })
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
    state: Arc<Mutex<InputState>>,
}

impl core::fmt::Debug for InputReader {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("InputReader").field("state", &*lock(&self.state)).finish_non_exhaustive()
    }
}

impl InputReader {
    /// The source run.
    pub fn run(&self) -> RunId {
        lock(&self.state).run
    }

    /// The source track.
    pub fn track(&self) -> TrackId {
        lock(&self.state).track
    }

    /// Which reader of the run this is: the order of [RunWriter::open_input](crate::RunWriter::open_input), from 0.
    pub fn reader(&self) -> u32 {
        lock(&self.state).reader
    }

    /// The next item [Self::read] hands out.
    pub fn next_item(&self) -> u64 {
        lock(&self.state).next
    }

    /// Up to `max` items from [Self::next_item] on, in order of ordinal: as far as the source's final items, or its
    /// open items too for a reader past them. Empty when nothing new is there yet. With the lineage kept, folds and
    /// writes a checkpoint when one is due.
    pub fn read(&mut self, max: usize) -> Result<Vec<EventItem>, StoreError> {
        self.shared.check_open()?;
        let mut s = lock(&self.state);
        let snap = s.snapshot()?;
        let limit = if s.past_stable { snap.len() } else { snap.stable_items() };
        let to = limit.min(s.next.saturating_add(max as u64));
        let mut items = Vec::new();
        if to > s.next {
            let reads = snap.reads(Arc::clone(&s.cache))?;
            for i in reads.iter_items(s.next..to) {
                items.push(i?);
            }
            s.next = to;
            s.last_start = items.last().map(|i| i.start).or(s.last_start);
        }
        let Some(o) = self.shared.options.lineage.as_ref() else {
            return Ok(items);
        };
        if !s.due(o)? {
            return Ok(items);
        }
        s.fold()?;
        drop(s);
        self.shared.checkpoint()?;
        Ok(items)
    }
}

/// What a fold over one piece's chunks gave.
enum PieceFold {
    /// The hash after the chunks, folded from the hash given, and how many chunks were stated and read.
    Hashed { hash: TrackHash, stated: u64, read: u64 },
    /// A finished piece that gives no hash, and why.
    Unfolded(Unfolded),
    /// The piece is still written and gives no hash yet: the chunks wait for a later fold.
    Wait,
}

/// The range hash of `chunks`, whole chunks of track `track` in one piece, consecutive and in order, folded from
/// `from` over the unit hashes their writer stated at seal ([ChunkLoc::unit]), in memory, finished piece or not.
///
/// Where a chunk's unit hash isn't known (an entry a follower made by a scan), the piece is opened again and folded as
/// its index states it ([TapeReader::range_hash]), which reads the chunks whose entries state none.
fn range_hash(chunks: &[&ChunkLoc], track: TrackId, files: &OpenFiles, from: TrackHash) -> Result<PieceFold, StoreError> {
    let (Some(first), Some(last)) = (chunks.first(), chunks.last()) else {
        return Ok(PieceFold::Hashed { hash: from, stated: 0, read: 0 });
    };
    if chunks.iter().all(|c| !c.unit.is_none()) {
        let hash = chunks.iter().fold(from, |h, c| h.then(&c.unit));
        return Ok(PieceFold::Hashed { hash, stated: chunks.len() as u64, read: 0 });
    }
    let finished = first.piece.dir.join(ww_tape_fs::piece_name(first.piece.seq)).exists();
    let file = first.piece.open(files)?;
    let items = first.first_item..last.first_item.saturating_add(last.count);
    let folded = TapeReader::open(&*file).and_then(|t| t.range_hash(track.0, ww_tape::OwnerId([0; 32]), items.clone(), from));
    judge(folded, &items, finished)
}

/// What a fold over the chunks of `items` gave, `finished` saying whether their piece is: a hash only from a fold that
/// skipped no bytes, met no piece without its head and folded the chunks asked (D6); else why, or, for a piece still
/// written, a wait.
fn judge<E: core::fmt::Debug + Send + Sync + 'static>(
    folded: Result<ww_tape::RangeHash, ww_tape::ReadError<E>>,
    items: &core::ops::Range<u64>,
    finished: bool,
) -> Result<PieceFold, StoreError> {
    Ok(match folded {
        Err(ww_tape::ReadError::Source(e)) => return Err(crate::read::read_err(ww_tape::ReadError::Source(e))),
        Ok(r) if r.skipped == 0 && r.headless == 0 && r.items == *items => {
            PieceFold::Hashed { hash: r.hash, stated: r.stated(), read: r.read }
        }
        _ if !finished => PieceFold::Wait,
        Ok(r) if r.skipped != 0 => PieceFold::Unfolded(Unfolded::Skipped { bytes: r.skipped }),
        Ok(r) if r.headless != 0 => PieceFold::Unfolded(Unfolded::Headless { pieces: r.headless }),
        _ => PieceFold::Unfolded(Unfolded::Unreadable),
    })
}

/// What the lineage of a run says, read from its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunLineage {
    /// The run opened no input: it read nothing through the store.
    NoInputs,
    /// The run read inputs and kept no lineage: what it read is not known.
    NotKept(LineageOff),
    /// Each reader's checkpoints, in the order the run opened them, and the stretches of the lineage track that don't
    /// read: checkpoints there are not known, of any reader.
    Kept {
        readers: Vec<ReaderLineage>,
        faults: Vec<LineageFault>,
    },
}

/// A stretch of a run's lineage track whose checkpoints don't read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineageFault {
    /// The lineage track's items, by ordinal.
    pub items: core::ops::Range<u64>,
    pub why: FaultKind,
}

/// Why lineage items don't read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FaultKind {
    /// Their chunk doesn't read, and where it lies.
    Damaged(Damage),
    /// No chunk the run's pieces hold has them.
    Missing,
    /// The item is no checkpoint this build reads.
    Undecodable,
    /// The item names reader `reader`, at or above [INPUTS_MAX]: no run has that many.
    ReaderAboveMax { reader: u32 },
}

/// One reader's lineage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReaderLineage {
    pub run: RunId,
    pub track: TrackId,
    pub reader: u32,
    pub checkpoints: Vec<InputCheckpoint>,
    /// Each checkpoint's ordinal in the lineage track
    pub ordinals: Vec<u64>,
    /// The end of the whole chunks the checkpoints name, from 0
    pub covered: u64,
    /// The last checkpoint's tail: read past `covered`, not hashed
    pub tail: Option<OpenRead>,
    pub after: ReadsAfter,
}

/// What a run read after a reader's last checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadsAfter {
    /// Nothing: the last checkpoint was written at the run's finish.
    Nothing,
    /// Not known: the run stopped without its finish (a crash, then a recovery), and its output may rest on reads no
    /// checkpoint names.
    Unknown,
    /// Not known: lineage items after the last checkpoint don't read ([RunLineage::Kept]'s faults), and later
    /// checkpoints of the reader may be among them.
    Damaged,
}

/// The lineage of the run whose events chain is `chain`: what its lineage track and describe set say. Each chunk of
/// the lineage track is read alone, each checkpoint stands alone: one that doesn't read is a fault, never a shorter
/// answer.
pub fn run_lineage<P: PieceSources + Sync>(chain: &ChainReader<P>) -> Result<RunLineage, StoreError> {
    if let Some(off) = chain.described().lineage_off {
        return Ok(RunLineage::NotKept(off));
    }
    let Some(def) = chain.described().tracks.get(&LINEAGE_TRACK) else {
        return Ok(RunLineage::NoInputs);
    };
    let id = crate::describe::track_def_id(def);
    let (items, mut damaged) = chain.items_each_chunk(id)?;
    if chain.report().head_cut {
        // items before the first piece at hand went with the run's removed head pieces: gone, not damaged
        damaged.retain(|(items, d)| d.is_some() || items.start != 0);
    }
    Ok(lineage_of(items, damaged))
}

/// The lineage the lineage track's `items` give, `damaged` the stretches of it that don't read, and where.
fn lineage_of(items: Vec<EventItem>, damaged: crate::read::ChunkFaults) -> RunLineage {
    let mut faults: Vec<LineageFault> = damaged
        .into_iter()
        .map(|(items, d)| LineageFault { items, why: d.map_or(FaultKind::Missing, FaultKind::Damaged) })
        .collect();
    let mut readers: Vec<ReaderLineage> = Vec::new();
    for item in items {
        let at = item.ordinal..item.ordinal.saturating_add(1);
        let Ok(c) = InputCheckpoint::from_ww_bytes_owned(&item.payload) else {
            faults.push(LineageFault { items: at, why: FaultKind::Undecodable });
            continue;
        };
        if item.suspect {
            faults.push(LineageFault { items: at, why: FaultKind::Undecodable });
            continue;
        }
        if c.reader as usize >= INPUTS_MAX {
            faults.push(LineageFault { items: at, why: FaultKind::ReaderAboveMax { reader: c.reader } });
            continue;
        }
        let n = c.reader as usize;
        while readers.len() <= n {
            readers.push(ReaderLineage {
                run: c.run,
                track: c.track,
                reader: u32::try_from(readers.len()).expect("below INPUTS_MAX"),
                checkpoints: Vec::new(),
                ordinals: Vec::new(),
                covered: 0,
                tail: None,
                after: ReadsAfter::Unknown,
            });
        }
        let r = readers.get_mut(n).expect("made above");
        (r.run, r.track) = (c.run, c.track);
        r.covered = c.end;
        r.tail = c.tail;
        r.after = if c.at_finish { ReadsAfter::Nothing } else { ReadsAfter::Unknown };
        r.checkpoints.push(c);
        r.ordinals.push(item.ordinal);
    }
    faults.sort_by_key(|f| f.items.start);
    for r in &mut readers {
        let last = r.ordinals.last().copied();
        if r.after != ReadsAfter::Nothing && faults.iter().any(|f| last.is_none_or(|l| f.items.end > l)) {
            r.after = ReadsAfter::Damaged;
        }
    }
    RunLineage::Kept { readers, faults }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hashed(skipped: u64, headless: u64, items: core::ops::Range<u64>) -> Result<ww_tape::RangeHash, ww_tape::ReadError<std::io::Error>> {
        Ok(ww_tape::RangeHash {
            hash: TrackHash([1; 32]),
            items,
            chunks: 4,
            read: 1,
            skipped,
            headless,
        })
    }

    fn judged(r: Result<ww_tape::RangeHash, ww_tape::ReadError<std::io::Error>>, finished: bool) -> String {
        match judge(r, &(0..16), finished).expect("no source error") {
            PieceFold::Hashed { stated, read, .. } => format!("hashed {stated} {read}"),
            PieceFold::Unfolded(why) => format!("{why:?}"),
            PieceFold::Wait => "wait".to_owned(),
        }
    }

    fn item(ordinal: u64, payload: Vec<u8>) -> EventItem {
        EventItem { ordinal, start: 0, end: 0, flags: 0, payload, suspect: false }
    }

    fn checkpoint_item(ordinal: u64, reader: u32, first: u64, end: u64) -> EventItem {
        let c = InputCheckpoint {
            run: RunId { record: [1; 16], nonce: 0 },
            track: TrackId(7),
            reader,
            first,
            end,
            hash: RangeHashed::Folded { hash: [2; 32], stated: 1, read: 0 },
            tail: None,
            past_final: false,
            late: 0,
            source_late: 0,
            at_finish: false,
        };
        item(ordinal, c.to_ww_bytes_owned().expect("encode"))
    }

    /// A checkpoint naming a reader no run has, or no checkpoint at all, is a fault of its own: nothing is allocated
    /// for it, the checkpoints around it stand, and reads after the last one read are damaged, not merely unknown.
    #[test]
    fn a_lineage_item_out_of_bounds_is_a_fault() {
        let items = vec![
            checkpoint_item(0, 0, 0, 16),
            checkpoint_item(1, u32::MAX - 1, 0, 16),
            item(2, vec![0xff; 3]),
            checkpoint_item(3, 0, 16, 32),
        ];
        let RunLineage::Kept { readers, faults } = lineage_of(items, vec![(4..6, None)]) else {
            panic!("kept");
        };
        let [r] = &readers[..] else {
            panic!("no reader made for the one out of bounds: {readers:?}");
        };
        assert_eq!(r.ordinals, [0, 3]);
        assert_eq!(r.after, ReadsAfter::Damaged, "items 4 and 5 don't read");
        let why: Vec<_> = faults.iter().map(|f| (f.items.clone(), f.why.clone())).collect();
        assert_eq!(
            why,
            [
                (1..2, FaultKind::ReaderAboveMax { reader: u32::MAX - 1 }),
                (2..3, FaultKind::Undecodable),
                (4..6, FaultKind::Missing)
            ]
        );
    }

    /// A hash only from a clean fold of the chunks asked; a finished piece's damage named, a written piece waited for.
    #[test]
    fn a_fold_gives_a_hash_only_when_nothing_was_skipped() {
        assert_eq!(judged(hashed(0, 0, 0..16), true), "hashed 3 1", "three stated, one read");
        assert_eq!(judged(hashed(5, 0, 0..16), true), "Skipped { bytes: 5 }");
        assert_eq!(judged(hashed(0, 1, 0..16), true), "Headless { pieces: 1 }");
        assert_eq!(judged(hashed(0, 0, 0..12), true), "Unreadable", "chunks missing from the range");
        assert_eq!(judged(Err(ww_tape::ReadError::Overlap { offset: 0, end: 4 }), true), "Unreadable");
        for r in [hashed(5, 0, 0..16), hashed(0, 1, 0..16), hashed(0, 0, 0..12)] {
            assert_eq!(judged(r, false), "wait", "a piece still written");
        }
    }
}
