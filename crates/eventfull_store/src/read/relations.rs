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
//! A damaged chunk or a value a salvage could not vouch for is [StoreError::Damaged]: an answer is exact or refused.
//! A chain read in [ReadMode::Salvage](super::ReadMode::Salvage) lists no chunk it could not salvage: its lookups
//! cover the chunks it holds.
//! A state track has no backfill run (a late put stays in its run), so [ChainReader::state_at] needs none.

use core::ops::ControlFlow;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use eventfull_core::{RunId, TrackId};
use eventfull_time::{Tick, TickSpan};
use ww_tape::times::RelationColumn;
use ww_tape::{RelationTarget, TrackDefOwned};

use super::{ChainReader, ChunkParsed, ChunkRef, EventItem, EventReads, ParsedChunk, RunReader, StateAt, read_items};
use crate::error::{CodecError, Refused, StoreError};
use crate::live::{ChunkCache, ChunkLoc, OpenChunk, RunSnapshot, TrackSnapshot};
use crate::relations::{StoredValues, backfill_def};
use crate::sources::PieceSources;

/// The name of the relation whose values are the ordinal of each item's parent item in its target track.
pub const PARENT: &str = "parent";

/// Most chunks a lookup scans in one part (the run's track or its backfill copy) where no order of values lets it
/// search: 16 M items in chunks of 4096. Past it the lookup is refused ([Refused::ScanAboveMax]).
pub const RELATION_SCAN_CHUNKS_MAX: usize = 4096;

/// Bytes of chunks whose relation columns a [Relations] keeps opened for its next lookups, the least recently used
/// dropped first: the parent column of 32 M items in chunks of 4096 (2 bytes an item).
pub const RELATION_KEPT_BYTES_MAX: usize = 64 << 20;

/// A relation column opened over its chunk: checked once (every group record, the track's columns), then read.
#[derive(yoke::Yokeable)]
struct Opened<'b>(RelationColumn<'b>);

/// A column opened and the chunk it is read over, held together.
type OpenedColumn = yoke::Yoke<Opened<'static>, Arc<ParsedChunk>>;

/// The relation columns opened in one chunk, by relation place, and when the chunk was last used.
struct KeptChunk<C> {
    columns: Vec<Option<Arc<C>>>,
    used: u64,
    bytes: usize,
}

/// Relation columns opened, by chunk; each chunk's bytes counted once, whatever number of its columns are open.
struct Kept<C = OpenedColumn> {
    chunks: BTreeMap<usize, KeptChunk<C>>,
    /// Chunks by when they were last used, the least recent first.
    by_use: BTreeMap<u64, usize>,
    bytes: usize,
    uses: u64,
}

impl<C> Default for Kept<C> {
    fn default() -> Self {
        Self {
            chunks: BTreeMap::new(),
            by_use: BTreeMap::new(),
            bytes: 0,
            uses: 0,
        }
    }
}

impl<C> Kept<C> {
    /// Mark chunk `i` used now.
    fn touch(&mut self, i: usize) -> Option<&mut KeptChunk<C>> {
        let chunk = self.chunks.get_mut(&i)?;
        self.by_use.remove(&chunk.used);
        self.uses += 1;
        chunk.used = self.uses;
        self.by_use.insert(self.uses, i);
        Some(chunk)
    }

    fn get(&mut self, (i, k): (usize, usize)) -> Option<Arc<C>> {
        let col = self.chunks.get(&i)?.columns.get(k)?.as_ref().map(Arc::clone)?;
        self.touch(i);
        Some(col)
    }

