//! Reads of one events track on its packed chunk bytes: lower bound, last at or before (CORE-55), get by item
//! number, iteration either way, counts in a range, and nodes of the item tree.
//!
//! An [EventReads] holds the track's chunk directory (first item, count, first and last tick, latest end per chunk)
//! and the items no chunk holds yet (a writer's open chunk, or a stopped writer's live log), and nothing decoded.
//! A query searches the directory, then the chunk in place through ww_tape's codecs: the group headers of the
//! starts column, one load per item. A chunk's block is checked and parsed once, the first time a query reaches it,
//! and kept parsed in the reader's [ChunkCache](crate::ChunkCache), shared with its other reads and dropped least
//! recently used first past the cache's budget; reads with no cache parse a chunk for each call that reaches it.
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

use std::any::Any;
use std::borrow::Cow;
use std::collections::VecDeque;
use std::ops::ControlFlow;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};

use eventfull_core::TrackId;
use eventfull_time::TickSpan;
use ww_tape::bitpack::GROUP;
use ww_tape::payloads::Payloads;
use ww_tape::times::{Ends, EventTimes};
use ww_tape_summary::{EVENT_BASE_SHIFT, EventNode};

use crate::error::{Refused, StoreError};
use crate::keep_hole::Gone;
use crate::live::OpenChunk;
use crate::read::check::{Copy, Fetched, Keep, read_checked};
use crate::read::chunk::{BlockSums, FINE_SHIFT, GroupSum, PayloadRun};
use crate::read::directory::Entry;
use crate::read::explain::ReadCounters;
use crate::read::group_sums::ChunkSums;
use crate::read::pyramid::level_shift;
use crate::read::residency::{ResidencyRead, ResidencyVersion, column, column_all, column_spans};
use crate::read::together::Together;
use crate::read::{Damage, EventItem, ParsedChunk};
use crate::verdicts::{Answer, Verdict, VerdictCell};

mod damaged;
mod dir;
mod explain;
mod open;
mod timed;

pub use damaged::DamagedChunk;
pub(crate) use dir::{Access, AwayTimes, EventDir, Fetch, FetchPrefix, Located, Paged};
use dir::{Gap, HeldChunk};
use open::Open;
pub(crate) use open::{Clustered, LoadStarts};
use timed::Timed;

/// A chunk whose times are on another PC and not here ([EventReads::lacking_times]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LackingTimes {
    /// The chunk's items
    pub items: Range<u64>,
    /// Bytes a read of its times lacks, as far as is known before their head is read
    pub bytes: u64,
}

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
        Self {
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
        Self {
            first_tick: s.first_start,
            last_tick: s.last_start,
            flags: s.flags,
            latest_end: s.latest_end,
        }
    }
}

/// The summary of a stretch of a track's sealed items, known without reading their chunk.
///
/// A level-0 node of the stored item tree ([LEAF_ITEMS] items), or, as a writer keeps them per sealed chunk, the part
/// of one inside a chunk.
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
    pub(crate) fn split(first_item: u64, starts: &[i64], ends: &[i64], flags: &[u32]) -> Vec<Self> {
        let mut out: Vec<Self> = Vec::new();
        for (o, ((s, e), f)) in (first_item..).zip(starts.iter().zip(ends).zip(flags)) {
            let item = EventNode::item(*s, *e, *f);
            match out.last_mut() {
                Some(n) if o % LEAF_ITEMS != 0 => {
                    let mut node = EventNode::from(n.summary);
                    node.merge(&item);
                    n.summary = node.into();
                    n.items += 1;
                }
                _ => out.push(Self { first_item: o, items: 1, summary: item.into() }),
            }
        }
        out
    }
}

/// A stretch of items as [EventReads::pieces] gives it.
enum Piece {
    /// A block or leaf node, taken without reading its chunks.
    Node(EventNode),
    /// Items read and merged.
    Items(EventNode),
    /// Items with ordinals in a chunk the cut may not read.
    Unknown(Range<u64>),
}

/// Whether a cut may take the items of a chunk, by its index: false for one it may not read, or that does not
/// read; errors of the source are errors.
pub(super) type MayRead<'r> = dyn Fn(usize) -> Result<bool, StoreError> + 'r;

/// Whether the items of `n` start and end within less than `window` ticks of its first start.
pub(super) fn narrow(n: &EventNode, window: u64) -> bool {
    i128::from(n.latest_end.max(n.last_tick)) - i128::from(n.first_tick) < i128::from(window)
}

/// What [EventReads::count] found. Items of lost chunks, whose ordinals no chunk holds, are never in [Self::items]:
/// a caller wanting one number adds [Self::lost] and what it takes of [Self::lost_at_ends].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EventCount {
    /// Items held starting in the range: those a walk over it gives and [segments](EventReads::segments) counts.
    pub items: u64,
    /// Chunks counted by their directory entries without a read having checked them, as [EventSummary::unread].
    pub unread: u32,
    /// Lost ordinals whose items start in the range for certain: those between two held items inside it.
    pub lost: u64,
    /// The stretches of [Self::lost].
    pub lost_stretches: u64,
    /// The first [LOST_SPANS_MAX] stretches of [Self::lost], in order.
    pub lost_spans: Vec<Range<u64>>,
    /// Lost stretches at the range's ends, at most two, in order: their items may start in the range or outside it,
    /// how many of each is unknown.
    pub lost_at_ends: Vec<Range<u64>>,
    /// When the range reaches past the last held item's start: damage after the track's last chunk that nothing ties
    /// to a block of any track. The track may go on there, how far is unknown; at most [LOST_SPANS_MAX] places.
    pub tail_damage: Vec<Damage>,
    /// The places of such damage: [Self::tail_damage] lists the first of them.
    pub tail_damage_places: u64,
    /// The ordinals a run kept in memory dropped with its oldest pieces, when the range reaches before the first item
    /// held: their items start before it, how many in the range is unknown. Not in [Self::lost_at_ends].
    pub dropped: Option<Range<u64>>,
    /// The ordinals a keep rule let go of behind the first item held (CORE-277), stretch by stretch in order: those at the
    /// range's ends may start in it or outside it. In none of the lost ones.
    pub dropped_between: Vec<Range<u64>>,
}

impl EventCount {
    /// Take the ordinals `gap`, which no chunk holds and some item starting in the range may have had: those in `holes` were
    /// let go of, the others are lost. `inside` where they lie between two items held of the range.
    fn take_gap(&mut self, holes: &Gone, gap: Range<u64>, inside: bool) {
        let gap = (gap.start, gap.end);
        self.dropped_between.extend(holes.part_of(gap).map(|(first, end)| first..end));
        for (first, end) in holes.left_of(gap) {
            if !inside {
                self.lost_at_ends.push(first..end);
                continue;
            }
            self.lost += end - first;
            self.lost_stretches += 1;
            if self.lost_spans.len() < LOST_SPANS_MAX {
                self.lost_spans.push(first..end);
            }
        }
    }
}

/// Most stretches [EventCount::lost_spans] lists, and most places [EventCount::tail_damage] does.
pub const LOST_SPANS_MAX: usize = 64;

/// What [EventReads::verify] found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Verified {
    /// Chunks it read again: those of the range whose verdict did not answer damage when the verify began.
    pub checked: usize,
    /// The chunks of the range that don't read, checked now or before, in order.
    pub damaged: Vec<Damage>,
}

/// Reads the payload of open item `at` when the open items hold none (a state track's puts, TL-194); None for no
/// such item.
pub(crate) type OpenFetch<'a> = Box<dyn Fn(usize) -> Result<Option<Arc<[u8]>>, StoreError> + Send + Sync + 'a>;

/// A chunk whose head says what its directory entry says and whose columns read: what queries take.
struct Parsed(Arc<ParsedChunk>);

impl Parsed {
    fn times(&self) -> &EventTimes<'_> {
        match self.0.times() {
            Some(Ok(t)) => t,
            _ => unreachable!("the chunk check found that the times read"),
        }
    }

    /// None when the chunk has no payload columns: every payload is empty.
    fn payloads(&self) -> Option<&Payloads<'_>> {
        match self.0.payloads() {
            Some(Ok(p)) => p,
            _ => unreachable!("the chunk check found that the payloads read"),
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

/// A lower bound found ([EventReads::lower_bound]): its ordinal, and the first chunk whose last start is at or after
/// its tick with that chunk's entry; past the last chunk and None when no chunk is.
#[derive(Clone, Copy)]
struct Bound {
    o: u64,
    reach: usize,
    entry: Option<Entry>,
}

/// Chunks a page of [Slots] holds.
const SLOTS_PAGE: usize = 64;

/// A slot per chunk for its parsed form, allocated a page at a time when a query first reaches one of its chunks: reads
/// over many chunks that touch a few allocate a little.
struct Slots<T> {
    pages: Vec<OnceLock<Box<[OnceLock<T>]>>>,
    /// Slots of each page holding a chunk, a bit each
    held: Box<[AtomicU64]>,
    /// Chunks kept so far
    kept: AtomicU64,
}

impl<T> Slots<T> {
    fn new(chunks: usize) -> Self {
        let pages = chunks.div_ceil(SLOTS_PAGE);
        Self {
            pages: (0..pages).map(|_| OnceLock::new()).collect(),
            held: (0..pages).map(|_| AtomicU64::new(0)).collect(),
            kept: AtomicU64::new(0),
        }
    }

    /// Chunk `i` was kept in its slot.
    fn kept(&self, i: usize) {
        if let Some(n) = self.held.get(i / SLOTS_PAGE) {
            n.fetch_or(1 << (i % SLOTS_PAGE), Ordering::Release);
        }
        self.kept.fetch_add(1, Ordering::Release);
    }

    /// The chunks of `chunks` kept, ascending, from each page's bits: O(pages + chunks kept).
    fn held_in(&self, chunks: Range<usize>) -> impl Iterator<Item = usize> + '_ {
        let pages = chunks.start / SLOTS_PAGE..chunks.end.div_ceil(SLOTS_PAGE);
        pages.flat_map(move |p| {
            let mut bits = self.held.get(p).map_or(0, |n| n.load(Ordering::Acquire));
            std::iter::from_fn(move || {
                let b = bits.trailing_zeros() as usize;
                bits &= bits.wrapping_sub(1);
                (b < SLOTS_PAGE).then_some(p * SLOTS_PAGE + b)
            })
            .filter({
                let chunks = chunks.clone();
                move |i| chunks.contains(i)
            })
        })
    }

    /// Chunk `i`'s slot's content, allocating nothing.
    fn peek(&self, i: usize) -> Option<&T> {
        self.pages.get(i / SLOTS_PAGE)?.get()?.get(i % SLOTS_PAGE)?.get()
    }

    /// Chunk `i`'s slot.
    fn slot(&self, i: usize) -> &OnceLock<T> {
        let page = self.pages.get(i / SLOTS_PAGE).expect("i names a chunk of the directory");
        let page = page.get_or_init(|| (0..SLOTS_PAGE).map(|_| OnceLock::new()).collect());
        page.get(i % SLOTS_PAGE).expect("a page holds SLOTS_PAGE slots")
    }
}

