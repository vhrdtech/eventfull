//! The late items of one track of a run, read for its joined reads: which backfill runs hold them, their times in one
//! index, and what of them does not read.
//!
//! The store keeps the index of each track asked for, a bounded number of them ([LateKept]), and reads on where it was:
//! a sealed chunk's items never change, so one read stays good while the run is written, closed and reopened. The
//! files and snapshots the payloads come from are held by the reads alone, so nothing kept here keeps a run open.

use std::collections::{BTreeMap, BTreeSet};
use std::ops::{ControlFlow, Range};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use eventfull_core::{RunId, TrackId};
use eventfull_time::TickSpan;

use super::index::{LATE_ITEM_BYTES, LateIndex, LateItem, LateItems, has_name};
use crate::error::StoreError;
use crate::files::away::whole;
use crate::live::{ChunkLoc, OpenChunk};
use crate::marks::Marks;
use crate::parts::{Source, Stamp};
use crate::read::together::Together;
use crate::read::{ChunkRef, Damage, DamagedChunk, EventItem, EventReads, Ordinals};
use crate::store::Inner;
use crate::sync::Mutex;
use crate::timeline::{Missing, Timeline, TrackState};

/// Most late items of one track sorted into its reads: past it the reads give the run's own items alone and say so
/// ([Late::too_many]). A straightened run ([Store::straighten](crate::Store::straighten)) holds them in order.
pub const LATE_ITEMS_MAX: u64 = 4 << 20;

/// Most late items of a track read and sorted in the frame that asks for them ([LateRead::Frame]): about two milliseconds.
pub const LATE_ITEMS_FRAME_MAX: u64 = 1 << 16;

/// Default of [StoreOptions::late_index_bytes_max](crate::StoreOptions::late_index_bytes_max): 256 MiB, some 9 million
/// late items.
pub const LATE_INDEX_BYTES_DEFAULT: usize = 256 << 20;

/// Tracks whose late items a store keeps an index of.
const LATE_TRACKS_MAX: usize = 1024;
/// Damaged chunks of late items named one by one.
const DAMAGED_NAMED_MAX: usize = 64;
/// Changes of a track's late items remembered: a reader further behind takes all of them as changed.
const CHANGES_MAX: usize = 64;
/// Items beside the large index before they are merged into it, at least, and its size over them past that.
const RECENT_MIN: usize = 4096;
const RECENT_SHARE: usize = 64;
/// How many times more chunks a turn reads over a link once those in view are read.
const AWAY_CHUNKS_SHARE: usize = 16;

/// How much of a track's late items a call may read before it returns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LateRead {
    /// All of them.
    Whole,
    /// At most `max` chunks, those with items over `first` before the others. [Late::unread] says what is left.
    Chunks { max: usize, first: TickSpan },
    /// What a frame asks, which never waits: up to [LATE_ITEMS_FRAME_MAX] late items are read now. More are read by a thread of
    /// the store, those over the range given first, and the subscriptions of the store are raised when there is something to
    /// look at; what was joined before is given until then.
    Frame(TickSpan),
}

/// The late items of an events track of a run, those its backfill runs hold.
///
/// Joined with the run's own reads they give [JoinedReads](super::JoinedReads). Cheap to share: it holds the items'
/// times once, and the files or snapshots their payloads are read from.
pub struct Late {
    pub(super) items: LateItems,
    pub(super) sources: Vec<Source>,
    pub(super) track: TrackId,
    known: Known,
    /// Tells these late items from every other state of them
    version: u64,
    changes: Arc<[(u64, i64)]>,
}

/// What is known of a track's late items besides their times.
#[derive(Debug, Clone, Default)]
struct Known {
    unread: u64,
    unreadable: u64,
    damaged: Vec<(RunId, DamagedChunk)>,
    missing: Option<(RunId, Missing)>,
    too_many: Option<u64>,
    away: bool,
    bytes_read: u64,
}

impl core::fmt::Debug for Late {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Late")
            .field("items", &self.items.len())
            .field("known", &self.known)
            .finish_non_exhaustive()
    }
}

impl Late {
    fn again(&self) -> Self {
        Self {
            items: self.items.clone(),
            sources: self.sources.clone(),
            track: self.track,
            known: self.known.clone(),
            version: self.version,
            changes: Arc::clone(&self.changes),
        }
    }

    /// Late items joined into the reads.
    pub fn len(&self) -> u64 {
        self.items.len() as u64
    }

    /// Whether no late item is joined: there may be some that are not read yet, or don't read.
    pub fn is_empty(&self) -> bool {
        self.items.len() == 0
    }

