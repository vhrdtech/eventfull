//! Where a timeline reads one run's track from, as streams of parts in order of first start.
//!
//! A run written here or followed gives a [TrackSnapshot]: sealed chunks in order of start, read through the chunk
//! cache, then its open chunk. A run read from its files gives its chunks sorted by first tick with how far every
//! chunk up to each reaches ([ChunkOrder], made once per opened run and track), then what a stopped writer left
//! unsealed. Each stream passes over parts outside the range read or owned by another run without reading them,
//! filters a part it reads to the items its run owns, and gives a part that doesn't read as damage ([Loaded]).
//!
//! Opened runs are kept per store ([Readers]) until the least recently used past [RUN_READERS_MAX], each only while
//! its files are unchanged ([Stamp]): the same chain folders, each with as many files and its newest piece as long. Any
//! run may be reopened and written on after its close, so a timeline checks that once per run it reads.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, OnceLock};

use eventfull_core::{RunId, TrackId};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::SerializeShrinkWrapOwned as _;
use ww_tape::DescribeOwned;
use ww_tape::piece::ChainEnd;

use crate::describe::Described;
use crate::error::{StoreError, io};
use crate::layout::RunDir;
use crate::live::{ChunkCache, ChunkLoc, OpenChunk, OpenPart, TrackSnapshot};
use crate::merge::{Loaded, Owned, PartStream, Sealed, keep_owned, owned_parts, owner_at, owns_all, touches};
use crate::read::{ChunkRef, Damage, ItemColumns, RunReader, decode_items};
use crate::sync::Guarded;
use crate::verdicts::{Answer, Cell, VerdictCell};

/// Most runs whose opened files a store keeps for its timelines; the least recently used goes first.
pub const RUN_READERS_MAX: usize = 256;

/// A run's files opened, with each track's chunks in order of first tick.
pub(crate) struct RunIndex {
    pub reader: RunReader,
    orders: Mutex<BTreeMap<TrackId, Arc<ChunkOrder<ChunkRef>>>>,
    /// The run's definitions, series in chains of their own included, made on first ask
    described: OnceLock<Arc<Described>>,
}

impl RunIndex {
    pub(crate) fn new(reader: RunReader) -> Self {
        Self { reader, orders: Mutex::default(), described: OnceLock::new() }
    }

    /// What the run's definitions and typed items say, its series in chains of their own included: made once.
    pub(crate) fn described(&self) -> Result<Arc<Described>, StoreError> {
        if let Some(d) = self.described.get() {
            return Ok(Arc::clone(d));
        }
        let d = Arc::new(described_of(&self.reader)?);
        Ok(Arc::clone(self.described.get_or_init(|| d)))
    }

    pub(crate) fn order(&self, track: TrackId) -> Arc<ChunkOrder<ChunkRef>> {
        let mut orders = self.orders.held("no panic holds the chunk orders");
        Arc::clone(
            orders
                .entry(track)
                .or_insert_with(|| Arc::new(ChunkOrder::new(self.reader.chain_of(track).chunks(track).iter()))),
        )
    }

    /// Whether every chain of the run ends at a close as read, none missing or failed.
    pub(crate) fn closed(&self) -> bool {
        let r = &self.reader;
        r.missing.is_empty()
            && r.failed.is_empty()
            && std::iter::once(&r.events).chain(r.series.values()).all(|c| c.end() != ChainEnd::Unclosed)
    }
}

/// What `run`'s definitions and typed items say: its events chain's, and the definitions of each series in a chain
/// of its own, which may be there alone, with its clock: a run of series only has no events chain to define them.
fn described_of(run: &RunReader) -> Result<Described, StoreError> {
    let mut d = run.events.described().clone();
    for (track, chain) in &run.series {
        if d.track_by_id(*track).is_none()
            && let Some(def) = chain.described().track_by_id(*track)
        {
            let number = def.clock.get();
            if let Some(c) = chain.described().clocks.get(&number).filter(|_| !d.clocks.contains_key(&number)) {
                let clock = DescribeOwned::Clock(crate::describe::clock_to_tape(number, c));
                d.take(&clock.to_ww_bytes_owned().map_err(StoreError::Encode)?)?;
            }
            d.take(&DescribeOwned::Track(def.clone()).to_ww_bytes_owned().map_err(StoreError::Encode)?)?;
        }
    }
    Ok(d)
}