/// Reads of one ordered events track, see the module docs of `read/events.rs`.
pub struct EventReads<'a> {
    track: TrackId,
    /// Whether the track's items carry flags ([Self::with_flags])
    flagged: bool,
    /// The chunk directory, with how its chunks are fetched and kept
    dir: EventDir<'a>,
    /// Where the chunks parsed are kept, looked up by the keys the directory gives; None: each is parsed for its call
    kept: Option<Arc<crate::ChunkCache>>,
    /// The sums kept apart of the chunks' blocks of 128 items, taken from the store once per reads
    sums: Slots<Arc<ChunkSums>>,
    /// Bytes of the sums kept apart in `sums`
    sums_bytes: AtomicUsize,
    /// Blocks checked and parsed by these reads, not those a cache gave
    parses: AtomicUsize,
    /// Bytes of the blocks they fetched to check
    bytes_read: AtomicU64,
    /// Summary pieces taken, see [Self::pieces_taken]
    pieces: AtomicUsize,
    checks: ChunkChecks,
    /// The track was pruned: its chunks' payloads are gone, its directory and leaf nodes read
    pruned: bool,
    /// The chunks may be on another PC ([Self::with_away])
    away: bool,
    /// Items after the sealed ones, sorted by start
    open: Open<'a>,
    /// Ordinal of the first open item; past the last chunk when there is none
    open_first: u64,
    /// Past the last open item: the end ordinal
    open_end: u64,
    /// Where each open item's payload ends in the open chunk's payload bytes
    open_payload_ends: Vec<usize>,
    /// Reads an open item's payload where the open items hold none
    open_fetch: Option<OpenFetch<'a>>,
    /// Ordinals of the open items that may be wrong, sorted
    open_suspect: Vec<u64>,
    /// Whether a block that fails its check is salvaged instead of refused
    salvage: bool,
    /// Ordinals lost past the last chunk, with no open items after them
    lost_tail: Option<Range<u64>>,
    /// Damage past the last chunk no reader tied to a block, with no open items after it: the first places, and
    /// how many there are
    tail_damage: Vec<Damage>,
    tail_damage_places: u64,
    /// What holds the chunks in memory besides these reads
    ram: Ram<'a>,
}

/// What holds the chunks of an [EventReads] in memory besides the reads' own parsed chunks, for
/// [EventReads::residency].
pub(crate) enum Ram<'a> {
    /// Nothing: the pieces are files, read with no cache
    Own,
    /// Every chunk: the pieces are in memory, the only copy
    All,
    /// A chunk cache: `held` calls back with each chunk of a range of the directory the cache holds, ascending; `memory`
    /// when the pieces are in memory too, the only copy
    Cache {
        cache: Arc<crate::ChunkCache>,
        held: HeldBy<'a>,
        memory: bool,
    },
}

