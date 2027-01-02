//! Lookups by relation value (CORE-53): the items whose value of a relation lies in a span, an item's value, and the
//! conventions on top: an item's parent ([PARENT]), the children of an item, the item enclosing a span by time.
//!
//! A lookup covers the track in its run and the run's backfill run, where late items went: an answer from the run
//! alone would miss a late item silently. In the run, a relation that never decreases is searched per stretch between
//! breaks (an accepted break starts a stretch, ww_tape's `relation_break`): a binary search of the stretch's chunks by
//! their smallest and largest values (the index entry's range for the range relation, else the column's first and last
//! value), then lower bounds in the chunks that hold the span. Values of another relation, and every value in a
//! backfill run, whose chunks overlap and come in any order, are scanned chunk by chunk: at most
//! [RELATION_SCAN_CHUNKS_MAX] chunks per part, refused past it before a chunk is read, never answered in part. The open
//! items are scanned; they are at most a chunk and the window.
//!
//! A chain's lookups read only the index pages that may hold their answer (TL-98): an item's value by its item, the
//! range relation's values by the page rows' ranges, the enclosing item by the rows' ticks. The rows bound no other
//! relation: a lookup by one lists the part's chunks whole once.
//!
//! A lookup names each item it found as a read does ([ItemName]): an item of a sealed chunk by its
//! [ItemRef], an open one provisionally, as an item that comes later may still move it.
//!
//! A damaged chunk or a value a salvage could not vouch for is [StoreError::Damaged]: an answer is exact or refused.
//! A chain read in [ReadMode::Salvage](super::ReadMode::Salvage) lists no chunk it could not salvage: its lookups
//! cover the chunks it holds.
//! A state track has no backfill run (a late put stays in its run), so [ChainReader::state_at] needs none.

use core::ops::ControlFlow;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use eventfull_core::{ItemRef, RunId, TrackId};
use eventfull_time::{Tick, TickSpan};
use ww_tape::times::{RelationColumn, StoredRelations};
use ww_tape::{RelationTarget, TrackDefOwned};

use super::chunk_list::Rows;
use super::{ChainReader, ChunkParsed, ChunkRef, EventItem, EventReads, ParsedChunk, RunReader, StateAt, read_items};
use crate::error::{CodecError, Refused, StoreError};
use crate::item_name::{ItemName, ProvisionalItem};
use crate::live::{ChunkCache, ChunkLoc, OpenChunk, OpenPart, RunSnapshot, TrackSnapshot};
use crate::relations::{StoredValues, backfill_def};
use crate::sources::PieceSources;
use crate::sync::Mutex;

/// The name of the relation whose values are the ordinal of each item's parent item in its target track.
pub const PARENT: &str = "parent";

/// Most chunks a lookup scans in one part (the run's track or its backfill copy) where no order of values lets it
/// search: 16 M items in chunks of 4096.
///
/// Past it the lookup is refused ([Refused::ScanAboveMax]).
pub const RELATION_SCAN_CHUNKS_MAX: usize = 4096;

/// Bounds of relation columns a reader keeps once read, for lookups to pass over chunks without a value in the asked
/// span: about 64 bytes each. At the max the bounds kept are dropped and learnt again.
pub const RELATION_BOUNDS_KEPT_MAX: usize = 1 << 18;

/// The smallest and the largest value of relation columns read, by key, at most [RELATION_BOUNDS_KEPT_MAX].
#[derive(Debug)]
pub(crate) struct BoundsKept<K>(BTreeMap<K, (u64, u64)>);

impl<K> Default for BoundsKept<K> {
    fn default() -> Self {
        Self(BTreeMap::new())
    }
}

impl<K: Ord> BoundsKept<K> {
    /// About how many bytes the bounds take.
    pub(crate) fn held_bytes(&self) -> usize {
        crate::held_bytes::of_map(&self.0)
    }

    pub(crate) fn get(&self, key: &K) -> Option<(u64, u64)> {
        self.0.get(key).copied()
    }

    /// Drop the bounds of the keys in `range`.
    pub(crate) fn remove_range(&mut self, range: Range<K>)
    where
        K: Clone,
    {
        let gone: Vec<K> = self.0.range(range).map(|(k, _)| k.clone()).collect();
        for k in &gone {
            self.0.remove(k);
        }
    }

    /// Drop the bounds `keep` refuses.
    pub(crate) fn retain(&mut self, keep: impl Fn(&K) -> bool) {
        self.0.retain(|k, _| keep(k));
    }

    /// Keep `bounds` as `key`; at the max every bound kept is dropped first: they are learnt again from the columns.
    pub(crate) fn put(&mut self, key: K, bounds: (u64, u64)) {
        if self.0.len() >= RELATION_BOUNDS_KEPT_MAX {
            self.0.clear();
        }
        self.0.insert(key, bounds);
    }
}

/// What a lookup scanned of the backfill run's copy of the track.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scanned {
    pub chunks: u64,
    pub items: u64,
}

/// The items a lookup by relation value found: an item of a sealed chunk by its [ItemRef](eventfull_core::ItemRef),
/// an open one provisionally ([ItemName]), as its ordinal may still move.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Related {
    /// The items in the track's own run, by ordinal.
    pub items: Vec<ItemName>,
    /// Late items, in the backfill run's copy of the track, by ordinal.
    pub late: Vec<ItemName>,
    /// What was scanned of the backfill run; None when the run has none.
    pub late_scanned: Option<Scanned>,
    /// Items in the span lie in more than one stretch between breaks of the run's track: its values start again
    /// somewhere in the span, so they are not one ordered run there.
    pub break_in_span: bool,
}