/// What a [ChunkOrder] needs of a chunk.
pub(crate) trait ChunkTicks: Clone {
    /// First start, last start, latest end and first item.
    fn ticks(&self) -> (i64, i64, i64, u64);
}

impl ChunkTicks for ChunkRef {
    fn ticks(&self) -> (i64, i64, i64, u64) {
        (self.first_tick, self.last_tick, self.latest_end, self.first_item)
    }
}

impl ChunkTicks for ChunkLoc {
    fn ticks(&self) -> (i64, i64, i64, u64) {
        (self.first_tick, self.last_tick, self.latest_end, self.first_item)
    }
}

/// A track's chunks in order of first tick, and how far each and every one before it reach.
#[derive(Debug)]
pub(crate) struct ChunkOrder<C> {
    chunks: Vec<C>,
    reach: Vec<i64>,
    /// Past the latest end and the last start of every chunk
    end: Option<i64>,
    /// The most chunks whose starts share one tick
    depth: usize,
}

impl<C: ChunkTicks> ChunkOrder<C> {
    pub(crate) fn new<'a>(chunks: impl Iterator<Item = &'a C>) -> Self
    where
        C: 'a,
    {
        let mut chunks: Vec<C> = chunks.cloned().collect();
        chunks.sort_by_key(|c| {
            let (first, _, _, item) = c.ticks();
            (first, item)
        });
        let mut at = i64::MIN;
        let reach = chunks
            .iter()
            .map(|c| {
                let (_, last, end, _) = c.ticks();
                at = at.max(end).max(last);
                at
            })
            .collect();
        let end = chunks
            .iter()
            .map(|c| {
                let (_, last, end, _) = c.ticks();
                end.max(last.saturating_add(1))
            })
            .max();
        // each chunk holds starts from its first to its last tick: +1 there, -1 past it, ends before starts
        let mut edges: Vec<(i64, i8)> = Vec::with_capacity(chunks.len() * 2);
        for c in &chunks {
            let (first, last, _, _) = c.ticks();
            edges.push((first, 1));
            edges.push((last.max(first).saturating_add(1), -1));
        }
        edges.sort_unstable();
        let (mut at, mut depth) = (0usize, 0usize);
        for (_, d) in edges {
            if d > 0 {
                at += 1;
                depth = depth.max(at);
            } else {
                at -= 1;
            }
        }
        Self { chunks, reach, end, depth }
    }

    /// The most chunks whose starts share one tick: 1 for chunks that follow each other (2 where a tick's items
    /// were cut into two), more where they overlap; 0 for none. A merge holds that many chunks of the track there.
    pub(crate) fn depth(&self) -> usize {
        self.depth
    }

    /// The chunks, in order of first tick, then first item.
    pub(crate) fn chunks(&self) -> &[C] {
        &self.chunks
    }

    /// The index of the first chunk that, or a chunk before it, reaches `tick` or later.
    fn reaching(&self, tick: i64) -> usize {
        self.reach.partition_point(|x| *x < tick)
    }
}

/// What a run's files are at one moment: each chain folder's name, how many piece files it holds, and the length of
/// the newest piece (the greatest name). A writer adding a piece, appending or finishing changes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Stamp(Vec<(std::ffi::OsString, usize, u64)>);

