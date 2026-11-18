//! Reads of one events track on its packed chunk bytes: lower bound, last at or before (CORE-55), get by item
//! number, iteration either way, counts in a range, and nodes of the item tree.
//!
//! An [EventReads] holds the track's chunk directory (first item, count, first and last tick, latest end per chunk)
//! and the items no chunk holds yet (a writer's open chunk, or a stopped writer's live log), and nothing decoded.
//! A query searches the directory, then the chunk in place through ww_tape's codecs: the group headers of the
//! starts column, one load per item. A chunk's block is checked and parsed once, the first time a query reaches it,
//! and kept parsed while the reads live, up to a byte budget; past it a chunk is parsed for the call and let go. A
//! snapshot's reads take chunks a [ChunkCache](crate::ChunkCache) checked and parsed already.
//!
//! Item numbers are the track's ordinals: a chunk's items are numbered from its first item, the open items after
//! the last sealed one. Ordinals that no chunk holds (chunks a reader passed over or lost) are skipped by
//! iteration and give None from [EventReads::get]. Reads need a track whose chunks follow each other in time, as a
//! run's own tracks do; a backfill run's track, whose chunks overlap, is read with the timeline's
//! [Cursor](crate::Cursor).
//!
//! A chunk that doesn't read gives [StoreError::Damaged] to each query that reaches it, and iteration ends there;
//! queries on the other chunks still answer. A chunk whose head says other than its directory entry (track, first
//! item, count, ticks) is such a chunk. This holds in [ReadMode::Prefix](crate::ReadMode::Prefix) too, where
//! [ChainReader::items](crate::ChainReader::items) instead stops at the first bad chunk and gives the items before
//! it. In [ReadMode::Salvage](crate::ReadMode::Salvage) a chunk whose block fails its check is salvaged and its
//! items may be [suspect](EventItem::suspect).

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use eventfull_core::TrackId;
use eventfull_time::TickSpan;
use ww_tape::BlockKind;
use ww_tape::bitpack::GROUP;
use ww_tape::payloads::Payloads;
use ww_tape::summary::{EVENT_BASE_SHIFT, EventNode};
use ww_tape::times::{Ends, EventTimes};

use crate::error::{Refused, StoreError};
use crate::live::OpenChunk;
use crate::read::chunk::PayloadRun;
use crate::read::directory::{Directory, Entry, Verdict};
use crate::read::{Damage, EventItem, ParsedChunk};

/// Default of [EventReads::with_budget]: 64 MiB of parsed chunk bytes kept.
pub const PARSED_BYTES_DEFAULT: usize = 64 << 20;

/// The summary of a run of items: one node of the item tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventSummary {
    /// The start of the first item.
    pub first_start: i64,
    /// The start of the last item.
    pub last_start: i64,
    /// The OR of the items' flags.
    pub flags: u32,
    /// The largest end of any item, at least [Self::last_start].
    pub latest_end: i64,
    /// Chunks whose items [EventReads::node] took from the directory's leaf nodes without any read having checked
    /// the chunk's own block, as [ChunkChecks::Overview] does: their summary comes from the stored item tree (whose
    /// blocks have their own check) or from the writer's items. 0 for a summary read from the items.
    pub unread: u32,
}

/// What [EventReads::node] checks before taking a chunk's items from the directory's leaf nodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ChunkChecks {
    /// Take them unread, counted in [EventSummary::unread]: skimming a run reads only its overview, and a chunk's
    /// block is checked the first time a query reads its items. The default.
    #[default]
    Overview,
    /// Check every chunk of the range first, once per reader: no answer covers a chunk not checked.
    Strict,
}

impl From<EventNode> for EventSummary {
    fn from(n: EventNode) -> Self {
        EventSummary {
            first_start: n.first_tick,
            last_start: n.last_tick,
            flags: n.flags,
            latest_end: n.latest_end,
            unread: 0,
        }
    }
}

impl From<EventSummary> for EventNode {
    fn from(s: EventSummary) -> Self {
        EventNode {
            first_tick: s.first_start,
            last_tick: s.last_start,
            flags: s.flags,
            latest_end: s.latest_end,
        }
    }
}

/// The summary of a stretch of a track's sealed items, known without reading their chunk: a level-0 node of the
/// stored item tree ([LEAF_ITEMS] items), or, as a writer keeps them per sealed chunk, the part of one inside a chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LeafNode {
    pub first_item: u64,
    /// Items it covers, 1 and up.
    pub items: u64,
    pub summary: EventSummary,
}

/// Items in a level-0 node of an event tree.
pub const LEAF_ITEMS: u64 = 1 << EVENT_BASE_SHIFT;

impl LeafNode {
    /// The nodes of items `first_item..` with times `starts`, `ends` and `flags`: split where an ordinal is a multiple
    /// of [LEAF_ITEMS], as the item tree's level-0 nodes of a track starting at item 0 are.
    pub(crate) fn split(first_item: u64, starts: &[i64], ends: &[i64], flags: &[u32]) -> Vec<LeafNode> {
        let mut out: Vec<LeafNode> = Vec::new();
        for (o, ((s, e), f)) in (first_item..).zip(starts.iter().zip(ends).zip(flags)) {
            let item = EventNode::item(*s, *e, *f);
            match out.last_mut() {
                Some(n) if o % LEAF_ITEMS != 0 => {
                    let mut node = EventNode::from(n.summary);
                    node.merge(&item);
                    n.summary = node.into();
                    n.items += 1;
                }
                _ => out.push(LeafNode { first_item: o, items: 1, summary: item.into() }),
            }
        }
        out
    }
}

/// What [EventReads::verify] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verified {
    /// Chunks it checked: those no read had checked before.
    pub checked: usize,
    /// The chunks of the range that don't read, checked now or before, in order.
    pub damaged: Vec<Damage>,
}

/// What a fetch of a chunk's bytes gives.
pub(crate) enum Fetched {
    /// The block's bytes, not checked yet.
    Bytes(Arc<[u8]>),
    /// The block, checked and parsed already.
    Parsed(Arc<ParsedChunk>),
    /// The block doesn't read, and where it is.
    Bad(Damage),
}

/// Fetches the bytes of chunk `i` of the directory as given to [EventReads::new].
pub(crate) type Fetch<'a> = Box<dyn Fn(usize) -> Result<Fetched, StoreError> + Send + Sync + 'a>;

/// A chunk whose head says what its directory entry says and whose columns read: what queries take.
struct Parsed(Arc<ParsedChunk>);

impl Parsed {
    /// `p` as chunk `e` of track `track`; None when its head says otherwise or its columns don't read.
    fn new(p: Arc<ParsedChunk>, track: TrackId, e: &Entry) -> Option<Self> {
        let h = p.head()?;
        let same = h.kind == BlockKind::Events
            && h.track_id == track.0
            && h.first_item == e.first_item
            && u64::from(h.count) == e.count
            && h.first_tick == e.first_tick
            && h.last_tick == e.last_tick
            && h.latest_end == e.latest_end;
        let times = p.times()?.ok()?;
        let readable = times.len() as u64 == e.count && p.payloads()?.is_ok();
        (same && readable).then_some(Parsed(p))
    }

    fn times(&self) -> &EventTimes<'_> {
        match self.0.times() {
            Some(Ok(t)) => t,
            _ => unreachable!("Parsed::new checked that the times read"),
        }
    }

    /// None when the chunk has no payload columns: every payload is empty.
    fn payloads(&self) -> Option<&Payloads<'_>> {
        match self.0.payloads() {
            Some(Ok(p)) => p,
            _ => unreachable!("Parsed::new checked that the payloads read"),
        }
    }

    /// Whether a salvage took the chunk: its items may be suspect.
    fn salvaged(&self) -> bool {
        !self.0.is_intact()
    }

    /// Item `i`'s payload, and whether it may be wrong.
    fn payload(&self, i: usize) -> (&[u8], bool) {
        let salvaged = self.salvaged();
        let (payload, suspect) = match self.payloads() {
            Some(p) => match p.get(i) {
                // an intact chunk's payloads are never suspect
                Some(bytes) => (bytes, salvaged && p.is_suspect(i)),
                // a salvaged chunk whose payload columns hold fewer items than its times
                None => (&[][..], true),
            },
            None => (&[][..], false),
        };
        (payload, suspect || (salvaged && self.times().is_suspect(i)))
    }

    fn item_times(&self, i: usize, ordinal: u64) -> ItemTimes {
        let t = self.times();
        ItemTimes { ordinal, start: t.start(i), end: t.end(i), flags: t.flag(i) }
    }
}

/// A parsed chunk: kept by the reads, or parsed for one call past the budget.
enum Held<'r> {
    Kept(&'r Parsed),
    Own(Parsed),
}

impl core::ops::Deref for Held<'_> {
    type Target = Parsed;

    fn deref(&self) -> &Parsed {
        match self {
            Held::Kept(p) => p,
            Held::Own(p) => p,
        }
    }
}

/// The start, end and flags of one item, without its payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ItemTimes {
    pub ordinal: u64,
    pub start: i64,
    /// The start for an instant.
    pub end: i64,
    pub flags: u32,
}

/// Items after the sealed ones, sorted by start, numbered from `first`.
pub(crate) struct OpenItems {
    pub chunk: Arc<OpenChunk>,
    pub first: u64,
    /// Ordinals of the open items that may be wrong, sorted
    pub suspect: Vec<u64>,
}

/// Chunks a page of [Slots] holds.
const SLOTS_PAGE: usize = 64;

/// A slot per chunk for its parsed form, allocated a page at a time when a query first reaches one of its chunks: reads
/// over many chunks that touch a few allocate a little.
struct Slots {
    pages: Vec<OnceLock<Box<[OnceLock<Parsed>]>>>,
}

impl Slots {
    fn new(chunks: usize) -> Self {
        Slots {
            pages: (0..chunks.div_ceil(SLOTS_PAGE)).map(|_| OnceLock::new()).collect(),
        }
    }

    /// Chunk `i`'s slot.
    fn slot(&self, i: usize) -> &OnceLock<Parsed> {
        let page = self.pages.get(i / SLOTS_PAGE).expect("i names a chunk of the directory");
        let page = page.get_or_init(|| (0..SLOTS_PAGE).map(|_| OnceLock::new()).collect());
        page.get(i % SLOTS_PAGE).expect("a page holds SLOTS_PAGE slots")
    }
}