/// An item of the view a [Relations] reads by its ordinal there: in the track's own run, or late, in its backfill
/// run's copy; [Relations::name] names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Placed {
    Run(u64),
    Late(u64),
}

/// Where a lookup reads a sealed chunk of its part.
#[derive(Debug, Clone, Copy)]
enum Loc {
    /// The chunk at this place among a snapshot's sealed chunks
    Sealed(usize),
    /// A chunk of a chain
    Chain(ChunkRef),
}

/// One sealed chunk of a part, as a lookup takes it.
#[derive(Debug, Clone)]
struct Meta {
    loc: Loc,
    first_item: u64,
    count: u64,
    first_tick: i64,
    latest_end: i64,
    range: Option<(u64, u64)>,
    relation_break: bool,
    /// Each stored relation's bounds as the writer sealed them, by place
    values: Option<Arc<[(u64, u64)]>>,
}

impl Meta {
    fn end_item(&self) -> u64 {
        self.first_item.saturating_add(self.count)
    }
}

/// How a part's chunks are read: through the shared caches, each verdict asked on each read.
type FetchChunk<'a> = Box<dyn Fn(&Meta) -> Result<Arc<ParsedChunk>, StoreError> + 'a>;

/// The bounds of relation `relation` in a chunk a reader learnt before; None when not known.
type KnownBounds<'a> = Box<dyn Fn(&Meta, u16) -> Option<(u64, u64)> + 'a>;

/// Keep the bounds of relation `relation` in a chunk with the reader, for the lookups after this one.
type LearnBounds<'a> = Box<dyn Fn(&Meta, u16, (u64, u64)) + 'a>;

/// The part's chunks that [Rows] take, by first item: a chain's read through its page rows, only the pages that may
/// hold one.
type SelectChunks<'a> = Box<dyn Fn(Rows) -> Result<Vec<Meta>, StoreError> + 'a>;

/// The part's chunk holding an item: the first whose items reach past it, if it starts at or before it.
type HoldingChunk<'a> = Box<dyn Fn(u64) -> Result<Option<Meta>, StoreError> + 'a>;

/// Every chunk of the part, by first item.
type ListChunks<'a> = Box<dyn Fn() -> Result<Vec<Meta>, StoreError> + 'a>;

/// One part of a lookup: the track in its run, or its backfill copy.
///
/// A lookup by item, by time, or by the range relation's values reads only the chunks the page rows say may hold
/// the answer ([Rows]); one by another relation's values reads the whole list, which the page rows don't bound.
struct Part<'a> {
    run: RunId,
    track: TrackId,
    stored: StoredValues,
    tape: StoredRelations,
    select: SelectChunks<'a>,
    holding: HoldingChunk<'a>,
    list: ListChunks<'a>,
    /// Every chunk, once a lookup by a relation the pages don't bound asked
    all: OnceLock<Vec<Meta>>,
    fetch: FetchChunk<'a>,
    known: KnownBounds<'a>,
    learn: LearnBounds<'a>,
    open_first: u64,
    open: Arc<OpenChunk>,
}

