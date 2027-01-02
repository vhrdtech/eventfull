//! The live log: items of slow events tracks in record blocks before their chunks are sealed (time-storage Q44).
//!
//! A chunk is sealed by count or bytes, so a track that gets few items keeps them open for long, out of reach of a
//! reader in another process and of recovery after a crash. While a track is slow, the writer also writes each of its
//! items as a record ([EventRecord] at its start) to record blocks of the events chain, batched,
//! always before the chunk that seals them. A [LiveLogMark] on [LIVE_LOG_TRACK] switches a track's log on (followed
//! by every item of its open chunk) or off. The marks count the live log's own clock, [LIVE_LOG_CLOCK]: nanoseconds
//! of the writer's [LiveClock], since a record counts its track's clock and the marks are of tracks on any clock.
//!
//! A reader ([LogReader]) keeps per track the logged items not yet in a chunk: at each chunk of the track it drops as
//! many of the oldest as the chunk holds past the ones dropped before. The writer sorts its open chunk by start, an item
//! after those with an equal start, and the log is in arrival order, so a stable sort by start gives the writer's
//! order.
//!
//! A closed piece's index lists its chunks apart from its records, so a reader takes them after the piece's log. Each
//! logged item keeps the place of its block, and a chunk drops only items logged before it: a backfill run seals its
//! items in any order of start, so which ones a chunk holds depends on when it was sealed. Where a log grows past what
//! a reader keeps, the chunks written up to there are taken first.
//!
//! An item of a track whose relations carry values (ww_tape `RelationValues::Stored`) has its values after the
//! [EventRecord], one u64 per such relation in definition order, little endian: a reader takes them off the record's
//! end before it decodes the record, whose payload is its tail.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_core::LiveLogMark;
use shrink_wrap::prelude::*;
use ww_tape::{BlockKind, BlockWriter, ClockNum, ClockTime, EventRecord, EventsDef, TrackNum};

use crate::describe::{Described, Logged};
use crate::error::{CodecError, Refused, StoreError, push_error};
use crate::live::OpenChunk;

/// Name of the live log's clock and mark track, its key's one segment under the store's root.
pub const LIVE_LOG_NAME: &str = "live log";
/// The record track of [LiveLogMark]s; refused as a track's number.
pub const LIVE_LOG_TRACK: u32 = u32::MAX;
/// The clock of [LIVE_LOG_TRACK]: nanoseconds of the live writer's [LiveClock], a number no clock of a run takes.
pub const LIVE_LOG_CLOCK: u32 = u32::MAX;
/// Default of [LiveLog::latency]: a slow track's items are in the files within about 50 ms.
pub const LIVE_LATENCY_DEFAULT: Duration = Duration::from_millis(50);
/// Bytes of a live log record block.
const LOG_BLOCK_BYTES: usize = 64 << 10;
/// Most clocks a log record block names; more start a new block.
const LOG_BLOCK_CLOCKS_MAX: usize = 16;
/// Most items in no chunk a reader keeps logged for one track; past it the track's log is dropped as damage. A writer
/// keeps at most a chunk and a reorder window open.
pub const LOG_ITEMS_MAX: usize = 1 << 17;
/// Most payload bytes in no chunk a reader keeps logged for one track; past it the track's log is dropped as damage.
pub const LOG_BYTES_MAX: usize = 64 << 20;

/// Where a live writer reads the time.
#[derive(Debug, Clone)]
pub enum LiveClock {
    /// The system's monotonic clock.
    System,
    /// Nanoseconds a test sets.
    Manual(Arc<AtomicU64>),
}

impl LiveClock {
    pub(crate) fn now(&self) -> Duration {
        match self {
            Self::System => {
                static START: std::sync::OnceLock<web_time::Instant> = std::sync::OnceLock::new();
                START.get_or_init(web_time::Instant::now).elapsed()
            }
            Self::Manual(ns) => Duration::from_nanos(ns.load(Ordering::Acquire)),
        }
    }

    /// The same clock as ww_tape's writer reads it, for its sync, checkpoint and cut intervals.
    pub(crate) fn to_tape(&self) -> ww_tape::ClockRef {
        match self {
            Self::System => ww_tape::ClockRef::SYSTEM,
            Self::Manual(ns) => ww_tape::ClockRef::new(ManualMs(Arc::clone(ns))),
        }
    }
}

/// A [LiveClock::Manual] in milliseconds, as ww_tape's [Clock](ww_tape::Clock) port reads it.
struct ManualMs(Arc<AtomicU64>);

impl ww_tape::Clock for ManualMs {
    fn now(&self) -> Duration {
        Duration::from_nanos(self.0.load(Ordering::Acquire))
    }
}