/// Reads of one ordered events track, see the [module docs](self).
pub struct EventReads<'a> {
    track: TrackId,
    dir: Arc<Directory>,
    fetch: Fetch<'a>,
    /// Each chunk once parsed, while within the budget
    parsed: Slots,
    parsed_bytes: AtomicUsize,
    /// Blocks checked and parsed by these reads, not those a cache gave
    parses: AtomicUsize,
    budget: usize,
    checks: ChunkChecks,
    /// Items after the sealed ones, sorted by start
    open: Arc<OpenChunk>,
    /// Ordinal of the first open item; past the last chunk when there is none
    open_first: u64,
    /// Past the last open item: the end ordinal
    open_end: u64,
    /// Where each open item's payload ends in the open chunk's payload bytes
    open_payload_ends: Vec<usize>,
    /// Ordinals of the open items that may be wrong, sorted
    open_suspect: Vec<u64>,
    /// Whether a block that fails its check is salvaged instead of refused
    salvage: bool,
}

impl core::fmt::Debug for EventReads<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("EventReads")
            .field("track", &self.track)
            .field("chunks", &self.dir.len())
            .field("open", &self.open.len())
            .finish_non_exhaustive()
    }
}

impl<'a> EventReads<'a> {
    /// The reads of `track` over its chunk directory `dir`, fetched by `fetch`, and the `open` items. Refuses open
    /// items starting before the last sealed start or numbered below the last sealed item.
    ///
    /// # Panics
    ///
    /// When the open items' ordinals pass u64: their numbers come from a writer or the log reader, which refuses
    /// such a base.
    pub(crate) fn new(track: TrackId, dir: Arc<Directory>, fetch: Fetch<'a>, open: OpenItems, salvage: bool) -> Result<Self, StoreError> {
        let OpenItems { chunk: open, first, suspect: open_suspect } = open;
        let sealed_end = dir.last().map_or(0, Entry::end_item);
        // with no open item, the open part starts where the chunks end, whatever number it came with
        let open_first = if open.is_empty() { sealed_end } else { first };
        let open_end = open_first
            .checked_add(open.len() as u64)
            .expect("open ordinals fit u64: writers and the log reader number them so");
        let open_after = match (dir.last(), open.starts.first()) {
            (Some(l), Some(f)) => l.last_tick <= *f && sealed_end <= open_first,
            _ => true,
        };
        if !open_after {
            return Err(StoreError::Refused(Refused::UnorderedTrack { id: track }));
        }
        let parsed = Slots::new(dir.len());
        let open_payload_ends = open
            .lengths
            .iter()
            .scan(0usize, |at, l| {
                *at += *l as usize;
                Some(*at)
            })
            .collect();
        Ok(EventReads {
            track,
            dir,
            fetch,
            parsed,
            parsed_bytes: AtomicUsize::new(0),
            parses: AtomicUsize::new(0),
            budget: PARSED_BYTES_DEFAULT,
            checks: ChunkChecks::default(),
            open,
            open_first,
            open_end,
            open_payload_ends,
            open_suspect,
            salvage,
        })
    }

    /// Keep at most `bytes` of parsed chunk bytes (default [PARSED_BYTES_DEFAULT]).
    pub fn with_budget(mut self, bytes: usize) -> Self {
        self.budget = bytes;
        self
    }

    /// These reads with `checks` before [Self::node] takes chunks from the directory.
    pub fn with_checks(mut self, checks: ChunkChecks) -> Self {
        self.checks = checks;
        self
    }

    pub fn track(&self) -> TrackId {
        self.track
    }

    #[cfg(test)]
    fn directory(&self) -> &Arc<Directory> {
        &self.dir
    }

    /// Blocks these reads checked and parsed themselves: 0 for a snapshot's reads, whose chunks its cache checked.
    pub fn parses(&self) -> usize {
        self.parses.load(Ordering::Relaxed)
    }

    /// The ordinal past the last item: the number of items when no chunk was lost.
    pub fn end_ordinal(&self) -> u64 {
        self.open_end
    }

    /// Items held: those of the chunks read and the open ones.
    pub fn len(&self) -> u64 {
        self.dir.held() + self.open.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The ordinal of the first item the reads hold; None when there is none.
    pub fn first_ordinal(&self) -> Option<u64> {
        self.next_held(0)
    }

    /// The first start and the last start of the track; None when empty.
    pub fn extent(&self) -> Option<(i64, i64)> {
        let first = self.dir.first().map(|e| e.first_tick).or_else(|| self.open.starts.first().copied())?;
        let last = self.open.starts.last().copied().or_else(|| self.dir.last().map(|e| e.last_tick))?;
        Some((first, last))
    }

    /// The largest end of any item; None when empty.
    pub fn latest_end(&self) -> Option<i64> {
        let sealed = self.dir.entries_from(0).map(|(_, e)| e.latest_end.max(e.last_tick)).max();
        let open = self.open.ends.iter().copied().max();
        sealed.max(open)
    }

    /// Chunk `i` of the directory, parsed, its head checked against its entry; what was found is recorded as its
    /// [Verdict] in the directory.
    fn chunk(&self, i: usize) -> Result<Held<'_>, StoreError> {
        let slot = self.parsed.slot(i);
        if let Some(p) = slot.get() {
            return Ok(Held::Kept(p));
        }
        let read = self.read_chunk(i, slot);
        match &read {
            Ok(c) => self.dir.record(i, if c.0.is_intact() { Verdict::Intact } else { Verdict::Salvaged }),
            Err(StoreError::Damaged(_)) => self.dir.record(i, Verdict::Damaged),
            // an error of the source (a file that won't open) says nothing of the block
            Err(_) => {}
        }
        read
    }

    fn read_chunk<'r>(&'r self, i: usize, slot: &'r OnceLock<Parsed>) -> Result<Held<'r>, StoreError> {
        let e = self.dir.entry(i).expect("i names a chunk of the directory");
        let p = match (self.fetch)(self.dir.given(i))? {
            Fetched::Bytes(bytes) => {
                self.parses.fetch_add(1, Ordering::Relaxed);
                Arc::new(ParsedChunk::parse(bytes, self.salvage).ok_or(StoreError::Damaged(e.at))?)
            }
            Fetched::Parsed(p) => p,
            Fetched::Bad(d) => return Err(StoreError::Damaged(d)),
        };
        let len = p.held_bytes();
        let parsed = Parsed::new(p, self.track, e).ok_or(StoreError::Damaged(e.at))?;
        Ok(self.hold(slot, parsed, len))
    }

    /// Keep `parsed`, `len` bytes, in `slot` while within the budget; else it is the caller's for the call.
    fn hold<'r>(&'r self, slot: &'r OnceLock<Parsed>, parsed: Parsed, len: usize) -> Held<'r> {
        if self.parsed_bytes.fetch_add(len, Ordering::Relaxed).saturating_add(len) > self.budget {
            self.parsed_bytes.fetch_sub(len, Ordering::Relaxed);
            return Held::Own(parsed);
        }
        if slot.set(parsed).is_err() {
            // a race kept another copy first: either is the same, and only that one is held
            self.parsed_bytes.fetch_sub(len, Ordering::Relaxed);
        }
        Held::Kept(slot.get().expect("set above, or by the race"))
    }

    /// The directory index of the chunk holding `ordinal`; None when no chunk does.
    fn chunk_of(&self, ordinal: u64) -> Option<usize> {
        // chunks of one size, the common case, are found by division
        if let Some(first) = self.dir.first()
            && let Some(k) = ordinal.checked_sub(first.first_item)
            && let Ok(i) = usize::try_from(k / first.count)
            && let Some(e) = self.dir.entry(i)
            && e.first_item <= ordinal
            && ordinal < e.end_item()
        {
            return Some(i);
        }
        let i = self.dir.ending_after(ordinal);
        self.dir.entry(i).filter(|e| e.first_item <= ordinal).map(|_| i)
    }

    /// `f` on the parsed chunk holding `ordinal` and the item's index in it; None when no chunk holds it.
    fn in_chunk<R>(&self, ordinal: u64, f: impl FnOnce(&Parsed, usize) -> R) -> Result<Option<R>, StoreError> {
        let Some(ci) = self.chunk_of(ordinal) else { return Ok(None) };
        let e = self.dir.entry(ci).expect("chunk_of names a chunk");
        let c = self.chunk(ci)?;
        // the head's count equals the entry's: the index is within the chunk
        Ok(Some(f(&c, (ordinal - e.first_item) as usize)))
    }

    /// Item `ordinal` with its payload; None when no chunk or open item has it.
    pub fn get(&self, ordinal: u64) -> Result<Option<EventItem>, StoreError> {
        if let Some(at) = self.open_index(ordinal) {
            return Ok(Some(self.open_item(at, ordinal)));
        }
        self.in_chunk(ordinal, |c, i| {
            let t = c.item_times(i, ordinal);
            let (payload, suspect) = c.payload(i);
            item(t, payload, suspect)
        })
    }

    /// The start, end and flags of item `ordinal`; None when no chunk or open item has it.
    pub fn times(&self, ordinal: u64) -> Result<Option<ItemTimes>, StoreError> {
        if let Some(at) = self.open_index(ordinal) {
            return Ok(open_times(&self.open, at, ordinal));
        }
        self.in_chunk(ordinal, |c, i| c.item_times(i, ordinal))
    }

    /// The start of item `ordinal` alone: one group header and one load; None when no chunk or open item has it.
    pub fn start(&self, ordinal: u64) -> Result<Option<i64>, StoreError> {
        if let Some(at) = self.open_index(ordinal) {
            return Ok(self.open.starts.get(at).copied());
        }
        self.in_chunk(ordinal, |c, i| c.times().start(i))
    }

    /// The payload of item `ordinal`; None when no chunk or open item has it.
    pub fn payload(&self, ordinal: u64) -> Result<Option<Vec<u8>>, StoreError> {
        if let Some(at) = self.open_index(ordinal) {
            return Ok(Some(self.open_payload(at).to_vec()));
        }
        self.in_chunk(ordinal, |c, i| c.payload(i).0.to_vec())
    }