    /// Late items still to be read, counted from their chunks' index entries. Those over the range asked for first
    /// ([LateRead::Chunks]) are joined once all of them are read, what was joined before stays.
    pub fn unread(&self) -> u64 {
        self.known.unread
    }

    /// Late items in chunks that don't read.
    pub fn unreadable(&self) -> u64 {
        self.known.unreadable
    }

    /// Late items of the track, joined or not, as their chunks count them; those of a backfill run that is
    /// [missing](Self::missing) are not known.
    pub fn count(&self) -> u64 {
        self.known.too_many.unwrap_or(self.len() + self.known.unread + self.known.unreadable)
    }

    /// The first chunks of late items that don't read, each with the backfill run it lies in, its items numbered as there.
    pub fn damaged(&self) -> &[(RunId, DamagedChunk)] {
        &self.known.damaged
    }

    /// The backfill run that gives nothing of the track, and why: how many late items it holds is not known.
    pub fn missing(&self) -> Option<(RunId, Missing)> {
        self.known.missing
    }

    /// The late items of the track when they are more than [LATE_ITEMS_MAX], or take the store past
    /// [StoreOptions::late_index_bytes_max](crate::StoreOptions::late_index_bytes_max) with those of the tracks read
    /// now: none are joined.
    pub fn too_many(&self) -> Option<u64> {
        self.known.too_many
    }

    /// Whether some bytes of them are on another PC still, asked for: a later read goes on.
    pub fn is_away(&self) -> bool {
        self.known.away
    }

    /// Bytes read for the times of the late items: their time and flag columns alone where a chunk is large enough to be
    /// read in part, each chunk once.
    pub fn bytes_read(&self) -> u64 {
        self.known.bytes_read
    }

    /// Whether every late item is joined.
    pub fn is_whole(&self) -> bool {
        let k = &self.known;
        k.unread == 0 && k.unreadable == 0 && k.missing.is_none() && k.too_many.is_none() && !k.away
    }