impl Part<'_> {
    /// Every chunk of the part, listed on first ask.
    fn all(&self) -> Result<&[Meta], StoreError> {
        if let Some(all) = self.all.get() {
            return Ok(all);
        }
        let all = (self.list)()?;
        Ok(self.all.get_or_init(|| all))
    }

    /// Whether the relation at place `k` is the track's range relation: its values bound the page rows.
    fn paged(&self, k: usize) -> bool {
        self.stored.range() == Some(k)
    }

    /// The column of the relation at place `k` of [Self::stored] in chunk `meta`, with `f`.
    fn column<R>(&self, meta: &Meta, k: usize, f: impl FnOnce(&RelationColumn<'_>) -> R) -> Result<R, StoreError> {
        let relation = self.stored.0.get(k).expect("a stored relation's place").index;
        let parsed = (self.fetch)(meta)?;
        let bad = || StoreError::Codec(CodecError::RelationRead(ww_tape::times::TimesError::Relation { relation }));
        let column = match parsed.relation(self.tape, relation) {
            Some(Ok(Some(c))) => c,
            Some(Ok(None)) | None => return Err(bad()),
            Some(Err(e)) => return Err(StoreError::Codec(CodecError::RelationRead(e))),
        };
        if column.len() as u64 != meta.count {
            return Err(bad());
        }
        // only a salvaged chunk holds suspect values
        if !parsed.is_intact() && column.suspect_items().next().is_some() {
            return Err(StoreError::Refused(Refused::SuspectValues { relation, first_item: meta.first_item }));
        }
        if self.known_bounds(meta, k).is_none() {
            (self.learn)(meta, relation, column.range());
        }
        Ok(f(column))
    }

    /// The bounds of the relation at place `k` in chunk `meta` known without reading it: as sealed, from the range
    /// index, or learnt by an earlier read.
    fn known_bounds(&self, meta: &Meta, k: usize) -> Option<(u64, u64)> {
        if let Some(v) = meta.values.as_ref().and_then(|v| v.get(k)) {
            return Some(*v);
        }
        if let (true, Some(r)) = (self.paged(k), meta.range) {
            return Some(r);
        }
        (self.known)(meta, self.stored.0.get(k).expect("a stored relation's place").index)
    }

    /// Names of the items `ordinals` (ascending) of this part: sealed ones by reference, open ones provisionally.
    fn names(&self, ordinals: &[u64]) -> Vec<ItemName> {
        let open = OpenPart::chunk(self.open_first, Arc::clone(&self.open));
        ordinals
            .iter()
            .filter_map(|o| match o.checked_sub(self.open_first) {
                None => Some(ItemName::Sealed(ItemRef { run: self.run, track: self.track, ordinal: *o })),
                Some(at) => {
                    let item = self.open.item(self.open_first, usize::try_from(at).ok()?)?;
                    Some(ItemName::Provisional(ProvisionalItem::new(
                        self.run,
                        self.track,
                        (item.start, item.end),
                        &item,
                        &open,
                    )))
                }
            })
            .collect()
    }

    /// The ordinal here of item `name`; None for one of another run or track, or not held: a sealed one past the
    /// sealed items, a provisional one not among the open items as its read saw them.
    fn ordinal_of(&self, name: &ItemName) -> Option<u64> {
        if name.run() != self.run || name.track() != self.track {
            return None;
        }
        match name {
            ItemName::Sealed(r) => (r.ordinal < self.open_first).then_some(r.ordinal),
            ItemName::Provisional(p) => p.ordinal_in(&OpenPart::chunk(self.open_first, Arc::clone(&self.open))),
        }
    }

    /// The value of the relation at place `k` of item `ordinal`; None for an item the part doesn't hold.
    fn value(&self, ordinal: u64, k: usize) -> Result<Option<u64>, StoreError> {
        if ordinal >= self.open_first {
            let at = usize::try_from(ordinal - self.open_first).unwrap_or(usize::MAX);
            return Ok(self.open.relations.get(k).and_then(|c| c.get(at)).copied());
        }
        match (self.holding)(ordinal)? {
            Some(c) => {
                let at = usize::try_from(ordinal - c.first_item).expect("a chunk holds at most CHUNK_ITEMS_MAX items");
                self.column(&c, k, |col| Some(col.get(at)))
            }
            None => Ok(None),
        }
    }

    /// The smallest and the largest value of the relation at place `k` in chunk `meta`.
    fn bounds(&self, meta: &Meta, k: usize) -> Result<(u64, u64), StoreError> {
        match self.known_bounds(meta, k) {
            Some(b) => Ok(b),
            None => self.column(meta, k, |c| c.range()),
        }
    }

    /// Ordinals of the open items whose value at place `k` lies in `lo..=hi`, into `out`.
    fn open_matches(&self, k: usize, (lo, hi): (u64, u64), out: &mut Vec<u64>) {
        if let Some(c) = self.open.relations.get(k) {
            out.extend(
                c.iter()
                    .enumerate()
                    .filter(|(_, v)| (lo..=hi).contains(*v))
                    .map(|(i, _)| self.open_first + i as u64),
            );
        }
    }

    /// Every item whose value at place `k` lies in `lo..=hi`, chunk by chunk, past the chunks whose known bounds
    /// hold no such value; refused past [RELATION_SCAN_CHUNKS_MAX] chunks to read before any is read.
    fn scan(&self, k: usize, (lo, hi): (u64, u64), out: &mut Vec<u64>) -> Result<Scanned, StoreError> {
        let paged;
        let chunks = if self.paged(k) {
            paged = (self.select)(Rows::Values { lo, hi })?;
            &paged[..]
        } else {
            self.all()?
        };
        let read: Vec<&Meta> = chunks
            .iter()
            .filter(|m| self.known_bounds(m, k).is_none_or(|(min, max)| min <= hi && lo <= max))
            .collect();
        if read.len() > RELATION_SCAN_CHUNKS_MAX {
            return Err(StoreError::Refused(Refused::ScanAboveMax { chunks: read.len(), max: RELATION_SCAN_CHUNKS_MAX }));
        }
        let mut scanned = Scanned::default();
        for meta in read {
            self.column(meta, k, |col| {
                out.extend((0..col.len()).filter(|j| (lo..=hi).contains(&col.get(*j))).map(|j| meta.first_item + j as u64));
            })?;
            scanned.chunks += 1;
            scanned.items += meta.count;
        }
        self.open_matches(k, (lo, hi), out);
        scanned.items += self.open.len() as u64;
        out.sort_unstable();
        Ok(scanned)
    }

    /// Every item whose value at place `k`, of a relation that never decreases, lies in `lo..=hi`, and how many
    /// stretches between breaks held one: the range relation's through the chunks the page rows say may hold one,
    /// another's per stretch of the whole list.
    fn search(&self, k: usize, span: (u64, u64), out: &mut Vec<u64>) -> Result<usize, StoreError> {
        if self.paged(k) {
            return self.search_paged(k, span, out);
        }
        let chunks = self.all()?;
        let mut hits = Vec::new();
        let mut from = 0usize;
        while from < chunks.len() {
            let to = chunks.iter().skip(from + 1).position(|c| c.relation_break).map_or(chunks.len(), |p| from + 1 + p);
            let before = out.len();
            self.search_stretch(k, chunks.get(from..to).expect("a stretch of the list"), span, out)?;
            hits.push(out.len() > before);
            from = to;
        }
        let before = out.len();
        self.open_matches(k, span, out);
        Ok(stretches_hit(&hits, out.len() > before))
    }

    /// [Self::search] of the range relation: the chunks whose range reaches into the span, lower bounds in each, the
    /// stretches counted by [stretches_of].
    fn search_paged(&self, k: usize, span: (u64, u64), out: &mut Vec<u64>) -> Result<usize, StoreError> {
        let mut hits = Vec::new();
        for meta in (self.select)(Rows::Values { lo: span.0, hi: span.1 })? {
            let before = out.len();
            self.lower_bounds(&meta, k, span, out)?;
            if out.len() > before {
                hits.push((meta.first_item, meta.relation_break));
            }
        }
        let before = out.len();
        self.open_matches(k, span, out);
        stretches_of(&hits, out.len() > before, |after, before| self.break_between(after, before))
    }

    /// Whether a chunk starting after item `after` and before item `before` starts a stretch: read through the pages
    /// that hold those items.
    fn break_between(&self, after: u64, before: u64) -> Result<bool, StoreError> {
        let Some(start) = after.checked_add(1).filter(|s| *s < before) else {
            return Ok(false);
        };
        let between = (self.select)(Rows::Items { start, end: before })?;
        Ok(between.iter().any(|c| c.relation_break && c.first_item > after && c.first_item < before))
    }

    /// The chunks of `stretch`, one between breaks of a relation that never decreases, holding a value in `lo..=hi`:
    /// a search of the first whose largest value reaches `lo`, then lower bounds in each up to the first past `hi`.
    fn search_stretch(&self, k: usize, stretch: &[Meta], (lo, hi): (u64, u64), out: &mut Vec<u64>) -> Result<(), StoreError> {
        let (mut a, mut b) = (0, stretch.len());
        while a < b {
            let mid = a + (b - a) / 2;
            if self.bounds(stretch.get(mid).expect("mid lies in the stretch"), k)?.1 < lo {
                a = mid + 1;
            } else {
                b = mid;
            }
        }
        for meta in stretch.get(a..).unwrap_or_default() {
            if self.bounds(meta, k)?.0 > hi {
                break;
            }
            self.lower_bounds(meta, k, (lo, hi), out)?;
        }
        Ok(())
    }

    /// The items of chunk `meta` whose value at place `k`, of a relation that never decreases, lies in `lo..=hi`,
    /// found by lower bounds, into `out`.
    fn lower_bounds(&self, meta: &Meta, k: usize, (lo, hi): (u64, u64), out: &mut Vec<u64>) -> Result<(), StoreError> {
        let (from, to) = self.column(meta, k, |col| {
            let from = col.lower_bound(lo).expect("a relation that never decreases is in the starts codec");
            let to = match hi.checked_add(1) {
                Some(h) => col.lower_bound(h).expect("a relation that never decreases is in the starts codec"),
                None => col.len(),
            };
            (from, to)
        })?;
        out.extend((from..to).map(|j| meta.first_item + j as u64));
        Ok(())
    }

    /// The item of this part enclosing `span` (see [Relations::enclosing]), read chunk by chunk with the open ones,
    /// past the chunks that start after it or end before its end, found through the page rows; refused past
    /// [RELATION_SCAN_CHUNKS_MAX] chunks to read.
    fn enclosing(&self, (start, end): (i64, i64)) -> Result<(Option<EventItem>, Scanned), StoreError> {
        let read = (self.select)(Rows::Encloses { start, end })?;
        if read.len() > RELATION_SCAN_CHUNKS_MAX {
            return Err(StoreError::Refused(Refused::ScanAboveMax { chunks: read.len(), max: RELATION_SCAN_CHUNKS_MAX }));
        }
        let span = TickSpan::new(Tick(start), Tick(end.max(start)));
        let mut items = Vec::new();
        let mut scanned = Scanned::default();
        for meta in &read {
            let parsed = (self.fetch)(meta)?;
            read_items(&parsed, 0, span, &mut items)?;
            scanned.chunks += 1;
            scanned.items += meta.count;
        }
        self.open.items(self.open_first, span, &mut items);
        scanned.items += self.open.len() as u64;
        // the newest start, then the last written (the largest ordinal) of those with that start
        let best = items
            .into_iter()
            .filter(|i| encloses(i.start, i.end, start, end))
            .max_by_key(|i| (i.start, i.ordinal));
        Ok((best, scanned))
    }
}