    fn open_index(&self, ordinal: u64) -> Option<usize> {
        let at = usize::try_from(ordinal.checked_sub(self.open_first)?).ok()?;
        (at < self.open.len()).then_some(at)
    }

    fn open_payload(&self, at: usize) -> &[u8] {
        let from = at.checked_sub(1).map_or(0, |p| *self.open_payload_ends.get(p).expect("at is an open item"));
        let to = *self.open_payload_ends.get(at).expect("at is an open item");
        self.open.payload.get(from..to).expect("lengths add up to the payload bytes")
    }

    /// Open item `at`, numbered `ordinal`.
    fn open_item(&self, at: usize, ordinal: u64) -> EventItem {
        let t = open_times(&self.open, at, ordinal).expect("at is an open item");
        item(t, self.open_payload(at), self.open_suspect.binary_search(&ordinal).is_ok())
    }

    /// Whether a chunk or open item holds `ordinal`.
    fn holds(&self, ordinal: u64) -> bool {
        self.open_index(ordinal).is_some() || self.chunk_of(ordinal).is_some()
    }

    /// The first ordinal at or after `o` an item has; None when none is.
    pub(super) fn next_held(&self, o: u64) -> Option<u64> {
        if self.holds(o) {
            return Some(o);
        }
        let ci = self.dir.ending_after(o);
        match self.dir.entry(ci) {
            Some(e) => Some(e.first_item),
            None => (o < self.open_first && !self.open.is_empty()).then_some(self.open_first),
        }
    }

    /// The last ordinal below `o` an item has; None when none is.
    fn prev_held(&self, o: u64) -> Option<u64> {
        let o = o.checked_sub(1)?;
        if self.holds(o) {
            return Some(o);
        }
        if !self.open.is_empty() && o >= self.open_end {
            return Some(self.open_end - 1);
        }
        let ci = self.dir.ending_after(o);
        ci.checked_sub(1).and_then(|i| self.dir.entry(i)).map(|e| e.end_item() - 1)
    }

    /// The ordinal of the first item starting at or after `t`; [Self::end_ordinal] when none does.
    pub fn lower_bound(&self, t: i64) -> Result<u64, StoreError> {
        self.lower_bound_below(t, u64::MAX)
    }

    /// [Self::lower_bound], `past` when that is at or past `past`: no chunk starting at or past `past` is read.
    pub(super) fn lower_bound_below(&self, t: i64, past: u64) -> Result<u64, StoreError> {
        let ci = self.dir.reaching_start(t);
        if let Some(e) = self.dir.entry(ci) {
            if e.first_item >= past {
                return Ok(past);
            }
            if t <= e.first_tick {
                return Ok(e.first_item.min(past));
            }
            let c = self.chunk(ci)?;
            let i = c.times().starts().lower_bound(t);
            return Ok((e.first_item + i as u64).min(past));
        }
        // past every chunk: in the open items, or the end when there are none
        Ok((self.open_first + self.open.starts.partition_point(|s| *s < t) as u64).min(past))
    }

    /// The ordinal of the last item starting at or before `t` (CORE-55); None when every item starts after it.
    pub fn last_at_or_before(&self, t: i64) -> Result<Option<u64>, StoreError> {
        let past = match t.checked_add(1) {
            Some(t1) => self.lower_bound(t1)?,
            None => self.end_ordinal(),
        };
        Ok(self.prev_held(past))
    }

    /// The ordinals of the items starting in `range` (an instant range: those starting at its tick), by two lower
    /// bounds.
    pub(super) fn span_ordinals(&self, range: TickSpan) -> Result<Range<u64>, StoreError> {
        let from = self.lower_bound(range.start().0)?;
        let to = match range.is_instant() {
            true => match range.start().0.checked_add(1) {
                Some(t) => self.lower_bound(t)?,
                None => self.end_ordinal(),
            },
            false => self.lower_bound(range.end().0)?,
        };
        Ok(from..to.max(from))
    }

    /// Items starting in `range` (an instant range: those starting at its tick).
    pub fn count(&self, range: TickSpan) -> Result<u64, StoreError> {
        let r = self.span_ordinals(range)?;
        Ok(self.held_between(r.start, r.end))
    }

    /// The times of the items numbered below `below` that end after tick `t`, in order. A chunk whose latest end is
    /// at or before `t` is passed over by its directory entry, unread.
    pub(super) fn reaching(&self, t: i64, below: u64) -> Result<Vec<ItemTimes>, StoreError> {
        let mut out = Vec::new();
        for (_, e) in self.dir.entries_from(0) {
            if e.first_item >= below {
                break;
            }
            if e.latest_end.max(e.last_tick) <= t {
                continue;
            }
            self.scan(e.first_item..below.min(e.end_item()), false, |b| {
                for (i, (s, end)) in b.starts.iter().zip(b.ends).enumerate() {
                    if *end > t {
                        let flags = b.flags.get(i).copied().unwrap_or(0);
                        out.push(ItemTimes { ordinal: b.first + i as u64, start: *s, end: *end, flags });
                    }
                }
                core::ops::ControlFlow::Continue(())
            })?;
        }
        for o in self.open_first..below.min(self.open_end) {
            if let Some(i) = open_times(&self.open, (o - self.open_first) as usize, o)
                && i.end > t
            {
                out.push(i);
            }
        }
        Ok(out)
    }

    /// Items held with ordinals in `from..to`: what no chunk holds is not counted.
    pub(super) fn held_between(&self, from: u64, to: u64) -> u64 {
        self.held_below(to) - self.held_below(from)
    }

    /// Items held with ordinals below `o`.
    fn held_below(&self, o: u64) -> u64 {
        let ci = self.dir.ending_after(o);
        let before = self.dir.held_before(ci);
        let inside = self.dir.entry(ci).map_or(0, |e| o.saturating_sub(e.first_item).min(e.count));
        before + inside + self.open_end.min(o).saturating_sub(self.open_first)
    }

    /// The times of items `ordinals`, in order; `.rev()` walks them back. Decoded a group of 128 at a time.
    pub fn iter_times(&self, ordinals: Range<u64>) -> TimesIter<'_, 'a> {
        TimesIter {
            reads: self,
            front: ordinals.start,
            back: ordinals.end.max(ordinals.start),
            fbuf: None,
            bbuf: None,
            fchunk: None,
            bchunk: None,
        }
    }

