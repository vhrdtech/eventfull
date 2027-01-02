//! A state track's puts, listed by the pieces' index entries and read on demand (TL-194).
//!
//! A closed piece's index lists each state track's puts in a list of its own, in pages whose rows state their puts'
//! ticks. An open reads none of those pages: a whole piece's are kept unread ([PagedPuts]). A piece whose index lists a
//! lost block or covers only part of it, or whose block of definitions doesn't read, has its puts listed at open from
//! their entries, each lost one known; so has a piece a scan read. A put found by a walk (a salvage, the piece a
//! refresh walks on) holds its item, as the walk read it.
//!
//! [ChainReader::state_at] reads the pages whose rows may hold the put in force, the newest tick first, then the block
//! of that put; the pages and blocks read are kept, up to [STATE_PAGES_BYTES_MAX] and [STATE_BLOCKS_BYTES_MAX]. Where
//! a put of the chain is known lost or not known, it orders every put of the track instead, as [ChainReader::items]
//! and [ChainReader::event_reads] do: their pages are read on first need and kept until the puts change. A block that
//! doesn't read, or that holds no record its entry names, is damage from then on ([ChainReader::damage]): its puts are
//! lost, and the answer is the one an open that read every block gives. A page that doesn't read is damage, and no
//! state of the chain is whole from then on. [ChainReader::items] and [ChainReader::event_reads] take a track's items
//! as a [StatePart]: their times from the entries, each payload read when a read reaches its item, so a lane's first
//! look reads the blocks of the items it shows. [ChainReader::state_records] reads every block of the track's puts.
//!
//! What a reader makes of a track's puts (its whole list, its order by start, its pages by tick) is extended by the
//! puts a refresh adds after the last in chain order, in shared segments ([PutList], [Placed]): a refresh costs the
//! puts it added and the items whose place they changed. Any other change of the puts makes them again.

use super::shared_pages::{is_sound, read_entries};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::{Arc, MutexGuard};

use eventfull_core::TrackId;
use eventfull_time::{Tick, TickSpan};
use ww_tape::index::IndexEntry;
use ww_tape::{Block, ByteSource, IndexPage, ItemHash, KeyId, KeyedItem, ReadError, RecordTrack, Slot};

use super::chunk_list::page_bytes_damage;
use super::events::{Clustered, LoadStarts};
use super::segmented::Segmented;
use super::state_ordinals::{ClusterItems, StateClusters};
use super::{ChainReader, Damage, EventItem, StateAt, StateValue, source_err, state_number};
use crate::error::StoreError;
use crate::held_bytes::{of_list, of_map_with, shared};
use crate::sources::PieceSources;

/// Bytes of the blocks of puts a reader keeps decoded, the least recently used let go past it.
pub(crate) const STATE_BLOCKS_BYTES_MAX: usize = 4 << 20;

/// Bytes of the clusters of a state track's items a reader keeps read ([super::state_ordinals]).
pub(crate) const STATE_CLUSTERS_BYTES_MAX: usize = 4 << 20;

/// Bytes of the pages of puts' index entries a reader keeps, the least recently used let go past it: 16 Ki entries.
pub(crate) const STATE_PAGES_BYTES_MAX: usize = 1 << 20;

/// Bytes a decoded record costs beside its item.
const RECORD_OVERHEAD_BYTES: usize = 64;

/// Puts by their place: a track's [PutList], or a cluster's puts.
pub(super) trait Puts {
    /// The put at place `k`, None past the last.
    fn put(&self, k: usize) -> Option<&Put>;

    /// The put at place `k`, which a caller found in an order of these puts.
    fn nth(&self, k: usize) -> &Put {
        self.put(k).expect("an order names puts of the track")
    }
}

impl Puts for [Put] {
    fn put(&self, k: usize) -> Option<&Put> {
        self.get(k)
    }
}

impl Puts for PutList {
    fn put(&self, k: usize) -> Option<&Put> {
        self.get(k)
    }
}

/// Puts a segment of a [PutList] holds.
const PUTS_SEGMENT: usize = 1024;

/// Items a segment of a [Placed] holds: a lane's reads take a state track's starts a segment at a time.
const PLACED_SEGMENT: usize = 4096;

/// A state track's puts in chain order, in shared segments: a copy shares them, and a put added copies only the last.
pub(super) type PutList = Segmented<Put, PUTS_SEGMENT>;

/// Puts as (tick, place in a track's puts), in order of tick, then place, in shared segments.
type Placed = Segmented<(i64, usize), PLACED_SEGMENT>;

/// Place `new`, puts after every one `items` places, into `items` in order of tick: those of `items` from the first
/// tick of `new` on are placed again after the others. The number of items placed.
fn place(items: &mut Placed, mut new: Vec<(i64, usize)>) -> usize {
    // places ascend: sorted by tick alone, the order of each tick stays
    new.sort_by_key(|(tick, _)| *tick);
    let Some(&(first, _)) = new.first() else { return 0 };
    let from = items.partition_point(|(tick, _)| *tick <= first);
    let mut tail: Vec<(i64, usize)> = items.iter_from(from).copied().collect();
    items.truncate(from);
    // those of `items` come first at each tick: their places are below the new ones
    tail.extend(new);
    tail.sort_by_key(|(tick, _)| *tick);
    let placed = tail.len();
    for t in tail {
        items.push(t);
    }
    placed
}

/// Where a block of puts is: its source, its offset in the source and its length.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct BlockAt {
    source: usize,
    offset: u64,
    len: u32,
}

/// Where the blocks of puts read in one go may end, from the first one's start.
const STATE_SPAN_BYTES_MAX: u64 = 1 << 20;

/// Bytes of other blocks between two blocks of puts read in one go, at most.
const STATE_GAP_BYTES_MAX: u64 = 4096;

/// The puts named by `ks` from place `i` on whose blocks lie close after `first`, the block of put `ks[i]`, in one
/// source: the end of the run in `ks`, and where its last block ends.
fn near_blocks(puts: &(impl Puts + ?Sized), ks: &[usize], i: usize, first: BlockAt) -> (usize, u64) {
    let mut to = first.offset + u64::from(first.len);
    let mut end = i + 1;
    while let Some(Put { at: PutAt::Block(b), .. }) = ks.get(end).and_then(|k| puts.put(*k)) {
        let b_end = b.offset + u64::from(b.len);
        if b.source != first.source
            || b.offset < first.offset
            || b.offset > to + STATE_GAP_BYTES_MAX
            || b_end - first.offset > STATE_SPAN_BYTES_MAX
        {
            break;
        }
        to = to.max(b_end);
        end += 1;
    }
    (end, to)
}

/// Where a put's item is.
#[derive(Debug, Clone)]
pub(super) enum PutAt {
    /// Taken from a walked block
    Held(Arc<[u8]>),
    /// In a block of puts, not read at open
    Block(BlockAt),
    /// In a block the piece's index lists as lost
    Lost,
}