/// How many stretches between breaks hold an item a search found: `sealed` says it of each stretch of sealed chunks
/// in order, `open` of the open items, which continue the last stretch (they are checked against the newest sealed
/// item).
fn stretches_hit(sealed: &[bool], open: bool) -> usize {
    let hit = sealed.iter().filter(|h| **h).count();
    hit + usize::from(open && !sealed.last().copied().unwrap_or(false))
}

/// How many stretches between breaks hold an item a search found, from the chunks that found one: `hits` the first
/// item of each and whether it starts a stretch, by first item, `open` whether the open items found one. Two hits lie
/// in one stretch unless the later starts one or `break_between(a, b)` says a chunk starting after item `a` and before
/// item `b` does; the open items continue the last stretch unless one starts after the last hit (`b` [u64::MAX]).
/// The count [stretches_hit] gives over the whole list.
fn stretches_of<E>(hits: &[(u64, bool)], open: bool, mut break_between: impl FnMut(u64, u64) -> Result<bool, E>) -> Result<usize, E> {
    let mut stretches = 0usize;
    let mut last: Option<u64> = None;
    for (first, starts) in hits {
        let new = match last {
            None => true,
            Some(after) => *starts || break_between(after, *first)?,
        };
        stretches += usize::from(new);
        last = Some(*first);
    }
    if open {
        let new = match last {
            None => true,
            Some(after) => break_between(after, u64::MAX)?,
        };
        stretches += usize::from(new);
    }
    Ok(stretches)
}