    /// Call `f` with the times of items `ordinals` a decoded group at a time (at most 128 items), in order, or from
    /// the last back with `back`; each batch is in order of ordinal either way. Stops when `f` breaks. The fastest
    /// walk: no item is copied out one by one.
    pub fn scan(
        &self,
        ordinals: Range<u64>,
        back: bool,
        mut f: impl FnMut(&TimesBatch<'_>) -> core::ops::ControlFlow<()>,
    ) -> Result<(), StoreError> {
        let mut it = self.iter_times(ordinals);
        let mut buf: Option<Box<GroupBuf>> = None;
        let mut chunk: Option<(usize, Held<'_>)> = None;
        while it.front < it.back {
            let o = match back {
                false => match self.next_held(it.front) {
                    Some(o) if o < it.back => o,
                    _ => break,
                },
                true => match self.prev_held(it.back) {
                    Some(o) if o >= it.front => o,
                    _ => break,
                },
            };
            if let Some(at) = self.open_index(o) {
                // the open items from `o` in one batch
                let (lo, hi) = match back {
                    false => (at, (it.back.min(self.open_end) - self.open_first) as usize),
                    true => ((it.front.max(self.open_first) - self.open_first) as usize, at + 1),
                };
                let batch = TimesBatch {
                    first: self.open_first + lo as u64,
                    starts: self.open.starts.get(lo..hi).unwrap_or(&[]),
                    ends: self.open.ends.get(lo..hi).unwrap_or(&[]),
                    flags: self.open.flags.get(lo..hi).unwrap_or(&[]),
                };
                match back {
                    false => it.front = batch.first + batch.starts.len() as u64,
                    true => it.back = batch.first,
                }
                if f(&batch).is_break() {
                    break;
                }
                continue;
            }
            it.load(o, &mut buf, &mut chunk)?;
            let b = buf.as_deref().expect("loaded");
            let lo = (it.front.max(b.first) - b.first) as usize;
            let hi = (it.back.min(b.first + b.n as u64) - b.first) as usize;
            let batch = TimesBatch {
                first: b.first + lo as u64,
                starts: b.starts.get(lo..hi).unwrap_or(&[]),
                ends: b.ends.get(lo..hi).unwrap_or(&[]),
                flags: b.flags.get(lo..hi).unwrap_or(&[]),
            };
            match back {
                false => it.front = batch.first + batch.starts.len() as u64,
                true => it.back = batch.first,
            }
            if f(&batch).is_break() {
                break;
            }
        }
        Ok(())
    }

    /// Items `ordinals` with their payloads, in order; `.rev()` walks them back. Decoded a batch at a time, from
    /// [ITEMS_BATCH_FIRST] items doubling up to [ITEMS_BATCH] each way, a chunk taken once per batch whatever the
    /// parse budget: taking a few items pays for a few.
    pub fn iter_items(&self, ordinals: Range<u64>) -> impl DoubleEndedIterator<Item = Result<EventItem, StoreError>> + '_ {
        self.items_iter(ordinals)
    }

    fn items_iter(&self, ordinals: Range<u64>) -> ItemsIter<'_, 'a> {
        ItemsIter {
            reads: self,
            front: ordinals.start,
            back: ordinals.end.max(ordinals.start),
            fq: VecDeque::new(),
            bq: VecDeque::new(),
            fbatch: ITEMS_BATCH_FIRST,
            bbatch: ITEMS_BATCH_FIRST,
            fchunk: None,
            bchunk: None,
        }
    }

    /// Items `from..to` of chunk `ci`, parsed as `c`, which holds them all, decoded into `out` in order.
    fn decode_run(&self, ci: usize, c: &Parsed, from: u64, to: u64, out: &mut VecDeque<EventItem>) {
        let e = self.dir.entry(ci).expect("ci names a chunk");
        let t = c.times();
        let salvaged = c.salvaged();
        // the head's count equals the entry's: the places are within the chunk
        let (at, end) = ((from - e.first_item) as usize, (to - e.first_item) as usize);
        let mut payloads = PayloadRun::new(c.payloads(), at, end, salvaged);
        let (mut starts, mut ends, mut flags) = ([0i64; GROUP], [0i64; GROUP], [0u32; GROUP]);
        let mut i = at;
        while i < end {
            let g = i / GROUP;
            let g_from = g * GROUP;
            t.decode_group_ends(g, &mut ends);
            t.starts().decode_group(g, &mut starts);
            match t.flags() {
                Some(f) => {
                    f.decode_group(g, &mut flags);
                }
                None => flags = [0; GROUP],
            }
            let times_suspect = salvaged && t.is_suspect_group(g);
            let g_to = (g_from + GROUP).min(end);
            let (lo, hi) = (i - g_from, g_to - g_from);
            let group_starts = starts.get(lo..hi).expect("a group holds at most GROUP items");
            let group_ends = ends.get(lo..hi).expect("a group holds at most GROUP items");
            let group_flags = flags.get(lo..hi).expect("a group holds at most GROUP items");
            for (j, ((&start, &item_end), &flag)) in (i..g_to).zip(group_starts.iter().zip(group_ends).zip(group_flags)) {
                let (payload, suspect) = payloads.get(j);
                out.push_back(EventItem {
                    ordinal: e.first_item + j as u64,
                    start,
                    end: item_end,
                    flags: flag,
                    payload: payload.to_vec(),
                    suspect: suspect || times_suspect,
                });
            }
            i = g_to;
        }
    }

    /// The times of the items starting in `range` (an instant range: those starting at its tick), in order.
    pub fn iter_range(&self, range: TickSpan) -> Result<TimesIter<'_, 'a>, StoreError> {
        Ok(self.iter_times(self.span_ordinals(range)?))
    }

    /// The summary of items `ordinals` as one tree node (first and last start, flags OR, latest end); None when no
    /// item is held there. Stretches the directory's [LeafNode]s cover whole are taken from them, the rest from
    /// group headers and the group flag ORs where a whole group is inside, then item by item.
    ///
    /// What it says of a chunk depends only on what reads found out about that chunk so far, never on the range: a
    /// chunk any read found damaged gives its damage (the first such chunk's in the range), however the range
    /// covers it. A chunk under whole nodes that no read checked yet is taken from the nodes unread and counted in
    /// [EventSummary::unread] ([ChunkChecks::Overview]), or checked first ([ChunkChecks::Strict]).
    pub fn node(&self, ordinals: Range<u64>) -> Result<Option<EventSummary>, StoreError> {
        let first_ci = self.dir.ending_after(ordinals.start);
        // the first chunk of the range known damaged; with strict checks, each one not checked yet is checked
        for (ci, e) in self.dir.entries_from(first_ci) {
            if e.first_item >= ordinals.end {
                break;
            }
            match self.dir.verdict(ci) {
                Verdict::Damaged => return Err(StoreError::Damaged(e.at)),
                Verdict::Unverified if self.checks == ChunkChecks::Strict => {
                    self.chunk(ci)?;
                }
                Verdict::Unverified | Verdict::Intact | Verdict::Salvaged => {}
            }
        }
        let mut acc: Option<EventNode> = None;
        let mut merge = |n: EventNode| match acc.as_mut() {
            Some(a) => a.merge(&n),
            None => acc = Some(n),
        };
        // the chunks from the first under a node taken to past the last: any other chunk among them is read
        let mut under: Option<Range<usize>> = None;
        let mut at = ordinals.start;
        // the chunk holding the next node's first item, found by stepping on: nodes come in order
        let mut ci = first_ci;
        let step = |ci: &mut usize, o: u64| {
            while self.dir.entry(*ci).is_some_and(|e| e.end_item() <= o) {
                *ci += 1;
            }
        };
        for n in self.dir.nodes_from(at) {
            // nodes that the directory kept end below u64::MAX
            let end = n.first_item + n.items;
            if end > ordinals.end {
                break;
            }
            // the directory keeps a node only where its chunks hold all of its items; a salvaged chunk is read
            step(&mut ci, n.first_item);
            let mut last = ci;
            step(&mut last, end - 1);
            if (ci..=last).any(|c| self.dir.verdict(c) == Verdict::Salvaged) {
                continue;
            }
            self.node_items(at..n.first_item, &mut merge)?;
            merge(n.summary.into());
            under = Some(under.map_or(ci, |u| u.start)..last + 1);
            at = end;
        }
        self.node_items(at..ordinals.end, &mut merge)?;
        // counted after the reads: a chunk under a node whose other items this call read is checked
        let unread = under.into_iter().flatten().filter(|c| self.dir.verdict(*c) == Verdict::Unverified).count();
        let unread = u32::try_from(unread).unwrap_or(u32::MAX);
        Ok(acc.map(|n| EventSummary { unread, ..EventSummary::from(n) }))
    }

    /// Check the blocks of the chunks holding items `ordinals` that no read checked yet, without decoding items, and
    /// record what was found, for every reads over the directory: the pass a user asks for, or [ChunkChecks::Strict]
    /// does ahead of its first look. An error of the source (a file that won't open) stops it.
    pub fn verify(&self, ordinals: Range<u64>) -> Result<Verified, StoreError> {
        let mut out = Verified::default();
        for (ci, e) in self.dir.entries_from(self.dir.ending_after(ordinals.start)) {
            if e.first_item >= ordinals.end {
                break;
            }
            if self.dir.verdict(ci) == Verdict::Unverified {
                out.checked += 1;
                match self.chunk(ci) {
                    Ok(_) | Err(StoreError::Damaged(_)) => {}
                    Err(other) => return Err(other),
                }
            }
            if self.dir.verdict(ci) == Verdict::Damaged {
                out.damaged.push(e.at);
            }
        }
        Ok(out)
    }

    /// The edge of the directory's [LeafNode] holding `ordinal` nearer to it, its first item on a tie; `ordinal`
    /// itself where no node holds it. Ranges between such edges are read by [Self::node] without touching a chunk:
    /// what a zoomed-out view takes for its slices' edges.
    pub fn leaf_edge(&self, ordinal: u64) -> u64 {
        let Some(n) = self.dir.node_holding(ordinal) else {
            return ordinal;
        };
        // nodes that the directory kept end below u64::MAX
        let end = n.first_item + n.items;
        if ordinal - n.first_item <= end - ordinal {
            n.first_item
        } else {
            end
        }
    }

    /// Merge items `ordinals`, held or open, into a node with `merge`, in order: whole groups from their headers.
    fn node_items(&self, ordinals: Range<u64>, merge: &mut impl FnMut(EventNode)) -> Result<(), StoreError> {
        if ordinals.is_empty() {
            return Ok(());
        }
        let ci = self.dir.ending_after(ordinals.start);
        let mut buf = [0i64; GROUP];
        for (ci, e) in self.dir.entries_from(ci) {
            if e.first_item >= ordinals.end {
                break;
            }
            let from = (ordinals.start.max(e.first_item) - e.first_item) as usize;
            let to = (ordinals.end.min(e.end_item()) - e.first_item) as usize;
            // the head's count equals the entry's: `to` is within the chunk
            let c = self.chunk(ci)?;
            let t = c.times();
            let mut i = from;
            while i < to {
                let g = i / GROUP;
                let g_from = g * GROUP;
                let g_to = (g_from + GROUP).min(t.len());
                if i == g_from && g_to <= to {
                    let first = t.start(g_from);
                    let last = t.start(g_to - 1);
                    // instants end where they start: no ends to decode
                    let latest_end = match t.ends() {
                        Ends::Absent => last,
                        _ => {
                            let n = t.decode_group_ends(g, &mut buf);
                            buf.iter().take(n).copied().max().unwrap_or(i64::MIN)
                        }
                    };
                    merge(EventNode {
                        first_tick: first,
                        last_tick: last,
                        flags: t.group_flags(g),
                        latest_end: latest_end.max(last),
                    });
                    i = g_to;
                } else {
                    let end = g_to.min(to);
                    for j in i..end {
                        merge(EventNode::item(t.start(j), t.end(j), t.flag(j)));
                    }
                    i = end;
                }
            }
        }
        for o in ordinals.start.max(self.open_first)..ordinals.end.min(self.open_end) {
            let at = (o - self.open_first) as usize;
            if let Some(t) = open_times(&self.open, at, o) {
                merge(EventNode::item(t.start, t.end, t.flags));
            }
        }
        Ok(())
    }
}

fn item(t: ItemTimes, payload: &[u8], suspect: bool) -> EventItem {
    EventItem {
        ordinal: t.ordinal,
        start: t.start,
        end: t.end,
        flags: t.flags,
        payload: payload.to_vec(),
        suspect,
    }
}

fn open_times(open: &OpenChunk, at: usize, ordinal: u64) -> Option<ItemTimes> {
    Some(ItemTimes {
        ordinal,
        start: *open.starts.get(at)?,
        end: *open.ends.get(at)?,
        flags: *open.flags.get(at)?,
    })
}

/// The times of consecutive items, numbered from `first`: one decoded group, or open items.
#[derive(Debug, Clone, Copy)]
pub struct TimesBatch<'b> {
    pub first: u64,
    pub starts: &'b [i64],
    /// The start for an instant.
    pub ends: &'b [i64],
    pub flags: &'b [u32],
}

/// A decoded group: its first ordinal and its items' times.
struct GroupBuf {
    first: u64,
    n: usize,
    starts: [i64; GROUP],
    ends: [i64; GROUP],
    flags: [u32; GROUP],
}

impl GroupBuf {
    fn holds(&self, ordinal: u64) -> bool {
        ordinal >= self.first && ordinal < self.first + self.n as u64
    }

    fn at(&self, ordinal: u64) -> ItemTimes {
        let i = (ordinal - self.first) as usize;
        ItemTimes {
            ordinal,
            start: *self.starts.get(i).expect("held"),
            end: *self.ends.get(i).expect("held"),
            flags: *self.flags.get(i).expect("held"),
        }
    }
}

/// Items [EventReads::iter_items] decodes at a time, at most.
pub const ITEMS_BATCH: u64 = 1024;

/// Items [EventReads::iter_items] decodes first, each way.
pub const ITEMS_BATCH_FIRST: u64 = 16;