impl Stamp {
    /// The stamp of the files of run folder `dir` now.
    pub(crate) fn of(dir: &RunDir) -> Result<Self, StoreError> {
        let mut chains = vec![dir.events()];
        chains.extend(
            dir.series_chains()
                .map_err(io("listing the series chains", dir.path()))?
                .into_iter()
                .map(|(_, p)| p),
        );
        let mut out = Vec::with_capacity(chains.len());
        for chain in chains {
            let name = chain.file_name().map(std::ffi::OsStr::to_os_string).unwrap_or_default();
            let entries = match std::fs::read_dir(&chain) {
                Ok(e) => e,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    out.push((name, 0, 0));
                    continue;
                }
                Err(e) => return Err(io("listing a chain", &chain)(e)),
            };
            let (mut count, mut newest) = (0usize, None);
            for e in entries {
                let e = e.map_err(io("listing a chain", &chain))?;
                // a lock file comes and goes with its piece's writer: no change of the run's data
                if !e.file_name().to_str().is_some_and(crate::layout::is_piece_name) {
                    continue;
                }
                count += 1;
                if newest.as_ref().is_none_or(|n: &std::fs::DirEntry| e.file_name() > n.file_name()) {
                    newest = Some(e);
                }
            }
            let len = match newest {
                Some(n) => n.metadata().map_err(io("reading a piece's length", &chain))?.len(),
                None => 0,
            };
            out.push((name, count, len));
        }
        Ok(Self(out))
    }
}

/// The opened runs a store keeps, see the [module docs](self).
#[derive(Default)]
pub(crate) struct Readers {
    /// Each run's index, its last use, and the stamp of its files taken before it was opened
    runs: BTreeMap<RunId, (Arc<RunIndex>, u64, Stamp)>,
    order: BTreeMap<u64, RunId>,
    uses: u64,
}

impl Readers {
    /// Run `id` as kept, and the stamp its files had: it may be used while they still do.
    pub(crate) fn get(&mut self, id: RunId) -> Option<(Arc<RunIndex>, Stamp)> {
        let (index, used, stamp) = self.runs.get_mut(&id)?;
        self.order.remove(used);
        self.uses += 1;
        *used = self.uses;
        self.order.insert(self.uses, id);
        Some((Arc::clone(index), stamp.clone()))
    }

    /// Keep `index` of run `id`, with the stamp of its files taken before it was opened.
    pub(crate) fn put(&mut self, id: RunId, index: Arc<RunIndex>, stamp: Stamp) {
        self.remove(id);
        while self.runs.len() >= RUN_READERS_MAX
            && let Some((_, old)) = self.order.pop_first()
        {
            self.runs.remove(&old);
        }
        self.uses += 1;
        self.order.insert(self.uses, id);
        self.runs.insert(id, (index, self.uses, stamp));
    }

    pub(crate) fn remove(&mut self, id: RunId) {
        if let Some((_, used, _)) = self.runs.remove(&id) {
            self.order.remove(&used);
        }
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.runs.len()
    }
}

/// Where one run's items of a track are read from.
#[derive(Clone)]
pub(crate) enum Source {
    /// A run being written, here or followed from another process.
    Snap {
        run: RunId,
        track: TrackSnapshot,
        cache: Arc<ChunkCache>,
    },
    /// A run's files.
    Chain {
        run: RunId,
        index: Arc<RunIndex>,
        track: TrackId,
        order: Arc<ChunkOrder<ChunkRef>>,
        /// What a writer that stopped left unsealed, or a state track's items, and the ordinal of its first item
        unsealed: Option<(u64, Arc<OpenChunk>)>,
        /// Ordinals of the unsealed items that may be wrong, sorted: a state track's items whose state a lost block
        /// of puts may have ended early
        suspect: Arc<[u64]>,
    },
}

/// The first and last start and the end of the reach of an open chunk's items.
fn open_bounds(o: &OpenChunk) -> Option<(i64, i64, i64)> {
    let (first, last) = (*o.starts.first()?, *o.starts.last()?);
    let end = o.ends.iter().copied().max().unwrap_or(last).max(last);
    Some((first, last, end))
}