    /// Keep column `k` of chunk `i`, whose chunk holds `bytes`; the least recently used chunks are dropped while past
    /// [RELATION_KEPT_BYTES_MAX], O(log kept) per drop.
    fn put(&mut self, (i, k): (usize, usize), col: Arc<C>, bytes: usize) {
        if !self.chunks.contains_key(&i) {
            self.bytes += bytes;
            self.chunks.insert(i, KeptChunk { columns: Vec::new(), used: 0, bytes });
        }
        let chunk = self.touch(i).expect("the chunk just kept");
        if chunk.columns.len() <= k {
            chunk.columns.resize_with(k + 1, || None);
        }
        *chunk.columns.get_mut(k).expect("resized to hold place k") = Some(col);
        while self.bytes > RELATION_KEPT_BYTES_MAX && self.chunks.len() > 1 {
            let (_, oldest) = self.by_use.pop_first().expect("one use per kept chunk");
            let gone = self.chunks.remove(&oldest).expect("a used chunk is kept");
            self.bytes -= gone.bytes;
        }
    }
}

/// What a lookup scanned of the backfill run's copy of the track.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Scanned {
    pub chunks: u64,
    pub items: u64,
}

/// The items a lookup by relation value found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Related {
    /// Ordinals of the items in the track's own run, ascending.
    pub items: Vec<u64>,
    /// Ordinals of late items, in the backfill run's copy of the track, ascending.
    pub late: Vec<u64>,
    /// What was scanned of the backfill run; None when the run has none.
    pub late_scanned: Option<Scanned>,
    /// Items in the span lie in more than one stretch between breaks of the run's track: its values start again
    /// somewhere in the span, so they are not one ordered run there.
    pub break_in_span: bool,
}

/// Where an item is: in the track's own run, or late, in its backfill run's copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Placed {
    Run(u64),
    Late(u64),
}

/// One sealed chunk of a part, as a lookup takes it.
#[derive(Debug, Clone, Copy)]
struct Meta {
    first_item: u64,
    count: u64,
    range: Option<(u64, u64)>,
    relation_break: bool,
}

/// How a part's chunks are read.
type FetchChunk<'a> = Box<dyn Fn(usize) -> Result<Arc<ParsedChunk>, StoreError> + 'a>;

/// One part of a lookup: the track in its run, or its backfill copy.
struct Part<'a> {
    stored: StoredValues,
    chunks: Vec<Meta>,
    fetch: FetchChunk<'a>,
    open_first: u64,
    open: Arc<OpenChunk>,
    /// Relation columns opened, kept for the next lookups
    kept: Mutex<Kept>,
}