impl PartialEq for LiveClock {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::System, Self::System) => true,
            (Self::Manual(a), Self::Manual(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }
}

impl Eq for LiveClock {}

/// How a writer keeps slow tracks' items in reach while they are open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveLog {
    /// A track whose open chunk is older than this is slow and logged; the log is written at least this often, at a
    /// push or a [tick](crate::RunWriter::tick).
    pub latency: Duration,
    pub clock: LiveClock,
}

impl Default for LiveLog {
    fn default() -> Self {
        Self { latency: LIVE_LATENCY_DEFAULT, clock: LiveClock::System }
    }
}

/// Bytes of live log records after which they are written without waiting for the latency.
const LOG_FLUSH_BYTES: usize = 32 << 10;

/// Bytes of one relation value after a record.
const VALUE_LEN: usize = 8;

/// One record waiting to be written.
pub(crate) struct Pending {
    track: u32,
    clock: u32,
    at: i64,
    item: Vec<u8>,
}

impl Pending {
    /// The record of an item of track `track` on clock `clock`, with its relation values.
    pub fn item(kind: EventsDef, track: u32, clock: u32, item: (i64, i64, u32, &[u8]), values: &[u64]) -> Result<Self, StoreError> {
        let (start, end, flags, payload) = item;
        let r = EventRecord {
            end: (kind.ends == ww_tape::Ends::Spans).then_some(end),
            flags,
            payload,
        };
        let codec = |e| StoreError::Codec(CodecError::EventRecord(e));
        let len = r.encoded_len(kind, start).map_err(codec)?;
        let mut bytes = vec![0u8; len];
        r.encode(kind, start, &mut bytes).map_err(codec)?;
        bytes.reserve(values.len() * VALUE_LEN);
        for v in values {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
        Ok(Self { track, clock, at: start, item: bytes })
    }

    /// The record alone.
    pub fn into_record(self) -> Vec<u8> {
        self.item
    }
}

/// Where a live log's record blocks go: the numbers it gives the run's tracks and clocks, and the blocks.
pub(crate) trait LogOut {
    /// The id the next block is built with.
    fn next_id(&self) -> ww_tape::BlockId;
    /// The number of the run's track `track` where the blocks go.
    fn track(&self, track: u32) -> Result<TrackNum, StoreError>;
    /// The number of the run's clock `clock`, which its track `track` counts, where the blocks go.
    fn clock(&self, track: u32, clock: u32) -> Result<ClockNum, StoreError>;
    fn write_block(&mut self, block: &[u8]) -> Result<(), StoreError>;
}

impl LogOut for crate::sink::Out<'_> {
    fn next_id(&self) -> ww_tape::BlockId {
        Self::next_id(self)
    }
    fn track(&self, track: u32) -> Result<TrackNum, StoreError> {
        Ok(TrackNum::new(track))
    }
    fn clock(&self, _track: u32, clock: u32) -> Result<ClockNum, StoreError> {
        Ok(ClockNum::new(clock))
    }
    fn write_block(&mut self, block: &[u8]) -> Result<(), StoreError> {
        Self::write_block(self, block)
    }
}

/// Log records not written yet.
#[derive(Default)]
pub(crate) struct LogWriter {
    pending: Vec<Pending>,
    bytes: usize,
    /// When the log was last written
    pub flushed: Duration,
    /// Records pushed over the run's life: the sequence number of the newest
    pushed: u64,
}

impl LogWriter {
    /// An item of track `track` on clock `clock` with its relation values; its record's sequence number.
    pub fn item(
        &mut self,
        kind: EventsDef,
        track: u32,
        clock: u32,
        item: (i64, i64, u32, &[u8]),
        values: &[u64],
    ) -> Result<u64, StoreError> {
        let p = Pending::item(kind, track, clock, item, values)?;
        Ok(self.push(p))
    }

    /// A switch of a track's log, at `now` of the live log's clock.
    pub fn mark(&mut self, mark: LiveLogMark, now: Duration) -> Result<(), StoreError> {
        let item = mark.to_ww_bytes_owned().map_err(StoreError::Encode)?;
        let at = i64::try_from(now.as_nanos()).map_err(|_e| StoreError::Refused(Refused::TooMany))?;
        self.push(Pending { track: LIVE_LOG_TRACK, clock: LIVE_LOG_CLOCK, at, item });
        Ok(())
    }