/// Items of a range either way, see [EventReads::iter_items].
struct ItemsIter<'r, 'a> {
    reads: &'r EventReads<'a>,
    /// The next ordinal not decoded from the front, and past the next from the back
    front: u64,
    back: u64,
    /// Items decoded from the front, before `front`, and from the back, from `back` on
    fq: VecDeque<EventItem>,
    bq: VecDeque<EventItem>,
    /// Items the next batch from the front, and from the back, decodes
    fbatch: u64,
    bbatch: u64,
    /// The chunk the last batch from the front, and from the back, took, held for the next: past the parse budget
    /// a chunk is parsed once per walk, not once per batch
    fchunk: Option<(usize, Held<'r>)>,
    bchunk: Option<(usize, Held<'r>)>,
}

impl ItemsIter<'_, '_> {
    /// A chunk that doesn't read ends the walk both ways.
    fn fail(&mut self, e: StoreError) -> Option<Result<EventItem, StoreError>> {
        self.front = self.back;
        self.fq.clear();
        self.bq.clear();
        Some(Err(e))
    }
}

impl Iterator for ItemsIter<'_, '_> {
    type Item = Result<EventItem, StoreError>;

    fn next(&mut self) -> Option<Self::Item> {
        if let Some(i) = self.fq.pop_front() {
            return Some(Ok(i));
        }
        let r = self.reads;
        let Some(o) = r.next_held(self.front).filter(|o| *o < self.back) else {
            self.front = self.back;
            return self.bq.pop_front().map(Ok);
        };
        if let Some(at) = r.open_index(o) {
            self.front = o + 1;
            return Some(Ok(r.open_item(at, o)));
        }
        let ci = r.chunk_of(o).expect("a held ordinal outside the open items is in a chunk");
        let end = r.dir.entry(ci).expect("chunk_of names a chunk").end_item();
        let to = end.min(self.back).min(o.saturating_add(self.fbatch));
        self.fbatch = (self.fbatch * 2).min(ITEMS_BATCH);
        if self.fchunk.as_ref().is_none_or(|(held, _)| *held != ci) {
            match r.chunk(ci) {
                Ok(c) => self.fchunk = Some((ci, c)),
                Err(e) => return self.fail(e),
            }
        }
        let (_, c) = self.fchunk.as_ref().expect("held above");
        r.decode_run(ci, c, o, to, &mut self.fq);
        self.front = to;
        self.fq.pop_front().map(Ok)
    }
}

impl DoubleEndedIterator for ItemsIter<'_, '_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if let Some(i) = self.bq.pop_back() {
            return Some(Ok(i));
        }
        let r = self.reads;
        let Some(o) = r.prev_held(self.back).filter(|o| *o >= self.front) else {
            self.back = self.front;
            return self.fq.pop_back().map(Ok);
        };
        if let Some(at) = r.open_index(o) {
            self.back = o;
            return Some(Ok(r.open_item(at, o)));
        }
        let ci = r.chunk_of(o).expect("a held ordinal outside the open items is in a chunk");
        let first = r.dir.entry(ci).expect("chunk_of names a chunk").first_item;
        let from = first.max(self.front).max((o + 1).saturating_sub(self.bbatch));
        self.bbatch = (self.bbatch * 2).min(ITEMS_BATCH);
        if self.bchunk.as_ref().is_none_or(|(held, _)| *held != ci) {
            match r.chunk(ci) {
                Ok(c) => self.bchunk = Some((ci, c)),
                Err(e) => return self.fail(e),
            }
        }
        let (_, c) = self.bchunk.as_ref().expect("held above");
        r.decode_run(ci, c, from, o + 1, &mut self.bq);
        self.back = from;
        self.bq.pop_back().map(Ok)
    }
}