/// The span from the first start to past the last start and the latest end.
fn part_span(first: i64, last: i64, end: i64) -> TickSpan {
    let end = end.max(last.saturating_add(1));
    TickSpan::new(Tick(first), Tick(end.max(first))).expect("the end is past the first start")
}

impl Source {
    pub(crate) fn run(&self) -> RunId {
        match self {
            Self::Snap { run, .. } | Self::Chain { run, .. } => *run,
        }
    }

    /// The span from the first item's start to past the last start and the latest end; None for no items.
    pub(crate) fn extent(&self) -> Option<TickSpan> {
        let mut spans: Vec<TickSpan> = Vec::with_capacity(2);
        match self {
            Self::Snap { track, .. } => {
                if let (Some(first), Some(end)) = (track.sealed.first_tick(), track.sealed.end()) {
                    spans.push(part_span(first, first, end));
                }
                if let Some((f, l, e)) = open_bounds(&track.open) {
                    spans.push(part_span(f, l, e));
                }
            }
            Self::Chain { order, unsealed, .. } => {
                if let (Some(c), Some(end)) = (order.chunks.first(), order.end) {
                    spans.push(part_span(c.first_tick, c.first_tick, end));
                }
                if let Some((f, l, e)) = unsealed.as_ref().and_then(|(_, o)| open_bounds(o)) {
                    spans.push(part_span(f, l, e));
                }
            }
        }
        spans.into_iter().reduce(TickSpan::hull)
    }

    /// The most sealed chunks of this source whose starts share one tick ([ChunkOrder::depth]).
    pub(crate) fn overlap_depth(&self) -> usize {
        match self {
            Self::Snap { track, .. } => track.sealed.by_start().depth(),
            Self::Chain { order, .. } => order.depth(),
        }
    }

    /// This source's parts that overlap `range` and that run `slot` of `owned` owns some starts of, as a stream.
    pub(crate) fn stream(&self, slot: usize, range: Option<TickSpan>, owned: Arc<[Owned]>) -> Box<dyn PartStream> {
        let filter = Arc::new(Filter { range, owned, slot });
        match self {
            Self::Snap { track, cache, .. } => {
                let at = if track.sealed.is_ordered() {
                    SnapAt::Listed(range.map_or((0, 0), |r| track.sealed.locate(r.start().0)))
                } else {
                    let order = track.sealed.by_start();
                    let at = range.map_or(0, |r| order.reaching(r.start().0));
                    SnapAt::Sorted(order, at)
                };
                Box::new(SnapStream {
                    track: track.clone(),
                    cache: Arc::clone(cache),
                    at,
                    filter,
                    open: true,
                })
            }
            Self::Chain { index, track, order, unsealed, suspect, .. } => {
                let at = range.map_or(0, |r| order.reaching(r.start().0));
                Box::new(ChainStream {
                    index: Arc::clone(index),
                    track: *track,
                    order: Arc::clone(order),
                    at,
                    filter,
                    unsealed: unsealed.clone(),
                    suspect: Arc::clone(suspect),
                })
            }
        }
    }
}

/// Which items a stream gives: those overlapping the range whose start its run owns.
struct Filter {
    range: Option<TickSpan>,
    owned: Arc<[Owned]>,
    slot: usize,
}

/// What a filter makes of a part whose items start from `first` to `last` and reach `reach`.
enum Verdict {
    /// Every later part starts past the range.
    Past,
    /// Nothing of it shows.
    Skip,
    Read,
}

impl Filter {
    fn verdict(&self, first: i64, last: i64, reach: i64) -> Verdict {
        if let Some(r) = self.range {
            let past = if r.is_instant() { first > r.start().0 } else { first >= r.end().0 };
            if past {
                return Verdict::Past;
            }
            if reach < r.start().0 {
                return Verdict::Skip;
            }
        }
        if touches(&self.owned, self.slot, first, last) {
            Verdict::Read
        } else {
            Verdict::Skip
        }
    }