    /// Every item of `open`, track `track`'s open chunk, in its order, from item `from` on; each one's record's
    /// sequence number goes to `seqs` at its place.
    pub fn open_chunk(
        &mut self,
        kind: EventsDef,
        track: u32,
        clock: u32,
        (open, seqs): (&OpenChunk, &mut [u64]),
        from: usize,
    ) -> Result<(), StoreError> {
        for (i, payload) in open.payloads().enumerate().skip(from) {
            let (Some(&s), Some(&e), Some(&f)) = (open.starts.get(i), open.ends.get(i), open.flags.get(i)) else {
                break;
            };
            let values: Vec<u64> = open.relations.iter().map(|c| *c.get(i).expect("a value per item")).collect();
            let seq = self.item(kind, track, clock, (s, e, f, payload), &values)?;
            if let Some(at) = seqs.get_mut(i) {
                *at = seq;
            }
        }
        Ok(())
    }

    /// Whether the log is due to be written at `now`: a block's worth waits, or half the latency passed.
    pub fn due(&self, now: Duration, latency: Duration) -> bool {
        self.bytes >= LOG_FLUSH_BYTES || now.saturating_sub(self.flushed) >= latency / 2
    }

    /// The waiting records as (track, item).
    #[cfg(test)]
    pub fn records(&self) -> Vec<(u32, Vec<u8>)> {
        self.pending.iter().map(|p| (p.track, p.item.clone())).collect()
    }

    /// Take the waiting records, leaving the log empty and written at `now`.
    pub fn take(&mut self, now: Duration) -> Self {
        let taken = Self {
            pending: std::mem::take(&mut self.pending),
            bytes: self.bytes,
            flushed: now,
            pushed: self.pushed,
        };
        self.bytes = 0;
        self.flushed = now;
        taken
    }

    /// The records that wait and the bytes of their items.
    pub(crate) fn waiting(&self) -> (usize, usize) {
        (self.pending.len(), self.bytes)
    }

    /// Add a record; its sequence number.
    pub fn push(&mut self, p: Pending) -> u64 {
        self.bytes += p.item.len();
        self.pending.push(p);
        self.pushed += 1;
        self.pushed
    }

    /// The sequence number of the newest record pushed: once a log taken ([Self::take]) is written, every record up
    /// to its own is in the files.
    pub fn pushed(&self) -> u64 {
        self.pushed
    }

    /// Write the waiting records to `writer` as record blocks, in order; `now` becomes the last write.
    pub fn flush(&mut self, writer: &mut dyn LogOut, now: Duration) -> Result<(), StoreError> {
        self.flushed = now;
        if self.pending.is_empty() {
            return Ok(());
        }
        let mut buf = vec![0u8; LOG_BLOCK_BYTES];
        let mut rest: &[Pending] = &self.pending;
        while !rest.is_empty() {
            // the clocks of the records that go in this block, in first use
            let mut clocks: Vec<ClockNum> = Vec::new();
            let mut n = 0;
            for p in rest {
                let clock = writer.clock(p.track, p.clock)?;
                if !clocks.contains(&clock) {
                    if clocks.len() == LOG_BLOCK_CLOCKS_MAX {
                        break;
                    }
                    clocks.push(clock);
                }
                n += 1;
            }
            // a block's clocks are in ascending order
            clocks.sort_unstable();
            let mut b = BlockWriter::new(&mut buf, BlockKind::Records, writer.next_id(), &clocks)?;
            let mut taken = 0;
            for p in rest.get(..n).expect("n counts records of rest") {
                let item = if p.track == LIVE_LOG_TRACK {
                    // a mark names its track by the number where the blocks go
                    let mut mark = LiveLogMark::from_ww_bytes(&p.item).map_err(StoreError::Encode)?;
                    mark.track = writer.track(mark.track)?.get();
                    std::borrow::Cow::Owned(mark.to_ww_bytes_owned().map_err(StoreError::Encode)?)
                } else {
                    std::borrow::Cow::Borrowed(p.item.as_slice())
                };
                match b.push(writer.track(p.track)?, ClockTime::new(writer.clock(p.track, p.clock)?, p.at), &[&item]) {
                    Ok(()) => taken += 1,
                    Err(ww_tape::PushError::Full) => break,
                    Err(e) => return Err(push_error(e)),
                }
            }
            if taken == 0 {
                // one record larger than a block: an item is checked to fit a chunk block, which is larger
                return Err(StoreError::Refused(Refused::TooMany));
            }
            let len = b.finish();
            writer.write_block(buf.get(..len).expect("a block writer reports a length within its buffer"))?;
            rest = rest.get(taken..).expect("taken counts records of rest");
        }
        self.pending.clear();
        self.bytes = 0;
        Ok(())
    }
}

/// What records of a block did to one track's log, as the reader of a project file's index read them: a later reader
/// follows the log by them without reading the block again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LogStep {
    /// The records' track: the marks' own, or the items'
    pub track: u32,
    pub what: Stepped,
}