/// The times of a range of items either way, see [EventReads::iter_times].
pub struct TimesIter<'r, 'a> {
    reads: &'r EventReads<'a>,
    /// The next ordinal from the front, and past the next from the back
    front: u64,
    back: u64,
    fbuf: Option<Box<GroupBuf>>,
    bbuf: Option<Box<GroupBuf>>,
    /// The chunk the front and the back last decoded from, and its place: taken once, whatever the parse budget
    fchunk: Option<(usize, Held<'r>)>,
    bchunk: Option<(usize, Held<'r>)>,
}

impl<'r> TimesIter<'r, '_> {
    /// Decode the group holding `ordinal`, which a chunk holds, into `buf`, taking its chunk into `chunk` unless it
    /// holds it already.
    fn load(&self, ordinal: u64, buf: &mut Option<Box<GroupBuf>>, chunk: &mut Option<(usize, Held<'r>)>) -> Result<(), StoreError> {
        let r = self.reads;
        let ci = r.chunk_of(ordinal).expect("a chunk holds the ordinal");
        let e = r.dir.entry(ci).expect("chunk_of names a chunk");
        if chunk.as_ref().is_none_or(|(held, _)| *held != ci) {
            *chunk = Some((ci, r.chunk(ci)?));
        }
        let (_, c) = chunk.as_ref().expect("taken above");
        let t = c.times();
        let g = (ordinal - e.first_item) as usize / GROUP;
        let b = buf.get_or_insert_with(|| {
            Box::new(GroupBuf {
                first: 0,
                n: 0,
                starts: [0; GROUP],
                ends: [0; GROUP],
                flags: [0; GROUP],
            })
        });
        b.n = t.decode_group_ends(g, &mut b.ends);
        t.starts().decode_group(g, &mut b.starts);
        match t.flags() {
            Some(f) => {
                f.decode_group(g, &mut b.flags);
            }
            None => b.flags = [0; GROUP],
        }
        b.first = e.first_item + (g * GROUP) as u64;
        Ok(())
    }

    /// The times of `o`, which the reads hold, through the front or back group buffer.
    fn take(&mut self, o: u64, front: bool) -> Result<ItemTimes, StoreError> {
        let r = self.reads;
        if let Some(at) = r.open_index(o) {
            return Ok(open_times(&r.open, at, o).expect("at is an open item"));
        }
        let (mut buf, mut chunk) = match front {
            true => (self.fbuf.take(), self.fchunk.take()),
            false => (self.bbuf.take(), self.bchunk.take()),
        };
        let out = match buf.as_ref().is_some_and(|b| b.holds(o)) {
            true => Ok(()),
            false => self.load(o, &mut buf, &mut chunk),
        }
        .map(|()| buf.as_ref().expect("loaded").at(o));
        if front {
            (self.fbuf, self.fchunk) = (buf, chunk);
        } else {
            (self.bbuf, self.bchunk) = (buf, chunk);
        }
        out
    }
}

impl Iterator for TimesIter<'_, '_> {
    type Item = Result<ItemTimes, StoreError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        if let Some(b) = self.fbuf.as_deref()
            && b.holds(self.front)
        {
            let t = b.at(self.front);
            self.front += 1;
            return Some(Ok(t));
        }
        let Some(o) = self.reads.next_held(self.front).filter(|o| *o < self.back) else {
            self.front = self.back;
            return None;
        };
        self.front = o + 1;
        let out = self.take(o, true);
        if out.is_err() {
            // a chunk that doesn't read ends the walk
            self.front = self.back;
        }
        Some(out)
    }
}

impl DoubleEndedIterator for TimesIter<'_, '_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        if self.front >= self.back {
            return None;
        }
        if let Some(b) = self.bbuf.as_deref()
            && self.back > b.first
            && b.holds(self.back - 1)
        {
            self.back -= 1;
            return Some(Ok(b.at(self.back)));
        }
        let Some(o) = self.reads.prev_held(self.back).filter(|o| *o >= self.front) else {
            self.back = self.front;
            return None;
        };
        self.back = o;
        let out = self.take(o, false);
        if out.is_err() {
            self.back = self.front;
        }
        Some(out)
    }
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod tests {
    use eventfull_core::{EventsDef, ProducerOwned, RunRecordOwned};
    use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
    use exact_units::Magnitude;
    use shrink_wrap::prelude::UNib32;
    use ww_tape::{DimensionOwned, TrackDefOwned};
    use ww_version::{FullVersionOwned, VersionOwned};

    use super::*;
    use crate::{ChainReader, PieceFiles, ReadMode, RunOptions, RunWriter};

    fn def() -> TrackDefOwned {
        TrackDefOwned {
            number: UNib32(1),
            key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("rx")]),
            clock: UNib32(1),
            dimensions: vec![DimensionOwned { name: "input".into(), value: "a".into() }],
            api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(1)],
            keys: vec![],
            item: None,
            label: "rx".into(),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: ww_tape::TrackKindOwned::Events(EventsDef { ends: eventfull_core::Ends::Instants, flags: true }),
        }
    }

    /// The flags of item `i` of [run_with]'s track.
    fn flag_of(i: i64) -> u32 {
        if i % 97 == 0 { 1 << (i % 5) } else { 0 }
    }

    /// The summary of items `range` of [run_with]'s track, item by item.
    fn naive_node(range: Range<u64>) -> EventSummary {
        let item = |i: u64| EventNode::item(i as i64 * 10, i as i64 * 10, flag_of(i as i64));
        let mut n = item(range.start);
        for i in range.start + 1..range.end {
            n.merge(&item(i));
        }
        n.into()
    }

    /// A finished run of one track: 2 chunks of 100 items, starts 0, 10, ...
    fn run(root: &std::path::Path) -> ChainReader<PieceFiles> {
        run_with(root, 100, 200)
    }

    /// A finished run of one track: `items` items in chunks of `chunk_items`, starts 0, 10, ...
    fn run_with(root: &std::path::Path, chunk_items: u32, items: i64) -> ChainReader<PieceFiles> {
        let rec = RunRecordOwned {
            producer: ProducerOwned {
                id: "t".into(),
                version: FullVersionOwned::new("x".into(), VersionOwned::new(0, 1, 0)),
                git_sha: "0".into(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
        };
        let mut o = RunOptions::deterministic();
        o.chunk_items = chunk_items;
        o.window = 0;
        let mut w = RunWriter::create(root, &rec, o).expect("create");
        let c =
            Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
        w.add_clock(&c).expect("clock");
        let mut ev = w.add_events_track(&def()).expect("track");
        for i in 0..items {
            ev.push(Tick(i * 10), Tick(i * 10), flag_of(i), &[i as u8]).expect("push");
        }
        drop(ev);
        let done = w.finish().expect("finish");
        ChainReader::open_dir(&done.dir.events(), ReadMode::Prefix).expect("open")
    }

    /// The reads of `r`'s track with its directory changed by `change`, without leaf nodes.
    fn changed<'r>(r: &'r ChainReader<PieceFiles>, change: impl FnOnce(&mut Vec<Entry>)) -> Result<EventReads<'r>, StoreError> {
        let EventReads { track, dir, fetch, open, open_first, open_suspect, salvage, .. } =
            r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
        let mut entries = dir.entries();
        change(&mut entries);
        let fetch: Fetch<'_> = Box::new(move |i| fetch(dir.given(i)));
        // no nodes: every query reads the chunks, whose damage these tests look at
        let dir = Arc::new(Directory::new(track, entries, Vec::new())?);
        EventReads::new(track, dir, fetch, OpenItems { chunk: open, first: open_first, suspect: open_suspect }, salvage)
    }

    /// Every query that reaches chunk 0 gives its damage; none hangs, ends early or says None.
    fn assert_chunk_0_damaged(reads: &EventReads<'_>) {
        let at = reads.dir.first().expect("chunk 0").at;
        let damaged = |e: StoreError| matches!(e, StoreError::Damaged(d) if d == at);
        assert!(damaged(reads.get(20).expect_err("get")));
        assert!(damaged(reads.times(20).expect_err("times")));
        assert!(damaged(reads.start(20).expect_err("start")));
        assert!(damaged(reads.node(10..40).expect_err("node")));
        assert!(damaged(reads.node(0..reads.end_ordinal()).expect_err("node of all")));
        let walk: Vec<_> = reads.iter_times(0..reads.end_ordinal()).collect();
        assert!(matches!(walk.as_slice(), [Err(StoreError::Damaged(d))] if *d == at), "{walk:?}");
    }

    #[test]
    fn an_entry_counting_more_items_than_its_chunk_is_damage() {
        let root = tempfile::tempdir().expect("scratch");
        let r = run(root.path());
        let reads = changed(&r, |dir| {
            dir[0].count = 150;
            dir[1].first_item = 150;
        })
        .expect("reads");
        assert_chunk_0_damaged(&reads);
        // the next chunk's entry, renumbered, no longer matches its head either
        let at = reads.dir.entry(1).expect("chunk 1").at;
        assert!(matches!(reads.times(150), Err(StoreError::Damaged(d)) if d == at));
    }

    #[test]
    fn an_entry_counting_fewer_items_than_its_chunk_is_damage() {
        let root = tempfile::tempdir().expect("scratch");
        let r = run(root.path());
        let reads = changed(&r, |dir| {
            dir[0].count = 50;
            dir[0].last_tick = 490;
            dir[1].first_item = 50;
        })
        .expect("reads");
        assert_chunk_0_damaged(&reads);
        assert!(matches!(reads.lower_bound(300), Err(StoreError::Damaged(_))));
    }

    #[test]
    fn an_entry_with_other_ticks_or_another_first_item_is_damage() {
        let root = tempfile::tempdir().expect("scratch");
        let r = run(root.path());
        assert_chunk_0_damaged(&changed(&r, |dir| dir[0].last_tick = 980).expect("reads"));
        assert_chunk_0_damaged(&changed(&r, |dir| dir[0].first_tick = -10).expect("reads"));
        assert_chunk_0_damaged(&changed(&r, |dir| dir[0].latest_end = 2000).expect("reads"));
    }

    #[test]
    fn an_entry_past_u64_or_with_ticks_backwards_is_refused() {
        let root = tempfile::tempdir().expect("scratch");
        let r = run(root.path());
        let at = r.chunks(crate::describe::track_def_id(&def()))[1];
        let e = changed(&r, |dir| dir[1].first_item = u64::MAX - 5).expect_err("past u64");
        assert!(matches!(e, StoreError::Damaged(d) if d.offset == at.offset), "{e:?}");
        let e = changed(&r, |dir| dir[1].last_tick = dir[1].first_tick - 1).expect_err("backwards");
        assert!(matches!(e, StoreError::Damaged(d) if d.offset == at.offset), "{e:?}");
    }

    /// A copy parsed by a thread that lost the race to keep it leaves the budget as it was.
    #[test]
    fn a_lost_parse_race_counts_one_copy() {
        let root = tempfile::tempdir().expect("scratch");
        let r = run(root.path());
        let reads = r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
        drop(reads.chunk(0).expect("chunk 0"));
        let kept = reads.parsed_bytes.load(Ordering::Relaxed);
        assert!(kept > 0, "chunk 0 kept");
        // the loser's copy: parsed apart, then offered for the slot the winner filled
        let reads2 = r.event_reads(crate::describe::track_def_id(&def())).expect("reads").with_budget(0);
        let Held::Own(copy) = reads2.chunk(0).expect("chunk 0") else {
            panic!("past a budget of 0")
        };
        let slot = reads.parsed.slot(0);
        assert!(matches!(reads.hold(slot, copy, kept), Held::Kept(_)));
        assert_eq!(reads.parsed_bytes.load(Ordering::Relaxed), kept);
    }

    /// A copy of a chunk in the directory (damage left two) is passed over; the chunks after it fetch their own bytes.
    #[test]
    fn a_copy_of_a_chunk_is_passed_over_and_the_next_chunk_reads() {
        let root = tempfile::tempdir().expect("scratch");
        let r = run(root.path());
        let EventReads { track, dir, fetch, .. } = r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
        let nodes = dir.nodes();
        let mut dir = dir.entries();
        let copy = *dir.first().expect("chunk 0");
        dir.insert(1, copy);
        let dir = Arc::new(Directory::new(track, dir, nodes).expect("a directory"));
        let fetch: Fetch<'_> = Box::new(move |i| fetch(i.saturating_sub(1)));
        let open = OpenItems {
            chunk: Arc::new(OpenChunk::default()),
            first: 0,
            suspect: Vec::new(),
        };
        let reads = EventReads::new(track, dir, fetch, open, false).expect("reads");
        assert_eq!(reads.len(), 200);
        assert_eq!(reads.start(150).expect("start"), Some(1500));
        let starts: Vec<i64> = reads.iter_times(0..200).map(|t| t.expect("times").start).collect();
        assert_eq!(starts, (0..200).map(|i| i * 10).collect::<Vec<i64>>());
    }

    /// An empty open part numbered anywhere, as the live log can give, beside a lost chunk: the reads hold the
    /// chunks' items alone.
    #[test]
    fn an_empty_open_part_starts_where_the_chunks_end() {
        let root = tempfile::tempdir().expect("scratch");
        let r = run(root.path());
        for first in [0, 50, 300] {
            let EventReads { track, dir, fetch, .. } = r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
            // chunk 0 lost: ordinals 0 to 99 are a gap
            let nodes = dir.nodes();
            let mut dir = dir.entries();
            dir.remove(0);
            let dir = Arc::new(Directory::new(track, dir, nodes).expect("a directory"));
            let fetch: Fetch<'_> = Box::new(move |i| fetch(i + 1));
            let open = OpenItems {
                chunk: Arc::new(OpenChunk::default()),
                first,
                suspect: Vec::new(),
            };
            let reads = EventReads::new(track, dir, fetch, open, false).expect("reads");
            assert_eq!(reads.end_ordinal(), 200, "open part at {first}");
            assert_eq!(reads.first_ordinal(), Some(100), "open part at {first}");
            assert_eq!(reads.last_at_or_before(5).expect("at or before"), None, "open part at {first}");
            assert_eq!(reads.last_at_or_before(i64::MAX).expect("at or before"), Some(199), "open part at {first}");
            assert_eq!(reads.iter_times(0..1000).count(), 100, "open part at {first}");
            assert_eq!(reads.iter_times(0..1000).rev().count(), 100, "open part at {first}");
            let mut n = 0;
            reads
                .scan(0..1000, false, |b| {
                    n += b.starts.len();
                    core::ops::ControlFlow::Continue(())
                })
                .expect("scan");
            assert_eq!(n, 100, "open part at {first}");
            assert!(reads.dir.node_count() == 0, "the tree's node over 0..200 holds a lost chunk's items");
            assert_eq!(reads.node(0..200).expect("node"), Some(naive_node(100..200)), "open part at {first}");
        }
    }

    /// Taking a few items decodes a few: batches start at ITEMS_BATCH_FIRST and double up to ITEMS_BATCH (CORE-79).
    #[test]
    fn a_short_walk_decodes_a_short_batch() {
        let root = tempfile::tempdir().expect("scratch");
        let r = run_with(root.path(), 4096, 4096);
        let reads = r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
        let mut it = reads.items_iter(0..4096);
        let first: Vec<u64> = it.by_ref().take(5).map(|i| i.expect("an item").ordinal).collect();
        assert_eq!(first, vec![0, 1, 2, 3, 4]);
        assert_eq!(it.front, ITEMS_BATCH_FIRST, "one batch of {ITEMS_BATCH_FIRST} decoded");
        let back = it.next_back().expect("an item").expect("an item");
        assert_eq!((back.ordinal, it.back), (4095, 4096 - ITEMS_BATCH_FIRST));
        let rest = it.by_ref().count() as u64;
        assert_eq!(rest, 4096 - 5 - 1);
    }

    /// Past a parse budget of 0, a walk takes each chunk once, not once per item or per group (CORE-79).
    #[test]
    fn a_walk_past_the_budget_parses_each_chunk_once() {
        let root = tempfile::tempdir().expect("scratch");
        let r = run_with(root.path(), 1000, 3000);
        let id = crate::describe::track_def_id(&def());
        let reads = || r.event_reads(id).expect("reads").with_budget(0);
        let want: Vec<(i64, u8)> = (0..3000).map(|i| (i * 10, i as u8)).collect();
        let walk = reads();
        let got: Vec<(i64, u8)> = walk.iter_items(0..3000).map(|i| i.expect("an item")).map(|i| (i.start, i.payload[0])).collect();
        assert_eq!(got, want);
        assert_eq!(walk.parses(), 3, "items forward");
        let walk = reads();
        let mut got: Vec<(i64, u8)> = walk
            .iter_items(0..3000)
            .rev()
            .map(|i| i.expect("an item"))
            .map(|i| (i.start, i.payload[0]))
            .collect();
        got.reverse();
        assert_eq!(got, want);
        assert_eq!(walk.parses(), 3, "items back");
        let walk = reads();
        assert_eq!(walk.iter_times(0..3000).count(), 3000);
        assert_eq!(walk.parses(), 3, "times forward");
        let walk = reads();
        assert_eq!(walk.iter_times(0..3000).rev().count(), 3000);
        assert_eq!(walk.parses(), 3, "times back");
        let walk = reads();
        let mut n = 0;
        walk.scan(0..3000, false, |b| {
            n += b.starts.len();
            core::ops::ControlFlow::Continue(())
        })
        .expect("scan");
        assert_eq!((n, walk.parses()), (3000, 3), "scan");
        // both ends at once meet in the middle, each item once
        let walk = reads();
        let mut it = walk.iter_items(500..2600);
        let (mut front, mut back) = (Vec::new(), Vec::new());
        loop {
            match (it.next(), it.next_back()) {
                (None, None) => break,
                (f, b) => {
                    front.extend(f.map(|i| i.expect("an item").ordinal));
                    back.extend(b.map(|i| i.expect("an item").ordinal));
                }
            }
        }
        back.reverse();
        front.extend(back);
        assert_eq!(front, (500..2600).collect::<Vec<u64>>());
    }

    /// Reads over the same chunks share one directory: a snapshot's reads until a chunk is sealed, a reader's reads
    /// always; slots for parsed chunks are allocated for the pages queries reach (CORE-79).
    #[test]
    fn reads_over_the_same_chunks_share_one_directory() {
        let root = tempfile::tempdir().expect("scratch");
        let r = run(root.path());
        let id = crate::describe::track_def_id(&def());
        let (a, b) = (r.event_reads(id).expect("reads"), r.event_reads(id).expect("reads"));
        assert!(Arc::ptr_eq(a.directory(), b.directory()), "a reader's reads");
        assert!(a.parsed.pages.iter().all(|p| p.get().is_none()), "no slot before a query");

        let live_root = tempfile::tempdir().expect("scratch");
        let mut o = RunOptions::deterministic();
        o.chunk_items = 100;
        o.window = 0;
        let rec = r.described().run.clone().expect("a run record");
        let mut w = RunWriter::create(live_root.path(), &rec, o).expect("create");
        let c =
            Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
        w.add_clock(&c).expect("clock");
        let mut ev = w.add_events_track(&def()).expect("track");
        let live = w.live();
        let cache = crate::ChunkCache::new(1 << 20, crate::OpenFiles::new(core::num::NonZeroUsize::MIN));
        for i in 0..250i64 {
            ev.push(Tick(i * 10), Tick(i * 10), 0, &[]).expect("push");
        }
        let snap = |live: &crate::LiveRun| live.snapshot().tracks.get(&id).expect("the track").clone();
        let (s1, s2) = (snap(&live), snap(&live));
        let (a, b) = (s1.reads(Arc::clone(&cache)).expect("reads"), s2.reads(Arc::clone(&cache)).expect("reads"));
        assert!(Arc::ptr_eq(a.directory(), b.directory()), "snapshots with the same sealed chunks");
        assert_eq!(a.start(150).expect("start"), Some(1500));
        for i in 250..300i64 {
            ev.push(Tick(i * 10), Tick(i * 10), 0, &[]).expect("push");
        }
        let c = snap(&live).reads(Arc::clone(&cache)).expect("reads");
        assert!(!Arc::ptr_eq(a.directory(), c.directory()), "a chunk sealed since");
        assert_eq!(c.directory().len(), 3);
        drop(ev);
        w.finish().expect("finish");
    }

    /// A node takes the stretches the directory's level-0 nodes cover whole from them, reading a chunk only for items
    /// outside such nodes: from a chain (the item tree's nodes, which straddle chunks of 3000 items), unread chunks
    /// counted, or checked first with strict checks; and from a snapshot (the writer's nodes, split at each chunk's
    /// edges, its chunks checked as written) (CORE-79).
    #[test]
    fn a_node_reads_chunks_only_outside_whole_leaf_nodes() {
        let root = tempfile::tempdir().expect("scratch");
        let r = run_with(root.path(), 3000, 4 * 2048);
        let id = crate::describe::track_def_id(&def());
        let reads = r.event_reads(id).expect("reads");
        assert_eq!(reads.dir.node_count(), 4, "a level-0 node per 2048 items");
        let n = reads.node(2048..6144).expect("node").expect("items");
        assert_eq!(n, EventSummary { unread: 3, ..naive_node(2048..6144) }, "3 chunks not read, none checked");
        assert_eq!(reads.parses(), 0, "whole nodes only, across a chunk's edge");
        let strict = r.event_reads(id).expect("reads").with_checks(ChunkChecks::Strict);
        assert_eq!(strict.node(2048..6144).expect("node"), Some(naive_node(2048..6144)), "checked first");
        assert_eq!(strict.parses(), 3, "the first strict look checks the chunks it covers, once per reader");
        assert_eq!(reads.node(2048..6144).expect("node"), Some(naive_node(2048..6144)), "checked for every reads");
        assert_eq!(reads.node(100..8000).expect("node"), Some(naive_node(100..8000)));
        assert_eq!(reads.parses(), 2, "the chunks holding 100..2048 and 6144..8000, not the one between");
        assert_eq!([0, 1000, 1025, 3000, 8191, 9000].map(|o| reads.leaf_edge(o)), [0, 0, 2048, 2048, 8192, 9000]);
        for range in [0..1, 2047..2049, 0..8192, 3000..6000, 1..8191, 4095..4097] {
            assert_eq!(r.event_reads(id).expect("reads").node(range.clone()).expect("node"), Some(naive_node(range)));
        }

        let live_root = tempfile::tempdir().expect("scratch");
        let mut o = RunOptions::deterministic();
        o.chunk_items = 3000;
        o.window = 0;
        let rec = r.described().run.clone().expect("a run record");
        let mut w = RunWriter::create(live_root.path(), &rec, o).expect("create");
        let c =
            Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
        w.add_clock(&c).expect("clock");
        let mut ev = w.add_events_track(&def()).expect("track");
        for i in 0..9010 {
            ev.push(Tick(i * 10), Tick(i * 10), flag_of(i), &[]).expect("push");
        }
        let cache = crate::ChunkCache::new(1 << 20, crate::OpenFiles::new(core::num::NonZeroUsize::MIN));
        let snap = w.live().snapshot();
        let reads = snap.tracks.get(&id).expect("the track").reads(Arc::clone(&cache)).expect("reads");
        assert_eq!(reads.dir.len(), 3, "chunks of 3000 sealed, 10 items open");
        assert_eq!(reads.node(2048..6144).expect("node"), Some(naive_node(2048..6144)));
        assert_eq!(cache.checks(), 0, "nodes split at the chunks' edges cover it whole");
        assert_eq!(reads.node(100..9005).expect("node"), Some(naive_node(100..9005)), "into the open items");
        assert_eq!(cache.checks(), 1, "the first chunk alone: the open items are in memory");
        for range in [0..1, 2999..3001, 0..9010, 1..9009, 6143..6145] {
            assert_eq!(reads.node(range.clone()).expect("node"), Some(naive_node(range)));
        }
        drop((reads, snap));
        drop(ev);
        w.finish().expect("finish");
    }

    /// The owner's rule on damage: what a query says of a chunk depends only on what reads found out about that chunk,
    /// never on how the range lines up, its width, or the queries before it.
    mod damage_rule {
        use std::sync::LazyLock;

        use proptest::prelude::*;

        use super::*;
        use crate::{PieceBytes, Segment};

        /// Items of the fixture: chunks of 700, level-0 nodes of 2048 straddling them.
        const ITEMS: u64 = 6144;
        const CHUNK: u32 = 700;
        const CHUNKS: usize = 9;

        /// The fixture run's single piece, written once.
        static PIECE: LazyLock<Vec<u8>> = LazyLock::new(|| {
            let root = tempfile::tempdir().expect("scratch");
            let r = run_with(root.path(), CHUNK, ITEMS as i64);
            assert_eq!(r.chunks(crate::describe::track_def_id(&def())).len(), CHUNKS);
            let dir = std::fs::read_dir(root.path())
                .expect("the root")
                .filter_map(Result::ok)
                .next()
                .expect("a run folder");
            let pieces =
                crate::layout::piece_files(&crate::layout::RunDir::at(&dir.path()).expect("a run folder").events()).expect("pieces");
            let [piece] = pieces.as_slice() else {
                panic!("one piece: {pieces:?}")
            };
            std::fs::read(piece).expect("the piece")
        });

        #[derive(Debug, Clone, Copy)]
        enum Hurt {
            /// A byte of the block flipped: its check fails.
            Crc,
            /// Its index entry says another latest end than its head.
            Head,
        }

        /// Reads of the fixture with `hurt` chunks, in `mode`, with `checks`; the reader is the caller's to keep.
        fn reader(hurt: &[(usize, Hurt)], mode: ReadMode) -> ChainReader<PieceBytes> {
            let id = crate::describe::track_def_id(&def());
            let mut bytes = PIECE.clone();
            let clean = ChainReader::from_bytes(vec![bytes.clone()], mode).expect("open");
            for (ci, h) in hurt {
                if let Hurt::Crc = h {
                    let c = clean.chunks(id)[*ci];
                    bytes[(c.offset + u64::from(c.len) - 40) as usize] ^= 0x10;
                }
            }
            ChainReader::from_bytes(vec![bytes], mode).expect("open")
        }

        fn reads_of<'r>(r: &'r ChainReader<PieceBytes>, hurt: &[(usize, Hurt)], checks: ChunkChecks) -> EventReads<'r> {
            let EventReads { track, dir, fetch, open, open_first, open_suspect, salvage, .. } =
                r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
            let mut entries = dir.entries();
            for (ci, h) in hurt {
                if let Hurt::Head = h {
                    entries[*ci].latest_end += 1;
                }
            }
            let dir = Arc::new(Directory::new(track, entries, dir.nodes()).expect("a directory"));
            let open = OpenItems { chunk: open, first: open_first, suspect: open_suspect };
            EventReads::new(track, dir, fetch, open, salvage).expect("reads").with_checks(checks)
        }

        /// Whether chunk `ci` doesn't read in `mode`: a salvage takes a block that fails its check.
        fn bad(hurt: &[(usize, Hurt)], ci: usize, mode: ReadMode) -> bool {
            hurt.iter().any(|(c, h)| *c == ci && (matches!(h, Hurt::Head) || mode == ReadMode::Prefix))
        }

        /// The chunks holding items `range`.
        fn chunks_of(reads: &EventReads<'_>, range: &Range<u64>) -> Range<usize> {
            if range.is_empty() {
                return 0..0;
            }
            reads.dir.ending_after(range.start)..(reads.dir.ending_after(range.end - 1) + 1).min(reads.dir.len())
        }

        /// What `node(range)` must answer now that it answered: the first chunk of the range known damaged gives its
        /// damage, else the items' summary, with the chunks of the range no read checked counted unread.
        fn expect_known(reads: &EventReads<'_>, range: &Range<u64>) -> Result<Option<EventSummary>, Damage> {
            let cs = chunks_of(reads, range);
            if let Some(ci) = cs.clone().find(|ci| reads.dir.verdict(*ci) == Verdict::Damaged) {
                return Err(reads.dir.entry(ci).expect("a chunk").at);
            }
            let unread = cs.filter(|ci| reads.dir.verdict(*ci) == Verdict::Unverified).count() as u32;
            Ok((!range.is_empty()).then(|| EventSummary { unread, ..naive_node(range.clone()) }))
        }

        fn answer(r: Result<Option<EventSummary>, StoreError>) -> Result<Option<EventSummary>, Damage> {
            r.map_err(|e| match e {
                StoreError::Damaged(d) => d,
                other => panic!("{other:?}"),
            })
        }

        /// Segments over ordinals `range` at `window`, unread counts left out; or the damage met.
        fn segments(reads: &EventReads<'_>, range: &Range<u64>, window: u64) -> Result<Vec<Segment>, Damage> {
            let span = TickSpan::new(Tick(range.start as i64 * 10), Tick(range.end as i64 * 10)).expect("a span");
            let unread = |s: Segment| match s {
                Segment::Group { first, past, count, start, end, flags, .. } => {
                    Segment::Group { first, past, count, start, end, flags, unread: 0 }
                }
                single => single,
            };
            reads
                .segments(span, window)
                .and_then(|s| s.map(|s| s.map(unread)).collect::<Result<Vec<_>, _>>())
                .map_err(|e| match e {
                    StoreError::Damaged(d) => d,
                    other => panic!("{other:?}"),
                })
        }

        /// One query of a test: a node over a range, or the segments of a range at a window.
        #[derive(Debug, Clone)]
        enum Query {
            Node(Range<u64>),
            Segments(Range<u64>, u64),
        }

        fn query() -> impl Strategy<Value = Query> {
            let range = (0..ITEMS, 1..ITEMS).prop_map(|(a, n)| a..(a + n).min(ITEMS));
            prop_oneof![
                range.clone().prop_map(Query::Node),
                (range, 4u32..17).prop_map(|(r, w)| Query::Segments(r, 1u64 << w)),
            ]
        }

        fn hurt() -> impl Strategy<Value = Vec<(usize, Hurt)>> {
            // one hurt per chunk: a byte flipped twice is whole again
            proptest::collection::btree_map(0..CHUNKS, prop_oneof![Just(Hurt::Crc), Just(Hurt::Head)], 0..4)
                .prop_map(|m| m.into_iter().collect())
        }

        /// Ask `q` of `reads` and check the answer against what is known after it ([ChunkChecks::Overview]): damage
        /// is said of a chunk exactly when a read found it, by every range that covers it, and only of a bad chunk.
        fn ask_known(reads: &EventReads<'_>, clean: &EventReads<'_>, q: &Query, hurt: &[(usize, Hurt)], mode: ReadMode) {
            for ci in 0..reads.dir.len() {
                if reads.dir.verdict(ci) == Verdict::Damaged {
                    assert!(bad(hurt, ci, mode), "chunk {ci} said damaged, good in {mode:?}");
                }
            }
            match q {
                Query::Node(r) => assert_eq!(answer(reads.node(r.clone())), expect_known(reads, r), "node {r:?}"),
                Query::Segments(r, w) => {
                    let got = segments(reads, r, *w);
                    let known = chunks_of(reads, r).find(|ci| reads.dir.verdict(*ci) == Verdict::Damaged);
                    match (got, known) {
                        (Ok(got), None) => assert_eq!(Ok(got), segments(clean, r, *w), "segments {r:?} at {w}"),
                        // a lower bound past the range may meet a bad chunk first: any chunk known damaged
                        (Err(d), Some(_)) => assert!(
                            (0..reads.dir.len())
                                .any(|ci| reads.dir.entry(ci).is_some_and(|e| e.at == d) && reads.dir.verdict(ci) == Verdict::Damaged),
                            "segments {r:?} at {w}: {d:?} not known damaged"
                        ),
                        (got, known) => panic!("segments {r:?} at {w}: {got:?} with chunk {known:?} known damaged"),
                    }
                }
            }
        }

        proptest! {
            #![proptest_config(ProptestConfig { cases: 32, ..ProptestConfig::default() })]

            /// Overview checks, chains in Prefix and salvage: after each query every earlier query asked again agrees
            /// with what reads found so far.
            #[test]
            fn overview_answers_agree_with_what_was_read(
                hurt in hurt(),
                queries in proptest::collection::vec(query(), 1..10),
                salvage in any::<bool>(),
            ) {
                let mode = if salvage { ReadMode::Salvage } else { ReadMode::Prefix };
                let r = reader(&hurt, mode);
                let reads = reads_of(&r, &hurt, ChunkChecks::Overview);
                let c = reader(&[], mode);
                let clean = reads_of(&c, &[], ChunkChecks::Strict);
                for n in 0..queries.len() {
                    for earlier in queries.get(..=n).unwrap_or_default() {
                        ask_known(&reads, &clean, earlier, &hurt, mode);
                    }
                }
            }

            /// Overview checks on a snapshot, whose chunks start checked as their writer wrote them: a chunk is
            /// said damaged from the first read that finds it so, by every query after, and never before.
            #[test]
            fn snapshot_answers_agree_with_what_was_read(
                hurt in proptest::collection::btree_set(0..CHUNKS - 1, 0..4),
                queries in proptest::collection::vec(query(), 1..10),
            ) {
                let root = tempfile::tempdir().expect("scratch");
                let rec = ChainReader::from_bytes(vec![PIECE.clone()], ReadMode::Prefix).expect("open").described().run.clone();
                let mut o = RunOptions::deterministic();
                o.chunk_items = CHUNK;
                o.window = 0;
                let mut w = RunWriter::create(root.path(), &rec.expect("a run record"), o).expect("create");
                let c = Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into())
                    .expect("clock");
                w.add_clock(&c).expect("clock");
                let mut ev = w.add_events_track(&def()).expect("track");
                for i in 0..ITEMS as i64 {
                    ev.push(Tick(i * 10), Tick(i * 10), flag_of(i), &[i as u8]).expect("push");
                }
                let snap = w.live().snapshot();
                let t = snap.tracks.get(&crate::describe::track_def_id(&def())).expect("the track");
                for ci in &hurt {
                    let c = t.sealed.get(*ci).expect("a sealed chunk");
                    let done = c.piece.dir.join(ww_tape::piece::piece_name(c.piece.seq));
                    let path = if done.exists() { done } else { ww_tape::writer::partial_name(&done) };
                    let mut bytes = std::fs::read(&path).expect("the piece");
                    bytes[(c.offset + u64::from(c.len) - 40) as usize] ^= 0x10;
                    std::fs::write(&path, bytes).expect("the piece");
                }
                let cache = crate::ChunkCache::new(1 << 24, crate::OpenFiles::new(core::num::NonZeroUsize::MIN));
                let reads = t.reads(cache).expect("reads");
                let c = reader(&[], ReadMode::Prefix);
                let clean = reads_of(&c, &[], ChunkChecks::Strict);
                let hurt: Vec<(usize, Hurt)> = hurt.into_iter().map(|ci| (ci, Hurt::Crc)).collect();
                for n in 0..queries.len() {
                    for earlier in queries.get(..=n).unwrap_or_default() {
                        ask_known(&reads, &clean, earlier, &hurt, ReadMode::Prefix);
                    }
                }
                drop((reads, snap, ev));
            }

            /// Strict checks, chains in Prefix and salvage: from the first query, answers are those of a model that
            /// knows every bad chunk.
            #[test]
            fn strict_answers_know_every_bad_chunk(
                hurt in hurt(),
                queries in proptest::collection::vec(query(), 1..10),
                salvage in any::<bool>(),
            ) {
                let mode = if salvage { ReadMode::Salvage } else { ReadMode::Prefix };
                let r = reader(&hurt, mode);
                let reads = reads_of(&r, &hurt, ChunkChecks::Strict);
                let c = reader(&[], mode);
                let clean = reads_of(&c, &[], ChunkChecks::Strict);
                for q in &queries {
                    let range = match q {
                        Query::Node(r) | Query::Segments(r, _) => r.clone(),
                    };
                    let first_bad = chunks_of(&reads, &range).find(|ci| bad(&hurt, *ci, mode));
                    let damage = first_bad.map(|ci| reads.dir.entry(ci).expect("a chunk").at);
                    match q {
                        Query::Node(r) => {
                            let want = match damage {
                                Some(d) => Err(d),
                                None => Ok(Some(naive_node(r.clone()))),
                            };
                            prop_assert_eq!(answer(reads.node(r.clone())), want, "node {:?}", r);
                        }
                        Query::Segments(r, w) => {
                            let got = segments(&reads, r, *w);
                            match damage {
                                Some(_) => prop_assert!(got.is_err(), "segments {:?} at {} over a bad chunk: {:?}", r, w, got),
                                None => prop_assert_eq!(got, segments(&clean, r, *w), "segments {:?} at {}", r, w),
                            }
                        }
                    }
                }
            }
        }
    }
}