    /// A part whose items start from `first` to `last` that doesn't read: a hole over the starts its run owns.
    fn damaged(&self, first: i64, last: i64, damage: Damage) -> Loaded {
        let starts = TickSpan::new(Tick(first), Tick(last.saturating_add(1).max(first))).expect("ordered");
        Loaded::Damaged {
            spans: owned_parts(&self.owned, self.slot, starts, self.range),
            damage,
        }
    }

    /// Whether an item starting at a tick shows, of a part whose items start from `first` to `last`: its run owns
    /// the tick.
    fn shows(&self, first: i64, last: i64) -> impl Fn(i64) -> bool + '_ {
        let all = owns_all(&self.owned, self.slot, first, last);
        move |t| all || owner_at(&self.owned, t).and_then(|i| self.owned.get(i)).is_some_and(|o| o.run == self.slot)
    }

    /// The open items `open`, numbered from `first_ordinal`, as a part.
    fn open(&self, open: &Arc<OpenChunk>, first_ordinal: u64) -> Loaded {
        let (f, l, _) = open_bounds(open).expect("an open part holds items");
        let mut items = Vec::new();
        open.items(first_ordinal, self.range, &mut items);
        if !owns_all(&self.owned, self.slot, f, l) {
            keep_owned(&mut items, &self.owned, self.slot);
        }
        Loaded::Items {
            items: ItemColumns::from_items(items, 0),
            open: Some(Arc::new(OpenPart { first_ordinal, chunk: Arc::clone(open) })),
            again: None,
        }
    }
}

/// The first start of a part that shows, of the next sealed chunk and of the open items: None for neither.
fn next_of(sealed: Option<i64>, open: Option<i64>) -> Option<i64> {
    match (sealed, open) {
        (Some(s), Some(o)) => Some(s.min(o)),
        (s, o) => s.or(o),
    }
}

/// Whether the open items come before the next sealed chunk: their first start is earlier.
fn open_first(sealed: Option<i64>, open: Option<i64>) -> bool {
    open.is_some_and(|o| sealed.is_none_or(|s| o < s))
}

/// A sealed chunk of a snapshot read through `cache` as a part, decoded again the same way when let go.
fn snap_chunk(cache: &Arc<ChunkCache>, track: &TrackSnapshot, c: &ChunkLoc, filter: &Arc<Filter>) -> Result<Loaded, StoreError> {
    let id = track.id;
    let read = move |cache: &ChunkCache, cell: &Cell, c: &ChunkLoc, filter: &Filter, from: usize| -> Result<Loaded, StoreError> {
        let parsed = match cache.checked(id, c, cell)? {
            Ok(parsed) => parsed,
            Err(damage) => return Ok(filter.damaged(c.first_tick, c.last_tick, damage)),
        };
        let items = decode_items(&parsed, from, filter.range, &filter.shows(c.first_tick, c.last_tick))?;
        Ok(Loaded::Items { items, open: None, again: None })
    };
    let cell = track.sealed.cell(c);
    let mut loaded = read(cache, &cell, c, filter, 0)?;
    if let Loaded::Items { again, .. } = &mut loaded {
        let (cache, c, filter, held) = (Arc::clone(cache), c.clone(), Arc::clone(filter), cell.clone());
        *again = Some(Sealed {
            again: Box::new(move |from| read(&cache, &cell, &c, &filter, from)),
            readable: Box::new(move || held.get().answer(false) == Answer::Read),
        });
    }
    Ok(loaded)
}

/// Where a [SnapStream] is among its sealed chunks.
enum SnapAt {
    /// The list's own place: its order is order of start
    Listed((usize, usize)),
    /// An index into the chunks sorted by start, for a list whose chunks overlap
    Sorted(Arc<ChunkOrder<ChunkLoc>>, usize),
}

/// A [Source::Snap] as a stream.
struct SnapStream {
    track: TrackSnapshot,
    cache: Arc<ChunkCache>,
    at: SnapAt,
    filter: Arc<Filter>,
    /// The open chunk is still to come
    open: bool,
}