    /// The backfill runs its items lie in, in the order equal ones come.
    pub fn runs(&self) -> impl Iterator<Item = RunId> + '_ {
        self.sources.iter().map(Source::run)
    }

    /// A number no other state of a track's late items has: equal versions, equal items joined.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// The first tick from which on the items joined may differ from those of `version`; None when they don't.
    pub fn changed_since(&self, version: u64) -> Option<i64> {
        if version == self.version {
            return None;
        }
        // the changes after `version`, when it is among those remembered
        match self.changes.iter().position(|(v, _)| *v == version) {
            Some(at) => self.changes.get(at + 1..)?.iter().map(|(_, from)| *from).min(),
            None => Some(i64::MIN),
        }
    }

    /// The run and the ordinal there of the late item of rank `rank`, their number in order of time from 0; None past the
    /// last.
    pub fn named(&self, rank: u64) -> Option<(RunId, u64)> {
        let i = self.items.get(usize::try_from(rank).ok()?)?;
        Some((self.sources.get(i.source)?.run(), i.ordinal))
    }

    /// The rank of the first late item starting at or after `t`; [Self::len] when none does.
    pub fn rank_from(&self, t: i64) -> u64 {
        self.items.below(t) as u64
    }

    /// Where item `ordinal` of backfill run `run` starts; None when it is not among the late items joined.
    ///
    /// # Errors
    ///
    /// The run's index does not read.
    pub fn start_of(&self, run: RunId, ordinal: u64) -> Result<Option<i64>, StoreError> {
        Ok(self.find(run, ordinal)?.and_then(|r| self.items.get(r)).map(|i| i.start))
    }

    /// The run and the ordinals there of the late items of ranks `r`, in order.
    pub fn names(&self, r: Range<u64>) -> impl Iterator<Item = (RunId, u64)> + '_ {
        let at = |n: u64| usize::try_from(n).unwrap_or(usize::MAX).min(self.items.len());
        let items = self.items.iter(at(r.start)..at(r.end));
        items.filter_map(|i| Some((self.sources.get(i.source)?.run(), i.ordinal)))
    }

    /// The run and the ordinal there of late item `i`, when it is sealed: an open one may be numbered anew.
    pub(super) fn settled(&self, i: LateItem) -> Option<(RunId, u64)> {
        let s = self.sources.get(i.source)?;
        s.open_items().is_none_or(|(first, _)| i.ordinal < first).then(|| (s.run(), i.ordinal))
    }

    /// The late items of ranks `r` in chunks, whose numbers stay: the rank, the run and the ordinal there of each.
    pub fn sealed(&self, r: Range<u64>) -> impl Iterator<Item = (u64, RunId, u64)> + '_ {
        let at = |n: u64| usize::try_from(n).unwrap_or(usize::MAX).min(self.items.len());
        let (from, to) = (at(r.start), at(r.end));
        let settled = move |(n, i)| self.settled(i).map(|(run, ordinal)| ((from + n) as u64, run, ordinal));
        self.items.iter(from..to).enumerate().filter_map(settled)
    }

    /// Late item `i` with its payload, its ordinal `place`.
    pub(super) fn item(&self, place: u64, i: LateItem) -> Result<EventItem, StoreError> {
        let open = |payload: &[u8]| EventItem {
            ordinal: place,
            start: i.start,
            end: i.end,
            flags: i.flags,
            payload: payload.to_vec(),
            suspect: false,
        };
        let lost = || StoreError::Damaged(Damage::new(0, 0, 0).with_ordinals(i.ordinal, i.ordinal + 1));
        self.with_payload(i, open)?.ok_or_else(lost)
    }

    /// The rank among the late items of item `ordinal` of run `run`.
    pub(super) fn find(&self, run: RunId, ordinal: u64) -> Result<Option<usize>, StoreError> {
        let Some((slot, s)) = self.sources.iter().enumerate().find(|(_, s)| s.run() == run) else {
            return Ok(None);
        };
        let open = s.open_items().and_then(|(first, o)| {
            let start = *o.starts.get(usize::try_from(ordinal.checked_sub(first)?).ok()?)?;
            Some((start, start))
        });
        let ticks = match open {
            Some(t) => Some(t),
            None => s.chunk_holding(self.track, ordinal)?.map(|c| {
                let c = c.as_damaged();
                (c.first_tick, c.last_tick)
            }),
        };
        Ok(ticks.and_then(|t| self.items.find(slot, ordinal, t)))
    }

    /// What `f` makes of the payload of late item `i`, read in place.
    pub(super) fn with_payload<R>(&self, i: LateItem, f: impl FnOnce(&[u8]) -> R) -> Result<Option<R>, StoreError> {
        let Some(source) = self.sources.get(i.source) else {
            return Ok(None);
        };
        if let Some((first, open)) = source.open_items()
            && let Some(at) = i.ordinal.checked_sub(first).and_then(|at| usize::try_from(at).ok())
            && at < open.len()
        {
            return Ok(open.payloads().nth(at).map(f));
        }
        let Some(c) = source.chunk_holding(self.track, i.ordinal)? else {
            return Ok(None);
        };
        source.chunk_reads(self.track, &c)?.with_payload(i.ordinal, f)
    }
}

/// A sealed chunk of a source, wherever it lies.
#[derive(Clone)]
pub(crate) enum AnyChunk {
    Live(ChunkLoc),
    Filed(ChunkRef),
}

impl AnyChunk {
    fn first_item(&self) -> u64 {
        match self {
            Self::Live(c) => c.first_item,
            Self::Filed(c) => c.first_item,
        }
    }

    fn count(&self) -> u64 {
        match self {
            Self::Live(c) => c.count,
            Self::Filed(c) => c.count,
        }
    }

    fn past(&self) -> u64 {
        self.first_item().saturating_add(self.count())
    }

    /// Whether an item of it may lie in or reach into `range`.
    fn reaches(&self, range: TickSpan) -> bool {
        let (first, last, end) = match self {
            Self::Live(c) => (c.first_tick, c.last_tick, c.latest_end),
            Self::Filed(c) => (c.first_tick, c.last_tick, c.latest_end),
        };
        first <= range.end().0 && end.max(last) >= range.start().0
    }

    fn damage(&self) -> Damage {
        match self {
            Self::Live(c) => c.damage(),
            Self::Filed(c) => {
                Damage::new(c.piece, c.offset, u64::from(c.len)).with_ordinals(c.first_item, c.first_item.saturating_add(c.count))
            }
        }
    }

    fn as_damaged(&self) -> DamagedChunk {
        let (first_tick, last_tick) = match self {
            Self::Live(c) => (c.first_tick, c.last_tick),
            Self::Filed(c) => (c.first_tick, c.last_tick),
        };
        DamagedChunk {
            damage: self.damage(),
            items: Ordinals { first: self.first_item(), past: self.past() },
            first_tick,
            last_tick,
        }
    }
}