/// A put of a state track, in chain order.
#[derive(Debug, Clone)]
pub(super) struct Put {
    pub(super) tick: i64,
    pub(super) hash: ItemHash,
    /// The number of the piece it is in
    pub(super) piece: usize,
    pub(super) at: PutAt,
    /// The key of a keyed state track's put; None for a plain state track's, or a keyed record whose key doesn't read
    pub(super) key: Option<KeyId>,
}

impl Put {
    /// Where its block is in its source; 0 for a put whose block is not read.
    pub(super) fn offset(&self) -> u64 {
        match self.at {
            PutAt::Block(b) => b.offset,
            PutAt::Held(_) | PutAt::Lost => 0,
        }
    }
}

/// The entries of a page of puts, None when it doesn't read.
type PageRead = Result<Option<Arc<Vec<IndexEntry>>>, StoreError>;

/// The state track and the put index entry `e` lists, of piece number `piece` starting at byte `start` of source
/// `source`; `lost` when the piece's index lists its block as lost. None for an entry of no put.
pub(super) fn put_of(e: &IndexEntry, (piece, source, start): (usize, usize, u64), lost: bool) -> Option<(u32, Put)> {
    let s = e.state()?;
    let (track, key) = match s.slot {
        Slot::State { track } => (track, None),
        Slot::Keyed { track, key } => (track, Some(key)),
        _ => return None,
    };
    let at = if lost {
        PutAt::Lost
    } else {
        PutAt::Block(BlockAt { source, offset: start.saturating_add(e.offset), len: e.len })
    };
    Some((track.get(), Put { tick: s.ticks, hash: s.hash, piece, at, key }))
}

/// A whole closed piece's pages of one state track's puts, their entries unread.
#[derive(Debug)]
pub(crate) struct PagedPuts {
    /// The piece's number in the reader, its source and where the piece starts in it
    pub(super) piece: usize,
    pub(super) source: usize,
    pub(super) start: u64,
    /// In file order
    pub(super) pages: Vec<IndexPage>,
}

/// The puts of every state track a reader reads, by track number, in chain order: those listed one by one, and the
/// pages of whole closed pieces. A piece's puts are listed or paged, never both.
#[derive(Debug, Default, Clone)]
pub(crate) struct StatePuts {
    /// Shared with the [StatePart]s made of them
    tracks: BTreeMap<u32, PutList>,
    /// In piece order
    paged: BTreeMap<u32, Vec<Arc<PagedPuts>>>,
    /// Part of the chain whose state records are not known (a piece's index doesn't read or doesn't cover all of
    /// it, a salvage walk skipped bytes): any state may be missing
    pub(crate) unknown: bool,
    /// Changes with every change of the puts
    stamp: u64,
    /// Changes with every change of the puts but puts added after the last of their track in chain order: what a
    /// reader made of them before is made again, where else it is extended
    reset: u64,
}

impl StatePuts {
    /// About how many bytes the puts listed and the pages take.
    pub(crate) fn held_bytes(&self) -> usize {
        let of_piece = |p: &Arc<PagedPuts>| shared::<PagedPuts>(of_list(&p.pages));
        let paged = of_map_with(&self.paged, |pieces| of_list(pieces) + pieces.iter().map(of_piece).sum::<usize>());
        of_map_with(&self.tracks, Segmented::held_bytes) + paged
    }

    /// Take the put index entry `e` lists, of piece number `piece` starting at byte `start` of source `source`, when
    /// it is a record of a state track `reads` names; `lost` when the piece's index lists its block as lost.
    pub(crate) fn listed(&mut self, at: (usize, usize, u64), e: &IndexEntry, lost: bool, reads: impl Fn(u32) -> bool) {
        let Some((number, put)) = put_of(e, at, lost) else { return };
        if reads(number) {
            self.push(number, put);
        }
    }

    /// Add `put` to track `number`'s puts listed: after the last in chain order unless a piece paged comes after it.
    fn push(&mut self, number: u32, put: Put) {
        if self.paged.get(&number).and_then(|p| p.last()).is_some_and(|p| p.piece > put.piece) {
            self.reset += 1;
        }
        self.tracks.entry(number).or_default().push(put);
        self.stamp += 1;
    }

    /// Take the pages `pages` of the puts of the state tracks `reads` names, of whole closed piece number `piece`
    /// starting at byte `start` of source `source`, unread.
    pub(crate) fn paged(&mut self, (piece, source, start): (usize, usize, u64), pages: &[IndexPage], reads: impl Fn(u32) -> bool) {
        let mut by_track: BTreeMap<u32, Vec<IndexPage>> = BTreeMap::new();
        for p in pages.iter().filter(|p| reads(p.key.state_track)) {
            by_track.entry(p.key.state_track).or_default().push(*p);
        }
        for (number, pages) in by_track {
            let after = |p: Option<usize>| p.is_none_or(|p| p < piece);
            if !after(self.tracks.get(&number).and_then(|t| t.last()).map(|p| p.piece))
                || !after(self.paged.get(&number).and_then(|p| p.last()).map(|p| p.piece))
            {
                self.reset += 1;
            }
            self.paged.entry(number).or_default().push(Arc::new(PagedPuts { piece, source, start, pages }));
            self.stamp += 1;
        }
    }

    /// Take a put of track `number` at `tick` of piece number `piece`, its item `item` read by a walk; `keyed` when the
    /// track is a keyed state track.
    pub(crate) fn held(&mut self, number: u32, tick: i64, item: &[u8], (piece, keyed): (usize, bool)) {
        let put = Put {
            tick,
            hash: ItemHash::of(item),
            piece,
            at: PutAt::Held(Arc::from(item)),
            key: keyed.then(|| KeyedItem::read(item).ok()?.id()).flatten(),
        };
        self.push(number, put);
    }

    /// Whether the chain lost a put, by the indexes, or has puts not known at all.
    pub(crate) fn any_lost(&self) -> bool {
        self.unknown || self.tracks.values().flat_map(|p| p.iter_from(0)).any(|p| matches!(p.at, PutAt::Lost))
    }

    /// The puts listed and the pieces paged of each track, by number.
    pub(crate) fn counts(&self) -> BTreeMap<u32, (usize, usize)> {
        let mut out: BTreeMap<u32, (usize, usize)> = self.tracks.iter().map(|(n, p)| (*n, (p.len(), 0))).collect();
        for (n, p) in &self.paged {
            out.entry(*n).or_default().1 = p.len();
        }
        out
    }

    /// Keep the first `counts` puts listed and pieces paged of each track ([Self::counts]), none of those it doesn't
    /// name.
    pub(crate) fn truncate(&mut self, counts: &BTreeMap<u32, (usize, usize)>) {
        self.tracks.retain(|n, p| match counts.get(n) {
            Some((len, _)) => {
                p.truncate(*len);
                true
            }
            None => false,
        });
        self.paged.retain(|n, p| match counts.get(n) {
            Some((_, len)) => {
                p.truncate(*len);
                true
            }
            None => false,
        });
        self.stamp += 1;
        self.reset += 1;
    }