impl Part<'_> {
    /// The column of the relation at place `k` of [Self::stored] in chunk `i`, with `f`.
    fn column<R>(&self, i: usize, k: usize, f: impl FnOnce(&RelationColumn<'_>) -> R) -> Result<R, StoreError> {
        if let Some(col) = self.kept.lock().expect("no panic holds the kept columns").get((i, k)) {
            let col: Arc<OpenedColumn> = col;
            return Ok(f(&col.get().0));
        }
        let relation = self.stored.0.get(k).expect("a stored relation's place").index;
        let meta = *self.chunks.get(i).expect("a chunk of this part");
        let tape = self.stored.tape();
        let parsed = (self.fetch)(i)?;
        let opened: OpenedColumn = yoke::Yoke::try_attach_to_cart(parsed, |p: &ParsedChunk| {
            let bad = || StoreError::Codec(CodecError::RelationRead(ww_tape::times::TimesError::Relation { relation }));
            let column = match p.relation(tape, relation) {
                Some(Ok(Some(c))) => c,
                Some(Ok(None)) | None => return Err(bad()),
                Some(Err(e)) => return Err(StoreError::Codec(CodecError::RelationRead(e))),
            };
            if column.len() as u64 != meta.count {
                return Err(bad());
            }
            if column.suspect_items().next().is_some() {
                return Err(StoreError::Refused(Refused::SuspectValues { relation, first_item: meta.first_item }));
            }
            Ok(Opened(column))
        })?;
        let opened: Arc<OpenedColumn> = Arc::new(opened);
        let r = f(&opened.get().0);
        let bytes = opened.backing_cart().held_bytes();
        self.kept.lock().expect("no panic holds the kept columns").put((i, k), opened, bytes);
        Ok(r)
    }

    /// The value of the relation at place `k` of item `ordinal`; None for an item the part doesn't hold.
    fn value(&self, ordinal: u64, k: usize) -> Result<Option<u64>, StoreError> {
        if ordinal >= self.open_first {
            let at = usize::try_from(ordinal - self.open_first).unwrap_or(usize::MAX);
            return Ok(self.open.relations.get(k).and_then(|c| c.get(at)).copied());
        }
        let i = self.chunks.partition_point(|c| c.first_item.saturating_add(c.count) <= ordinal);
        match self.chunks.get(i) {
            Some(c) if c.first_item <= ordinal => {
                let at = usize::try_from(ordinal - c.first_item).expect("a chunk holds at most CHUNK_ITEMS_MAX items");
                self.column(i, k, |col| Some(col.get(at)))
            }
            _ => Ok(None),
        }
    }

    /// The smallest and the largest value of the relation at place `k` in chunk `i`.
    fn bounds(&self, i: usize, k: usize) -> Result<(u64, u64), StoreError> {
        let meta = self.chunks.get(i).expect("a chunk of this part");
        match (self.stored.range() == Some(k), meta.range) {
            (true, Some(r)) => Ok(r),
            _ => self.column(i, k, |c| c.range()),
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

    /// Every item whose value at place `k` lies in `lo..=hi`, chunk by chunk; refused past
    /// [RELATION_SCAN_CHUNKS_MAX] chunks before any is read.
    fn scan(&self, k: usize, (lo, hi): (u64, u64), out: &mut Vec<u64>) -> Result<Scanned, StoreError> {
        if self.chunks.len() > RELATION_SCAN_CHUNKS_MAX {
            return Err(StoreError::Refused(Refused::ScanAboveMax {
                chunks: self.chunks.len(),
                max: RELATION_SCAN_CHUNKS_MAX,
            }));
        }
        let mut scanned = Scanned::default();
        for (i, meta) in self.chunks.iter().enumerate() {
            self.column(i, k, |col| {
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

    /// Every item whose value at place `k`, of a relation that never decreases, lies in `lo..=hi`: per stretch between
    /// breaks a search of the chunks, then lower bounds; and how many stretches held one.
    fn search(&self, k: usize, (lo, hi): (u64, u64), out: &mut Vec<u64>) -> Result<usize, StoreError> {
        let mut hit = 0usize;
        let mut from = 0usize;
        while from < self.chunks.len() {
            let to = self
                .chunks
                .iter()
                .skip(from + 1)
                .position(|c| c.relation_break)
                .map_or(self.chunks.len(), |p| from + 1 + p);
            let before = out.len();
            self.search_stretch(k, from..to, (lo, hi), out)?;
            hit += usize::from(out.len() > before);
            from = to;
        }
        let before = out.len();
        self.open_matches(k, (lo, hi), out);
        // the open items continue the last stretch: they are checked against the newest sealed one
        if out.len() > before && hit == 0 {
            hit = 1;
        }
        Ok(hit)
    }

    fn search_stretch(
        &self,
        k: usize,
        stretch: core::ops::Range<usize>,
        (lo, hi): (u64, u64),
        out: &mut Vec<u64>,
    ) -> Result<(), StoreError> {
        // the first chunk whose largest value reaches lo
        let (mut a, mut b) = (stretch.start, stretch.end);
        while a < b {
            let mid = a + (b - a) / 2;
            if self.bounds(mid, k)?.1 < lo {
                a = mid + 1;
            } else {
                b = mid;
            }
        }
        for i in a..stretch.end {
            let meta = *self.chunks.get(i).expect("a chunk of this part");
            let (min, _) = self.bounds(i, k)?;
            if min > hi {
                break;
            }
            let (from, to) = self.column(i, k, |col| {
                let from = col.lower_bound(lo).expect("a relation that never decreases is in the starts codec");
                let to = match hi.checked_add(1) {
                    Some(h) => col.lower_bound(h).expect("a relation that never decreases is in the starts codec"),
                    None => col.len(),
                };
                (from, to)
            })?;
            out.extend((from..to).map(|j| meta.first_item + j as u64));
        }
        Ok(())
    }

    /// The late items overlapping `span` that enclose it, read chunk by chunk with the open ones; refused past
    /// [RELATION_SCAN_CHUNKS_MAX] chunks.
    fn enclosing(&self, (start, end): (i64, i64)) -> Result<(Option<EventItem>, Scanned), StoreError> {
        if self.chunks.len() > RELATION_SCAN_CHUNKS_MAX {
            return Err(StoreError::Refused(Refused::ScanAboveMax {
                chunks: self.chunks.len(),
                max: RELATION_SCAN_CHUNKS_MAX,
            }));
        }
        let span = TickSpan::new(Tick(start), Tick(end.max(start)));
        let mut items = Vec::new();
        let mut scanned = Scanned::default();
        for (i, meta) in self.chunks.iter().enumerate() {
            let parsed = (self.fetch)(i)?;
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

/// Whether an item spanning `ps..pe` encloses one spanning `cs..ce`: `c` starts at or after `p`'s start and ends at or
/// before its end, inside `p`'s ticks `[start, end)`; an instant encloses only an instant at its tick.
fn encloses(ps: i64, pe: i64, cs: i64, ce: i64) -> bool {
    match ps == pe {
        true => cs == ps && ce == cs,
        false => ps <= cs && ce <= pe && cs < pe,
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
            .field("chunks", &self.run.chunks.len())
            .field("backfill", &self.backfill.as_ref().map(|b| b.chunks.len()))
            .finish_non_exhaustive()
    }
}

/// A part over the sealed chunks and open items of snapshot `t`, read through `cache`.
fn snapshot_part<'a>(t: &'a TrackSnapshot, stored: StoredValues, cache: &'a ChunkCache) -> Part<'a> {
    let locs: Vec<&'a ChunkLoc> = t.sealed.iter().collect();
    let chunks = locs
        .iter()
        .map(|c| Meta {
            first_item: c.first_item,
            count: c.count,
            range: c.range,
            relation_break: c.relation_break,
        })
        .collect();
    let id = t.id;
    let fetch: FetchChunk<'a> = Box::new(move |i| {
        let c = *locs.get(i).expect("a chunk of this part");
        cache.checked(id, c, &t.sealed.cell(c))?.map_err(StoreError::Damaged)
    });
    Part {
        stored,
        chunks,
        fetch,
        open_first: t.sealed.items(),
        open: Arc::clone(&t.open),
        kept: Mutex::default(),
    }
}

/// A part over the chunks and the live log's unsealed items of track `track` in chain `r`.
fn chain_part<P: PieceSources>(r: &ChainReader<P>, track: TrackId, stored: StoredValues) -> Part<'_> {
    let refs: &[ChunkRef] = r.chunks(track);
    let chunks = refs
        .iter()
        .map(|c| Meta {
            first_item: c.first_item,
            count: c.count,
            range: c.range,
            relation_break: c.relation_break,
        })
        .collect();
    let fetch: FetchChunk<'_> = Box::new(move |i| {
        let c = refs.get(i).expect("a chunk of this part");
        match r.parsed_chunk(track, c)? {
            ChunkParsed::Read(p) => Ok(p),
            ChunkParsed::Skip => Err(StoreError::Damaged(r.chunk_damage(c))),
            ChunkParsed::Stop(d) => Err(StoreError::Damaged(d)),
        }
    });
    let (open_first, open) = match r.unsealed(track) {
        Some((first, open)) => (first, open),
        None => (refs.last().map_or(0, |c| c.first_item.saturating_add(c.count)), OpenChunk::default()),
    };
    Part {
        stored,
        chunks,
        fetch,
        open_first,
        open: Arc::new(open),
        kept: Mutex::default(),
    }
}

impl<'a> Relations<'a> {
    /// The lookups of track `track` of run snapshot `run`, its backfill copy from the snapshot's backfill run, chunks
    /// read through `cache`. Refuses a track the snapshot doesn't hold or `def` isn't of.
    pub fn of_snapshot(run: &'a RunSnapshot, def: &TrackDefOwned, cache: &'a ChunkCache) -> Result<Self, StoreError> {
        let id = crate::describe::track_def_id(def);
        let t = run.tracks.get(&id).ok_or(StoreError::Refused(Refused::UnknownTrackId { id }))?;
        let stored = StoredValues::of(def);
        let backfill = run
            .backfill
            .as_ref()
            .and_then(|b| b.tracks.get(&id))
            .map(|b| snapshot_part(b, StoredValues::of(&backfill_def(def)), cache));
        Ok(Relations { def: def.clone(), run: snapshot_part(t, stored, cache), backfill })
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
            .map(|b| chain_part(b, track, StoredValues::of(&backfill_def(&def))));
        Ok(Relations { run: chain_part(run, track, stored), def, backfill })
    }

    /// The place of relation `name` among the track's relations; None when it has none of that name.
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
            .ok_or(StoreError::Refused(Refused::NoRelationValues { track: self.def.number.0, relation }))
    }

    /// The value of relation `relation` (its place in the definition) of item `item`; None for an item not held.
    pub fn value(&self, item: Placed, relation: u16) -> Result<Option<u64>, StoreError> {
        let k = self.stored_place(relation)?;
        match item {
            Placed::Run(o) => self.run.value(o, k),
            Placed::Late(o) => self.backfill.as_ref().map_or(Ok(None), |b| b.value(o, k)),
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
        if monotone {
            out.break_in_span = self.run.search(k, (lo, hi), &mut out.items)? > 1;
        } else {
            self.run.scan(k, (lo, hi), &mut out.items)?;
        }
        if let Some(b) = &self.backfill {
            out.late_scanned = Some(b.scan(k, (lo, hi), &mut out.late)?);
        }
        Ok(out)
    }

    /// The parent of item `item`: its [PARENT] value, the parent item's ordinal in the relation's target track.
    /// Refused for a track without a [PARENT] relation that carries values.
    pub fn parent_item(&self, item: Placed) -> Result<Option<u64>, StoreError> {
        let relation = self
            .relation(PARENT)
            .ok_or(StoreError::Refused(Refused::NoRelationValues { track: self.def.number.0, relation: u16::MAX }))?;
        self.value(item, relation)
    }

    /// The items of this track whose [PARENT] is item `parent` of the relation's target track.
    pub fn children(&self, parent: u64) -> Result<Related, StoreError> {
        let relation = self
            .relation(PARENT)
            .ok_or(StoreError::Refused(Refused::NoRelationValues { track: self.def.number.0, relation: u16::MAX }))?;
        self.find(relation, parent, parent)
    }

    /// The item of this track enclosing `span` by time ([EventReads::enclosing]), late ones included: of those that
    /// enclose it, the one with the newest start; of one start, the run's last written before any late one, and of
    /// late ones the last sealed. `reads` are the reads of this track in its run. What was scanned of the backfill run
    /// comes with it.
    pub fn enclosing(&self, reads: &EventReads<'_>, span: TickSpan) -> Result<(Option<Placed>, Option<Scanned>), StoreError> {
        let (start, end) = (span.start().0, span.end().0);
        let run = reads.enclosing(span)?;
        let Some(b) = &self.backfill else {
            return Ok((run.map(Placed::Run), None));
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
        Ok((pick, Some(scanned)))
    }
}

/// The name of a relation without values naming a state track an item is read with; a track with several names
/// each `context.<name>`.
pub const CONTEXT: &str = "context";

/// Bytes of the run a relation target names (ww_tape `RelationTarget::run`): the run record's hash, without the
/// nonce of the run's id. Every conversion between a run id and a target's run goes through [target_run].
pub const TARGET_RUN_LEN: usize = 16;

/// The bytes a relation target names run `run` by. Two runs of one record (a decoder run twice over one input) give
/// the same bytes: a target naming them is ambiguous, refused by the store's resolver, never guessed.
pub fn target_run(run: RunId) -> [u8; TARGET_RUN_LEN] {
    run.record
}

/// A context of a track at a tick, see [RunReader::context_at].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextAt {
    /// The relation's place in the track's definition.
    pub relation: u16,
    pub target: RelationTarget,
    /// The target's item in force; None for a target in another run, which only the store reads.
    pub state: Option<StateAt>,
}

/// Whether `name` names a context relation ([CONTEXT]).
fn is_context(name: &str) -> bool {
    name == CONTEXT || name.strip_prefix(CONTEXT).is_some_and(|rest| rest.starts_with('.'))
}

impl RunReader {
    /// What `track` is read with at tick `at`: each context relation of its definition ([CONTEXT], no values), in its
    /// order, with the target state track's item in force there ([ChainReader::state_at]). A target naming this run
    /// ([target_run]) is read from its shared chain; one naming another run comes without a state. A late put stays in its state track's
    /// run, so no backfill run changes the answer. Refuses a target this run doesn't hold or that is not a state
    /// events track.
    pub fn context_at(&self, track: TrackId, at: Tick) -> Result<Vec<ContextAt>, StoreError> {
        let chain = self.chain_of(track);
        let def = chain
            .described
            .track_by_id(track)
            .ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?;
        let mut out = Vec::new();
        for (i, r) in def.relations.iter().enumerate() {
            let (true, ww_tape::RelationValues::None, Some(target)) = (is_context(&r.name), r.values, r.target) else {
                continue;
            };
            let relation = u16::try_from(i).expect("a definition holds at most RELATIONS_MAX relations");
            if target.run != target_run(self.events.run) {
                out.push(ContextAt { relation, target, state: None });
                continue;
            }
            let id = TrackId(target.track);
            let number = self
                .events
                .described
                .track_by_id(id)
                .ok_or(StoreError::Refused(Refused::UnknownTrackId { id }))?
                .number
                .0;
            let state = self.events.state_at(id, at).ok_or(StoreError::Refused(Refused::WrongKind { number }))?;
            out.push(ContextAt { relation, target, state: Some(state) });
        }
        Ok(out)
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
    use std::sync::Arc;

    use super::{Kept, RELATION_KEPT_BYTES_MAX, encloses};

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
    fn kept_columns_drop_the_least_recently_used_chunk_counting_each_chunk_once() {
        let mut kept = Kept::<u32>::default();
        let third = RELATION_KEPT_BYTES_MAX / 3;
        kept.put((0, 0), Arc::new(0), third);
        kept.put((0, 1), Arc::new(1), third);
        assert_eq!(kept.bytes, third, "a second column of a chunk adds no bytes");
        kept.put((1, 0), Arc::new(10), third);
        kept.put((2, 0), Arc::new(20), third);
        assert_eq!(kept.get((0, 1)).as_deref(), Some(&1), "three thirds fit");
        // chunk 1 is now the least recently used: the fourth chunk drops it, not chunk 0
        kept.put((3, 0), Arc::new(30), third);
        assert_eq!(kept.get((1, 0)), None, "dropped");
        assert_eq!(kept.get((0, 0)).as_deref(), Some(&0));
        assert_eq!(kept.get((2, 0)).as_deref(), Some(&20));
        assert_eq!(kept.get((3, 0)).as_deref(), Some(&30));
        assert_eq!(kept.bytes, 3 * third);
        assert_eq!(kept.by_use.len(), kept.chunks.len(), "one use per kept chunk");
        // a chunk alone past the max is still kept: the lookup that opened it reads it next
        kept.put((4, 0), Arc::new(40), RELATION_KEPT_BYTES_MAX * 2);
        assert_eq!(kept.chunks.len(), 1);
        assert_eq!(kept.get((4, 0)).as_deref(), Some(&40));
    }
}
