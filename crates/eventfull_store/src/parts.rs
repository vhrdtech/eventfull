//! Where a timeline reads one run's track from, as streams of parts in order of first start.
//!
//! A run written here or followed gives a [TrackSnapshot]: sealed chunks in order of start, read through the chunk
//! cache, then its open chunk. A run read from its files gives its chunks sorted by first tick with how far every
//! chunk up to each reaches ([ChunkOrder], made once per opened run and track), then what a stopped writer left
//! unsealed. Each stream passes over parts outside the range read or owned by another run without reading them,
//! filters a part it reads to the items its run owns, and gives a part that doesn't read as damage ([Loaded]).
//!
//! Opened runs are kept per store ([Readers]): a finished one until it is the least recently used past
//! [RUN_READERS_MAX], one not finished only while its files are unchanged ([Stamp]): the same chain folders, each
//! with as many files and its newest piece as long. A timeline checks that once per run it reads.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use eventfull_core::{RunId, TrackId};
use eventfull_time::{Tick, TickSpan};
use ww_tape::Block;

use crate::error::{StoreError, io};
use crate::layout::RunDir;
use crate::live::{ChunkCache, OpenChunk, TrackSnapshot};
use crate::merge::{Loaded, Owned, PartStream, keep_owned, owned_parts, owns_all, touches};
use crate::read::{ChunkRef, Damage, EventItem, RunReader, read_items};

/// Most runs whose opened files a store keeps for its timelines; the least recently used goes first.
pub const RUN_READERS_MAX: usize = 256;

/// A run's files opened, with each track's chunks in order of first tick.
pub(crate) struct RunIndex {
    pub reader: RunReader,
    orders: Mutex<BTreeMap<TrackId, Arc<ChunkOrder>>>,
}

impl RunIndex {
    pub(crate) fn new(reader: RunReader) -> Self {
        RunIndex { reader, orders: Mutex::default() }
    }

    pub(crate) fn order(&self, track: TrackId) -> Arc<ChunkOrder> {
        let mut orders = self.orders.lock().expect("no panic holds the chunk orders");
        Arc::clone(
            orders
                .entry(track)
                .or_insert_with(|| Arc::new(ChunkOrder::new(self.reader.chain_of(track).chunks(track)))),
        )
    }

    /// Whether every chain of the run is finished: its files change no more.
    pub(crate) fn finished(&self) -> bool {
        let r = &self.reader;
        r.missing.is_empty()
            && r.failed.is_empty()
            && std::iter::once(&r.events).chain(r.series.values()).all(|c| c.finish_state().is_some())
    }
}

/// A track's chunks of one chain in order of first tick, and how far each and every one before it reach.
pub(crate) struct ChunkOrder {
    chunks: Vec<ChunkRef>,
    reach: Vec<i64>,
    /// Past the latest end and the last start of every chunk
    end: Option<i64>,
}

impl ChunkOrder {
    fn new(chunks: &[ChunkRef]) -> Self {
        let mut chunks = chunks.to_vec();
        chunks.sort_by_key(|c| (c.first_tick, c.first_item));
        let mut at = i64::MIN;
        let reach = chunks
            .iter()
            .map(|c| {
                at = at.max(c.latest_end).max(c.last_tick);
                at
            })
            .collect();
        let end = chunks.iter().map(|c| c.latest_end.max(c.last_tick.saturating_add(1))).max();
        ChunkOrder { chunks, reach, end }
    }
}

/// What a run's files are at one moment: each chain folder's name, how many files it holds, and the length of the
/// newest piece (the greatest name). A writer adding a piece, appending or finishing changes it.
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
        Ok(Stamp(out))
    }
}

/// The opened runs a store keeps, see the [module docs](self).
#[derive(Default)]
pub(crate) struct Readers {
    /// Each run's index, its last use, and for a run not finished the stamp of its files taken before it was opened
    runs: BTreeMap<RunId, (Arc<RunIndex>, u64, Option<Stamp>)>,
    order: BTreeMap<u64, RunId>,
    uses: u64,
}

impl Readers {
    /// Run `id` as kept, and for a run not finished the stamp its files had: it may be used while they still do.
    pub(crate) fn get(&mut self, id: RunId) -> Option<(Arc<RunIndex>, Option<Stamp>)> {
        let (index, used, stamp) = self.runs.get_mut(&id)?;
        self.order.remove(used);
        self.uses += 1;
        *used = self.uses;
        self.order.insert(self.uses, id);
        Some((Arc::clone(index), stamp.clone()))
    }