impl Source {
    /// Up to `max` sealed chunks holding items from `from` on, in order of items.
    fn chunks_from(&self, track: TrackId, from: u64, max: usize) -> Result<Vec<AnyChunk>, StoreError> {
        Ok(match self {
            Self::Snap { track, .. } => track.sealed.holding_from(from).take(max).cloned().map(AnyChunk::Live).collect(),
            Self::Chain { index, .. } => {
                let chunks = index.reader.chain_of(track).chunks(track)?;
                let at = chunks.partition_point(|c| c.first_item.saturating_add(c.count) <= from);
                chunks.iter_in(at..at.saturating_add(max).min(chunks.len())).copied().map(AnyChunk::Filed).collect()
            }
        })
    }

    fn chunk_holding(&self, track: TrackId, ordinal: u64) -> Result<Option<AnyChunk>, StoreError> {
        Ok(self.chunks_from(track, ordinal, 1)?.pop().filter(|c| c.first_item() <= ordinal))
    }

    /// Reads of chunk `c` alone, through the store's cache.
    fn chunk_reads(&self, id: TrackId, c: &AnyChunk) -> Result<EventReads<'_>, StoreError> {
        match (self, c) {
            (Self::Snap { track, cache, .. }, AnyChunk::Live(c)) => track.chunk_reads(c, cache),
            (Self::Chain { index, .. }, AnyChunk::Filed(c)) => index.reader.chain_of(id).chunk_reads(id, c),
            _ => Err(StoreError::Damaged(c.damage())),
        }
    }

    /// The items in no chunk yet, and the number of the first.
    fn open_items(&self) -> Option<(u64, &Arc<OpenChunk>)> {
        match self {
            Self::Snap { track, .. } => Some((track.sealed.items(), &track.open)),
            Self::Chain { unsealed, .. } => unsealed.as_ref().map(|(first, o)| (*first, o)),
        }
        .filter(|(_, o)| !o.is_empty())
    }

    /// Past the last item in a chunk; the items before the second were dropped by a memory bound.
    fn sealed_ends(&self, track: TrackId) -> Result<(u64, u64), StoreError> {
        Ok(match self {
            Self::Snap { track, .. } => (track.sealed.items(), track.sealed.dropped_end()),
            Self::Chain { index, .. } => {
                let chain = index.reader.chain_of(track);
                let dropped = chain.dropped(track)?.map_or(0, |d| d.items.end);
                let end = chain.chunks(track)?.last().map_or(0, |c| c.first_item.saturating_add(c.count));
                (end.max(dropped), dropped)
            }
        })
    }

    /// Items held, sealed and open, by the chunks' index entries.
    fn held(&self, track: TrackId) -> Result<u64, StoreError> {
        let (end, dropped) = self.sealed_ends(track)?;
        Ok(end.saturating_sub(dropped).saturating_add(self.open_items().map_or(0, |(_, o)| o.len() as u64)))
    }

    /// Whether its chunks may be on another PC.
    fn may_be_away(&self, track: TrackId) -> bool {
        matches!(self, Self::Chain { index, .. } if index.reader.chain_of(track).may_be_away())
    }

    fn is_state(&self) -> bool {
        matches!(self, Self::Chain { state: Some(_), .. })
    }
}

/// Ask another PC for the times of `chunks`, each of the source of `sources` it names, all at once: they are read next.
fn ask_times(track: TrackId, sources: &[Source], chunks: &[(usize, AnyChunk)]) -> Vec<Together> {
    let of = |(slot, s): (usize, &Source)| {
        let Source::Chain { index, .. } = s else { return None };
        let chain = index.reader.chain_of(track);
        let filed = chunks.iter().filter(|(at, _)| *at == slot).filter_map(|(_, c)| match c {
            AnyChunk::Filed(c) => Some(*c),
            AnyChunk::Live(_) => None,
        });
        chain.may_be_away().then(|| chain.ask_times(&filed.collect::<Vec<_>>()))
    };
    sources.iter().enumerate().filter_map(of).collect()
}

/// How far one backfill run's items are read.
#[derive(Debug, Clone, Default)]
struct Read {
    run: Option<RunId>,
    /// Past the last item of the chunks read whole from the first on
    to: u64,
    /// The first items of the chunks after it that are read
    ahead: BTreeSet<u64>,
    /// Items before it were let go
    dropped: u64,
}

/// The items of a source in no chunk, and the number of the first.
type OpenPart = Option<(u64, Arc<OpenChunk>)>;