/// The records of a [LogStep].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Stepped {
    /// A mark's bytes
    Mark(Box<[u8]>),
    /// Items one after the other
    Items { count: usize },
}

/// The steps of a piece's blocks of live log records, by the block's offset in the piece.
pub(crate) type LoggedBlocks = BTreeMap<u64, Box<[LogStep]>>;

/// Where the live log of each track ends, by its steps in order: the ordinal past its last item. The items are counted, not
/// kept, so it is known of a log longer than a reader keeps ([LOG_ITEMS_MAX]).
#[derive(Debug, Default)]
pub(crate) struct LogEnds(BTreeMap<u32, (bool, u64)>);

impl LogEnds {
    /// The next step. A mark that doesn't decode is passed over: a reader of the track's log tells it.
    pub(crate) fn take(&mut self, step: &LogStep) {
        match &step.what {
            Stepped::Mark(item) => {
                let Ok(mark) = LiveLogMark::from_ww_bytes(item) else { return };
                let (on, end) = self.0.entry(mark.track).or_default();
                *on = mark.on;
                if mark.on {
                    *end = mark.first_ordinal;
                }
            }
            Stepped::Items { count } => {
                if let Some((true, end)) = self.0.get_mut(&step.track) {
                    *end = end.saturating_add(*count as u64);
                }
            }
        }
    }

    /// Whether track `track` has a log.
    pub(crate) fn knows(&self, track: u32) -> bool {
        self.0.contains_key(&track)
    }

    /// Where the log of track `track` ends; 0 for one never switched on.
    pub(crate) fn of(&self, track: u32) -> u64 {
        self.0.get(&track).map_or(0, |(_, end)| *end)
    }
}

/// The steps of one block, taken record by record.
#[derive(Debug, Default)]
pub(crate) struct LogSteps {
    steps: Vec<LogStep>,
    /// Where the last items of each track are in `steps`, those before its newest mark left out
    items: BTreeMap<u32, usize>,
}

impl LogSteps {
    /// The next record: `item` of track `track`, which is what `logged` says.
    pub(crate) fn push(&mut self, track: u32, logged: Logged, item: &[u8]) {
        if logged == Logged::Marks {
            self.steps.push(LogStep { track, what: Stepped::Mark(item.into()) });
            // the items after it are another step: the mark may be of any track
            self.items.clear();
            return;
        }
        let at = *self.items.entry(track).or_insert(self.steps.len());
        if at == self.steps.len() {
            self.steps.push(LogStep { track, what: Stepped::Items { count: 0 } });
        }
        if let Some(LogStep { what: Stepped::Items { count }, .. }) = self.steps.get_mut(at) {
            *count += 1;
        }
    }

    /// The block's steps, in order.
    pub(crate) fn into_steps(self) -> Box<[LogStep]> {
        self.steps.into()
    }
}

/// One track's log as a reader keeps it.
#[derive(Debug, Default, Clone)]
struct TrackLog {
    on: bool,
    /// Ordinal of the oldest item in `items`
    base: u64,
    /// Switched off by a mark at this place: the items go at the track's next chunk after it
    off_at: Option<u64>,
    /// In log order, those of an equal start at least
    items: Vec<LoggedItem>,
    /// Items logged beside those of `items`, known by a [LogStep] alone
    unread: usize,
    /// Bytes of `items`
    bytes: usize,
    /// The items dropped since the log's last mark, as it held more than a reader keeps: those from `base` on. Boxed, as
    /// few logs have any and each reader of a run keeps its logs
    lost: Option<Box<LostLog>>,
    /// Counts every change of `items`
    changes: u64,
}

/// Logged items a reader dropped, as the track had more in no chunk than one keeps ([LOG_ITEMS_MAX], [LOG_BYTES_MAX]).
/// Their records are still in the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LostLog {
    /// The track's number
    pub track: u32,
    /// How many are in no chunk
    pub items: u64,
    /// The earliest and the latest start of all that were dropped, in ticks of the track's clock
    pub first: i64,
    pub last: i64,
}

/// An item of a log.
#[derive(Debug, Clone)]
struct LoggedItem {
    start: i64,
    /// Where in the piece being taken its block is; 0 for an item of a piece before it
    at: u64,
    bytes: Vec<u8>,
}

impl TrackLog {
    /// Whether it holds more than a reader keeps. Items known by a [LogStep] alone take no memory: where some of them are
    /// in no chunk at the end, their blocks are read.
    fn is_over(&self) -> bool {
        self.items.len() > LOG_ITEMS_MAX || self.bytes > LOG_BYTES_MAX
    }
}