    /// The puts of track `number` listed, in chain order.
    pub(super) fn of(&self, number: u32) -> PutList {
        self.tracks.get(&number).cloned().unwrap_or_default()
    }

    /// Changes with every change of the puts.
    pub(super) fn stamp(&self) -> u64 {
        self.stamp
    }

    /// Changes with every change of the puts but puts added after the last of their track.
    pub(super) fn reset(&self) -> u64 {
        self.reset
    }

    /// The pieces paged of track `number`, in piece order.
    pub(super) fn pages_of(&self, number: u32) -> &[Arc<PagedPuts>] {
        self.paged.get(&number).map_or(&[], Vec::as_slice)
    }

    /// Drop the puts of the pieces numbered below `piece`; the numbers of the tracks that lost some.
    pub(crate) fn drop_before(&mut self, piece: usize) -> Vec<u32> {
        let mut changed = Vec::new();
        self.tracks.retain(|n, puts| {
            // in chain order: those of the pieces dropped come first
            let k = puts.partition_point(|p| p.piece < piece);
            if k > 0 {
                changed.push(*n);
                puts.drop_front(k);
            }
            puts.len() > 0
        });
        self.paged.retain(|n, pieces| {
            let k = pieces.partition_point(|p| p.piece < piece);
            if k > 0 {
                changed.push(*n);
                pieces.drain(..k);
            }
            !pieces.is_empty()
        });
        changed.sort_unstable();
        changed.dedup();
        self.stamp += 1;
        if !changed.is_empty() {
            self.reset += 1;
        }
        changed
    }
}

/// A block of puts read and decoded: its records of data tracks as (track, tick, item), by track and tick.
#[derive(Debug)]
struct PutsBlock {
    records: Vec<(u32, i64, Arc<[u8]>)>,
    bytes: usize,
}

impl PutsBlock {
    /// The block of puts `bytes`; None when it doesn't read.
    fn decode(bytes: &[u8]) -> Option<Self> {
        let block = Block::read(bytes).ok()?;
        let mut buf = Vec::new();
        let block = block.decode(&mut buf).ok()?;
        let mut records: Vec<(u32, i64, Arc<[u8]>)> = Vec::new();
        for r in block.records() {
            let r = r.ok()?;
            if let (Some(at), RecordTrack::Data(track)) = (r.at, r.track) {
                records.push((track.get(), at.ticks, Arc::from(r.item)));
            }
        }
        records.sort_by_key(|(track, tick, _)| (*track, *tick));
        let bytes = records.iter().map(|r| r.2.len() + RECORD_OVERHEAD_BYTES).sum();
        Some(Self { records, bytes })
    }

    /// The item of the record of track `number` at `tick` whose hash is `hash`.
    fn find(&self, number: u32, tick: i64, hash: ItemHash) -> Option<&Arc<[u8]>> {
        let from = self.records.partition_point(|(n, t, _)| (*n, *t) < (number, tick));
        let records = self.records.get(from..).unwrap_or_default();
        records
            .iter()
            .take_while(|(n, t, _)| (*n, *t) == (number, tick))
            .find(|(_, _, item)| ItemHash::of(item) == hash)
            .map(|(_, _, item)| item)
    }
}

/// A state track's puts that are not known lost as (start, place in the track's puts), in order of start, then write
/// order, a put again right after itself (a copy, or at a new piece's start) once; and the puts known lost as (tick,
/// hash), by tick.
#[derive(Debug, Clone, Default)]
struct Order {
    items: Placed,
    lost: Vec<(i64, ItemHash)>,
    /// The puts taken, the first of the track's
    taken: usize,
    /// The last put taken that is not lost, as (tick, hash)
    last: Option<(i64, ItemHash)>,
}

impl Order {
    /// Take the puts of `puts` past those taken, those of the blocks `lost` lost; the number of items placed.
    fn extend(&mut self, puts: &PutList, lost: &BTreeSet<BlockAt>) -> usize {
        let mut new = Vec::new();
        let gone = self.lost.len();
        for (k, p) in puts.iter_from(self.taken).enumerate().map(|(k, p)| (self.taken + k, p)) {
            let is_lost = match &p.at {
                PutAt::Lost => true,
                PutAt::Block(b) => lost.contains(b),
                PutAt::Held(_) => false,
            };
            if is_lost {
                self.lost.push((p.tick, p.hash));
                continue;
            }
            if self.last == Some((p.tick, p.hash)) {
                continue;
            }
            self.last = Some((p.tick, p.hash));
            new.push((p.tick, k));
        }
        self.taken = puts.len();
        if self.lost.len() > gone {
            self.lost.sort_by_key(|(tick, _)| *tick);
        }
        place(&mut self.items, new)
    }

    /// The first and the last start.
    fn extent(&self) -> Option<(i64, i64)> {
        Some((self.items.get(0)?.0, self.items.last()?.0))
    }
}

/// A state track's puts listed, as (tick, place), in order of tick, then chain order; and whether one is lost.
#[derive(Debug, Clone, Default)]
struct ListedOrder {
    items: Placed,
    lost: bool,
    /// The puts taken, the first of those listed
    taken: usize,
}

impl ListedOrder {
    /// Take the puts of `puts` past those taken; the number of items placed.
    fn extend(&mut self, puts: &PutList) -> usize {
        let new: Vec<(i64, usize)> = puts.iter_from(self.taken).enumerate().map(|(k, p)| (p.tick, self.taken + k)).collect();
        self.lost |= puts.iter_from(self.taken).any(|p| matches!(p.at, PutAt::Lost));
        self.taken = puts.len();
        place(&mut self.items, new)
    }
}

/// A page of a state track's puts by its row's ticks.
#[derive(Debug, Clone, Copy)]
struct PageTicks {
    first: i64,
    last: i64,
    /// Its paged piece among the track's, and its place in that piece's pages
    piece: usize,
    page: usize,
}

/// The pages of a state track's paged pieces by their rows' first tick, and the largest last tick of each page and
/// those before it.
#[derive(Debug, Clone, Default)]
struct PageTable {
    pages: Vec<PageTicks>,
    reach: Vec<i64>,
    /// The paged pieces taken, the first of the track's
    taken: usize,
}

impl PageTable {
    /// Take the pages of the pieces of `pieces` past those taken; the number of pages placed.
    fn extend(&mut self, pieces: &[Arc<PagedPuts>]) -> usize {
        let mut new: Vec<PageTicks> = Vec::new();
        for (piece, pp) in pieces.iter().enumerate().skip(self.taken) {
            let rows = pp.pages.iter().enumerate();
            new.extend(rows.map(|(page, p)| PageTicks { first: p.row.first_tick, last: p.row.last_tick, piece, page }));
        }
        self.taken = pieces.len();
        new.sort_by_key(|p| p.first);
        let Some(first) = new.first().map(|p| p.first) else { return 0 };
        let from = self.pages.partition_point(|p| p.first <= first);
        let mut tail = self.pages.split_off(from);
        tail.extend(new);
        tail.sort_by_key(|p| p.first);
        let placed = tail.len();
        self.pages.extend(tail);
        self.reach.truncate(from);
        let mut most = from.checked_sub(1).and_then(|i| self.reach.get(i)).copied().unwrap_or(i64::MIN);
        for p in self.pages.get(from..).unwrap_or_default() {
            most = most.max(p.last);
            self.reach.push(most);
        }
        placed
    }
}