/// Whether an item spanning `ps..pe` encloses one spanning `cs..ce`: `c` starts at or after `p`'s start and ends at or
/// before its end, inside `p`'s ticks `[start, end)`; an instant encloses only an instant at its tick.
fn encloses(ps: i64, pe: i64, cs: i64, ce: i64) -> bool {
    if ps == pe {
        cs == ps && ce == cs
    } else {
        ps <= cs && ce <= pe && cs < pe
    }
}

/// Lookups by relation value on one events track: in its run and in its run's backfill run, see the module docs of
/// `read::relations`.
pub struct Relations<'a> {
    def: TrackDefOwned,
    run: Part<'a>,
    backfill: Option<Part<'a>>,
}

impl core::fmt::Debug for Relations<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Relations")
            .field("track", &self.def.number)
            .field("run", &self.run.run)
            .field("backfill", &self.backfill.as_ref().map(|b| b.run))
            .finish_non_exhaustive()
    }
}

/// A part over the sealed chunks and open items of snapshot `t`, read through `cache`, which keeps the bounds a read
/// learns.
fn snapshot_part<'a>(run: RunId, t: &'a TrackSnapshot, stored: StoredValues, cache: &'a ChunkCache) -> Part<'a> {
    let locs: Arc<[&'a ChunkLoc]> = t.sealed.iter().collect();
    let metas: Arc<[Meta]> = locs
        .iter()
        .enumerate()
        .map(|(i, c)| Meta {
            loc: Loc::Sealed(i),
            first_item: c.first_item,
            count: c.count,
            first_tick: c.first_tick,
            latest_end: c.latest_end,
            range: c.range,
            relation_break: c.relation_break,
            values: c.values.clone(),
        })
        .collect();
    let id = t.id;
    let at = |locs: Arc<[&'a ChunkLoc]>| {
        move |m: &Meta| match m.loc {
            Loc::Sealed(i) => *locs.get(i).expect("a chunk of this part"),
            Loc::Chain(_) => unreachable!("a snapshot's part holds its sealed chunks only"),
        }
    };
    let loc = at(Arc::clone(&locs));
    let fetch: FetchChunk<'a> = Box::new(move |m| {
        let c = loc(m);
        cache.checked(id, c, &t.sealed.cell(c))?.map_err(StoreError::Damaged)
    });
    let (known, learn) = (at(Arc::clone(&locs)), at(locs));
    let listed = Arc::clone(&metas);
    let held = Arc::clone(&metas);
    Part {
        run,
        track: id,
        tape: stored.tape(),
        stored,
        select: Box::new(move |rows| {
            let takes = |m: &&Meta| rows.holds(m.first_item..m.end_item(), m.range, (m.first_tick, m.latest_end));
            Ok(match rows {
                Rows::Items { start, end } => {
                    let from = metas.partition_point(|m| m.end_item() <= start);
                    let to = metas.partition_point(|m| m.first_item < end);
                    metas.get(from..to.max(from)).unwrap_or_default().iter().filter(takes).cloned().collect()
                }
                _ => metas.iter().filter(takes).cloned().collect(),
            })
        }),
        holding: Box::new(move |ordinal| {
            let at = held.partition_point(|m| m.end_item() <= ordinal);
            Ok(held.get(at).filter(|m| m.first_item <= ordinal).cloned())
        }),
        list: Box::new(move || Ok(listed.to_vec())),
        all: OnceLock::new(),
        fetch,
        known: Box::new(move |m, relation| cache.relation_bounds(known(m), relation)),
        learn: Box::new(move |m, relation, b| cache.learn_relation_bounds(learn(m), relation, b)),
        open_first: t.sealed.items(),
        open: Arc::clone(&t.open),
    }
}

/// The most chunks a chain's lookups remember holding their items ([chain_part]): past it they start again.
const HOLDING_KNOWN_MAX: usize = 1 << 16;

/// The meta of chain chunk `c`.
fn chain_meta(c: &ChunkRef) -> Meta {
    Meta {
        loc: Loc::Chain(*c),
        first_item: c.first_item,
        count: c.count,
        first_tick: c.first_tick,
        latest_end: c.latest_end,
        range: c.range,
        relation_break: c.relation_break,
        values: None,
    }
}

/// The chain chunk of `m`.
fn chain_ref(m: &Meta) -> &ChunkRef {
    match &m.loc {
        Loc::Chain(c) => c,
        Loc::Sealed(_) => unreachable!("a chain's part holds its chunks only"),
    }
}

/// The chunk of track `track` in chain `r` holding item `ordinal`, through the chunks `known` holds, by first item:
/// each the chunk holding every item it holds, so a warm lookup is a search of them. A chunk found through the
/// pages is known so once it is also the one found for its first item: then no chunk before it reaches into it.
fn chain_holding<P: PieceSources>(
    r: &ChainReader<P>,
    track: TrackId,
    known: &Mutex<BTreeMap<u64, ChunkRef>>,
    ordinal: u64,
) -> Result<Option<Meta>, StoreError> {
    let lock = || known.held("no panic holds the chunks known");
    if let Some(c) = lock().range(..=ordinal).next_back().map(|(_, c)| *c).filter(|c| ordinal < c.end_item()) {
        return Ok(Some(chain_meta(&c)));
    }
    let Some(c) = r.chunk_holding(track, ordinal)? else {
        return Ok(None);
    };
    if c.first_item == ordinal || r.chunk_holding(track, c.first_item)? == Some(c) {
        let mut k = lock();
        if k.len() >= HOLDING_KNOWN_MAX {
            k.clear();
        }
        k.insert(c.first_item, c);
    }
    Ok(Some(chain_meta(&c)))
}