/// One track's late items as read so far.
#[derive(Default)]
struct Fill {
    sources: Vec<Read>,
    /// The items of sealed chunks: the large index, and those read since it was made
    sealed: Arc<LateIndex>,
    recent: Arc<LateIndex>,
    /// What was read and is not in either yet, each index at most half as large as the one before it: a chunk joins at the
    /// cost of a few merges of its size
    batch: Vec<LateIndex>,
    joined: LateItems,
    /// The open items joined, by source
    open: Vec<OpenPart>,
    /// Whether the indexes changed since the last join
    is_merged: bool,
    unreadable: u64,
    damaged: Vec<(RunId, DamagedChunk)>,
    changes: Vec<(u64, i64)>,
    bytes_read: u64,
}

impl Fill {
    /// Read on to what `sources` hold now, as far as `read` says, and join what is to be shown.
    fn advance(&mut self, track: TrackId, sources: &[Source], read: LateRead) -> Result<Reached, StoreError> {
        self.start_over_unless_same(track, sources)?;
        let (max, first) = match read {
            LateRead::Whole => (usize::MAX, None),
            LateRead::Chunks { max, first } => (max, Some(first)),
            LateRead::Frame(first) => (usize::MAX, Some(first)),
        };
        let mut pending = Vec::new();
        for (slot, s) in sources.iter().enumerate() {
            self.let_go(slot, s.sealed_ends(track)?.1);
            let Some(r) = self.sources.get(slot) else { continue };
            let chunks = s.chunks_from(track, r.to, usize::MAX)?;
            pending.extend(chunks.into_iter().filter(|c| !r.ahead.contains(&c.first_item())).map(|c| (slot, c)));
        }
        let is_first = |c: &AnyChunk| first.is_some_and(|f| c.reaches(f));
        pending.sort_by_key(|(_, c)| !is_first(c));
        let max = if pending.first().is_some_and(|(_, c)| !is_first(c)) && sources.iter().any(|s| s.may_be_away(track)) {
            // what is in view is read: over a link the rest comes with fewer ways there and back
            max.saturating_mul(AWAY_CHUNKS_SHARE)
        } else {
            max
        };
        let mut reached = Reached::default();
        let (mut done, mut some_first) = (0, false);
        let turn = pending.get(..max.min(pending.len())).unwrap_or_default();
        let mut asked = ask_times(track, sources, turn);
        for (slot, c) in turn {
            let Some(s) = sources.get(*slot) else { continue };
            if done == 1 {
                // the heads are here with the first one: they say of longer times what is to come still
                asked.extend(ask_times(track, sources, turn.get(1..).unwrap_or_default()));
            }
            match whole(|| self.take(track, (*slot, s), c)) {
                Err(e) if e.is_away() => {
                    reached.away = true;
                    break;
                }
                other => other?,
            }
            done += 1;
            some_first |= is_first(c);
        }
        drop(asked);
        let left = pending.get(done..).unwrap_or_default();
        reached.unread = left.iter().map(|(_, c)| c.count()).sum();
        let first_done = !left.iter().any(|(_, c)| first.is_none() || is_first(c));
        if left.is_empty() {
            for (slot, s) in sources.iter().enumerate() {
                let end = s.sealed_ends(track)?.0;
                if let Some(r) = self.sources.get_mut(slot) {
                    r.to = r.to.max(end);
                    r.ahead.clear();
                }
            }
        }
        if left.is_empty() || (first_done && some_first) {
            self.merge_batch();
        }
        self.join(sources);
        Ok(reached)
    }

    /// Forget what was read when `sources` are not those it was read from, or hold less than was read.
    fn start_over_unless_same(&mut self, track: TrackId, sources: &[Source]) -> Result<(), StoreError> {
        let mut same = self.sources.len() <= sources.len();
        for (r, s) in self.sources.iter().zip(sources) {
            same &= r.run == Some(s.run()) && r.to <= s.sealed_ends(track)?.0;
        }
        if !same {
            // the changes and the items joined stay: the next ones are told against them
            *self = Self {
                changes: core::mem::take(&mut self.changes),
                joined: core::mem::take(&mut self.joined),
                ..Self::default()
            };
        }
        let new = sources.get(self.sources.len()..).unwrap_or_default();
        self.sources.extend(new.iter().map(|s| Read { run: Some(s.run()), ..Read::default() }));
        Ok(())
    }