/// What is wrong with the logs of a chain.
#[derive(Debug, Clone, Default)]
struct LogFaults {
    /// Tracks whose log went past [LOG_ITEMS_MAX] or [LOG_BYTES_MAX], or held a mark that doesn't decode
    damaged: Vec<u32>,
    /// What logs that a mark or a lost block ended since had lost
    lost: Vec<LostLog>,
}

/// The logged items of every events track of a chain not yet in a chunk, see the [module docs](self).
#[derive(Debug, Default, Clone)]
pub struct LogReader {
    tracks: BTreeMap<u32, TrackLog>,
    /// Where in the piece the block of the records taken now is
    at: u64,
    /// The chunks of the piece being taken come after its log ([Self::piece])
    chunks_after: bool,
    /// None for most logs: each reader of a run keeps this
    faults: Option<Box<LogFaults>>,
    /// Items known by a [LogStep] alone don't tell what a log holds: a chunk took some of a log of which others are read
    unsure: bool,
}

impl LogReader {
    /// About how many bytes the items it holds take.
    pub(crate) fn held_bytes(&self) -> usize {
        crate::held_bytes::of_map_with(&self.tracks, |t| crate::held_bytes::of_list(&t.items) + t.bytes)
    }

    /// A record of an events chain's record block: a mark on [LIVE_LOG_TRACK], else an item of track `track`.
    pub fn record(&mut self, track: u32, at: i64, item: &[u8]) {
        if track == LIVE_LOG_TRACK {
            let Ok(mark) = LiveLogMark::from_ww_bytes(item) else {
                self.faults.get_or_insert_default().damaged.push(track);
                return;
            };
            let at_block = self.at;
            let t = self.tracks.entry(mark.track).or_default();
            if mark.on {
                if let Some(lost) = t.lost.as_deref() {
                    self.faults.get_or_insert_default().lost.push(*lost);
                }
                *t = TrackLog {
                    on: true,
                    base: mark.first_ordinal,
                    changes: t.changes + 1,
                    ..TrackLog::default()
                };
            } else {
                t.on = false;
                t.off_at = Some(at_block);
            }
            return;
        }
        let Some(t) = self.tracks.get_mut(&track) else { return };
        if let Some(lost) = &mut t.lost {
            lost.items += 1;
            (lost.first, lost.last) = (lost.first.min(at), lost.last.max(at));
        }
        if !t.on {
            return;
        }
        t.changes += 1;
        t.bytes += item.len();
        t.items.push(LoggedItem { start: at, at: self.at, bytes: item.to_vec() });
        if !self.chunks_after {
            self.drop_over(track);
        }
    }

    /// A piece's blocks come now: every item taken so far was logged before them. With `chunks_after`, its chunks come
    /// after its records, each with its place ([Self::chunk_at]): until [Self::piece_end] a log past what is kept waits
    /// for them ([Self::over]).
    pub(crate) fn piece(&mut self, chunks_after: bool) {
        (self.at, self.chunks_after) = (0, chunks_after);
        for t in self.tracks.values_mut() {
            t.off_at = t.off_at.map(|_| 0);
            t.items.iter_mut().for_each(|i| i.at = 0);
        }
    }

    /// The records taken from now on are of the block at `offset` of the piece.
    pub(crate) fn block(&mut self, offset: u64) {
        self.at = offset;
    }

    /// The place of the block whose records are taken ([Self::block]).
    pub(crate) fn place(&self) -> u64 {
        self.at
    }

    /// Every record of the piece is taken.
    pub(crate) fn piece_end(&mut self) {
        self.chunks_after = false;
    }

    /// The tracks that hold more logged items than a reader keeps, each with its log's base: chunks of the piece not
    /// taken yet may hold most of them.
    pub(crate) fn over(&self) -> Vec<(u32, u64)> {
        if !self.chunks_after {
            return Vec::new();
        }
        self.tracks.iter().filter(|(_, t)| t.is_over()).map(|(&n, t)| (n, t.base)).collect()
    }

    /// Drop the log of track `track` as damaged where it holds more than a reader keeps.
    pub(crate) fn drop_over(&mut self, track: u32) {
        let Some(t) = self.tracks.get_mut(&track).filter(|t| t.is_over()) else {
            return;
        };
        self.unsure |= t.unread > 0;
        let starts = t.items.iter().map(|i| i.start);
        let lost = starts
            .clone()
            .min()
            .zip(starts.max())
            .map(|(first, last)| Box::new(LostLog { track, items: t.items.len() as u64, first, last }));
        *t = TrackLog {
            base: t.base,
            changes: t.changes + 1,
            lost,
            ..TrackLog::default()
        };
        self.faults.get_or_insert_default().damaged.push(track);
    }