/// A part over the chunks and the live log's unsealed items of track `track` in chain `r`, read through the chunks,
/// page rows and bounds `r` keeps: only the pages a lookup's answer may lie in are read ([Rows]).
fn chain_part<P: PieceSources>(r: &ChainReader<P>, track: TrackId, stored: StoredValues) -> Result<Part<'_>, StoreError> {
    let fetch: FetchChunk<'_> = Box::new(move |m| {
        let c = chain_ref(m);
        // the verdict cell of the chunk's first item: the one the track's directory holds for it
        match r.parsed_chunk_in(track, c, None, super::check::Keep::Yes)? {
            ChunkParsed::Read(p) => Ok(p),
            ChunkParsed::Skip => Err(StoreError::Damaged(r.chunk_damage(c))),
            ChunkParsed::Stop(d) => Err(StoreError::Damaged(d)),
        }
    });
    let key = move |m: &Meta, relation: u16| {
        let c = chain_ref(m);
        (track, c.piece, c.offset, relation)
    };
    let (open_first, open) = match r.unsealed(track) {
        Some((first, open)) => (first, open),
        None => (r.last_chunk(track)?.map_or(0, |c| c.end_item()), OpenChunk::default()),
    };
    let holding = Mutex::new(r.marks().lock("run.relations"), BTreeMap::new());
    Ok(Part {
        run: r.run,
        track,
        tape: stored.tape(),
        stored,
        select: Box::new(move |rows| Ok(r.chunks_where(track, rows)?.iter().map(chain_meta).collect())),
        holding: Box::new(move |ordinal| chain_holding(r, track, &holding, ordinal)),
        list: Box::new(move || Ok(r.chunks(track)?.iter().map(chain_meta).collect())),
        all: OnceLock::new(),
        fetch,
        known: Box::new(move |m, relation| r.relation_bounds.held("no panic holds the bounds kept").get(&key(m, relation))),
        learn: Box::new(move |m, relation, b| r.relation_bounds.held("no panic holds the bounds kept").put(key(m, relation), b)),
        open_first,
        open: Arc::new(open),
    })
}

impl<'a> Relations<'a> {
    /// The lookups of track `track` of run snapshot `run`, its backfill copy from the snapshot's backfill run, chunks
    /// read through `cache`. Refuses a track the snapshot doesn't hold or `def` isn't of.
    ///
    /// The lookups keep no chunk of their own: a chunk `cache` no longer holds is read and parsed again on each lookup
    /// that needs it, so their speed follows the cache's size. With 1M items (245 chunks), a value takes about 0.3 µs
    /// through a cache of 256 MiB and about 5 µs through one of 1 MiB (the relations bench of
    /// `eventfull_benchmarks`).
    pub fn of_snapshot(run: &'a RunSnapshot, def: &TrackDefOwned, cache: &'a ChunkCache) -> Result<Self, StoreError> {
        let id = crate::describe::track_def_id(def);
        let t = run.tracks.get(&id).ok_or(StoreError::Refused(Refused::UnknownTrackId { id }))?;
        let stored = StoredValues::of(def);
        let backfill = run
            .backfill
            .as_ref()
            .and_then(|b| b.tracks.get(&id).map(|t| snapshot_part(b.run, t, StoredValues::of(&backfill_def(def)), cache)));
        Ok(Relations {
            def: def.clone(),
            run: snapshot_part(run.run, t, stored, cache),
            backfill,
        })
    }

    /// The lookups of events track `track` of chain `run`, its backfill copy from chain `backfill`, the backfill run's
    /// events chain: None says the run has no backfill run ([Store::read_relations](crate::Store::read_relations)
    /// finds it).
    pub fn of_chain<P: PieceSources>(
        run: &'a ChainReader<P>,
        backfill: Option<&'a ChainReader<P>>,
        track: TrackId,
    ) -> Result<Self, StoreError> {
        let def = run
            .described
            .track_by_id(track)
            .ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?
            .clone();
        run.events_number(track)?;
        let stored = StoredValues::of(&def);
        let backfill = backfill
            .filter(|b| b.described.track_by_id(track).is_some())
            .map(|b| chain_part(b, track, StoredValues::of(&backfill_def(&def))))
            .transpose()?;
        Ok(Relations { run: chain_part(run, track, stored)?, def, backfill })
    }

    /// The place of relation `name` among the track's relations; None when it has none of that name.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: a definition holds at most `RELATIONS_MAX` relations.
    pub fn relation(&self, name: &str) -> Option<u16> {
        self.def
            .relations
            .iter()
            .position(|r| r.name == name)
            .map(|i| u16::try_from(i).expect("a definition holds at most RELATIONS_MAX relations"))
    }

    /// The place among the stored values of relation `relation`; refused for a relation whose items carry no value.
    fn stored_place(&self, relation: u16) -> Result<usize, StoreError> {
        self.run
            .stored
            .0
            .iter()
            .position(|s| s.index == relation)
            .ok_or(StoreError::Refused(Refused::NoRelationValues { track: self.def.number.get(), relation }))
    }