/// A state track's items as an open part: their starts from the puts' index entries, in order of start, then write
/// order, and no payload: [ChainReader::state_payload] reads one, [ChainReader::state_part_items] those of a range.
/// Its items are instants with no flags. It shares the reader's puts and order: a copy costs their segments.
#[derive(Debug)]
pub(crate) struct StatePart {
    /// Ordinals of the items a lost block of puts may end early, sorted
    pub(crate) suspect: Vec<u64>,
    number: u32,
    puts: PutList,
    order: Arc<Order>,
}

impl StatePart {
    /// The first start and the last; None for no item.
    pub(crate) fn extent(&self) -> Option<(i64, i64)> {
        self.order.extent()
    }

    /// How many items there are.
    pub(crate) fn len(&self) -> usize {
        self.order.items.len()
    }

    /// The first start at `t` or later.
    pub(crate) fn first_from(&self, t: i64) -> Option<i64> {
        self.order.items.get(self.before(t)).map(|(s, _)| *s)
    }

    /// The number of items starting before `t`.
    pub(crate) fn before(&self, t: i64) -> usize {
        self.order.items.partition_point(|(s, _)| *s < t)
    }

    /// The ordinals of the items that `range` holds (all of them for None), by `holds`: whether a start is in it.
    fn window(&self, range: Option<TickSpan>, instant: bool) -> Range<usize> {
        let items = &self.order.items;
        let Some(r) = range else { return 0..items.len() };
        let lo = self.before(r.start().0);
        let hi = if instant && r.is_instant() {
            items.partition_point(|(s, _)| *s <= r.start().0)
        } else {
            self.before(r.end().0)
        };
        lo..hi.max(lo)
    }

    /// The items' starts as clusters of a segment each, each segment's starts taken on first need.
    pub(super) fn clustered(&self) -> Clustered<'static> {
        // no segment is empty: a segmented list holds none
        let segments = || self.order.items.slices();
        let counts: Vec<u64> = segments().map(|s| s.len() as u64).collect();
        let ticks = segments().map(|s| (s.first().map_or(0, |f| f.0), s.last().map_or(0, |l| l.0))).collect();
        let of = Arc::clone(&self.order);
        let load: LoadStarts<'static> = Box::new(move |c| Ok(of.items.slice(c).iter().map(|(s, _)| *s).collect()));
        Clustered::new(&counts, ticks, self.extent(), load)
    }
}

/// Values kept up to a number of bytes, the least recently used let go past it; one over it alone is kept while it is
/// the last kept.
#[derive(Debug)]
pub(super) struct Kept<K, V> {
    /// Each with its bytes and when it was last used
    held: BTreeMap<K, (Arc<V>, usize, u64)>,
    /// [Self::held] by when each was last used, the least recently used first
    by_use: BTreeMap<u64, K>,
    bytes: usize,
    bytes_max: usize,
    uses: u64,
}

impl<K: Ord + Copy, V> Kept<K, V> {
    const fn new(bytes_max: usize) -> Self {
        Self {
            held: BTreeMap::new(),
            by_use: BTreeMap::new(),
            bytes: 0,
            bytes_max,
            uses: 0,
        }
    }

    /// The value kept at `k`, marked used.
    pub(super) fn get(&mut self, k: K) -> Option<Arc<V>> {
        self.uses += 1;
        let uses = self.uses;
        let (v, _, used) = self.held.get_mut(&k)?;
        self.by_use.remove(used);
        *used = uses;
        self.by_use.insert(uses, k);
        Some(Arc::clone(v))
    }

    /// Keep `v` of `bytes` at `k`, letting the least recently used go past the bound.
    pub(super) fn keep(&mut self, k: K, v: Arc<V>, bytes: usize) {
        self.remove(k);
        self.uses += 1;
        self.bytes += bytes;
        self.held.insert(k, (v, bytes, self.uses));
        self.by_use.insert(self.uses, k);
        while self.bytes > self.bytes_max && self.held.len() > 1 {
            let Some((_, oldest)) = self.by_use.first_key_value() else { break };
            let oldest = *oldest;
            self.remove(oldest);
        }
    }

    /// Let the value at `k` go, if kept.
    fn remove(&mut self, k: K) {
        if let Some((_, bytes, used)) = self.held.remove(&k) {
            self.by_use.remove(&used);
            self.bytes -= bytes;
        }
    }

    /// Keep only the values whose keys `keep` takes.
    fn retain(&mut self, keep: impl Fn(&K) -> bool) {
        let gone: Vec<K> = self.held.keys().filter(|k| !keep(k)).copied().collect();
        for k in gone {
            self.remove(k);
        }
    }
}

/// A page of a state track's puts: the source and start of its piece, the track's number and its place in the piece's
/// pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct PageAt {
    source: usize,
    start: u64,
    number: u32,
    page: usize,
}

/// What a reader's state reads keep: the blocks of puts and pages read, those found lost, what is made of each
/// track's puts.
#[derive(Debug)]
pub(crate) struct StateReads {
    /// Blocks read, decoded
    blocks: Kept<BlockAt, PutsBlock>,
    /// Pages of puts' index entries read
    pages: Kept<PageAt, Vec<IndexEntry>>,
    /// Blocks of puts that didn't read when a read needed them
    lost: BTreeSet<BlockAt>,
    /// Pages of puts that didn't read: their puts are not known
    lost_pages: BTreeSet<PageAt>,
    /// The [StatePuts] stamp and reset count of what follows
    stamp: u64,
    reset: u64,
    /// Each state track's order, by number
    orders: BTreeMap<u32, Arc<Order>>,
    /// Each state track's puts, its pages read, and the puts listed and the pieces paged they were made of
    all: BTreeMap<u32, (PutList, usize, usize)>,
    /// Each state track's puts listed, by tick
    listed: BTreeMap<u32, Arc<ListedOrder>>,
    /// Each state track's pages, by tick
    tables: BTreeMap<u32, Arc<PageTable>>,
    /// Each state track's items numbered by its rows ([super::state_ordinals])
    pub(super) clusters: BTreeMap<u32, Arc<StateClusters>>,
    /// Clusters of items read, by track and cluster id
    pub(super) cluster_items: Kept<(u32, u64), ClusterItems>,
    /// The id the next cluster made takes
    pub(super) next_cluster: u64,
    /// State tracks whose puts disagreed with their rows' counts: ordered from all their puts from then on
    pub(super) whole: BTreeSet<u32>,
}