    /// Keep `index` of run `id`, with the stamp of its files taken before it was opened (None for a finished run).
    pub(crate) fn put(&mut self, id: RunId, index: Arc<RunIndex>, stamp: Option<Stamp>) {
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
        order: Arc<ChunkOrder>,
        /// What a writer that stopped left unsealed, and the ordinal of its first item
        unsealed: Option<(u64, Arc<OpenChunk>)>,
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
            Source::Snap { run, .. } | Source::Chain { run, .. } => *run,
        }
    }

    /// The span from the first item's start to past the last start and the latest end; None for no items.
    pub(crate) fn extent(&self) -> Option<TickSpan> {
        let mut spans: Vec<TickSpan> = Vec::with_capacity(2);
        match self {
            Source::Snap { track, .. } => {
                if let (Some(c), Some(end)) = (track.sealed.iter().next(), track.sealed.end()) {
                    spans.push(part_span(c.first_tick, c.first_tick, end));
                }
                if let Some((f, l, e)) = open_bounds(&track.open) {
                    spans.push(part_span(f, l, e));
                }
            }
            Source::Chain { order, unsealed, .. } => {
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

    /// This source's parts that overlap `range` and that run `slot` of `owned` owns some starts of, as a stream.
    pub(crate) fn stream(&self, slot: usize, range: Option<TickSpan>, owned: Arc<[Owned]>) -> Box<dyn PartStream> {
        let filter = Filter { range, owned, slot };
        match self {
            Source::Snap { track, cache, .. } => {
                let pos = range.map_or((0, 0), |r| track.sealed.locate(r.start().0));
                Box::new(SnapStream {
                    track: track.clone(),
                    cache: Arc::clone(cache),
                    pos,
                    filter,
                    open: true,
                })
            }
            Source::Chain { index, track, order, unsealed, .. } => {
                let at = range.map_or(0, |r| order.reach.partition_point(|x| *x < r.start().0));
                Box::new(ChainStream {
                    index: Arc::clone(index),
                    track: *track,
                    order: Arc::clone(order),
                    at,
                    filter,
                    unsealed: unsealed.clone(),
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

    fn keep(&self, items: &mut Vec<EventItem>, first: i64, last: i64) {
        if !owns_all(&self.owned, self.slot, first, last) {
            keep_owned(items, &self.owned, self.slot);
        }
    }
}

/// A [Source::Snap] as a stream.
struct SnapStream {
    track: TrackSnapshot,
    cache: Arc<ChunkCache>,
    pos: (usize, usize),
    filter: Filter,
    /// The open chunk is still to come
    open: bool,
}

impl PartStream for SnapStream {
    fn next_first(&mut self) -> Option<i64> {
        while let Some(c) = self.track.sealed.at(self.pos) {
            match self.filter.verdict(c.first_tick, c.last_tick, c.latest_end.max(c.last_tick)) {
                Verdict::Read => return Some(c.first_tick),
                Verdict::Skip => self.pos = self.track.sealed.after(self.pos),
                Verdict::Past => {
                    self.pos = (usize::MAX, 0);
                    break;
                }
            }
        }
        if self.open
            && let Some((f, l, e)) = open_bounds(&self.track.open)
            && matches!(self.filter.verdict(f, l, e), Verdict::Read)
        {
            return Some(f);
        }
        self.open = false;
        None
    }

    fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
        if self.next_first().is_none() {
            return Ok(None);
        }
        let range = self.filter.range;
        let mut items = Vec::new();
        if let Some(c) = self.track.sealed.at(self.pos) {
            let loaded = match self.cache.chunk(c)? {
                Some(bytes) => {
                    let block = Block::read(&bytes).map_err(StoreError::Block)?;
                    read_items(&block, 0, range, &mut items)?;
                    self.filter.keep(&mut items, c.first_tick, c.last_tick);
                    Loaded::Items { items, provisional: false }
                }
                None => {
                    let damage = Damage { source: 0, offset: c.offset, len: u64::from(c.len) };
                    self.filter.damaged(c.first_tick, c.last_tick, damage)
                }
            };
            // stepped past only once loaded: a failed load is tried again
            self.pos = self.track.sealed.after(self.pos);
            return Ok(Some(loaded));
        }
        self.open = false;
        let (f, l, _) = open_bounds(&self.track.open).expect("next_first found the open chunk");
        self.track.open.items(self.track.sealed.items(), range, &mut items);
        self.filter.keep(&mut items, f, l);
        Ok(Some(Loaded::Items { items, provisional: true }))
    }
}

/// A [Source::Chain] as a stream.
struct ChainStream {
    index: Arc<RunIndex>,
    track: TrackId,
    order: Arc<ChunkOrder>,
    at: usize,
    filter: Filter,
    unsealed: Option<(u64, Arc<OpenChunk>)>,
}

impl PartStream for ChainStream {
    fn next_first(&mut self) -> Option<i64> {
        while let Some(c) = self.order.chunks.get(self.at) {
            match self.filter.verdict(c.first_tick, c.last_tick, c.latest_end.max(c.last_tick)) {
                Verdict::Read => return Some(c.first_tick),
                Verdict::Skip => self.at += 1,
                Verdict::Past => {
                    self.at = self.order.chunks.len();
                    break;
                }
            }
        }
        if let Some((_, open)) = &self.unsealed
            && let Some((f, l, e)) = open_bounds(open)
            && matches!(self.filter.verdict(f, l, e), Verdict::Read)
        {
            return Some(f);
        }
        self.unsealed = None;
        None
    }

    fn load(&mut self) -> Result<Option<Loaded>, StoreError> {
        if self.next_first().is_none() {
            return Ok(None);
        }
        let range = self.filter.range;
        let mut items = Vec::new();
        if let Some(c) = self.order.chunks.get(self.at) {
            let loaded = match self.index.reader.chain_of(self.track).chunk_items(c, range, &mut items)? {
                Some(damage) => self.filter.damaged(c.first_tick, c.last_tick, damage),
                None => {
                    self.filter.keep(&mut items, c.first_tick, c.last_tick);
                    Loaded::Items { items, provisional: false }
                }
            };
            // stepped past only once loaded: a failed load is tried again
            self.at += 1;
            return Ok(Some(loaded));
        }
        let (first, open) = self.unsealed.take().expect("next_first found the unsealed items");
        let (f, l, _) = open_bounds(&open).expect("next_first found items");
        open.items(first, range, &mut items);
        self.filter.keep(&mut items, f, l);
        Ok(Some(Loaded::Items { items, provisional: true }))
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
        for n in 0..RUN_READERS_MAX {
            r.put(id(n), Arc::clone(&i), None);
        }
        assert!(r.get(id(0)).is_some(), "used again");
        r.put(id(RUN_READERS_MAX), Arc::clone(&i), None);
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
    }
}