/// The chunks of a range of a directory something holds, called back with ascending, once each.
pub(crate) type HeldBy<'a> = Box<dyn Fn(Range<usize>, &mut dyn FnMut(usize)) + Send + Sync + 'a>;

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
    /// The reads of `track` over its chunk directory `dir`, and the `open` items. Refuses open items starting before
    /// the last sealed start or numbered below the last sealed item.
    ///
    /// # Panics
    ///
    /// When the open items' ordinals pass u64: their numbers come from a writer or the log reader, which refuses
    /// such a base.
    pub(crate) fn new(track: TrackId, dir: EventDir<'a>, open: OpenItems, salvage: bool) -> Result<Self, StoreError> {
        let OpenItems { chunk: open, first, suspect: open_suspect } = open;
        // a track whose chunks were all dropped goes on from the last item dropped
        let sealed_end = dir.items().map_or(dir.dropped(), |r| r.end);
        // with no open item, the open part starts where the chunks end, whatever number it came with
        let open_first = if open.is_empty() { sealed_end } else { first };
        let open_end = open_first
            .checked_add(open.len() as u64)
            .expect("open ordinals fit u64: writers and the log reader number them so");
        let open_after = match (dir.ticks(), open.starts.first()) {
            (Some((_, last)), Some(f)) => last <= *f && sealed_end <= open_first,
            _ => true,
        };
        if !open_after {
            return Err(StoreError::Refused(Refused::UnorderedTrack { id: track }));
        }
        let sums = Slots::new(dir.len());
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
            // unknown until a caller who reads the definition says otherwise
            flagged: true,
            dir,
            kept: None,
            sums,
            sums_bytes: AtomicUsize::new(0),
            parses: AtomicUsize::new(0),
            bytes_read: AtomicU64::new(0),
            pieces: AtomicUsize::new(0),
            checks: ChunkChecks::default(),
            pruned: false,
            away: false,
            open: Open::held(open),
            open_first,
            open_end,
            open_payload_ends,
            open_fetch: None,
            open_suspect,
            salvage,
            lost_tail: None,
            tail_damage: Vec::new(),
            tail_damage_places: 0,
            ram: Ram::Own,
        })
    }

    /// Items `lost` past the last chunk, and damage after it that no block is known to own (`unknown`, the first
    /// [LOST_SPANS_MAX] of `places`): what
    /// [Self::count] says of a range reaching past the last chunk's last start, when there are no open items. A reader
    /// knows them from its item tree, index entries and chunk heads; the directory alone does not.
    pub(crate) fn with_lost_tail(mut self, lost: Option<Range<u64>>, unknown: Vec<Damage>, places: u64) -> Self {
        if self.open.is_empty() {
            self.lost_tail = lost;
            self.tail_damage = unknown;
            self.tail_damage_places = places;
        }
        self
    }

    /// These reads, the chunks they parse kept in and looked up from `cache`, by the keys their directory gives.
    pub(crate) fn with_kept(mut self, cache: Arc<crate::ChunkCache>) -> Self {
        self.kept = Some(cache);
        self
    }

    /// These reads keeping no chunk they parse: each is parsed again for each call that reaches it, as a reader with
    /// no cache does.
    pub fn without_cache(mut self) -> Self {
        self.kept = None;
        self
    }

    /// Chunk `i` of the directory as its cache keeps it, its use not counted; None when not kept, or when its group
    /// of pages doesn't open.
    fn peek_parsed(&self, i: usize) -> Option<Arc<ParsedChunk>> {
        let cache = self.kept.as_ref()?;
        cache.peek(&self.dir.locate(i).ok()??.key()?)
    }

    /// These reads of a track whose items carry flags, `flagged`, or have none by its definition.
    pub(crate) fn with_flags(mut self, flagged: bool) -> Self {
        self.flagged = flagged;
        self
    }

    /// Whether the track's items carry flags: else every item's flags are 0, known without a read.
    pub(crate) fn flagged(&self) -> bool {
        self.flagged
    }

    /// These reads, their chunks held in memory also by `ram`.
    pub(crate) fn with_ram(mut self, ram: Ram<'a>) -> Self {
        self.ram = ram;
        self
    }

    /// What [Self::residency] depends on: a few atomic loads, for a view to compare each frame and ask again only
    /// when it differs. Of these reads alone: a new snapshot's reads hold other chunks and open items, ask them
    /// again.
    pub fn residency_version(&self) -> ResidencyVersion {
        let held = match (&self.kept, &self.ram) {
            (Some(k), _) => k.changes(),
            (None, Ram::Cache { cache, .. }) => cache.changes(),
            (None, Ram::Own | Ram::All) => 0,
        };
        ResidencyVersion { verdicts: self.dir.verdicts().changes(), held }
    }

    /// Where the items of ticks `range` are, in `columns` columns of equal ticks (`read/residency.rs`): each
    /// sealed chunk counts in the columns its items' starts reach, the open items, in memory, as one chunk in those
    /// from their first start to past their latest end. Reads nothing: O(log chunks) a column, a sixty-fourth of the
    /// chunks of the range, and the chunks held in memory there.
    pub fn residency(&self, range: TickSpan, columns: usize) -> ResidencyRead {
        let version = self.residency_version();
        let open = self.open.extent().map(|(s, last)| {
            let end = self.open.latest_end().unwrap_or(s).max(last);
            i128::from(s)..i128::from(end) + 1
        });
        let tick = |t: i128| i64::try_from(t).unwrap_or(if t < 0 { i64::MIN } else { i64::MAX });
        let span = i128::from(range.start().0)..i128::from(range.end().0);
        let columns = column_spans(span, columns)
            .map(|span| {
                // a group of the directory that doesn't open counts as holding nothing
                let a = self.dir.reaching_start(tick(span.start)).unwrap_or(0);
                let b = self.dir.starting_from(tick(span.end)).unwrap_or(0).max(a);
                let mut col = match &self.ram {
                    Ram::All => column_all(&self.dir, a..b),
                    Ram::Own => column(&self.dir, a..b, self.held_in(a..b).into_iter()),
                    Ram::Cache { held, .. } => {
                        let mut all = self.held_in(a..b);
                        held(a..b, &mut |i| all.push(i));
                        all.sort_unstable();
                        all.dedup();
                        column(&self.dir, a..b, all.into_iter())
                    }
                };
                if open.as_ref().is_some_and(|o| o.start < span.end && span.start < o.end) {
                    col.ram += 1;
                }
                col
            })
            .collect();
        ResidencyRead { columns, version }
    }

    /// These reads with `checks` before [Self::node] takes chunks from the directory.
    pub fn with_checks(mut self, checks: ChunkChecks) -> Self {
        self.checks = checks;
        self
    }

    /// What [Self::node] checks before taking chunks from the directory: an overview for a pruned track, whose chunks
    /// are not there to check.
    pub fn checks(&self) -> ChunkChecks {
        if self.pruned { ChunkChecks::Overview } else { self.checks }
    }

    /// These reads of a pruned track ([Store::prune_track](crate::Store::prune_track)): segments come from its leaf
    /// nodes and chunk entries, each leaf block or chunk whole, as its summary says; no chunk is read.
    pub(crate) fn with_pruned(mut self, pruned: bool) -> Self {
        self.pruned = pruned;
        self
    }

    /// These reads of chunks that may be on another PC, `away`.
    pub(crate) fn with_away(mut self, away: bool) -> Self {
        self.away = away;
        self
    }

    /// Whether the chunks may be on another PC, where a read of one costs its way there (CORE-247): a lane draws from the
    /// item tree as far as that tells what it shows.
    pub fn may_be_away(&self) -> bool {
        self.away
    }

    /// Whether the track was pruned: its items are gone, its summaries read.
    pub fn is_pruned(&self) -> bool {
        self.pruned
    }

    pub fn track(&self) -> TrackId {
        self.track
    }

    #[cfg(test)]
    pub(crate) fn directory(&self) -> &EventDir<'a> {
        &self.dir
    }

    /// Blocks these reads checked and parsed themselves: 0 for a snapshot's reads, whose chunks its cache checked.
    pub fn parses(&self) -> usize {
        self.parses.load(Ordering::Relaxed)
    }

    /// The read counters of all calls so far (`read/explain.rs`): a view takes their difference over a frame.
    pub fn counters(&self) -> ReadCounters {
        ReadCounters {
            parses: self.parses(),
            bytes_read: self.bytes_read.load(Ordering::Relaxed),
            pieces: self.pieces_taken(),
            kept_bytes: self.kept.as_ref().map_or(0, |k| k.bytes()),
            sums_bytes: self.sums_bytes.load(Ordering::Relaxed),
        }
    }

    /// The ordinal past the last item: the number of items when no chunk was lost. Items a run kept in memory dropped
    /// count: a track whose items were all dropped ends where its last dropped one did.
    pub fn end_ordinal(&self) -> u64 {
        self.open_end
    }

    /// Items held: those of the chunks read and the open ones. An index fact, as are [Self::extent],
    /// [Self::latest_end], [Self::first_ordinal] and [Self::end_ordinal]: read from the chunks' directory entries, it
    /// says nothing of their contents, and a chunk found damaged still counts. Ranges are judged by [Self::node] and
    /// [Self::count].
    pub fn len(&self) -> u64 {
        self.dir.held() + self.open.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The items a run kept in memory dropped with its oldest pieces, and the first tick still held; None when none
    /// was. [ChainReader::dropped](crate::ChainReader::dropped) names the same for a chain.
    pub fn dropped(&self) -> Option<crate::Dropped> {
        let last_tick_dropped = self.dir.dropped_last_tick()?;
        Some(crate::Dropped {
            items: 0..self.dir.dropped(),
            last_tick_dropped,
            first_tick_held: self.dir.ticks().map(|t| t.0).or_else(|| self.open.extent().map(|e| e.0)),
        })
    }

    /// The items that a keep rule let go of with pieces between those held, in order (CORE-277).
    pub fn dropped_between(&self) -> Vec<Range<u64>> {
        self.dir.holes().ranges().map(|(first, end)| first..end).collect()
    }

    /// The ordinal of the first item the reads hold; None when there is none.
    pub fn first_ordinal(&self) -> Option<u64> {
        let sealed = self.dir.items().map(|r| r.start);
        sealed.or_else(|| (!self.open.is_empty()).then_some(self.open_first))
    }

    /// The ordinal of the first open item, [Self::end_ordinal] when none is open: a later read may renumber the items
    /// from it on, as late items are sorted in, while the sealed items before it never change.
    pub fn open_first(&self) -> u64 {
        self.open_first
    }

    /// The first start and the last start of the items held; None when none is, also for a track whose items a run
    /// kept in memory all dropped ([ChainReader::dropped](crate::ChainReader::dropped)).
    pub fn extent(&self) -> Option<(i64, i64)> {
        let ticks = self.dir.ticks();
        let open = self.open.extent();
        let first = ticks.map(|t| t.0).or_else(|| open.map(|e| e.0))?;
        let last = open.map(|e| e.1).or_else(|| ticks.map(|t| t.1))?;
        Some((first, last))
    }

    /// The largest end of any item; None when empty.
    pub fn latest_end(&self) -> Option<i64> {
        let sealed = self.dir.latest_end();
        sealed.max(self.open.latest_end())
    }

    /// Chunk `i` of the directory, found.
    pub(super) fn located(&self, i: usize) -> Result<Located<'_>, StoreError> {
        Ok(self.dir.locate(i)?.expect("i names a chunk of the directory"))
    }

    /// Chunk `i` of the directory, checked ([read_checked]): taken from the reads' cache when it keeps it, else
    /// fetched, checked and kept there. A kept chunk gives what its verdict answers now: its damage once a read found it
    /// bad. A hit allocates nothing.
    #[cfg(test)]
    fn chunk(&self, i: usize) -> Result<Parsed, StoreError> {
        self.chunk_at(&self.located(i)?)
    }

    /// Chunk `c`, as [Self::chunk] takes it.
    fn chunk_at(&self, c: &Located<'_>) -> Result<Parsed, StoreError> {
        let e = &c.entry;
        let kept = self.kept.as_ref().and_then(|cache| Some((cache, c.key()?)));
        let hit = std::cell::Cell::new(false);
        let fetch = |copy| {
            hit.set(false);
            match (copy, &kept) {
                (Copy::Any, Some((cache, key))) => {
                    if let Some(p) = cache.parsed(key) {
                        hit.set(true);
                        return Ok(Fetched::Parsed(p));
                    }
                }
                (Copy::Fresh, Some((cache, key))) => cache.forget(key),
                _ => {}
            }
            self.fetched(c.fetch(copy, Keep::Yes))
        };
        let read = read_checked(self.track, (e, None), self.salvage, c, &fetch)?;
        // a kept copy that read again is kept already, its use counted by the fetch
        if let Some((cache, key)) = kept.filter(|_| !(hit.get() && read.is_ok())) {
            // a copy that read is kept for the reads after this one; one found bad is let go
            match &read {
                Ok(good) => drop(cache.keep_parsed((self.track, key), Arc::clone(&good.chunk))),
                Err(_) => cache.forget(&key),
            }
        }
        let good = read.map_err(StoreError::Damaged)?;
        if !hit.get() {
            // the first parse of a chunk keeps its sums of 128 items apart, for the cuts that then need no body
            c.keep_group_sums(|| good.chunk.block_sums(e.first_item).map(BlockSums::chunk_sums));
        }
        Ok(Parsed(good.chunk))
    }

    /// The chunks of `chunks` the reads' cache keeps, ascending: a look per chunk, counting no use.
    fn held_in(&self, chunks: Range<usize>) -> Vec<usize> {
        match &self.kept {
            Some(_) => chunks.filter(|i| self.peek_parsed(*i).is_some()).collect(),
            None => Vec::new(),
        }
    }

    /// Chunk `c`'s damage when its verdict answers damage to these reads
    /// ([Verdict::answer](crate::verdicts::Verdict::answer)): what a chunk held across calls or batches is asked before
    /// each use.
    pub(super) fn readable_at(&self, c: &Located<'_>) -> Result<(), StoreError> {
        match c.get().answer(self.salvage) {
            Answer::Read => Ok(()),
            Answer::Damage => Err(StoreError::Damaged(c.entry.damage())),
        }
    }

    /// Check chunk `i` ([read_checked]) and keep nothing, not even in a cache: what [Self::verify] and strict checks
    /// do; with `backing` the backing's bytes read now, whatever copy is kept. An error of the source stops it;
    /// damage is the verdict.
    fn check_only(&self, i: usize, backing: bool) -> Result<(), StoreError> {
        let c = self.located(i)?;
        let fetch = |copy| {
            let copy = if backing && matches!(copy, Copy::Any | Copy::Fresh) {
                Copy::Backing
            } else {
                copy
            };
            self.fetched(c.fetch(copy, Keep::No))
        };
        // the damage found is the verdict's
        let found = read_checked(self.track, (&c.entry, None), self.salvage, &c, &fetch)?;
        if backing && found.is_ok() {
            // a chunk the file holds twice: the second place read too, its damage the reader's
            let _second = c.fetch(Copy::OtherToo, Keep::No)?;
        }
        Ok(())
    }

    /// `f`, a block's bytes counted as a parse when they are to be checked, whether they then read or not.
    fn fetched(&self, f: Result<Fetched, StoreError>) -> Result<Fetched, StoreError> {
        let read = match &f {
            Ok(Fetched::Bytes(b)) => Some(b.len()),
            Ok(Fetched::InPiece(_, at)) => Some(at.len()),
            _ => None,
        };
        if let Some(n) = read {
            self.parses.fetch_add(1, Ordering::Relaxed);
            self.bytes_read.fetch_add(n as u64, Ordering::Relaxed);
        }
        f
    }

    /// The directory index and entry of the chunk holding `ordinal`; None when no chunk does.
    pub(super) fn entry_of(&self, ordinal: u64) -> Result<Option<(usize, Entry)>, StoreError> {
        Ok(self.located_of(ordinal)?.map(|c| (c.i, c.entry)))
    }

    /// `f` on the parsed chunk holding `ordinal` and the item's index in it; None when no chunk holds it.
    fn in_chunk<R>(&self, ordinal: u64, f: impl FnOnce(&Parsed, usize) -> R) -> Result<Option<R>, StoreError> {
        let Some(c) = self.located_of(ordinal)? else { return Ok(None) };
        let p = self.chunk_at(&c)?;
        // the head's count equals the entry's: the index is within the chunk
        Ok(Some(f(&p, (ordinal - c.entry.first_item) as usize)))
    }

    /// `f` on the times of the chunk holding `ordinal` and the item's index in it, no payload read; None when no chunk
    /// holds it.
    fn in_timed<R>(&self, ordinal: u64, f: impl FnOnce(&Timed, usize) -> R) -> Result<Option<R>, StoreError> {
        let Some(c) = self.located_of(ordinal)? else { return Ok(None) };
        let t = self.timed_at(&c)?;
        // the head's count equals the entry's: the index is within the chunk
        Ok(Some(f(&t, (ordinal - c.entry.first_item) as usize)))
    }

    /// Item `ordinal` with its payload; None when no chunk or open item has it.
    pub fn get(&self, ordinal: u64) -> Result<Option<EventItem>, StoreError> {
        if let Some(at) = self.open_index(ordinal) {
            return self.open_item(at, ordinal).map(Some);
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
            return self.open.times(at, ordinal);
        }
        self.in_timed(ordinal, |c, i| c.item_times(i, ordinal))
    }

    /// The start of item `ordinal` alone: one group header and one load; None when no chunk or open item has it.
    pub fn start(&self, ordinal: u64) -> Result<Option<i64>, StoreError> {
        if let Some(at) = self.open_index(ordinal) {
            return self.open.start(at);
        }
        self.in_timed(ordinal, |c, i| c.times().start(i))
    }

    /// The payload of item `ordinal`; None when no chunk or open item has it.
    pub fn payload(&self, ordinal: u64) -> Result<Option<Vec<u8>>, StoreError> {
        self.with_payload(ordinal, <[u8]>::to_vec)
    }

    /// What `f` makes of the payload of item `ordinal`, read in place with no copy; None when no chunk or open item has
    /// it.
    pub fn with_payload<R>(&self, ordinal: u64, f: impl FnOnce(&[u8]) -> R) -> Result<Option<R>, StoreError> {
        if let Some(at) = self.open_index(ordinal) {
            return Ok(Some(f(&self.open_payload(at)?)));
        }
        self.in_chunk(ordinal, |c, i| f(c.payload(i).0))
    }

    #[inline]
    fn open_index(&self, ordinal: u64) -> Option<usize> {
        let at = usize::try_from(ordinal.checked_sub(self.open_first)?).ok()?;
        (at < self.open.len()).then_some(at)
    }

    #[inline]
    fn open_payload(&self, at: usize) -> Result<Cow<'_, [u8]>, StoreError> {
        if let Some(fetch) = &self.open_fetch {
            // None never: at names an open item
            return Ok(fetch(at)?.map_or(Cow::Borrowed(&[][..]), |p| Cow::Owned(p.to_vec())));
        }
        let from = at.checked_sub(1).map_or(0, |p| *self.open_payload_ends.get(p).expect("at is an open item"));
        let to = *self.open_payload_ends.get(at).expect("at is an open item");
        Ok(Cow::Borrowed(self.open.chunk().payload.get(from..to).expect("lengths add up to the payload bytes")))
    }

    /// Open item `at`, numbered `ordinal`.
    #[inline]
    fn open_item(&self, at: usize, ordinal: u64) -> Result<EventItem, StoreError> {
        let t = self.open.times(at, ordinal)?.expect("at is an open item");
        Ok(item(t, &self.open_payload(at)?, self.open_suspect.binary_search(&ordinal).is_ok()))
    }

    /// These reads with the open items' payloads read by `fetch`: open items that hold none (a state track's).
    pub(crate) fn with_open_fetch(mut self, fetch: OpenFetch<'a>) -> Self {
        self.open_fetch = Some(fetch);
        self
    }

    /// These reads with the open items `clustered`, numbered from the first ordinal past the chunks: reads with no
    /// open items held, of a state track's puts.
    ///
    /// # Panics
    ///
    /// When the reads hold open items: a broken invariant of this crate.
    pub(crate) fn with_clustered(mut self, clustered: Clustered<'a>) -> Self {
        assert!(self.open.is_empty(), "clustered items replace no held ones");
        self.open = Open::clustered(clustered);
        self.open_end = self.open_first + self.open.len() as u64;
        self
    }

    /// The first ordinal at or after `o` an item has; None when none is.
    #[inline]
    pub(super) fn next_held(&self, o: u64) -> Result<Option<u64>, StoreError> {
        if self.open_index(o).is_some() {
            return Ok(Some(o));
        }
        match self.dir.next_held(o)? {
            Some(h) => Ok(Some(h)),
            None => Ok((o < self.open_first && !self.open.is_empty()).then_some(self.open_first)),
        }
    }

    /// The last ordinal below `o` an item has; None when none is.
    pub(super) fn prev_held(&self, o: u64) -> Result<Option<u64>, StoreError> {
        let Some(q) = o.checked_sub(1) else { return Ok(None) };
        if self.open_index(q).is_some() {
            return Ok(Some(q));
        }
        if !self.open.is_empty() && q >= self.open_end {
            return Ok(Some(self.open_end - 1));
        }
        self.dir.prev_held(o)
    }

    /// The ordinal of the first item starting at or after `t`; [Self::end_ordinal] when none does.
    pub fn lower_bound(&self, t: i64) -> Result<u64, StoreError> {
        self.lower_bound_below(t, u64::MAX)
    }

    /// [Self::lower_bound], `past` when that is at or past `past`: no chunk starting at or past `past` is read.
    pub(super) fn lower_bound_below(&self, t: i64, past: u64) -> Result<u64, StoreError> {
        Ok(self.bound_below(t, past)?.o)
    }

    /// [Self::lower_bound_below], with the chunk it reached.
    fn bound_below(&self, t: i64, past: u64) -> Result<Bound, StoreError> {
        if let Some(c) = self.dir.locate_reaching_start(t)? {
            let e = c.entry;
            let o = if e.first_item >= past {
                past
            } else if t <= e.first_tick {
                e.first_item.min(past)
            } else if t > e.last_tick {
                // past the chunk's last start, known from its entry: no read
                e.end_item().min(past)
            } else {
                let i = self.timed_at(&c)?.times().starts().lower_bound(t);
                (e.first_item + i as u64).min(past)
            };
            return Ok(Bound { o, reach: c.i, entry: Some(e) });
        }
        // past every chunk: in the open items, or the end when there are none
        let o = (self.open_first + self.open.lower_bound(t)? as u64).min(past);
        Ok(Bound { o, reach: self.dir.len(), entry: None })
    }

    /// The ordinal of the last item starting at or before `t` (CORE-55); None when every item starts after it.
    pub fn last_at_or_before(&self, t: i64) -> Result<Option<u64>, StoreError> {
        let past = match t.checked_add(1) {
            Some(t1) => self.lower_bound(t1)?,
            None => self.end_ordinal(),
        };
        self.prev_held(past)
    }

    /// The ordinals of the items starting in `range` (an instant range: those starting at its tick), by two lower
    /// bounds.
    pub(super) fn span_ordinals(&self, range: TickSpan) -> Result<Range<u64>, StoreError> {
        let (from, to) = self.span_bounds(range)?;
        Ok(self.ordinals_between(&from, to.as_ref()))
    }

    /// The lower bounds of [Self::span_ordinals]: at the range's start, and at its end or past its instant; None past
    /// the last tick.
    fn span_bounds(&self, range: TickSpan) -> Result<(Bound, Option<Bound>), StoreError> {
        let from = self.bound_below(range.start().0, u64::MAX)?;
        let past = if range.is_instant() {
            range.start().0.checked_add(1)
        } else {
            Some(range.end().0)
        };
        Ok((from, past.map(|t| self.bound_below(t, u64::MAX)).transpose()?))
    }

    /// The ordinals from lower bound `from` to `to`, [Self::end_ordinal] for None.
    fn ordinals_between(&self, from: &Bound, to: Option<&Bound>) -> Range<u64> {
        let to = to.map_or_else(|| self.end_ordinal(), |b| b.o);
        from.o..to.max(from.o)
    }

    /// [Self::chunks_in] of ordinals `r` between lower bounds `from` and `to`: from the chunks they reached where those
    /// hold their ordinals, else looked up. Chunks before the one holding an ordinal end at or before it.
    fn chunks_between(&self, r: &Range<u64>, from: &Bound, to: Option<&Bound>) -> Result<Range<usize>, StoreError> {
        let holding = |b: &Bound| b.entry.filter(|e| e.first_item <= b.o && b.o < e.end_item());
        match (r.is_empty(), holding(from), to.and_then(|b| Some((b, holding(b)?)))) {
            (true, ..) => Ok(0..0),
            // the chunk holding `r.end` holds items of `r` when it starts before it
            (false, Some(_), Some((b, e))) => Ok(from.reach..(b.reach + usize::from(e.first_item < b.o)).max(from.reach)),
            _ => self.chunks_in(r),
        }
    }

    /// Items starting in `range` (an instant range: those starting at its tick). It follows the rule of [Self::node]:
    /// a chunk of the range whose verdict answers damage gives it, and chunks counted by their directory entries
    /// without a read having checked them are counted in [EventCount::unread] ([ChunkChecks::Overview]), or checked
    /// first ([ChunkChecks::Strict]). It reads at most the two chunks holding the range's ends, none when an end is a
    /// chunk's first start, and the count is exact: the checks differ only in what they verify. Lost chunks' ordinals
    /// are counted apart, from the directory ([EventCount::lost], [EventCount::lost_at_ends]).
    pub fn count(&self, range: TickSpan) -> Result<EventCount, StoreError> {
        let (from, to) = self.span_bounds(range)?;
        let r = self.ordinals_between(&from, to.as_ref());
        let chunks = self.chunks_between(&r, &from, to.as_ref())?;
        self.judge(chunks.clone())?;
        // counted after the lower bounds: the chunks they read are checked
        let unread = u32::try_from(self.dir.unverified(chunks)?).unwrap_or(u32::MAX);
        let mut count = EventCount {
            items: self.held_between(r.start, r.end)?,
            unread,
            ..EventCount::default()
        };
        // the first chunk whose last start is at or after the range's end, and the first starting in the range: past
        // the one reaching its start where that starts before it, the chunks following each other in time
        let n = self.dir.len();
        let last = to.map_or(n, |b| b.reach).min(n);
        let first = from.entry.map_or(n, |e| from.reach + usize::from(e.first_tick < range.start().0)).min(last);
        self.lost_in(range, first..last, &mut count)?;
        Ok(count)
    }

    /// The lost stretches whose items may start in `range` into `count`, from the directory alone: a stretch's items
    /// start from the last start of the chunk before it to the first start of the one after. Gaps strictly between
    /// the first chunk starting in the range and the last reaching it lie inside it: counted, not walked.
    /// `first..last` are the first chunk starting at or after its start and the first whose last start is at or after
    /// its end (past its instant), `first` at most `last`.
    fn lost_in(&self, range: TickSpan, Range { start: first, end: last }: Range<usize>, count: &mut EventCount) -> Result<(), StoreError> {
        let (t0, instant) = (range.start().0, range.is_instant());
        // items starting before `t1`, or at the instant
        let t1 = if instant { t0 } else { range.end().0 };
        let before = |t: i64| if instant { t <= t1 } else { t < t1 };
        let n = self.dir.len();
        // gap `i`, before chunk `i` (`n`: past the last chunk): the last start before it, its ordinals and the first
        // start after it, where known
        let gap = |i: usize| -> Result<Option<Gap>, StoreError> {
            let prev = match i.checked_sub(1) {
                Some(p) => self.dir.entry(p)?,
                None => None,
            };
            let (lo, from) = prev.map_or((None, 0), |p| (Some(p.last_tick), p.end_item()));
            Ok(match (self.dir.entry(i)?, self.open.extent()) {
                (Some(e), _) => Some((lo, from..e.first_item, Some(e.first_tick))),
                (None, Some((s, _))) => (self.open_first > from).then_some((lo, from..self.open_first, Some(s))),
                (None, None) => self.lost_tail.clone().map(|t| (lo, t, None)),
            })
        };
        let (dropped, holes) = (self.dir.dropped(), self.dir.holes());
        let edge = |i: usize, count: &mut EventCount| -> Result<(), StoreError> {
            if i < n && !self.dir.gap_before(i)? {
                return Ok(());
            }
            let Some((lo, mut span, hi)) = gap(i)? else { return Ok(()) };
            if hi.is_some_and(|h| h < t0) || lo.is_some_and(|l| !before(l)) {
                return Ok(());
            }
            if span.start < dropped {
                count.dropped = Some(span.start..dropped.min(span.end));
                span.start = dropped.min(span.end);
            }
            let inside = matches!((lo, hi), (Some(l), Some(h)) if l >= t0 && before(h));
            count.take_gap(holes, span, inside);
            Ok(())
        };
        edge(first, count)?;
        // the range reaches before the first chunk held: the items dropped before it may start in it
        if first == 0 && dropped > 0 {
            count.dropped = Some(0..dropped);
        }
        // between: every gap there lies inside the range
        // with no gap between them, the chunks hold every ordinal from the first's to the last's
        let inner = if first + 1 < last {
            self.dir.gaps_in(first + 1..last)?
        } else {
            Vec::new()
        };
        if holes.is_empty() && !inner.is_empty() {
            let (a, b) = (self.dir.entry(first)?.expect("first < n"), self.dir.entry(last - 1)?.expect("last <= n"));
            let held = self.dir.held_before(last)? - self.dir.held_before(first)?;
            count.lost += b.end_item() - a.first_item - held;
            count.lost_stretches += inner.len() as u64;
            for i in inner.into_iter().take(LOST_SPANS_MAX.saturating_sub(count.lost_spans.len())) {
                let (Some(p), Some(e)) = (self.dir.entry(i - 1)?, self.dir.entry(i)?) else {
                    continue;
                };
                count.lost_spans.push(p.end_item()..e.first_item);
            }
        } else {
            for i in inner {
                let (Some(p), Some(e)) = (self.dir.entry(i - 1)?, self.dir.entry(i)?) else {
                    continue;
                };
                count.take_gap(holes, p.end_item()..e.first_item, true);
            }
        }
        if last != first {
            edge(last, count)?;
        }
        // past the last held item: damage that may hide more of the track
        if self.dir.ticks().is_none_or(|(_, l)| before(l)) {
            count.tail_damage.clone_from(&self.tail_damage);
            count.tail_damage_places = self.tail_damage_places;
        }
        Ok(())
    }

    /// Chunks `chunks` as a summary over them takes them: in [ChunkChecks::Strict] those unchecked checked first, then
    /// the first whose verdict answers damage gives it.
    fn judge(&self, chunks: Range<usize>) -> Result<(), StoreError> {
        if self.checks() == ChunkChecks::Strict {
            self.check_unverified(chunks.clone())?;
        }
        match self.first_unreadable(chunks)? {
            Some(ci) => Err(StoreError::Damaged(self.located(ci)?.entry.damage())),
            None => Ok(()),
        }
    }

    /// The unit an overview cuts no finer without reading, holding the first item starting at or after `t`: its leaf
    /// block of [LEAF_ITEMS] ordinals, or its whole chunk when no leaf node covers any of the chunk's items; empty at
    /// [Self::end_ordinal] when no item starts there. Found from the directory's entries and leaf nodes without
    /// reading a chunk, except a chunk that leaf nodes cover in part only, as around a lost chunk.
    pub(super) fn leaf_from(&self, t: i64) -> Result<Range<u64>, StoreError> {
        let end = self.end_ordinal();
        let leaf = |o: u64| {
            if o >= end {
                end..end
            } else {
                let l = o / LEAF_ITEMS * LEAF_ITEMS;
                l..l.saturating_add(LEAF_ITEMS).min(end)
            }
        };
        let ci = self.dir.reaching_start(t)?;
        let Some(e) = self.dir.entry(ci)? else {
            // past every chunk: in the open items, held in memory
            return Ok(leaf(self.open_first + self.open.lower_bound(t)? as u64));
        };
        if self.dir.nodes().covers_none(e.first_item..e.end_item()) {
            return Ok(e.first_item..e.end_item());
        }
        if t <= e.first_tick || e.first_item / LEAF_ITEMS == (e.end_item() - 1) / LEAF_ITEMS {
            return Ok(leaf(e.first_item));
        }
        // the item is in this chunk, past the last node whose items all start before `t`: in the first node holding one
        // that does, or in the chunk's ordinals no node covers before it; known when those lie in one leaf block
        let (prev, n) = self.dir.nodes().reaching(t);
        let gap = prev.map_or(e.first_item, |p| (p.first_item + p.items).max(e.first_item));
        let (lo, hi) = match n.filter(|n| n.first_item < e.end_item()) {
            Some(n) => (gap.min(n.first_item), n.first_item),
            None => (gap, e.end_item() - 1),
        };
        if lo <= hi && lo / LEAF_ITEMS == hi / LEAF_ITEMS {
            return Ok(leaf(hi));
        }
        Ok(leaf(self.lower_bound(t)?))
    }

    /// The items leaf nodes cover from the one covering item `ordinal`, if one does, through up to 64 adjacent ones:
    /// no chunk holding one of them is [Self::nodeless].
    pub(super) fn nodes_over(&self, ordinal: u64) -> Option<Range<u64>> {
        self.dir.nodes().covered_from(ordinal, 64)
    }

    /// Whether no leaf node covers any item of the chunk with entry `e`, as when the item tree does not read.
    pub(super) fn nodeless(&self, e: &Entry) -> bool {
        self.dir.nodes().covers_none(e.first_item..e.end_item())
    }

    /// The first chunk of `chunks` no leaf node covers an item of for which `f` holds: of those [Self::nodeless]
    /// says are.
    pub(super) fn find_nodeless(
        &self,
        chunks: Range<usize>,
        f: impl FnMut(usize) -> Result<bool, StoreError>,
    ) -> Result<Option<usize>, StoreError> {
        self.dir.find_nodeless(chunks, f)
    }

    /// Whether chunk `ci` with entry `e` (the open items past the last, no entry) may hold an item starting at or
    /// after `from` and before `past`, by the ticks of its directory entry: false only when it holds none.
    pub(super) fn may_hold_ticks(&self, ci: usize, e: Option<&Entry>, from: i64, past: Option<i64>) -> bool {
        let (first, last) = match e {
            Some(e) => (e.first_tick, e.last_tick),
            None => match self.open.extent() {
                Some(e) if ci == self.dir.len() => e,
                _ => return false,
            },
        };
        last >= from && past.is_none_or(|p| first < p)
    }

    /// Whether chunk `ci` with entry `e` (the open items past the last, no entry) may hold an item of the range from
    /// `from` to `past`, by its directory entry: one starting in it, or one starting before it that ends after `from`,
    /// reaching in.
    pub(super) fn may_hold_items(&self, ci: usize, e: Option<&Entry>, from: i64, past: Option<i64>) -> bool {
        let reaches = match e {
            Some(e) => e.latest_end > from && past.is_none_or(|p| e.first_tick < p),
            None if ci == self.dir.len() => self.open.may_reach(from, past),
            None => false,
        };
        reaches || self.may_hold_ticks(ci, e, from, past)
    }

    /// Chunk `ci`'s directory entry: ordinals, ticks and latest end, known without reading it.
    pub(super) fn chunk_entry(&self, ci: usize) -> Result<Option<Entry>, StoreError> {
        self.dir.entry(ci)
    }

    /// Whether a read found a chunk holding items `ordinals` failed, salvaged or damaged.
    pub(super) fn over_found_bad(&self, ordinals: &Range<u64>) -> Result<bool, StoreError> {
        self.over_bad(ordinals)
    }

    /// Whether a read found a chunk holding items `ordinals` damaged, as a summary over it would say.
    pub(super) fn over_known_damaged(&self, ordinals: &Range<u64>) -> Result<bool, StoreError> {
        Ok(self.first_unreadable(self.chunks_in(ordinals)?)?.is_some())
    }

    /// Whether a read found chunk `ci` damaged, as a summary over it would say.
    pub(super) fn known_damaged(&self, ci: usize) -> Result<bool, StoreError> {
        Ok(self.first_unreadable(ci..ci + 1)?.is_some())
    }

    /// The OR of the flags of chunk `ci`'s items, from the sums kept of its blocks of 128 items; None when none are
    /// kept.
    pub(super) fn kept_flags(&self, ci: usize) -> Result<Option<u32>, StoreError> {
        Ok(self.located(ci)?.group_sums().map(|s| s.groups.iter().fold(0, |f, g| f | g.flags)))
    }

    /// Chunks of `chunks` no read checked yet.
    pub(super) fn unverified_in(&self, chunks: Range<usize>) -> Result<usize, StoreError> {
        self.dir.unverified(chunks)
    }

    /// The start of the first item at or after ordinal `o`, known without reading a chunk where it is a chunk's first
    /// item, an open item or a leaf node's first; None when no item is there.
    pub(super) fn first_start_from(&self, o: u64) -> Result<Option<i64>, StoreError> {
        let Some(o) = self.next_held(o)? else { return Ok(None) };
        if let Some(at) = self.open_index(o) {
            return self.open.start(at);
        }
        if let Some((_, e)) = self.entry_of(o)?
            && e.first_item == o
        {
            return Ok(Some(e.first_tick));
        }
        match self.dir.nodes().holding(o) {
            Some(n) if n.first_item == o => Ok(Some(n.summary.first_start)),
            _ => self.start(o),
        }
    }

    /// Where the leaf node whose first item is `o` starts; None when none begins there.
    pub(super) fn leaf_start(&self, o: u64) -> Option<i64> {
        self.dir.nodes().holding(o).filter(|n| n.first_item == o).map(|n| n.summary.first_start)
    }

    /// The ordinals of the units ([Self::leaf_from]) holding an item that starts in `range` (an instant range: at its
    /// tick), found as [Self::leaf_from] finds them.
    pub(super) fn leaf_ordinals(&self, range: TickSpan) -> Result<Range<u64>, StoreError> {
        let from = self.leaf_from(range.start().0)?.start;
        let past = if range.is_instant() {
            range.start().0.checked_add(1)
        } else {
            Some(range.end().0)
        };
        let Some(past) = past else { return Ok(from..self.end_ordinal()) };
        let at = self.leaf_from(past)?;
        // the unit of the first item at or after the range's end holds items before it unless that item is its first
        let before = at.start < self.end_ordinal() && self.first_start_from(at.start)?.is_some_and(|s| s < past);
        let to = if before { at.end } else { at.start };
        Ok(from..to.max(from))
    }

    /// The lower bound of `t` as near as the item tree tells it: every item before the range starts before `t`, and
    /// every one from its end on at or after it. Where the leaf block `t` falls in spans less than `leaf_window` ticks
    /// that is the block, no chunk read; else [Self::lower_bound], twice.
    pub fn bounds(&self, t: i64, leaf_window: u64) -> Result<Range<u64>, StoreError> {
        let leaf = self.leaf_from(t)?;
        if leaf.start < self.end_ordinal()
            && let Some(n) = self.taken(leaf.clone())?
            && narrow(&n.into(), leaf_window)
        {
            return Ok(if n.first_start >= t { leaf.start..leaf.start } else { leaf });
        }
        let o = self.lower_bound(t)?;
        Ok(o..o)
    }

    /// The chunks of the items `ordinals` whose times are on another PC and not here: until they are, how those items lie
    /// inside their leaf blocks is unknown ([Self::segments_by_leaf]).
    pub fn lacking_times(&self, ordinals: Range<u64>) -> Result<Vec<LackingTimes>, StoreError> {
        let mut out = Vec::new();
        if self.away {
            self.each_chunk_span(&ordinals, None, |c, _| {
                let lacking = c.times_lacking(self.kept.as_deref());
                out.extend(lacking.map(|bytes| LackingTimes { items: c.entry.first_item..c.entry.end_item(), bytes }));
                Ok(())
            })?;
        }
        Ok(out)
    }

    /// Whether the times of a chunk of the items `ordinals` are not here ([Self::lacking_times]).
    pub(super) fn lacks_times(&self, ordinals: &Range<u64>) -> Result<bool, StoreError> {
        let mut lacks = false;
        if self.away {
            self.each_chunk_span(ordinals, None, |c, _| {
                lacks = lacks || c.times_lacking(self.kept.as_deref()).is_some();
                Ok(())
            })?;
        }
        Ok(lacks)
    }

    /// Bring the times of `chunks`, all at once and in the background: for the [ReadView](crate::ReadView) the thread
    /// reads in, else for as long as the answer is held.
    pub fn bring_times(&self, chunks: &[LackingTimes]) -> Result<Box<dyn Any + Send + Sync>, StoreError> {
        let mut at = Vec::with_capacity(chunks.len());
        for c in chunks {
            at.extend(self.located_of(c.items.start)?);
        }
        Ok(Box::new(self.ask_times(&at)))
    }

    /// Ask another PC for the times of `chunks`, all at once: they are read next.
    pub(super) fn ask_times(&self, chunks: &[Located<'_>]) -> Together {
        self.dir.ask_times(chunks)
    }

    /// The latest end of the items `ordinals` as pieces taken for `cut` show it, with no chunk judged: stretches in a
    /// chunk `cut` may not read are left out, or with `bound` taken at their chunks' latest ends, open items at the latest
    /// of all open ones; None when no item is known.
    pub(super) fn known_end(&self, ordinals: Range<u64>, cut: &MayRead<'_>, bound: bool) -> Result<Option<i64>, StoreError> {
        let mut end: Option<i64> = None;
        let mut fold = |e: i64| end = Some(end.map_or(e, |a| a.max(e)));
        let mut failed = None;
        self.pieces(ordinals, (Some(cut), false), |piece| {
            match piece {
                Piece::Node(summary) | Piece::Items(summary) => fold(summary.latest_end.max(summary.last_tick)),
                Piece::Unknown(span) if bound => {
                    if span.start.max(self.open_first) < span.end.min(self.open_end) {
                        self.open.latest_end().into_iter().for_each(&mut fold);
                    }
                    let ends = self.each_chunk_span(&span, None, |c, _| {
                        fold(c.entry.latest_end.max(c.entry.last_tick));
                        Ok(())
                    });
                    if let Err(e) = ends {
                        failed = Some(e);
                        return ControlFlow::Break(());
                    }
                }
                Piece::Unknown(_) => {}
            }
            ControlFlow::Continue(())
        })?;
        failed.map_or(Ok(end), Err)
    }

    /// Items held with ordinals in `from..to`, what no chunk holds not counted: an index fact, read from the directory
    /// entries; callers judge the chunks first ([Self::node]).
    pub(super) fn held_between(&self, from: u64, to: u64) -> Result<u64, StoreError> {
        Ok(self.held_below(to)? - self.held_below(from)?)
    }

    /// Items held with ordinals below `o`.
    fn held_below(&self, o: u64) -> Result<u64, StoreError> {
        Ok(self.dir.held_below(o)? + self.open_end.min(o).saturating_sub(self.open_first))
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
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: a group buffer is loaded before it is read.
    pub fn scan(
        &self,
        ordinals: Range<u64>,
        back: bool,
        mut f: impl FnMut(&TimesBatch<'_>) -> core::ops::ControlFlow<()>,
    ) -> Result<(), StoreError> {
        let mut it = self.iter_times(ordinals);
        // on the stack: a scan allocates nothing to decode
        let mut buf = GroupBuf::new();
        let mut chunk: Option<HeldChunk<'_, Timed>> = None;
        while it.front < it.back {
            let o = if back {
                match self.prev_held_in(it.back, chunk.as_ref())? {
                    Some(o) if o >= it.front => o,
                    _ => break,
                }
            } else {
                match self.next_held_in(it.front, chunk.as_ref())? {
                    Some(o) if o < it.back => o,
                    _ => break,
                }
            };
            if let Some(at) = self.open_index(o) {
                // the open items from `o` in one batch
                let (lo, hi) = if back {
                    ((it.front.max(self.open_first) - self.open_first) as usize, at + 1)
                } else {
                    (at, (it.back.min(self.open_end) - self.open_first) as usize)
                };
                let (lo, starts, ends, flags) = self.open.run(lo, hi, back)?;
                let batch = TimesBatch { first: self.open_first + lo as u64, starts, ends, flags };
                if back {
                    it.back = batch.first;
                } else {
                    it.front = batch.first + batch.starts.len() as u64;
                }
                if f(&batch).is_break() {
                    break;
                }
                continue;
            }
            it.load(o, &mut buf, &mut chunk)?;
            let b = &buf;
            let lo = (it.front.max(b.first) - b.first) as usize;
            let hi = (it.back.min(b.first + b.n as u64) - b.first) as usize;
            let batch = TimesBatch {
                first: b.first + lo as u64,
                starts: b.starts.get(lo..hi).unwrap_or(&[]),
                ends: b.ends.get(lo..hi).unwrap_or(&[]),
                flags: b.flags.get(lo..hi).unwrap_or(&[]),
            };
            if back {
                it.back = batch.first;
            } else {
                it.front = batch.first + batch.starts.len() as u64;
            }
            if f(&batch).is_break() {
                break;
            }
        }
        Ok(())
    }

    /// Items `ordinals` with their payloads, in order; `.rev()` walks them back. Decoded a batch at a time, from
    /// [ITEMS_BATCH_FIRST] items doubling up to [ITEMS_BATCH] each way, a chunk taken once per batch whatever the
    /// cache keeps: taking a few items pays for a few.
    pub fn iter_items(&self, ordinals: Range<u64>) -> impl DoubleEndedIterator<Item = Result<EventItem, StoreError>> + '_ {
        self.items_iter(ordinals)
    }

    pub(super) fn items_iter(&self, ordinals: Range<u64>) -> ItemsIter<'_, 'a> {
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

    /// Items `from..to` of the chunk of entry `e`, parsed as `c`, which holds them all, decoded into `out` in order.
    fn decode_run(e: &Entry, c: &Parsed, from: u64, to: u64, out: &mut VecDeque<EventItem>) {
        crate::read_times::parse(c.0.marks(), || (Self::decode_run_untimed(e, c, from, to, out), to - from));
    }

    /// [Self::decode_run] without counting its time.
    fn decode_run_untimed(e: &Entry, c: &Parsed, from: u64, to: u64, out: &mut VecDeque<EventItem>) {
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
    /// item is held there. Aligned blocks of `2048 << j` items whose summaries the directory holds whole are taken from it, the
    /// largest that fits at each place, so a range takes at most two blocks of each size; stretches its [LeafNode]s
    /// cover whole come from them, the rest from group headers and the group flag ORs where a whole group is inside,
    /// then item by item. [Self::pieces_taken] counts the blocks, nodes and stretches taken.
    ///
    /// What it says of a chunk depends only on what reads found out about that chunk so far, never on the range: a
    /// chunk any read found damaged gives its damage (the first such chunk's in the range), however the range
    /// covers it. A chunk under whole nodes that no read checked yet is taken from the nodes unread and counted in
    /// [EventSummary::unread] ([ChunkChecks::Overview]), or checked first ([ChunkChecks::Strict]). It reads only
    /// chunks holding the range's items in its two end leaf blocks, at most [LEAF_ITEMS] items an end, never a chunk
    /// between, and the summary is exact. Chunks smaller than a leaf block make that more chunks: up to 8 an end at
    /// 256 items a chunk.
    pub fn node(&self, ordinals: Range<u64>) -> Result<Option<EventSummary>, StoreError> {
        self.summed(ordinals, false)
    }

    /// Where items `ordinals` start and end: [Self::node] with flags that may lack some items'. A chunk whose items are all
    /// in `ordinals` is taken from its index entry, which states its first start, last start and latest end, where
    /// neither a block nor a leaf node of the item tree covers it: only a chunk that `ordinals` cut is read. What a
    /// lane cuts its cells by, so a track of many small chunks is not read whole for them.
    ///
    /// An entry is its chunk's head as the writer indexed it. A chunk whose head says otherwise is found by the first
    /// read of it, as one taken from a leaf node is.
    pub fn node_extent(&self, ordinals: Range<u64>) -> Result<Option<EventSummary>, StoreError> {
        self.summed(ordinals, true)
    }

    /// [Self::node]; with `by_entry` as [Self::node_extent].
    fn summed(&self, ordinals: Range<u64>, by_entry: bool) -> Result<Option<EventSummary>, StoreError> {
        let chunks = self.chunks_in(&ordinals)?;
        self.judge(chunks.clone())?;
        let mut acc: Option<EventNode> = None;
        self.pieces(ordinals, (None, by_entry), |piece| {
            let n = match piece {
                Piece::Node(summary) | Piece::Items(summary) => summary,
                Piece::Unknown(_) => unreachable!("a summary without a cut takes every stretch"),
            };
            match acc.as_mut() {
                Some(a) => a.merge(&n),
                None => acc = Some(n),
            }
            ControlFlow::Continue(())
        })?;
        // counted after the reads: a chunk whose items this call read is checked; one taken from leaf nodes or from its
        // sums kept apart is not
        let unread = self.dir.unverified(chunks)?;
        let unread = u32::try_from(unread).unwrap_or(u32::MAX);
        Ok(acc.map(|n| EventSummary { unread, ..EventSummary::from(n) }))
    }

    /// Whether the items held in `ordinals` start and end within less than `window` ticks of the first one's start:
    /// None when none is held. What [Segments](super::Segments) decides where to cut by: read as [Self::node] reads,
    /// stopping once the answer is known, without judging the chunks first, and taking blocks and leaf nodes whatever
    /// reads found of their chunks, so where a cut falls never depends on what was read before.
    pub(super) fn narrower(&self, ordinals: Range<u64>, window: u64, may: &MayRead<'_>) -> Result<Option<bool>, StoreError> {
        let mut acc: Option<EventNode> = None;
        let mut wide = false;
        self.pieces(ordinals, (Some(may), false), |piece| {
            let n = match piece {
                Piece::Node(summary) | Piece::Items(summary) => summary,
                Piece::Unknown(_) => {
                    wide = true;
                    return ControlFlow::Break(());
                }
            };
            let a = match acc.as_mut() {
                Some(a) => {
                    a.merge(&n);
                    a
                }
                None => acc.insert(n),
            };
            wide = !narrow(a, window);
            if wide { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
        })?;
        Ok(acc.map(|_| !wide).or(wide.then_some(false)))
    }

    /// The summary of items `ordinals` from the blocks and leaf nodes over them, taken as [Self::narrower] takes them
    /// whatever reads found of their chunks, no chunk read or judged, with the chunks no read checked counted unread;
    /// None when a stretch of them has none.
    pub(super) fn taken(&self, ordinals: Range<u64>) -> Result<Option<EventSummary>, StoreError> {
        let mut acc: Option<EventNode> = None;
        let mut whole = true;
        self.pieces(ordinals.clone(), (Some(&|_| Ok(false)), false), |piece| {
            let n = match piece {
                Piece::Node(summary) | Piece::Items(summary) => summary,
                Piece::Unknown(_) => {
                    whole = false;
                    return ControlFlow::Break(());
                }
            };
            match acc.as_mut() {
                Some(a) => a.merge(&n),
                None => acc = Some(n),
            }
            ControlFlow::Continue(())
        })?;
        let unread = u32::try_from(self.dir.unverified(self.chunks_in(&ordinals)?)?).unwrap_or(u32::MAX);
        Ok(acc.filter(|_| whole).map(|n| EventSummary { unread, ..EventSummary::from(n) }))
    }

    /// Call `f` with the summaries of items `ordinals`, in order, a stretch at a time: the largest whole block of the
    /// directory's [Pyramid](super::pyramid::Pyramid) at each place, else the leaf node there, else the items up to
    /// the next node, merged from the chunk's group headers or item by item. Blocks and nodes over a chunk a read
    /// found bad are passed over, their items read, unless `cut`: then a stretch of items in a chunk `cut` may not read
    /// is [Piece::Unknown]. With `by_entry` a whole chunk among the items is taken from its index entry, without flags.
    /// Stops when `f` breaks.
    fn pieces(
        &self,
        ordinals: Range<u64>,
        (cut, by_entry): (Option<&MayRead<'_>>, bool),
        mut f: impl FnMut(Piece) -> ControlFlow<()>,
    ) -> Result<(), StoreError> {
        let end = ordinals.end;
        // items before `at` given, the next stretch looked for from `p`
        let (mut at, mut p) = (ordinals.start, ordinals.start);
        let items = |from: u64, to: u64, f: &mut dyn FnMut(Piece) -> ControlFlow<()>| -> Result<ControlFlow<()>, StoreError> {
            if let Some(may) = cut {
                for ci in self.chunks_in(&(from..to))? {
                    if !may(ci)? {
                        return Ok(f(Piece::Unknown(from..to)));
                    }
                }
            }
            let mut acc: Option<EventNode> = None;
            self.node_items(from..to, by_entry, &mut |n| match acc.as_mut() {
                Some(a) => a.merge(&n),
                None => acc = Some(n),
            })?;
            Ok(acc.map_or(ControlFlow::Continue(()), |n| f(Piece::Items(n))))
        };
        while p < end {
            let found = match self.whole_block(p, end, cut.is_some())? {
                Some((len, summary)) => Some((p, p + len, summary)),
                None => match self.dir.nodes().from(p).next() {
                    // nodes that the directory kept end below u64::MAX
                    Some(n) if n.first_item + n.items <= end => {
                        let span = n.first_item..n.first_item + n.items;
                        // the directory keeps a node only where its chunks hold all of its items; a salvaged chunk is read
                        if cut.is_none() && self.over_bad(&span)? {
                            p = span.end;
                            continue;
                        }
                        Some((span.start, span.end, n.summary.into()))
                    }
                    _ => None,
                },
            };
            let Some((from, to, summary)) = found else { break };
            self.pieces.fetch_add(1, Ordering::Relaxed);
            if at < from && items(at, from, &mut f)?.is_break() {
                return Ok(());
            }
            if f(Piece::Node(summary)).is_break() {
                return Ok(());
            }
            (at, p) = (to, to);
        }
        if at < end {
            self.pieces.fetch_add(1, Ordering::Relaxed);
            return items(at, end, &mut f).map(|_stopped| ());
        }
        Ok(())
    }

    /// The largest block of the directory's pyramid starting at `p` and ending at or before `end` that is whole and
    /// over no chunk a read found bad: its length, summary and chunks.
    fn whole_block(&self, p: u64, end: u64, cut: bool) -> Result<Option<(u64, EventNode)>, StoreError> {
        let pyramid = self.dir.nodes().pyramid();
        let fits = u64::BITS - 1 - (end - p).leading_zeros();
        let top = p.trailing_zeros().min(fits);
        for j in (0..pyramid.levels()).rev().filter(|j| level_shift(*j) <= top) {
            let Some(summary) = pyramid.whole(j, p) else { continue };
            let len = 1u64 << level_shift(j);
            if cut || !self.over_bad(&(p..p + len))? {
                return Ok(Some((len, summary)));
            }
        }
        Ok(None)
    }

    /// Whether a chunk holding items `ordinals` was found failed, salvaged or damaged.
    fn over_bad(&self, ordinals: &Range<u64>) -> Result<bool, StoreError> {
        Ok(self.dir.verdicts().any_bad() && self.dir.first_bad(self.chunks_in(ordinals)?)?.is_some())
    }

    /// Summary pieces taken so far by summaries of these reads: blocks, leaf nodes and stretches of items, each
    /// one; what bounds a summary's cost.
    pub fn pieces_taken(&self) -> usize {
        self.pieces.load(Ordering::Relaxed)
    }

    /// Check now the blocks of the chunks holding items `ordinals`, without decoding items, and record what was
    /// found, for every reads over the directory: the pass a user asks for. Each chunk whose verdict doesn't answer
    /// damage already is read again from its backing, an intact one too, whatever copy a cache keeps: one that no
    /// longer reads moves forward to failed (damaged in a salvaging read). [ChunkChecks::Strict] differs: it checks
    /// only the chunks no read checked yet. An error of the source (a file that won't open) stops it.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: each chunk index names a chunk of the directory.
    pub fn verify(&self, ordinals: Range<u64>) -> Result<Verified, StoreError> {
        let chunks = self.chunks_in(&ordinals)?;
        let mut checked = 0;
        for ci in chunks.clone() {
            if self.located(ci)?.get().answer(self.salvage) == Answer::Read {
                self.check_only(ci, true)?;
                checked += 1;
            }
        }
        let mut damaged = Vec::new();
        let mut at = chunks.start;
        while let Some(ci) = self.first_unreadable(at..chunks.end)? {
            damaged.push(self.located(ci)?.entry.damage());
            at = ci + 1;
        }
        Ok(Verified { checked, damaged })
    }

    /// Chunk `ci`'s items for a cut: read through the one check, and false when it does not read; the open items
    /// ([Self::open_part]) always read.
    pub(super) fn try_read(&self, ci: usize) -> Result<bool, StoreError> {
        if ci >= self.dir.len() {
            return Ok(true);
        }
        match self.timed(ci) {
            Ok(_) => Ok(true),
            Err(StoreError::Damaged(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// The open items as one more chunk of the directory, numbered past the last, for a cut: the chunk they are
    /// sealed into holds them; its index and the ordinals it holds, none when there are no open items. A cut takes
    /// them whole as it takes a sealed chunk's leaf nodes, and their items one by one as it takes that chunk's.
    pub(super) fn open_part(&self) -> (usize, Range<u64>) {
        (self.dir.len(), self.open_first..self.open_end)
    }

    /// Call `f` with each chunk holding items `ordinals`, in order, and the part of `ordinals` it holds: each group
    /// looked up once, none where `near` holds the first item. The walk lends each chunk found, copying none.
    pub(super) fn each_chunk_span<'s>(
        &'s self,
        ordinals: &Range<u64>,
        near: Option<&Located<'s>>,
        mut f: impl FnMut(&Located<'s>, Range<u64>) -> Result<(), StoreError>,
    ) -> Result<(), StoreError> {
        let (from, to) = (ordinals.start, ordinals.end);
        if from >= to {
            return Ok(());
        }
        let mut at = match near.filter(|c| c.holds(from)) {
            Some(c) => Some(c.clone()),
            None => self.dir.locate_ending_after(from)?,
        };
        while let Some(c) = at.as_ref().filter(|c| c.entry.first_item < to) {
            f(c, c.entry.first_item.max(from)..c.entry.end_item().min(to))?;
            at = self.dir.next_located(c)?;
        }
        Ok(())
    }

    /// Call `f` with the times of chunk `ci`'s items in each ordinal-aligned block of `1 << shift` items ([GROUP] or
    /// 16) with ordinals in `blocks`, from the sums its parsed form keeps, and the block's first ordinal; the
    /// chunk read through the one check if it is not held. False when it keeps none for this numbering, where a
    /// caller reads the items.
    pub(super) fn block_sums(
        &self,
        c: &Located<'_>,
        shift: u32,
        blocks: Range<u64>,
        mut f: impl FnMut(u64, GroupSum),
    ) -> Result<bool, StoreError> {
        let e = c.entry;
        let first = e.first_item >> shift;
        let from = (blocks.start >> shift).max(first);
        let to = blocks.end.min(e.end_item()).div_ceil(1 << shift);
        let at = |b: u64| usize::try_from(b - first).expect("a block of a chunk in memory");
        let mut give = |sums: &[GroupSum]| {
            for (k, sum) in sums.iter().enumerate().take(at(to.max(from))).skip(at(from)) {
                f((first + k as u64) << shift, *sum);
            }
        };
        // blocks of 128 from the sums kept apart: no body read
        if 1 << shift == GROUP
            && let Some(kept) = self.kept_sums_at(c)?
        {
            give(&kept.groups);
            return Ok(true);
        }
        let held = self.timed_at(c)?;
        let Some(sums) = held.block_sums(e.first_item) else {
            return Ok(false);
        };
        give(sums.of(shift));
        Ok(true)
    }

    /// The sums kept apart of chunk `ci`'s blocks of 128 items, served while its verdict answers items: its damage once
    /// a read found it bad, as its body would give. Strict checks read a chunk no read checked whole yet first, as
    /// they do under leaf nodes: None for one. None for the open items.
    fn kept_sums(&self, ci: usize) -> Result<Option<Arc<ChunkSums>>, StoreError> {
        if ci >= self.dir.len() {
            return Ok(None);
        }
        self.kept_sums_at(&self.located(ci)?)
    }

    /// [Self::kept_sums] of chunk `c`.
    fn kept_sums_at(&self, c: &Located<'_>) -> Result<Option<Arc<ChunkSums>>, StoreError> {
        let ci = c.i;
        if self.checks() == ChunkChecks::Strict && !c.get().checked_whole() {
            return Ok(None);
        }
        let slot = self.sums.slot(ci);
        let kept = if let Some(k) = slot.get() {
            Arc::clone(k)
        } else {
            let Some(k) = c.group_sums() else { return Ok(None) };
            let mut new = false;
            let kept = Arc::clone(slot.get_or_init(|| {
                new = true;
                k
            }));
            if new {
                self.sums.kept(ci);
                self.sums_bytes.fetch_add(kept.bytes(), Ordering::Relaxed);
            }
            kept
        };
        self.readable_at(c)?;
        Ok(Some(kept))
    }

    /// The chunks holding items `ordinals`.
    pub(super) fn chunks_in(&self, ordinals: &Range<u64>) -> Result<Range<usize>, StoreError> {
        Ok(self.chunks_over(ordinals)?.0)
    }

    /// Check each chunk of `chunks` no read checked whole yet, and for a salvaging read each one failed that no
    /// salvage tried, keeping none; the number checked.
    fn check_unverified(&self, chunks: Range<usize>) -> Result<usize, StoreError> {
        let mut checked = 0;
        let mut at = chunks.start;
        while let Some(ci) = self.dir.first_unchecked_whole(at..chunks.end)? {
            self.check_only(ci, false)?;
            checked += 1;
            at = ci + 1;
        }
        if self.salvage && self.dir.verdicts().any_bad() {
            for ci in chunks {
                if self.located(ci)?.get() == Verdict::Failed {
                    self.check_only(ci, false)?;
                    checked += 1;
                }
            }
        }
        Ok(checked)
    }

    /// The first chunk of `chunks` whose verdict answers damage to these reads, as a summary over it takes it: a
    /// pruned chunk's entry and leaf nodes hold, only its items are gone, which [Self::chunk] refuses.
    fn first_unreadable(&self, chunks: Range<usize>) -> Result<Option<usize>, StoreError> {
        self.dir.first_unreadable(chunks, self.salvage)
    }

    /// The edge of the directory's [LeafNode] holding `ordinal` nearer to it, its first item on a tie; `ordinal`
    /// itself where no node holds it. Ranges between such edges are read by [Self::node] without touching a chunk:
    /// what a zoomed-out view takes for its slices' edges.
    pub fn leaf_edge(&self, ordinal: u64) -> u64 {
        let Some(n) = self.dir.nodes().holding(ordinal) else {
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

    /// Merge items `ordinals`, held or open, into a node with `merge`, in order: whole groups from their headers. With
    /// `by_entry` a chunk they hold whole is merged from its index entry, unread, without flags.
    fn node_items(&self, ordinals: Range<u64>, by_entry: bool, merge: &mut impl FnMut(EventNode)) -> Result<(), StoreError> {
        if ordinals.is_empty() {
            return Ok(());
        }
        let mut buf = [0i64; GROUP];
        for ci in self.dir.ending_after(ordinals.start)?.. {
            let Some(e) = self.dir.entry(ci)? else { break };
            if e.first_item >= ordinals.end {
                break;
            }
            let from = (ordinals.start.max(e.first_item) - e.first_item) as usize;
            let to = (ordinals.end.min(e.end_item()) - e.first_item) as usize;
            // whole blocks of 128 of the chunk, ordinal-aligned or its own ends: from the sums kept apart, no body read
            let aligned = |o: usize| o == 0 || o as u64 == e.count || (e.first_item + o as u64).is_multiple_of(GROUP as u64);
            if aligned(from)
                && aligned(to)
                && let Some(kept) = self.kept_sums(ci)?
            {
                let (g0, g_from, g_to) = (
                    e.first_item / GROUP as u64,
                    (e.first_item + from as u64) / GROUP as u64,
                    (e.first_item + to as u64).div_ceil(GROUP as u64),
                );
                for sum in kept.groups.iter().take((g_to - g0) as usize).skip((g_from - g0) as usize).filter(|s| s.count > 0) {
                    merge(EventNode {
                        first_tick: sum.first,
                        last_tick: sum.last,
                        flags: sum.flags,
                        latest_end: sum.latest_end,
                    });
                }
                continue;
            }
            // a salvaged chunk may hold fewer items than its entry says
            if by_entry && !self.salvage && from == 0 && to as u64 == e.count && e.count > 0 {
                merge(EventNode {
                    first_tick: e.first_tick,
                    last_tick: e.last_tick,
                    flags: 0,
                    latest_end: e.latest_end.max(e.last_tick),
                });
                continue;
            }
            // the head's count equals the entry's: `to` is within the chunk
            let c = self.timed(ci)?;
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
                    let latest_end = if let Ends::Absent = t.ends() {
                        last
                    } else {
                        let n = t.decode_group_ends(g, &mut buf);
                        buf.iter().take(n).copied().max().unwrap_or(i64::MIN)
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
            if let Some(t) = self.open.times(at, o)? {
                merge(EventNode::item(t.start, t.end, t.flags));
            }
        }
        Ok(())
    }
}

#[inline]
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
    /// A buffer holding no group.
    fn new() -> Self {
        Self {
            first: 0,
            n: 0,
            starts: [0; GROUP],
            ends: [0; GROUP],
            flags: [0; GROUP],
        }
    }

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
pub struct ItemsIter<'r, 'a> {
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
    /// The chunk the last batch from the front, and from the back, took, held for the next: a chunk the cache let
    /// go is parsed once per walk, not once per batch
    fchunk: Option<HeldChunk<'r, Parsed>>,
    bchunk: Option<HeldChunk<'r, Parsed>>,
}

impl ItemsIter<'_, '_> {
    /// Whether the items `chunk` gave and a queue holds still read: a chunk found bad while its items wait gives
    /// its damage, not them.
    fn ask(&self, chunk: Option<&HeldChunk<'_, Parsed>>) -> Result<(), StoreError> {
        chunk.map_or(Ok(()), |(c, _)| self.reads.readable_at(c))
    }

    /// A chunk that doesn't read ends the walk both ways.
    #[expect(clippy::unnecessary_wraps, reason = "gives what `next` and `next_back` return")]
    fn fail(&mut self, e: StoreError) -> Option<Result<EventItem, StoreError>> {
        self.front = self.back;
        self.fq.clear();
        self.bq.clear();
        Some(Err(e))
    }
}

// the open items' path is a few loads and an allocation an item: inlined, or each call costs as much again (CORE-82)
impl Iterator for ItemsIter<'_, '_> {
    type Item = Result<EventItem, StoreError>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        if !self.fq.is_empty() {
            if let Err(e) = self.ask(self.fchunk.as_ref()) {
                return self.fail(e);
            }
            return self.fq.pop_front().map(Ok);
        }
        let r = self.reads;
        let held = match r.next_held_in(self.front, self.fchunk.as_ref()) {
            Ok(o) => o,
            Err(e) => return self.fail(e),
        };
        let Some(o) = held.filter(|o| *o < self.back) else {
            self.front = self.back;
            if !self.bq.is_empty()
                && let Err(e) = self.ask(self.bchunk.as_ref())
            {
                return self.fail(e);
            }
            return self.bq.pop_front().map(Ok);
        };
        if let Some(at) = r.open_index(o) {
            self.front = o + 1;
            return match r.open_item(at, o) {
                Ok(i) => Some(Ok(i)),
                Err(e) => self.fail(e),
            };
        }
        // a held chunk gives what its verdict answers now, each batch
        if let Err(e) = r.hold(o, &mut self.fchunk, |c| r.chunk_at(c)) {
            return self.fail(e);
        }
        let (at, c) = self.fchunk.as_ref().expect("held above");
        let to = at.entry.end_item().min(self.back).min(o.saturating_add(self.fbatch));
        self.fbatch = (self.fbatch * 2).min(ITEMS_BATCH);
        EventReads::decode_run(&at.entry, c, o, to, &mut self.fq);
        self.front = to;
        self.fq.pop_front().map(Ok)
    }
}

impl DoubleEndedIterator for ItemsIter<'_, '_> {
    #[inline]
    fn next_back(&mut self) -> Option<Self::Item> {
        if !self.bq.is_empty() {
            if let Err(e) = self.ask(self.bchunk.as_ref()) {
                return self.fail(e);
            }
            return self.bq.pop_back().map(Ok);
        }
        let r = self.reads;
        let held = match r.prev_held_in(self.back, self.bchunk.as_ref()) {
            Ok(o) => o,
            Err(e) => return self.fail(e),
        };
        let Some(o) = held.filter(|o| *o >= self.front) else {
            self.back = self.front;
            if !self.fq.is_empty()
                && let Err(e) = self.ask(self.fchunk.as_ref())
            {
                return self.fail(e);
            }
            return self.fq.pop_back().map(Ok);
        };
        if let Some(at) = r.open_index(o) {
            self.back = o;
            return match r.open_item(at, o) {
                Ok(i) => Some(Ok(i)),
                Err(e) => self.fail(e),
            };
        }
        if let Err(e) = r.hold(o, &mut self.bchunk, |c| r.chunk_at(c)) {
            return self.fail(e);
        }
        let (at, c) = self.bchunk.as_ref().expect("held above");
        let from = at.entry.first_item.max(self.front).max((o + 1).saturating_sub(self.bbatch));
        self.bbatch = (self.bbatch * 2).min(ITEMS_BATCH);
        EventReads::decode_run(&at.entry, c, from, o + 1, &mut self.bq);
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
    /// The chunk the front and the back last decoded from, and its place: taken once, whatever the cache keeps
    fchunk: Option<HeldChunk<'r, Timed>>,
    bchunk: Option<HeldChunk<'r, Timed>>,
}

impl<'r> TimesIter<'r, '_> {
    /// Decode the group holding `ordinal`, which a chunk holds, into `buf`, taking its chunk into `chunk` unless it
    /// holds it already.
    fn load(&self, ordinal: u64, b: &mut GroupBuf, chunk: &mut Option<HeldChunk<'r, Timed>>) -> Result<(), StoreError> {
        let r = self.reads;
        // a held chunk gives what its verdict answers now, each group
        r.hold(ordinal, chunk, |c| r.timed_at(c))?;
        let (at, c) = chunk.as_ref().expect("taken above");
        let e = &at.entry;
        let t = c.times();
        let g = (ordinal - e.first_item) as usize / GROUP;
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
            return Ok(r.open.times(at, o)?.expect("at is an open item"));
        }
        let (mut buf, mut chunk) = if front {
            (self.fbuf.take(), self.fchunk.take())
        } else {
            (self.bbuf.take(), self.bchunk.take())
        };
        let out = if buf.as_ref().is_some_and(|b| b.holds(o)) {
            Ok(())
        } else {
            self.load(o, buf.get_or_insert_with(|| Box::new(GroupBuf::new())), &mut chunk)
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
        let held = match self.reads.next_held_in(self.front, self.fchunk.as_ref()) {
            Ok(o) => o,
            Err(e) => {
                // an index that doesn't read ends the walk
                self.front = self.back;
                return Some(Err(e));
            }
        };
        let Some(o) = held.filter(|o| *o < self.back) else {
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
        let held = match self.reads.prev_held_in(self.back, self.bchunk.as_ref()) {
            Ok(o) => o,
            Err(e) => {
                self.back = self.front;
                return Some(Err(e));
            }
        };
        let Some(o) = held.filter(|o| *o >= self.front) else {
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
mod tests;

#[cfg(test)]
mod paged_tests;

#[cfg(test)]
mod facts_tests;

#[cfg(test)]
mod extent_tests;