    /// Take chunk `c` of source `slot`: its items, or its damage.
    fn take(&mut self, track: TrackId, (slot, s): (usize, &Source), c: &AnyChunk) -> Result<(), StoreError> {
        let range = c.first_item()..c.past();
        let mut items = Vec::with_capacity(usize::try_from(c.count()).unwrap_or(0).min(1 << 16));
        let read = s.chunk_reads(track, c).and_then(|reads| {
            let read = reads.scan(range, false, |b| {
                let times = b.starts.iter().zip(b.ends).zip(b.flags);
                items.extend((b.first..).zip(times).map(|(ordinal, ((start, end), flags))| LateItem {
                    source: slot,
                    ordinal,
                    start: *start,
                    end: *end,
                    flags: *flags,
                }));
                ControlFlow::Continue(())
            });
            self.bytes_read += reads.counters().bytes_read;
            read
        });
        match read {
            Ok(()) if has_name(slot, c.past()) => self.add(LateIndex::new(items)),
            Ok(()) | Err(StoreError::Damaged(_)) => {
                self.unreadable += c.count();
                if self.damaged.len() < DAMAGED_NAMED_MAX {
                    self.damaged.push((s.run(), c.as_damaged()));
                }
            }
            Err(e) => return Err(e),
        }
        if let Some(r) = self.sources.get_mut(slot) {
            r.ahead.insert(c.first_item());
        }
        Ok(())
    }

    fn add(&mut self, mut items: LateIndex) {
        while let Some(before) = self.batch.pop_if(|b| b.len() < 2 * items.len()) {
            items = before.merge(&items);
        }
        self.batch.push(items);
    }

    /// Put the items read into the indexes that are joined.
    fn merge_batch(&mut self) {
        let Some(mut items) = self.batch.pop() else { return };
        self.is_merged = true;
        while let Some(before) = self.batch.pop() {
            items = before.merge(&items);
        }
        self.recent = Arc::new(if self.recent.len() == 0 { items } else { self.recent.merge(&items) });
        if self.recent.len() > RECENT_MIN.max(self.sealed.len() / RECENT_SHARE) {
            self.sealed = if self.sealed.len() == 0 {
                core::mem::take(&mut self.recent)
            } else {
                Arc::new(self.sealed.merge(&self.recent))
            };
            self.recent = Arc::default();
        }
    }

    /// Let go of the items of source `slot` before `dropped`, which a memory bound dropped.
    fn let_go(&mut self, slot: usize, dropped: u64) {
        let Some(r) = self.sources.get_mut(slot).filter(|r| r.dropped < dropped) else {
            return;
        };
        r.dropped = dropped;
        r.to = r.to.max(dropped);
        self.is_merged = true;
        let held = |i: &LateItem| i.source != slot || i.ordinal >= dropped;
        for b in &mut self.batch {
            *b = b.retain(held);
        }
        self.sealed = Arc::new(self.sealed.retain(held));
        self.recent = Arc::new(self.recent.retain(held));
    }

    /// Join what is indexed with the open items of `sources`, and note from which tick on the items differ.
    fn join(&mut self, sources: &[Source]) {
        let parts: Vec<_> = sources.iter().map(|s| s.open_items().map(|(first, o)| (first, Arc::clone(o)))).collect();
        let same_part = |a: &OpenPart, b: &OpenPart| match (a, b) {
            (Some((a, x)), Some((b, y))) => a == b && Arc::ptr_eq(x, y),
            (a, b) => a.is_none() && b.is_none(),
        };
        let same_parts = parts.len() == self.open.len() && parts.iter().zip(&self.open).all(|(a, b)| same_part(a, b));
        if same_parts && !core::mem::take(&mut self.is_merged) {
            return;
        }
        self.is_merged = false;
        self.open = parts;
        let mut open = Vec::new();
        for (source, s) in sources.iter().enumerate() {
            let Some((first, o)) = s.open_items() else { continue };
            let times = o.starts.iter().zip(&o.ends).zip(&o.flags);
            let named = (first..).zip(times).filter(|(ordinal, _)| has_name(source, *ordinal));
            open.extend(named.map(|(ordinal, ((start, end), flags))| LateItem {
                source,
                ordinal,
                start: *start,
                end: *end,
                flags: *flags,
            }));
        }
        let open = if open.is_empty() {
            Arc::clone(&self.recent)
        } else {
            Arc::new(self.recent.merge(&LateIndex::new(open)))
        };
        let now = LateItems { sealed: Arc::clone(&self.sealed), open };
        if let Some(from) = now.differs_from(&self.joined) {
            self.note(from);
        }
        self.joined = now;
    }

    fn note(&mut self, from: i64) {
        // one count for every store of the process: a version names one state of one track's late items
        static NEXT: AtomicU64 = AtomicU64::new(1);
        if self.changes.is_empty() {
            self.changes.push((0, i64::MIN));
        }
        if self.changes.len() >= CHANGES_MAX {
            self.changes.remove(0);
        }
        self.changes.push((NEXT.fetch_add(1, Ordering::Relaxed), from));
    }