impl StateReads {
    /// About how many bytes the blocks read, and what is made of the puts, take.
    pub(crate) fn held_bytes(&self) -> usize {
        let read = self.blocks.bytes + self.pages.bytes + self.cluster_items.bytes;
        let orders = of_map_with(&self.orders, |o| shared::<Order>(o.items.held_bytes() + of_list(&o.lost)));
        let listed = of_map_with(&self.listed, |o| shared::<ListedOrder>(o.items.held_bytes()));
        let tables = of_map_with(&self.tables, |t| shared::<PageTable>(of_list(&t.pages) + of_list(&t.reach)));
        let all = of_map_with(&self.all, |(puts, _, _)| puts.held_bytes());
        read + orders + listed + tables + all + of_map_with(&self.clusters, |c| shared::<StateClusters>(c.held_bytes()))
    }
}

impl Default for StateReads {
    fn default() -> Self {
        Self {
            blocks: Kept::new(STATE_BLOCKS_BYTES_MAX),
            pages: Kept::new(STATE_PAGES_BYTES_MAX),
            lost: BTreeSet::new(),
            lost_pages: BTreeSet::new(),
            stamp: 0,
            reset: 0,
            orders: BTreeMap::new(),
            all: BTreeMap::new(),
            listed: BTreeMap::new(),
            tables: BTreeMap::new(),
            clusters: BTreeMap::new(),
            cluster_items: Kept::new(STATE_CLUSTERS_BYTES_MAX),
            next_cluster: 0,
            whole: BTreeSet::new(),
        }
    }
}

impl StateReads {
    /// Drop what was made of the puts: they changed.
    pub(crate) fn changed(&mut self) {
        self.orders.clear();
        self.all.clear();
        self.listed.clear();
        self.tables.clear();
        self.clusters.clear();
    }

    /// Drop what is kept of the sources numbered below `first`.
    pub(crate) fn drop_before(&mut self, first: usize) {
        self.blocks.retain(|b| b.source >= first);
        self.pages.retain(|p| p.source >= first);
        self.lost.retain(|b| b.source >= first);
        self.lost_pages.retain(|p| p.source >= first);
        self.changed();
    }

    /// Whether a read found a block or a page of puts lost.
    pub(crate) fn any_lost(&self) -> bool {
        !self.lost.is_empty() || !self.lost_pages.is_empty()
    }
}

/// A put's place in its track's write order: its tick, then its piece, its block's offset, its page and its place in
/// the page or in the puts listed.
type WriteKey = (i64, usize, u64, usize, usize);

/// What the pages of a state track say of the item in force at a tick.
enum ByPages {
    /// The item, None before every put
    Found(Option<StateValue>),
    /// A put of the chain is lost or not known, or the block of the put in force didn't read: the whole order decides
    Unsure,
}