    /// Take the `steps` of a block a reader of the tracks `d` describes doesn't read; false, nothing taken, where `d`
    /// has a track of theirs as something else: the block is to be read.
    pub(crate) fn take_steps(&mut self, d: &Described, steps: &[LogStep]) -> bool {
        let is_so = |s: &LogStep| {
            let logged = if matches!(s.what, Stepped::Mark(_)) {
                Logged::Marks
            } else {
                Logged::Items
            };
            !d.reads(s.track) || d.logged(s.track) == Some(logged)
        };
        if !steps.iter().all(is_so) {
            return false;
        }
        for s in steps.iter().filter(|s| d.reads(s.track)) {
            match &s.what {
                Stepped::Mark(item) => self.record(LIVE_LOG_TRACK, 0, item),
                Stepped::Items { count } => self.unread(s.track, *count),
            }
        }
        true
    }

    /// `count` items of track `track`, as [Self::record] takes them, their bytes not known.
    fn unread(&mut self, track: u32, count: usize) {
        let Some(t) = self.tracks.get_mut(&track).filter(|t| t.on) else {
            return;
        };
        t.changes += count as u64;
        t.unread = t.unread.saturating_add(count);
    }

    /// Whether an item in no chunk is known by a [LogStep] alone: the log is to be read again from its blocks.
    pub(crate) fn lacks_items(&self) -> bool {
        self.unsure || self.tracks.values().any(|t| t.unread > 0)
    }

    /// A chunk of track `track` holding items `first_item` on, `count` of them, that comes after every record taken.
    pub fn chunk(&mut self, track: u32, first_item: u64, count: u64) {
        self.chunk_at(track, (first_item, count), u64::MAX);
    }

    /// [Self::chunk] of the chunk at `at` of the piece: it holds none of the items logged after it.
    pub(crate) fn chunk_at(&mut self, track: u32, (first_item, count): (u64, u64), at: u64) {
        let Some(t) = self.tracks.get_mut(&track) else { return };
        let end = first_item.saturating_add(count);
        if t.off_at.is_some_and(|off| off < at) {
            *t = TrackLog { base: end, changes: t.changes + 1, ..TrackLog::default() };
            return;
        }
        if let Some(lost) = &mut t.lost {
            lost.items = lost.items.saturating_sub(end.saturating_sub(t.base));
        }
        t.lost.take_if(|l| l.items == 0);
        let logged = t.items.len() + t.unread;
        let drop = usize::try_from(end.saturating_sub(t.base)).unwrap_or(usize::MAX).min(logged);
        if drop > 0 && t.unread > 0 {
            if drop == logged {
                t.items.clear();
                (t.unread, t.bytes) = (0, 0);
            } else {
                // which items are the oldest, only bytes tell
                self.unsure |= !t.items.is_empty();
                t.unread = t.unread.saturating_sub(drop);
            }
            t.changes += 1;
        } else if drop > 0 {
            // stable: items of an equal start stay in the order they came
            t.items.sort_by_key(|i| i.start);
            let (mut left, mut gone) = (drop, 0);
            t.items.retain(|i| {
                let is_sealed = left > 0 && i.at < at;
                if is_sealed {
                    left -= 1;
                    gone += i.bytes.len();
                }
                !is_sealed
            });
            t.bytes -= gone;
            t.changes += 1;
        }
        t.base = t.base.max(end);
    }

    /// Whether anything of a log of track `track` was read: of no other does [Self::takes_chunk] say so.
    pub(crate) fn knows(&self, track: u32) -> bool {
        self.tracks.contains_key(&track)
    }

    /// Whether a chunk of track `track` ending before item `end_item` may change its log: one switched off, or one
    /// whose base it passes. Others leave it as it is.
    pub fn takes_chunk(&self, track: u32, end_item: u64) -> bool {
        self.tracks.get(&track).is_some_and(|t| t.off_at.is_some() || end_item > t.base)
    }

    /// A record block that doesn't read, of a track not known: every log switched on loses its place, so its items
    /// are dropped and it counts as damaged until a mark switches it on again.
    pub fn gap(&mut self) {
        for (&track, t) in self.tracks.iter_mut().filter(|(_, t)| t.on || !t.items.is_empty()) {
            let faults = self.faults.get_or_insert_default();
            faults.lost.extend(t.lost.as_deref());
            *t = TrackLog { changes: t.changes + 1, ..TrackLog::default() };
            faults.damaged.push(track);
        }
    }