    /// Items in the indexes and on their way there.
    fn held(&self) -> u64 {
        let batch: usize = self.batch.iter().map(LateIndex::len).sum();
        (self.sealed.len() + self.recent.len() + batch) as u64 + self.unreadable
    }

    fn bytes(&self) -> usize {
        let batch: usize = self.batch.iter().map(LateIndex::bytes).sum();
        self.sealed.bytes() + self.joined.open.bytes() + batch
    }

    /// The late items joined so far.
    fn late(&self, track: TrackId, sources: Vec<Source>, known: Known) -> Arc<Late> {
        Arc::new(Late {
            items: self.joined.clone(),
            sources,
            track,
            known,
            version: self.changes.last().map_or(0, |(v, _)| *v),
            changes: self.changes.as_slice().into(),
        })
    }
}

/// Who reads a track's late items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum By {
    Reader,
    /// The store's thread, for the readers ([super::fill])
    Filler,
}

/// How far a call read.
#[derive(Debug, Default)]
struct Reached {
    unread: u64,
    away: bool,
}

/// One kept track.
#[derive(Default)]
struct Slot {
    /// None until the first read
    fill: Option<Arc<Mutex<Fill>>>,
    /// When it was asked for last
    used: u64,
    bytes: usize,
    given: Weak<Late>,
    /// What the runs' files were when `given` was made whole; None while one of them is written
    stamps: Option<Vec<(RunId, Stamp)>>,
}

impl Slot {
    /// What was given last where it was whole and the files are as they were then.
    fn whole_at(&self, stamps: &[(RunId, Stamp)]) -> Option<Arc<Late>> {
        self.given.upgrade().filter(|_| self.stamps.as_deref() == Some(stamps))
    }

    fn fill(&mut self, marks: Marks) -> Arc<Mutex<Fill>> {
        Arc::clone(self.fill.get_or_insert_with(|| Arc::new(Mutex::new(marks.lock("late.fill"), Fill::default()))))
    }
}

/// The late items a store keeps the times of, by run and track.
#[derive(Default)]
pub(crate) struct LateKept {
    /// The ids the backfill runs of a run have, by run: hashes of its record
    ids: BTreeMap<RunId, Arc<[RunId]>>,
    slots: BTreeMap<(RunId, TrackId), Slot>,
    uses: u64,
}

impl LateKept {
    fn slot(&mut self, of: (RunId, TrackId)) -> &mut Slot {
        self.uses += 1;
        let used = self.uses;
        let slot = self.slots.entry(of).or_default();
        slot.used = used;
        slot
    }

    /// Whether the index of `of` may take `bytes` with those of the other tracks under `max`: the ones no reader holds go
    /// first, those asked for longest ago before others.
    fn make_room(&mut self, of: (RunId, TrackId), bytes: usize, max: usize) -> bool {
        let slot = self.slot(of);
        slot.bytes = slot.bytes.max(bytes);
        let mut all: usize = self.slots.values().map(|s| s.bytes).sum();
        while all > max || self.slots.len() > LATE_TRACKS_MAX {
            let unread = self.slots.iter().filter(|(k, s)| **k != of && s.given.strong_count() == 0);
            let Some(oldest) = unread.min_by_key(|(_, s)| s.used).map(|(k, _)| *k) else {
                break;
            };
            all -= self.slots.remove(&oldest).map_or(0, |s| s.bytes);
        }
        all <= max
    }
}

impl Inner {
    /// The late items of events track `track` of run `run`; None when it has none, and for a track whose late writes stay
    /// in the run.
    ///
    /// # Errors
    ///
    /// The run or the project file does not read. A backfill run that does not is said in what is given.
    pub(crate) fn late(self: &Arc<Self>, run: RunId, track: TrackId, read: LateRead) -> Result<Option<Arc<Late>>, StoreError> {
        self.late_for((run, track), read, By::Reader)
    }