impl<P: PieceSources> ChainReader<P> {
    /// The state reads, what they made of the puts dropped when the puts changed since other than by puts added after
    /// the last of their track: what is kept of those is extended on its next ask.
    pub(super) fn state_reads(&self) -> MutexGuard<'_, StateReads> {
        let mut reads = self.state_reads.held("no panic holds the state reads");
        if reads.reset != self.puts.reset() {
            reads.reset = self.puts.reset();
            reads.stamp = self.puts.stamp();
            reads.changed();
        } else if reads.stamp != self.puts.stamp() {
            // puts added after the last: what is kept extends on its next ask
            reads.stamp = self.puts.stamp();
        }
        reads
    }

    /// The item in force at tick `at` of state events track `track`: of the items starting at or before `at`, the
    /// one with the newest start, the last written of those with the same start. Not [whole](StateAt::whole) when a
    /// block of puts that didn't read may have held a newer one. None when the track is not a state events track.
    ///
    /// The pages of the track's puts whose rows may hold the put in force are read, then the block of that put; both
    /// are kept. A tick in a gap of the track has none ([StateAt::unknown_since]).
    ///
    /// A block that doesn't read is damage, its puts lost, and the put before it is read instead. Where a
    /// put is known lost or not known, every page of the track's puts is read; a track whose items were read already
    /// is searched in their order.
    ///
    /// # Errors
    ///
    /// A source failed: the next read reads its block again.
    pub fn state_at(&self, track: TrackId, at: Tick) -> Result<Option<StateAt>, StoreError> {
        let Some(number) = state_number(&self.described, track) else {
            return Ok(None);
        };
        let Some(gaps) = self.state_gaps.get(&track) else {
            return self.state_put_at(number, at).map(Some);
        };
        let i = gaps.closed.partition_point(|g| g.end() <= at);
        if let Some(gap) = gaps.closed.get(i).filter(|g| g.start() <= at) {
            return Ok(Some(StateAt { item: None, unknown_since: Some(gap.start()), whole: true }));
        }
        let mut found = self.state_put_at(number, at)?;
        // an item starting in the open gap ends it
        if let Some(from) = gaps.open.filter(|from| *from <= at)
            && found.item.as_ref().is_none_or(|i| i.start < from.0)
        {
            found.item = None;
            found.unknown_since = Some(from);
        }
        Ok(Some(found))
    }

    /// The put in force at tick `at` of state track `number`, whatever gap holds the tick.
    fn state_put_at(&self, number: u32, at: Tick) -> Result<StateAt, StoreError> {
        // a track whose whole order a lane or a list made is searched in it, its pages not read again
        let ordered = self.state_reads().orders.contains_key(&number);
        if !ordered && let ByPages::Found(item) = self.state_at_pages(number, at.0)? {
            return Ok(StateAt { item, unknown_since: None, whole: true });
        }
        // each pass that finds a block lost reads again over the order without it
        loop {
            let found = self.lost_found();
            let puts = self.all_puts(number)?;
            let order = self.put_order(number)?;
            let n = order.items.partition_point(|(start, _)| *start <= at.0);
            let mut best = None;
            if let Some(&(start, k)) = n.checked_sub(1).and_then(|i| order.items.get(i)) {
                let Some(item) = self.put_item(number, puts.nth(k))? else {
                    continue;
                };
                // where the item's state ends matters only where a lost put may end it early
                let mut until = i64::MAX;
                if !order.lost.is_empty() {
                    let next = order.items.partition_point(|(s, _)| *s <= start);
                    if let Some((s, k)) = order.items.get(next) {
                        if self.put_item(number, puts.nth(*k))?.is_none() {
                            continue;
                        }
                        until = s - 1;
                    }
                }
                let suspect = self.put_hides(number, &puts, &order, Some(start), until)?;
                best = Some(StateValue { start, payload: item.to_vec(), suspect });
            }
            let whole = !self.put_hides(number, &puts, &order, best.as_ref().map(|b| b.start), at.0)?;
            if self.lost_found() == found {
                return Ok(StateAt { item: best, unknown_since: None, whole });
            }
        }
    }

    /// The item in force at tick `at` of state track `number` by the pages whose rows may hold it, newest tick first,
    /// and the puts listed.
    fn state_at_pages(&self, number: u32, at: i64) -> Result<ByPages, StoreError> {
        if self.unknown() || self.lost_found() > 0 {
            return Ok(ByPages::Unsure);
        }
        let listed = self.listed_order(number);
        if listed.lost {
            return Ok(ByPages::Unsure);
        }
        let puts = self.puts.of(number);
        let mut best: Option<(WriteKey, Put)> = None;
        let n = listed.items.partition_point(|(tick, _)| *tick <= at);
        if let Some(&(tick, k)) = n.checked_sub(1).and_then(|i| listed.items.get(i)) {
            let put = puts.get(k).expect("a listed order names puts listed");
            best = Some(((tick, put.piece, 0, 0, k), put.clone()));
        }
        let pieces = self.puts.pages_of(number);
        let table = self.page_table(number);
        let newer = |best: &Option<(WriteKey, Put)>, tick: i64| best.as_ref().is_none_or(|(b, _)| tick >= b.0);
        for i in (0..table.pages.partition_point(|p| p.first <= at)).rev() {
            // no page from here back holds a put newer than the newest found
            if !newer(&best, (*table.reach.get(i).expect("a reach per page")).min(at)) {
                break;
            }
            let p = table.pages.get(i).expect("i names a page");
            if !newer(&best, p.last.min(at)) {
                continue;
            }
            let pp = pieces.get(p.piece).expect("a page table names the track's paged pieces");
            let src = self.sources.open(pp.source)?;
            let Some(entries) = self.puts_page(&src, number, (pp, p.page), true)? else {
                return Ok(ByPages::Unsure);
            };
            for (j, e) in entries.iter().enumerate() {
                let Some((track, put)) = put_of(e, (pp.piece, pp.source, pp.start), false) else {
                    continue;
                };
                let key = (put.tick, pp.piece, e.offset, p.page, j);
                if track == number && put.tick <= at && best.as_ref().is_none_or(|(b, _)| key > *b) {
                    best = Some((key, put));
                }
            }
        }
        let Some(((start, ..), put)) = best else {
            return Ok(ByPages::Found(None));
        };
        Ok(match self.put_item(number, &put)? {
            Some(item) => ByPages::Found(Some(StateValue { start, payload: item.to_vec(), suspect: false })),
            None => ByPages::Unsure,
        })
    }

    /// The puts listed of state track `number` by tick, kept and extended by the puts listed since.
    fn listed_order(&self, number: u32) -> Arc<ListedOrder> {
        let puts = self.puts.of(number);
        let mut reads = self.state_reads();
        let order = reads.listed.entry(number).or_default();
        if order.taken != puts.len() {
            let placed = Arc::make_mut(order).extend(&puts);
            self.work.state_ordered(placed as u64);
        }
        Arc::clone(order)
    }

    /// The pages of state track `number`'s paged pieces by tick, kept and extended by the pieces paged since.
    fn page_table(&self, number: u32) -> Arc<PageTable> {
        let pieces = self.puts.pages_of(number);
        let mut reads = self.state_reads();
        let table = reads.tables.entry(number).or_default();
        if table.taken != pieces.len() {
            let placed = Arc::make_mut(table).extend(pieces);
            self.work.state_ordered(placed as u64);
        }
        Arc::clone(table)
    }

    /// The entries of page `k` of `pp`, state track `number`'s, read from `src` on first ask and kept when `keep`;
    /// None when it doesn't read, found lost now or before. One whose entries were found without its bytes is noted as damage.
    pub(super) fn puts_page(&self, src: &P::Source, number: u32, (pp, k): (&PagedPuts, usize), keep: bool) -> PageRead {
        let at = PageAt { source: pp.source, start: pp.start, number, page: k };
        {
            let mut reads = self.state_reads();
            if reads.lost_pages.contains(&at) {
                return Ok(None);
            }
            if let Some(entries) = reads.pages.get(at) {
                return Ok(Some(entries));
            }
        }
        let page = pp.pages.get(k).expect("k names a page of the piece");
        let info = self.piece_info(pp.piece).expect("a paged piece is a piece of this reader");
        let entries = match read_entries(src, info, page, self.marks()) {
            Ok(entries) => {
                if !is_sound(src, info, page).map_err(source_err)? {
                    self.page_without_bytes(page_bytes_damage(pp.source, info, page));
                }
                Arc::new(entries)
            }
            // the source failing is no fact of the page: the next read reads it again
            Err(ReadError::Source(e)) => return Err(source_err(e)),
            Err(_) => {
                self.state_reads().lost_pages.insert(at);
                self.page_failed(page_bytes_damage(pp.source, info, page));
                return Ok(None);
            }
        };
        if keep {
            let bytes = entries.len() * size_of::<IndexEntry>();
            self.state_reads().pages.keep(at, Arc::clone(&entries), bytes);
        }
        Ok(Some(entries))
    }

    /// Every put of state track `number` in chain order: those listed, and those of its paged pieces, every page read.
    /// The whole is kept, and extended by the puts listed and the pieces paged since: they come after it.
    pub(super) fn all_puts(&self, number: u32) -> Result<PutList, StoreError> {
        let pieces = self.puts.pages_of(number);
        let listed = self.puts.of(number);
        if pieces.is_empty() {
            return Ok(listed);
        }
        let kept = self.state_reads().all.get(&number).cloned();
        let (mut all, from_listed, from_paged) = kept.unwrap_or_default();
        if (from_listed, from_paged) == (listed.len(), pieces.len()) {
            return Ok(all);
        }
        let taken = all.len();
        let mut rest = listed.iter_from(from_listed).peekable();
        for pp in pieces.get(from_paged..).unwrap_or_default() {
            while let Some(p) = rest.next_if(|p| p.piece < pp.piece) {
                all.push(p.clone());
            }
            for p in self.paged_puts(number, pp, false)? {
                all.push(p);
            }
        }
        for p in rest {
            all.push(p.clone());
        }
        self.work.state_ordered((all.len() - taken) as u64);
        self.state_reads().all.insert(number, (all.clone(), listed.len(), pieces.len()));
        Ok(all)
    }

    /// The puts of state track `number` in the pages of `pp`, in file order, its pages kept when `keep`.
    fn paged_puts(&self, number: u32, pp: &PagedPuts, keep: bool) -> Result<Vec<Put>, StoreError> {
        let src = self.sources.open(pp.source)?;
        let mut piece = Vec::new();
        for k in 0..pp.pages.len() {
            if let Some(page) = self.puts_page(&src, number, (pp, k), keep)? {
                let puts = page.iter().filter_map(|e| put_of(e, (pp.piece, pp.source, pp.start), false));
                piece.extend(puts.filter(|(n, _)| *n == number).map(|(_, p)| p));
            }
        }
        // in file order, as a piece's entries are listed: the pages of a list mostly are already
        if !piece.is_sorted_by_key(Put::offset) {
            piece.sort_by_key(Put::offset);
        }
        Ok(piece)
    }

    /// The puts of state track `number` in piece `piece`, in chain order, where every put of the pieces before it is at tick
    /// `at` or earlier, by their pages' rows. None where one is later. No page of another piece is read.
    pub(super) fn puts_since(&self, number: u32, piece: usize, at: i64) -> Result<Option<PutList>, StoreError> {
        let (pages, listed) = (self.puts.pages_of(number), self.puts.of(number));
        let mut before = pages.iter().filter(|pp| pp.piece < piece).flat_map(|pp| pp.pages.iter());
        if before.any(|page| page.row.latest_end > at) || listed.iter_from(0).any(|p| p.piece < piece && p.tick > at) {
            return Ok(None);
        }
        let mut puts = PutList::default();
        for p in listed.iter_from(0).filter(|p| p.piece == piece) {
            puts.push(p.clone());
        }
        for pp in pages.iter().filter(|pp| pp.piece == piece) {
            for p in self.paged_puts(number, pp, true)? {
                puts.push(p);
            }
        }
        Ok(Some(puts))
    }

    /// Whether part of the chain's puts is not known: by the indexes, or a page of puts that didn't read.
    pub(super) fn unknown(&self) -> bool {
        self.puts.unknown || !self.state_reads().lost_pages.is_empty()
    }

    /// The puts of state track `number` whose blocks read, as (tick, item), in the order found: every block of its
    /// puts read. A put the file holds more than once against damage is given as often.
    ///
    /// # Errors
    ///
    /// A source failed.
    pub fn state_records(&self, number: u32) -> Result<Vec<(i64, Vec<u8>)>, StoreError> {
        let puts = self.all_puts(number)?;
        let ks: Vec<usize> = (0..puts.len()).collect();
        let items = self.read_puts(number, &puts, &ks)?;
        Ok(puts.iter_from(0).zip(items).filter_map(|(p, item)| Some((p.tick, item?.to_vec()))).collect())
    }

    /// The items of the puts `ks` names of `puts`, track `number`'s, read in runs of nearby blocks and not kept: None
    /// for one lost, its block found lost now if it doesn't read.
    pub(super) fn read_puts(&self, number: u32, puts: &(impl Puts + ?Sized), ks: &[usize]) -> Result<Vec<Option<Arc<[u8]>>>, StoreError> {
        let mut out = Vec::with_capacity(ks.len());
        let mut i = 0;
        while let Some(&k) = ks.get(i) {
            let Some(PutAt::Block(first)) = puts.put(k).map(|p| &p.at) else {
                out.push(self.put_item(number, puts.nth(k))?);
                i += 1;
                continue;
            };
            let first = *first;
            let (end, to) = near_blocks(puts, ks, i, first);
            let run = ks.get(i..end).unwrap_or_default();
            let Ok(span) = usize::try_from(to - first.offset) else {
                // more than this machine holds in one buffer: block by block
                for &j in run {
                    out.push(self.put_item(number, puts.nth(j))?);
                }
                i = end;
                continue;
            };
            let src = self.sources.open(first.source)?;
            let mut bytes = vec![0; span];
            src.read_at(first.offset, &mut bytes).map_err(source_err)?;
            let mut last: Option<(BlockAt, Option<PutsBlock>)> = None;
            for &j in run {
                let Some(Put { at: PutAt::Block(at), tick, hash, .. }) = puts.put(j) else {
                    out.push(None);
                    continue;
                };
                let at = *at;
                if last.as_ref().is_none_or(|(b, _)| *b != at) {
                    let lost = self.state_reads().lost.contains(&at);
                    let from = usize::try_from(at.offset - first.offset).ok();
                    let held = from.and_then(|f| bytes.get(f..f.checked_add(at.len as usize)?));
                    let block = if lost { None } else { held.and_then(PutsBlock::decode) };
                    if block.is_none() && !lost {
                        self.block_lost(at);
                    }
                    last = Some((at, block));
                }
                let block = last.as_ref().and_then(|(_, b)| b.as_ref());
                match block.map(|b| b.find(number, *tick, *hash)) {
                    Some(Some(item)) => out.push(Some(Arc::clone(item))),
                    Some(None) => {
                        // the entry names a record the block doesn't hold: the block is not the one indexed
                        self.block_lost(at);
                        last = Some((at, None));
                        out.push(None);
                    }
                    None => out.push(None),
                }
            }
            i = end;
        }
        Ok(out)
    }

    /// The items of state events track `track` that start in `range` (all of them for None), as an open that read
    /// every block lists them ([super::state_items]): the blocks of their puts read; None for a track that is not one.
    pub(super) fn state_items(&self, track: TrackId, range: Option<TickSpan>) -> Result<Option<Vec<EventItem>>, StoreError> {
        if let Some(items) = self.clustered_items(track, range)? {
            return Ok(Some(items));
        }
        let Some(part) = self.state_part(track)? else { return Ok(None) };
        let (_, items) = self.state_part_items(track, Arc::new(part), range, false)?;
        Ok(Some(items))
    }

    /// The items of `part`, state events track `track`'s, that `range` holds (all for None; `instant`: an instant
    /// range holds the items starting at it), their puts' blocks read; and the part they are numbered by: a fresh one
    /// when a block found lost changed the order.
    ///
    /// # Errors
    ///
    /// A source failed.
    pub(crate) fn state_part_items(
        &self,
        track: TrackId,
        mut part: Arc<StatePart>,
        range: Option<TickSpan>,
        instant: bool,
    ) -> Result<(Arc<StatePart>, Vec<EventItem>), StoreError> {
        loop {
            let found = self.lost_found();
            let window = part.window(range, instant);
            let placed = || part.order.items.iter_from(window.start).take(window.len());
            let ks: Vec<usize> = placed().map(|(_, k)| *k).collect();
            let read = self.read_puts(part.number, &part.puts, &ks)?;
            if self.lost_found() == found {
                let items = window
                    .clone()
                    .zip(placed().map(|(start, _)| start))
                    .zip(read)
                    .filter_map(|((n, start), payload)| {
                        let ordinal = n as u64;
                        Some(EventItem {
                            ordinal,
                            start: *start,
                            end: *start,
                            flags: 0,
                            payload: payload?.to_vec(),
                            suspect: part.suspect.binary_search(&ordinal).is_ok(),
                        })
                    })
                    .collect();
                return Ok((part, items));
            }
            // a block found lost: its puts leave the order, the items around them may be suspect
            match self.state_part(track)? {
                Some(fresh) => part = Arc::new(fresh),
                None => return Ok((part, Vec::new())),
            }
        }
    }

    /// The items of state events track `track` as an open part, from the puts' entries: only the blocks of copies of
    /// puts known lost are read, to tell which items are suspect. None for a track that is not one.
    ///
    /// # Errors
    ///
    /// A source failed.
    pub(crate) fn state_part(&self, track: TrackId) -> Result<Option<StatePart>, StoreError> {
        let Some(number) = state_number(&self.described, track) else {
            return Ok(None);
        };
        loop {
            let found = self.lost_found();
            let puts = self.all_puts(number)?;
            let order = self.put_order(number)?;
            let mut suspect = Vec::new();
            if self.unknown() {
                suspect.extend(0..order.items.len() as u64);
            } else if !order.lost.is_empty() {
                for (n, (start, _)) in order.items.iter_from(0).enumerate() {
                    let next = order.items.partition_point(|(s, _)| s <= start);
                    let until = order.items.get(next).map_or(i64::MAX, |(s, _)| s - 1);
                    if self.put_hides(number, &puts, &order, Some(*start), until)? {
                        suspect.push(n as u64);
                    }
                }
            }
            if self.lost_found() != found {
                continue;
            }
            return Ok(Some(StatePart { suspect, number, puts, order }));
        }
    }

    /// The payload of item `ordinal` of `part`, its block read and kept; None for no such item.
    ///
    /// # Errors
    ///
    /// [StoreError::Damaged]: the block of its put doesn't read, or holds no such record; a source failed.
    pub(crate) fn state_payload(&self, part: &StatePart, ordinal: usize) -> Result<Option<Arc<[u8]>>, StoreError> {
        let Some((_, k)) = part.order.items.get(ordinal) else {
            return Ok(None);
        };
        self.put_payload(part.number, part.puts.nth(*k)).map(Some)
    }

    /// The item of put `p`, track `number`'s, its block read and kept.
    ///
    /// # Errors
    ///
    /// [StoreError::Damaged]: the block of its put doesn't read, or holds no such record; a source failed.
    pub(super) fn put_payload(&self, number: u32, p: &Put) -> Result<Arc<[u8]>, StoreError> {
        if let Some(item) = self.put_item(number, p)? {
            return Ok(item);
        }
        let damage = match &p.at {
            PutAt::Block(at) => Damage::new(at.source, at.offset, u64::from(at.len)),
            // a held put reads and a lost one is no item: never
            _ => Damage::new(0, 0, 0),
        };
        Err(StoreError::Damaged(damage))
    }

    /// Whether the chain lost a state record, by the indexes or by a read.
    pub(super) fn states_lost(&self) -> bool {
        self.puts.any_lost() || self.state_reads().any_lost()
    }

    /// How many blocks and pages of puts reads found lost: a read that saw it change reads again.
    pub(crate) fn lost_found(&self) -> usize {
        let reads = self.state_reads();
        reads.lost.len() + reads.lost_pages.len()
    }

    /// The order of state track `number`'s puts, kept and extended by the puts added since.
    fn put_order(&self, number: u32) -> Result<Arc<Order>, StoreError> {
        let puts = self.all_puts(number)?;
        let mut guard = self.state_reads();
        let reads = &mut *guard;
        let order = reads.orders.entry(number).or_default();
        if order.taken != puts.len() {
            let placed = Arc::make_mut(order).extend(&puts, &reads.lost);
            self.work.state_ordered(placed as u64);
        }
        Ok(Arc::clone(order))
    }

    /// Whether a put known lost of track `number` may be the item in force at `to` instead of one starting at `from`
    /// (None: no item): one starting in `from..=to` with no copy (its tick and item) that reads. Any may when the chain
    /// has state records not known at all.
    fn put_hides(&self, number: u32, puts: &PutList, order: &Order, from: Option<i64>, to: i64) -> Result<bool, StoreError> {
        if self.unknown() {
            return Ok(true);
        }
        let first = order.lost.partition_point(|(tick, _)| from.is_some_and(|f| *tick < f));
        for (tick, hash) in order.lost.get(first..).unwrap_or_default().iter().take_while(|(tick, _)| *tick <= to) {
            let lo = order.items.partition_point(|(s, _)| s < tick);
            let hi = order.items.partition_point(|(s, _)| s <= tick);
            let mut kept = false;
            for (_, k) in order.items.iter_from(lo).take(hi - lo) {
                if puts.get(*k).is_some_and(|p| p.hash == *hash) && self.put_item(number, puts.nth(*k))?.is_some() {
                    kept = true;
                    break;
                }
            }
            if !kept {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The item of put `p`, track `number`'s; None when it is lost, its block found lost now if it doesn't read.
    pub(super) fn put_item(&self, number: u32, p: &Put) -> Result<Option<Arc<[u8]>>, StoreError> {
        let at = match &p.at {
            PutAt::Held(item) => return Ok(Some(Arc::clone(item))),
            PutAt::Lost => return Ok(None),
            PutAt::Block(at) => *at,
        };
        let Some(block) = self.puts_block(at)? else { return Ok(None) };
        if let Some(item) = block.find(number, p.tick, p.hash) {
            return Ok(Some(Arc::clone(item)));
        }
        // the entry names a record the block doesn't hold: the block is not the one indexed
        self.block_lost(at);
        Ok(None)
    }

    /// The block of puts at `at`, read on first ask; None when it doesn't read, found lost now or before.
    fn puts_block(&self, at: BlockAt) -> Result<Option<Arc<PutsBlock>>, StoreError> {
        {
            let mut reads = self.state_reads();
            if reads.lost.contains(&at) {
                return Ok(None);
            }
            if let Some(b) = reads.blocks.get(at) {
                return Ok(Some(b));
            }
        }
        let src = self.sources.open(at.source)?;
        let mut buf = vec![0; at.len as usize];
        src.read_at(at.offset, &mut buf).map_err(source_err)?;
        let Some(block) = PutsBlock::decode(&buf) else {
            self.block_lost(at);
            return Ok(None);
        };
        let bytes = block.bytes;
        let block = Arc::new(block);
        self.state_reads().blocks.keep(at, Arc::clone(&block), bytes);
        Ok(Some(block))
    }

    /// Note the block of puts at `at` as lost, and as damage.
    fn block_lost(&self, at: BlockAt) {
        {
            let mut reads = self.state_reads();
            reads.lost.insert(at);
            reads.blocks.remove(at);
            reads.orders.clear();
        }
        self.page_failed(Damage::new(at.source, at.offset, u64::from(at.len)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(offset: u64) -> BlockAt {
        BlockAt { source: 0, offset, len: 1 }
    }

    /// The values kept stay within their bound, the least recently used let go first.
    #[test]
    fn the_blocks_kept_are_bounded() {
        let mut kept: Kept<BlockAt, ()> = Kept::new(STATE_BLOCKS_BYTES_MAX);
        let quarter = STATE_BLOCKS_BYTES_MAX / 4;
        for k in 0..4 {
            kept.keep(at(k), Arc::new(()), quarter);
        }
        assert!(kept.get(at(0)).is_some(), "four quarters fit");
        kept.keep(at(4), Arc::new(()), quarter);
        assert!(kept.bytes <= STATE_BLOCKS_BYTES_MAX, "{} bytes kept", kept.bytes);
        assert!(kept.get(at(1)).is_none(), "the least recently used let go");
        assert!(kept.get(at(0)).is_some(), "a block used since stays");
        kept.keep(at(9), Arc::new(()), 2 * STATE_BLOCKS_BYTES_MAX);
        assert!(kept.get(at(9)).is_some(), "a block over the bound alone is kept while it is the last read");
        assert_eq!(kept.held.len(), 1);
        kept.retain(|b| b.offset != 9);
        assert_eq!((kept.held.len(), kept.bytes), (0, 0), "a value retain drops is let go");
    }
}