impl SnapStream {
    fn chunk(&self) -> Option<&ChunkLoc> {
        match &self.at {
            SnapAt::Listed(pos) => self.track.sealed.at(*pos),
            SnapAt::Sorted(order, i) => order.chunks.get(*i),
        }
    }

    fn step(&mut self) {
        match &mut self.at {
            SnapAt::Listed(pos) => *pos = self.track.sealed.after(*pos),
            SnapAt::Sorted(_, i) => *i += 1,
        }
    }

    fn end(&mut self) {
        match &mut self.at {
            SnapAt::Listed(pos) => *pos = (usize::MAX, 0),
            SnapAt::Sorted(order, i) => *i = order.chunks.len(),
        }
    }

    /// The first start of the next sealed chunk that shows, passing over those that don't.
    fn next_sealed(&mut self) -> Option<i64> {
        while let Some(c) = self.chunk() {
            match self.filter.verdict(c.first_tick, c.last_tick, c.latest_end.max(c.last_tick)) {
                Verdict::Read => return Some(c.first_tick),
                Verdict::Skip => self.step(),
                Verdict::Past => self.end(),
            }
        }
        None
    }

    /// The first start of the open items when they show and are still to come.
    fn next_open(&mut self) -> Option<i64> {
        if self.open
            && let Some((f, l, e)) = open_bounds(&self.track.open)
            && matches!(self.filter.verdict(f, l, e), Verdict::Read)
        {
            return Some(f);
        }
        self.open = false;
        None
    }
}

impl PartStream for SnapStream {
    fn next_first(&mut self) -> Option<i64> {
        let sealed = self.next_sealed();
        next_of(sealed, self.next_open())
    }

    fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
        let (sealed, open) = (self.next_sealed(), self.next_open());
        if open_first(sealed, open) {
            self.open = false;
            return Ok(Some(self.filter.open(&self.track.open, self.track.sealed.items())));
        }
        let Some(c) = self.chunk() else { return Ok(None) };
        let loaded = snap_chunk(&self.cache, &self.track, c, &self.filter)?;
        // stepped past only once loaded: a failed load is tried again
        self.step();
        Ok(Some(loaded))
    }
}

/// A chunk of a run's files as a part, decoded again the same way when let go.
fn chain_chunk(index: &Arc<RunIndex>, track: TrackId, c: &ChunkRef, filter: &Arc<Filter>) -> Result<Loaded, StoreError> {
    let read = move |index: &RunIndex, c: &ChunkRef, filter: &Filter, from: usize| -> Result<Loaded, StoreError> {
        let shows = filter.shows(c.first_tick, c.last_tick);
        Ok(match index.reader.chain_of(track).chunk_columns(track, c, from, filter.range, &shows)? {
            Err(damage) => filter.damaged(c.first_tick, c.last_tick, damage),
            Ok(items) => Loaded::Items { items, open: None, again: None },
        })
    };
    let mut loaded = read(index, c, filter, 0)?;
    if let Loaded::Items { again, .. } = &mut loaded {
        let readable = index.reader.chain_of(track).readable(track, c);
        let (index, c, filter) = (Arc::clone(index), *c, Arc::clone(filter));
        *again = Some(Sealed {
            again: Box::new(move |from| read(&index, &c, &filter, from)),
            readable,
        });
    }
    Ok(loaded)
}

/// A [Source::Chain] as a stream.
struct ChainStream {
    index: Arc<RunIndex>,
    track: TrackId,
    order: Arc<ChunkOrder<ChunkRef>>,
    at: usize,
    filter: Arc<Filter>,
    unsealed: Option<(u64, Arc<OpenChunk>)>,
    suspect: Arc<[u64]>,
}

impl ChainStream {
    fn next_sealed(&mut self) -> Option<i64> {
        while let Some(c) = self.order.chunks.get(self.at) {
            match self.filter.verdict(c.first_tick, c.last_tick, c.latest_end.max(c.last_tick)) {
                Verdict::Read => return Some(c.first_tick),
                Verdict::Skip => self.at += 1,
                Verdict::Past => self.at = self.order.chunks.len(),
            }
        }
        None
    }