    pub(super) fn late_for(
        self: &Arc<Self>,
        (run, track): (RunId, TrackId),
        read: LateRead,
        by: By,
    ) -> Result<Option<Arc<Late>>, StoreError> {
        let ids = self.backfill_ids(run);
        let Some(first) = ids.first() else { return Ok(None) };
        if !self.holds(*first) && self.run_state(*first).is_none() {
            return Ok(None);
        }
        let known_runs = ids.iter().copied().filter(|id| self.run_state(*id).is_some());
        let stamps: Vec<(RunId, Stamp)> = std::iter::once(run).chain(known_runs).map(|id| (id, self.run_stamp(id))).collect();
        let settled = stamps.iter().all(|(_, s)| !s.is_changing());
        let whole_then = self.late_kept().slot((run, track)).whole_at(&stamps);
        if let Some(late) = whole_then.filter(|_| settled) {
            return Ok(Some(late));
        }
        let away = || Known { away: true, ..Known::default() };
        let timeline = Timeline::new(Arc::clone(self), Arc::default());
        let at = match whole(|| timeline.run_at(run, track)) {
            Ok(at) => at,
            Err(e) if e.is_away() => return Ok(Some(Fill::default().late(track, Vec::new(), away()))),
            Err(e) => return Err(e),
        };
        let mut own = at.sources().iter().filter(|s| s.run() == run);
        // a series or a grid has no source, a state track's late puts are the run's own
        let Some(own) = own.next().filter(|_| at.series.is_none()) else {
            return Ok(None);
        };
        if own.is_state() {
            return Ok(None);
        }
        let sources: Vec<Source> = at.sources().iter().filter(|s| s.run() != run).cloned().collect();
        let mut known = Known::default();
        if let TrackState::Partial { backfill, why } = at.state {
            known.missing = Some((backfill, why));
        }
        if sources.is_empty() && known.missing.is_none() {
            return Ok(None);
        }
        let mut total = 0u64;
        for s in &sources {
            total = total.saturating_add(s.held(track)?);
        }
        let bytes = usize::try_from(total).unwrap_or(usize::MAX).saturating_mul(LATE_ITEM_BYTES);
        let fits = total <= LATE_ITEMS_MAX && self.late_kept().make_room((run, track), bytes, self.options.late_index_bytes_max);
        if !fits {
            self.late_kept().slots.remove(&(run, track));
            known.too_many = Some(total);
            return Ok(Some(Fill::default().late(track, sources, known)));
        }
        let fill = self.late_kept().slot((run, track)).fill(self.marks());
        let mut fill = match read {
            LateRead::Whole => fill.held("no panic holds a track's late items"),
            LateRead::Chunks { .. } | LateRead::Frame(_) => {
                let Ok(fill) = fill.try_lock() else {
                    // another thread reads them: those given last stay until the next call
                    if let LateRead::Frame(first) = read {
                        self.late_fills.put_first((run, track), first);
                    }
                    let last = self.late_kept().slot((run, track)).given.upgrade();
                    let joined = last.as_ref().map_or(0, |l| l.len());
                    let known = Known { unread: total.saturating_sub(joined), ..known };
                    return Ok(Some(match last {
                        Some(l) => Arc::new(Late { known, ..l.again() }),
                        None => Fill::default().late(track, sources, known),
                    }));
                };
                fill
            }
        };
        // what is left to read after the items joined and those read ahead
        let handed = match read {
            LateRead::Frame(first) if total > fill.held().saturating_add(LATE_ITEMS_FRAME_MAX) => Some(first),
            _ => None,
        };
        let reached = match handed {
            Some(first) => fill.advance(track, &sources, LateRead::Chunks { max: 0, first })?,
            None => fill.advance(track, &sources, read)?,
        };
        (known.unread, known.away) = (reached.unread, reached.away);
        (known.unreadable, known.bytes_read) = (fill.unreadable, fill.bytes_read);
        known.damaged.clone_from(&fill.damaged);
        let is_done = known.unread == 0 && !known.away;
        let late = fill.late(track, sources, known);
        let bytes = fill.bytes();
        drop(fill);
        if let Some(first) = handed.filter(|_| !is_done) {
            self.late_fills.ask(self, (run, track), first);
        }
        let mut kept = self.late_kept();
        let slot = kept.slot((run, track));
        slot.bytes = bytes;
        if by == By::Filler {
            // what the readers hold still says that they read the track
            return Ok(Some(late));
        }
        slot.given = Arc::downgrade(&late);
        slot.stamps = (settled && is_done).then_some(stamps);
        Ok(Some(late))
    }

    fn late_kept(&self) -> std::sync::MutexGuard<'_, LateKept> {
        self.late.held("no panic holds the late items kept")
    }

    /// The ids the backfill runs of run `run` have, the first that of its own: none for a run whose record does not read.
    fn backfill_ids(&self, run: RunId) -> Arc<[RunId]> {
        if let Some(ids) = self.late_kept().ids.get(&run) {
            return Arc::clone(ids);
        }
        let Some(record) = self.record_of(run) else { return Arc::from([]) };
        let ids: Arc<[RunId]> = crate::timeline::backfill_ids(run, &record).into();
        self.late_kept().ids.insert(run, Arc::clone(&ids));
        ids
    }
}