    /// Whether no record of the live log was read: no mark, no item, nothing damaged.
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty() && self.damaged().is_empty()
    }

    /// Changes of track `track`'s logged items so far.
    pub fn changes(&self, track: u32) -> u64 {
        self.tracks.get(&track).map_or(0, |t| t.changes)
    }

    /// Changes of every track's logged items so far.
    pub fn all_changes(&self) -> u64 {
        self.tracks.values().map(|t| t.changes).sum()
    }

    /// The logged items dropped that are in no chunk since.
    pub fn lost(&self) -> impl Iterator<Item = LostLog> {
        let ended = self.faults.iter().flat_map(|f| &f.lost).copied();
        ended.chain(self.tracks.values().filter_map(|t| t.lost.as_deref().copied()))
    }

    /// Tracks whose log was dropped as damaged, by number.
    pub fn damaged(&self) -> &[u32] {
        self.faults.as_ref().map_or(&[], |f| &f.damaged)
    }

    /// The logged items of track `track` (kind `kind`, `values` relation values per item) not in a chunk, sorted as
    /// the writer's open chunk, and the ordinal of the first; None when its log is off and empty, or when its base
    /// can't number its items (past u64, damage). Records that don't decode are left out.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: a record is shorter than a block.
    pub fn open(&self, track: u32, kind: EventsDef, values: usize) -> Option<(u64, OpenChunk)> {
        let t = self.tracks.get(&track).filter(|t| !t.items.is_empty())?;
        t.base.checked_add(t.items.len() as u64)?;
        let mut items: Vec<&LoggedItem> = t.items.iter().collect();
        items.sort_by_key(|i| i.start);
        let mut open = OpenChunk { relations: vec![Vec::new(); values], ..OpenChunk::default() };
        let tail = values * VALUE_LEN;
        for LoggedItem { start, bytes: item, .. } in items {
            let Some(record_len) = item.len().checked_sub(tail) else { continue };
            let (record, stored) = item.split_at(record_len);
            let Ok(r) = EventRecord::decode(kind, *start, record) else {
                continue;
            };
            for (column, v) in open.relations.iter_mut().zip(stored.as_chunks::<VALUE_LEN>().0) {
                column.push(u64::from_le_bytes(*v));
            }
            open.starts.push(*start);
            open.ends.push(r.end.unwrap_or(*start));
            open.flags.push(r.flags);
            open.lengths.push(u32::try_from(r.payload.len()).expect("a record is shorter than a block"));
            open.payload.extend_from_slice(r.payload);
        }
        Some((t.base, open))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIND: EventsDef = EventsDef { ends: ww_tape::Ends::Instants, flags: false };

    fn item(start: i64, payload: u8) -> Vec<u8> {
        let mut w = LogWriter::default();
        w.item(KIND, 1, 1, (start, start, 0, &[payload]), &[]).expect("encodes");
        w.pending.pop().expect("one").item
    }

    fn on(log: &mut LogReader, first_ordinal: u64) {
        let mark = LiveLogMark { track: 1, on: true, first_ordinal }.to_ww_bytes_owned().expect("encodes");
        log.record(LIVE_LOG_TRACK, 0, &mark);
    }

    fn starts(log: &LogReader) -> Vec<i64> {
        log.open(1, KIND, 0).map(|(_, o)| o.starts).unwrap_or_default()
    }

    #[test]
    fn a_chunk_takes_the_oldest_items_in_the_writers_order() {
        let mut log = LogReader::default();
        on(&mut log, 10);
        // arrival order; equal starts keep it
        for (s, p) in [(5, 0), (3, 1), (5, 2), (4, 3), (3, 4)] {
            log.record(1, s, &item(s, p));
        }
        log.chunk(1, 10, 2);
        let (first, open) = log.open(1, KIND, 0).expect("three left");
        assert_eq!(first, 12);
        assert_eq!(open.starts, [4, 5, 5]);
        assert_eq!(open.payload, [3, 0, 2], "5 then 5 in the order they came");
        // a chunk read again (a copy) drops nothing more
        log.chunk(1, 10, 2);
        assert_eq!(starts(&log), [4, 5, 5]);
    }

    /// Chunks taken after the log of their piece leave it as if each came in its place.
    #[test]
    fn a_chunk_taken_late_holds_only_items_logged_before_it() {
        let mut log = LogReader::default();
        log.piece(true);
        log.block(10);
        on(&mut log, 0);
        for s in [100, 101, 102] {
            log.record(1, s, &item(s, 0));
        }
        log.block(30);
        for s in [0, 1] {
            log.record(1, s, &item(s, 0));
        }
        let mut whole = log.clone();
        log.chunk_at(1, (0, 2), 20);
        assert_eq!(starts(&log), [0, 1, 102]);
        log.chunk_at(1, (2, 1), 40);
        assert_eq!(starts(&log), [1, 102]);
        // in the next piece, every item of this one was logged before any chunk
        whole.piece(true);
        whole.chunk_at(1, (0, 2), 20);
        assert_eq!(starts(&whole), [100, 101, 102]);
    }

    /// A log switched off after a chunk was written keeps its items until the chunk after.
    #[test]
    fn a_chunk_before_the_switch_off_does_not_clear_the_log() {
        let mut log = LogReader::default();
        log.piece(true);
        log.block(10);
        on(&mut log, 0);
        for s in [1, 2, 3] {
            log.record(1, s, &item(s, 0));
        }
        log.block(30);
        let off = LiveLogMark { track: 1, on: false, first_ordinal: 3 }.to_ww_bytes_owned().expect("encodes");
        log.record(LIVE_LOG_TRACK, 0, &off);
        log.chunk_at(1, (0, 1), 20);
        assert_eq!(starts(&log), [2, 3]);
        log.chunk_at(1, (1, 2), 40);
        assert_eq!(starts(&log), []);
    }

    fn step(track: u32, what: Stepped) -> LogStep {
        LogStep { track, what }
    }

    fn mark(on: bool, first_ordinal: u64) -> LogStep {
        let mark = LiveLogMark { track: 1, on, first_ordinal }.to_ww_bytes_owned().expect("encodes");
        step(9, Stepped::Mark(mark.into()))
    }

    /// Where a log's items end is known by their count, whatever a reader could keep of them; a log switched on again
    /// replaces the one before, as for a reader.
    #[test]
    fn a_log_ends_after_as_many_items_as_it_took() {
        let items = |count| step(1, Stepped::Items { count });
        let ends = |steps: &[LogStep]| {
            let mut ends = LogEnds::default();
            for s in steps {
                ends.take(s);
            }
            ends.of(1)
        };
        let many = LOG_ITEMS_MAX;
        assert_eq!(ends(&[]), 0);
        assert_eq!(ends(&[items(5)]), 0, "a reader takes no item of a log not on");
        assert_eq!(ends(&[mark(true, 10), items(many), items(3)]), 10 + many as u64 + 3);
        assert_eq!(ends(&[mark(true, 10), items(4), mark(false, 14), items(2)]), 14);
        assert_eq!(ends(&[mark(true, 10), items(4), mark(true, 12), items(1)]), 13);
    }

    #[test]
    fn switched_off_the_items_go_at_the_next_chunk() {
        let mut log = LogReader::default();
        on(&mut log, 0);
        log.record(1, 1, &item(1, 0));
        log.record(1, 2, &item(2, 0));
        let off = LiveLogMark { track: 1, on: false, first_ordinal: 2 }.to_ww_bytes_owned().expect("encodes");
        log.record(LIVE_LOG_TRACK, 0, &off);
        log.record(1, 3, &item(3, 0));
        assert_eq!(starts(&log), [1, 2], "an item after the switch is not taken");
        log.chunk(1, 0, 1);
        assert_eq!(starts(&log), []);
        assert_eq!(log.open(1, KIND, 0), None);
    }

    /// A base from the file that can't number its items gives no open items: their ordinals would pass u64.
    #[test]
    fn a_base_that_cannot_number_the_items_gives_none() {
        let mut log = LogReader::default();
        on(&mut log, u64::MAX - 1);
        log.record(1, 1, &item(1, 0));
        assert_eq!(starts(&log), [1], "one item numbered u64::MAX - 1");
        log.record(1, 2, &item(2, 0));
        assert_eq!(log.open(1, KIND, 0), None);
    }

    #[test]
    fn items_of_a_track_whose_log_is_off_are_not_kept() {
        let mut log = LogReader::default();
        log.record(1, 1, &item(1, 0));
        assert_eq!(log.open(1, KIND, 0), None);
        assert_eq!(log.all_changes(), 0);
    }

    #[test]
    fn a_gap_drops_the_logs_it_may_hold_records_of_until_switched_on_again() {
        let mut log = LogReader::default();
        on(&mut log, 0);
        log.record(1, 1, &item(1, 0));
        log.gap();
        log.record(1, 2, &item(2, 0));
        assert_eq!(log.open(1, KIND, 0), None, "items past a lost block can't be numbered");
        assert_eq!(log.damaged(), [1]);
        on(&mut log, 5);
        log.record(1, 3, &item(3, 0));
        assert_eq!(
            log.open(1, KIND, 0).map(|(first, o)| (first, o.starts)),
            Some((5, vec![3])),
            "a mark numbers them again"
        );
    }
}