    /// The part an item of run `run` is in: the track's own or its backfill copy.
    fn part(&self, run: RunId) -> Option<&Part<'a>> {
        if run == self.run.run {
            Some(&self.run)
        } else {
            self.backfill.as_ref().filter(|b| b.run == run)
        }
    }

    /// The name of item `item` of this view: its [ItemRef](eventfull_core::ItemRef) when its chunk is sealed, else
    /// provisional. None for an item the view doesn't hold.
    pub fn name(&self, item: Placed) -> Option<ItemName> {
        let (part, o) = match item {
            Placed::Run(o) => (Some(&self.run), o),
            Placed::Late(o) => (self.backfill.as_ref(), o),
        };
        part?.names(&[o]).pop()
    }

    /// The value of relation `relation` (its place in the definition) of item `item`. None for an item this view
    /// doesn't hold: of another run or track, sealed after this view, or provisional and named by a read whose open
    /// items began elsewhere ([Store::resolve](crate::Store::resolve) names it again).
    pub fn value(&self, item: &ItemName, relation: u16) -> Result<Option<u64>, StoreError> {
        let k = self.stored_place(relation)?;
        match self.part(item.run()).and_then(|p| Some((p, p.ordinal_of(item)?))) {
            Some((part, o)) => part.value(o, k),
            None => Ok(None),
        }
    }

    /// The items whose value of relation `relation` lies in `lo..=hi`, in the run and in its backfill run.
    pub fn find(&self, relation: u16, lo: u64, hi: u64) -> Result<Related, StoreError> {
        let k = self.stored_place(relation)?;
        let mut out = Related::default();
        if lo > hi {
            return Ok(out);
        }
        let monotone = self.run.stored.0.get(k).is_some_and(|s| s.monotone);
        let mut found = Vec::new();
        if monotone {
            out.break_in_span = self.run.search(k, (lo, hi), &mut found)? > 1;
        } else {
            self.run.scan(k, (lo, hi), &mut found)?;
        }
        out.items = self.run.names(&found);
        if let Some(b) = &self.backfill {
            found.clear();
            out.late_scanned = Some(b.scan(k, (lo, hi), &mut found)?);
            out.late = b.names(&found);
        }
        Ok(out)
    }

    /// The parent of item `item`: its [PARENT] value, the parent item's ordinal in the relation's target track; None
    /// as [Self::value] says. Refused for a track without a [PARENT] relation that carries values.
    pub fn parent_item(&self, item: &ItemName) -> Result<Option<u64>, StoreError> {
        let relation = self
            .relation(PARENT)
            .ok_or(StoreError::Refused(Refused::NoRelationValues { track: self.def.number.get(), relation: u16::MAX }))?;
        self.value(item, relation)
    }

    /// The items of this track whose [PARENT] is item `parent` of the relation's target track.
    pub fn children(&self, parent: u64) -> Result<Related, StoreError> {
        let relation = self
            .relation(PARENT)
            .ok_or(StoreError::Refused(Refused::NoRelationValues { track: self.def.number.get(), relation: u16::MAX }))?;
        self.find(relation, parent, parent)
    }

    /// The item of this track enclosing `span` by time ([EventReads::enclosing]), late ones included: of those that
    /// enclose it, the one with the newest start; of one start, the run's last written before any late one, and of
    /// late ones the last sealed. `reads` are the reads of this track in its run. What was scanned of the backfill run
    /// comes with it, and the item is named as [Related] names items.
    pub fn enclosing(&self, reads: &EventReads<'_>, span: TickSpan) -> Result<(Option<ItemName>, Option<Scanned>), StoreError> {
        let (start, end) = (span.start().0, span.end().0);
        let run = reads.enclosing(span)?;
        let Some(b) = &self.backfill else {
            return Ok((run.and_then(|o| self.name(Placed::Run(o))), None));
        };
        let (late, scanned) = b.enclosing((start, end))?;
        let run_start = match run {
            Some(o) => reads.times(o)?.map(|t| t.start),
            None => None,
        };
        let pick = match (run, run_start, late) {
            (Some(o), Some(s), Some(l)) if s >= l.start => Some(Placed::Run(o)),
            (_, _, Some(l)) => Some(Placed::Late(l.ordinal)),
            (Some(o), _, None) => Some(Placed::Run(o)),
            (None, _, None) => None,
        };
        Ok((pick.and_then(|p| self.name(p)), Some(scanned)))
    }
}

/// The name of a relation without values naming a state track an item is read with; a track with several names
/// each `context.<name>`.
pub const CONTEXT: &str = "context";

/// Bytes of the run a relation target names (ww_tape `RelationTarget::run`): the run record's hash, without the nonce
/// of the run's id.
///
/// Every conversion between a run id and a target's run goes through [target_run].
pub const TARGET_RUN_LEN: usize = 16;

/// The bytes a relation target names run `run` by.
///
/// Two runs of one record (a decoder run twice over one input) give the same bytes: a target naming them is ambiguous,
/// refused by [Store::context_at](crate::Store::context_at), never guessed.
pub fn target_run(run: RunId) -> [u8; TARGET_RUN_LEN] {
    run.record
}

/// A context of a track at a tick, see [Store::context_at](crate::Store::context_at).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextAt {
    /// The relation's place in the track's definition.
    pub relation: u16,
    pub target: RelationTarget,
    /// The target's item in force; None where the store holds no run the target names.
    pub state: Option<StateAt>,
}

/// Whether `name` names a context relation ([CONTEXT]).
fn is_context(name: &str) -> bool {
    name == CONTEXT || name.strip_prefix(CONTEXT).is_some_and(|rest| rest.starts_with('.'))
}