    fn next_open(&mut self) -> Option<i64> {
        if let Some((_, open)) = &self.unsealed
            && let Some((f, l, e)) = open_bounds(open)
            && matches!(self.filter.verdict(f, l, e), Verdict::Read)
        {
            return Some(f);
        }
        self.unsealed = None;
        None
    }
}

impl PartStream for ChainStream {
    fn next_first(&mut self) -> Option<i64> {
        let sealed = self.next_sealed();
        next_of(sealed, self.next_open())
    }

    fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
        let (sealed, open) = (self.next_sealed(), self.next_open());
        if open_first(sealed, open) {
            let (first, open) = self.unsealed.take().expect("next_open found the unsealed items");
            let mut loaded = self.filter.open(&open, first);
            if let Loaded::Items { items, .. } = &mut loaded
                && !self.suspect.is_empty()
            {
                items.mark_suspect(&self.suspect);
            }
            return Ok(Some(loaded));
        }
        let Some(c) = self.order.chunks.get(self.at) else { return Ok(None) };
        let loaded = chain_chunk(&self.index, self.track, c, &self.filter)?;
        // stepped past only once loaded: a failed load is tried again
        self.at += 1;
        Ok(Some(loaded))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(root: &std::path::Path) -> Arc<RunIndex> {
        let dir = crate::layout::RunDir::new(root, RunId { record: [0; 16], nonce: 0 });
        std::fs::create_dir(dir.path()).expect("folder");
        Arc::new(RunIndex::new(
            RunReader::open(&dir, crate::ReadMode::Prefix).expect("an empty folder reads as an empty run"),
        ))
    }

    #[test]
    fn the_least_recently_used_run_goes_first() {
        let root = tempfile::tempdir().expect("scratch");
        let mut r = Readers::default();
        let id = |n: usize| RunId { record: [0; 16], nonce: n as u64 + 1 };
        let i = index(root.path());
        let stamp = Stamp(Vec::new());
        for n in 0..RUN_READERS_MAX {
            r.put(id(n), Arc::clone(&i), stamp.clone());
        }
        assert!(r.get(id(0)).is_some(), "used again");
        r.put(id(RUN_READERS_MAX), Arc::clone(&i), stamp);
        assert_eq!(r.len(), RUN_READERS_MAX);
        assert!(r.get(id(0)).is_some(), "kept: used last but one");
        assert!(r.get(id(1)).is_none(), "the least recently used went");
    }

    #[test]
    fn a_stamp_changes_with_a_piece_added_or_grown() {
        let root = tempfile::tempdir().expect("scratch");
        let dir = crate::layout::RunDir::new(root.path(), RunId { record: [0; 16], nonce: 0 });
        std::fs::create_dir_all(dir.events()).expect("folder");
        let empty = Stamp::of(&dir).expect("stamp");
        std::fs::write(dir.events().join("00000000.wwt"), b"ab").expect("piece");
        let one = Stamp::of(&dir).expect("stamp");
        assert_ne!(one, empty);
        std::fs::write(dir.events().join("00000000.wwt"), b"abc").expect("grown");
        let grown = Stamp::of(&dir).expect("stamp");
        assert_ne!(grown, one);
        std::fs::write(dir.events().join("00000001.wwt"), b"").expect("another");
        assert_ne!(Stamp::of(&dir).expect("stamp"), grown);
        std::fs::create_dir(dir.series(TrackId(7))).expect("a series chain");
        let more = Stamp::of(&dir).expect("stamp");
        assert_eq!(more.0.len(), 2);
        assert_eq!(Stamp::of(&dir).expect("stamp"), more, "unchanged files, one stamp");
        std::fs::write(dir.events().join("00000001.wwt"), b"a").expect("grown");
        assert_ne!(Stamp::of(&dir).expect("stamp"), more, "the piece grew");
    }
}