impl RunReader {
    /// The context relations of `track` ([CONTEXT], no values), in the order of its definition, with their place.
    pub(crate) fn context_relations(&self, track: TrackId) -> Result<Vec<(u16, RelationTarget)>, StoreError> {
        let def = self
            .chain_of(track)
            .described
            .track_by_id(track)
            .ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?;
        Ok(def
            .relations
            .iter()
            .enumerate()
            .filter_map(|(i, r)| match (is_context(&r.name), r.values, r.target) {
                (true, ww_tape::RelationValues::None, Some(target)) => {
                    Some((u16::try_from(i).expect("a definition holds at most RELATIONS_MAX relations"), target))
                }
                _ => None,
            })
            .collect())
    }

    /// The item in force at tick `at` of state track `track` of this run ([ChainReader::state_at]). A late put stays
    /// in its state track's run, so no backfill run changes the answer. Refuses a track this run doesn't hold or that
    /// is not a state events track.
    pub(crate) fn target_state(&self, track: TrackId, at: Tick) -> Result<StateAt, StoreError> {
        let number = self
            .events
            .described
            .track_by_id(track)
            .ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?
            .number
            .get();
        self.events.state_at(track, at)?.ok_or(StoreError::Refused(Refused::WrongKind { number }))
    }
}

impl EventReads<'_> {
    /// The ordinal of the item enclosing `span`: of the items that enclose it, the one with the newest start, the
    /// last written of those with the same start. None when no item encloses it. Late items are in the backfill run:
    /// [Relations::enclosing] covers both.
    pub fn enclosing(&self, span: TickSpan) -> Result<Option<u64>, StoreError> {
        let (start, end) = (span.start().0, span.end().0);
        let Some(last) = self.last_at_or_before(start)? else {
            return Ok(None);
        };
        // no item up to `last` reaches the span's end: none encloses it
        match self.node(0..last + 1)? {
            Some(n) if n.latest_end >= end => {}
            _ => return Ok(None),
        }
        let mut found = None;
        self.scan(0..last + 1, true, |b| {
            let hit = (0..b.starts.len()).rev().find(|&i| match (b.starts.get(i), b.ends.get(i)) {
                (Some(s), Some(e)) => encloses(*s, *e, start, end),
                _ => false,
            });
            match hit {
                Some(i) => {
                    found = Some(b.first + i as u64);
                    ControlFlow::Break(())
                }
                None => ControlFlow::Continue(()),
            }
        })?;
        Ok(found)
    }
}

#[cfg(test)]
mod tests {

    use proptest::prelude::*;

    use super::{BoundsKept, RELATION_BOUNDS_KEPT_MAX, encloses, stretches_hit, stretches_of};

    proptest! {
        /// Stretches counted from the chunks that found items, asking only about the chunks between them, equal the
        /// count over the whole list: chunks numbered by first item, `starts` marking a break, `found` the hits.
        #[test]
        fn stretches_of_hits_equal_stretches_of_the_whole_list(
            chunks in prop::collection::vec((any::<bool>(), any::<bool>()), 0..40),
            open in any::<bool>(),
        ) {
            let mut sealed = Vec::new();
            for (i, (starts, found)) in chunks.iter().enumerate() {
                if i == 0 || *starts {
                    sealed.push(false);
                }
                if *found {
                    *sealed.last_mut().expect("a stretch") = true;
                }
            }
            let hits: Vec<(u64, bool)> =
                chunks.iter().enumerate().filter(|(_, c)| c.1).map(|(i, c)| (i as u64 * 3, c.0)).collect();
            let between = |after: u64, before: u64| {
                Ok::<_, ()>(chunks.iter().enumerate().any(|(i, c)| c.0 && i as u64 * 3 > after && (i as u64 * 3) < before))
            };
            prop_assert_eq!(stretches_of(&hits, open, between), Ok(stretches_hit(&sealed, open)));
        }
    }

    #[test]
    fn open_items_join_the_last_stretch_only() {
        assert_eq!(stretches_hit(&[true, false], true), 2, "an earlier stretch and the open items: a break between");
        assert_eq!(stretches_hit(&[false, true], true), 1, "the last stretch goes on in the open items");
        assert_eq!(stretches_hit(&[], true), 1);
        assert_eq!(stretches_hit(&[true, false, true], false), 2);
        assert_eq!(stretches_hit(&[false], false), 0);
    }

    #[test]
    fn a_span_encloses_what_lies_inside_its_ticks() {
        assert!(encloses(0, 10, 0, 10));
        assert!(encloses(0, 10, 2, 5));
        assert!(encloses(0, 10, 9, 9), "an instant inside");
        assert!(!encloses(0, 10, 10, 10), "an instant at the end is past it");
        assert!(!encloses(0, 10, 5, 11));
        assert!(!encloses(2, 10, 1, 5));
        assert!(encloses(4, 4, 4, 4), "an instant encloses an instant at its tick");
        assert!(!encloses(4, 4, 4, 5));
    }

    #[test]
    fn bounds_kept_start_again_at_their_max() {
        let mut b = BoundsKept::default();
        for k in 0..RELATION_BOUNDS_KEPT_MAX {
            b.put(k, (0, 1));
        }
        assert_eq!(b.get(&0), Some((0, 1)));
        b.put(RELATION_BOUNDS_KEPT_MAX, (2, 3));
        assert_eq!(
            (b.get(&0), b.get(&RELATION_BOUNDS_KEPT_MAX)),
            (None, Some((2, 3))),
            "dropped, then the new one kept"
        );
        assert_eq!(b.0.len(), 1);
    }
}
