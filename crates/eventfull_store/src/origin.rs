//! Origin tracks: where each item of a straightened run came from ([Store::item_origin]), and what an item of a run
//! became once straightened ([Store::item_straightened]). A [straighten](crate::straighten) writes them.
//!
//! Each events track of a straightened run has two, typed by `eventfull_core`'s bundle: its origin map
//! ([StoreNote::OriginMap]), one [OriginStretch] per stretch of items that came from consecutive items of one run, in
//! order of [OriginStretch::first]; and the same stretches in order of source run and source ordinal
//! ([StoreNote::OriginBySource]). A lookup is a binary search over a track's chunks: it decodes the chunks it probes,
//! not the track, and keeps them in a cache of at most
//! [StoreOptions::origin_cache_bytes_max](crate::StoreOptions::origin_cache_bytes_max) bytes.
//!
//! A straighten sorts the stretches by source in batches of at most [ORIGIN_SORT_BYTES_MAX] bytes, spilled to a
//! scratch folder beside the project file (`<name>.files/`[SCRATCH_DIR]) and merged from there, at most [ORIGIN_SORT_FILES_MAX] files at
//! once: its memory does not grow with the track. A store kept in memory has no folder: it sorts every stretch in
//! memory, as many as the items its bound holds.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};
use std::io::{BufReader, BufWriter, Read, Write};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eventfull_core::{Ends, EventsDef, ItemRef, OriginStretch, RunId, StoreNote, TrackId};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::{DimensionOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use crate::error::{RunRefused, StoreError, io};
use crate::events::EventsWriter;
use crate::item_name::ItemName;
use crate::store::{Store, StoreWriter};
use crate::timeline::TimelineTrack;

/// Items a straighten reads in one batch.
const BATCH_ITEMS: usize = 4096;

/// The dimension that sets an origin track apart from the events track it maps.
///
/// Its name, and its value for the origin map ([StoreNote::OriginMap]) and for the stretches by source
/// ([StoreNote::OriginBySource]).
pub const ORIGIN_DIMENSION: (&str, &str, &str) = ("eventfull.origin", "items", "sources");

/// Path of [OriginStretch] in `eventfull_core`'s bundle: the item type of an origin track.
const ORIGIN_PATH: &str = "OriginStretch";

/// Folder in the project's `<name>.files` where a straighten sorts stretches; a straighten of a run removes its own when done.
pub const SCRATCH_DIR: &str = "scratch";

/// Most bytes of stretches a straighten sorts in memory at once; more are spilled to [SCRATCH_DIR].
pub const ORIGIN_SORT_BYTES_MAX: usize = 64 << 20;

/// Most spilled batches merged at once; more are merged in passes.
pub const ORIGIN_SORT_FILES_MAX: usize = 64;

/// Default of [StoreOptions::origin_cache_bytes_max](crate::StoreOptions::origin_cache_bytes_max): 4 MiB.
pub const ORIGIN_CACHE_BYTES_DEFAULT: usize = 4 << 20;

/// The two origin tracks of an events track.
pub(crate) struct OriginDefs {
    /// The origin map, in order of the straightened ordinal
    pub(crate) map: TrackDefOwned,
    /// The same stretches in order of source
    pub(crate) by_source: TrackDefOwned,
}

/// The origin tracks of events track `def`, numbered `number` and the one after: its key, clock and dimensions with
/// [ORIGIN_DIMENSION], [OriginStretch] items typed by `eventfull_core`'s bundle. The map's items span their
/// stretches; those by source are instants at one tick, as their order is not one of time.
pub(crate) fn origin_defs(def: &TrackDefOwned, number: u32) -> OriginDefs {
    let one = |number: u32, value: &str, label: &str, ends: Ends| {
        let mut dimensions = def.dimensions.clone();
        dimensions.push(DimensionOwned { name: ORIGIN_DIMENSION.0.to_owned(), value: value.to_owned() });
        dimensions.sort_by(|a, b| a.name.cmp(&b.name));
        let krate = eventfull_core::crate_version().make_owned();
        TrackDefOwned {
            number: ww_tape::TrackNum::new(number),
            key: def.key,
            clock: def.clock,
            dimensions,
            items: ww_tape::ItemsOwned::ShrinkWrap(TypeRefOwned {
                bundle: eventfull_core::SNAPSHOT_API_HASH.to_vec(),
                krate,
                path: ORIGIN_PATH.to_owned(),
            }),
            label: format!("{}.{label}", def.label),
            repeat: ww_tape::TrackRepeat::Stream,
            kind: TrackKindOwned::Events(EventsDef { ends, flags: false }),
            owner: [0; 32],
            relations: Vec::new(),
            defined_twice: false,
        }
    };
    OriginDefs {
        map: one(number, ORIGIN_DIMENSION.1, "origin", Ends::Spans),
        by_source: one(number.saturating_add(1), ORIGIN_DIMENSION.2, "sources", Ends::Instants),
    }
}

/// Copy events track `id` (`def`), read through `track`, to `w` in order of start, and where each item came from to
/// its origin tracks `origins`; the stretches are sorted by source in `scratch`, a folder of this copy's own, or all in
/// memory for None. A state
/// track's items are put again, its origin tracks left empty: a put has no reference.
pub(crate) fn copy_track(
    w: &mut StoreWriter,
    def: &TrackDefOwned,
    origins: &OriginDefs,
    track: &Arc<TimelineTrack>,
    id: TrackId,
    scratch: Option<&Path>,
) -> Result<(), StoreError> {
    let mut h = w.add_events_track(def)?;
    let map_id = crate::describe::track_def_id(&origins.map);
    let mut o = w.add_events_track_noted(&origins.map, StoreNote::OriginMap { map: map_id, of: id })?;
    if def.repeat.state().is_some() {
        // a state track's items are puts, with no reference to keep: copied as puts, its origin tracks empty
        drop(o);
        let by_id = crate::describe::track_def_id(&origins.by_source);
        drop(w.add_events_track_noted(&origins.by_source, StoreNote::OriginBySource { map: by_id, of: id })?);
        let mut cursor = track.cursor(None)?;
        while let Some(batch) = cursor.next_batch(NonZeroUsize::new(BATCH_ITEMS).expect("not zero"))? {
            if let Some(hole) = batch.holes.first() {
                return Err(StoreError::Runs(RunRefused::Unreadable { run: hole.run }));
            }
            for i in batch.items {
                h.push(Tick(i.start), Tick(i.end), i.flags, &i.payload)?;
            }
        }
        return Ok(());
    }
    let mut sorter = match scratch {
        Some(dir) => Sorter::new(dir.to_path_buf(), ORIGIN_SORT_BYTES_MAX / core::mem::size_of::<Stretch>()),
        None => Sorter::in_memory(),
    };
    let mut stretch: Option<(OriginStretch, i64, i64)> = None;
    let mut first_start = None;
    let mut next = 0u64;
    let step = NonZeroUsize::new(BATCH_ITEMS).expect("not zero");
    let mut cursor = track.cursor(None)?;
    while let Some(batch) = cursor.next_batch(step)? {
        if let Some(hole) = batch.holes.first() {
            return Err(StoreError::Runs(RunRefused::Unreadable { run: hole.run }));
        }
        for i in batch.items {
            // the origin tracks keep references: an item still open has none
            let ItemName::Sealed(from) = i.name else {
                return Err(StoreError::Runs(RunRefused::Writing { run: i.run() }));
            };
            h.push(Tick(i.start), Tick(i.end), i.flags, &i.payload)?;
            first_start.get_or_insert(i.start);
            match &mut stretch {
                Some((s, _, last)) if s.source == from.run && s.source_first + s.count == from.ordinal => {
                    s.count += 1;
                    *last = i.start;
                }
                _ => {
                    if let Some(done) = stretch.take() {
                        sorter.push(done.0)?;
                        push_stretch(&mut o, done)?;
                    }
                    let s = OriginStretch {
                        first: next,
                        count: 1,
                        source: from.run,
                        source_first: from.ordinal,
                    };
                    stretch = Some((s, i.start, i.start));
                }
            }
            next += 1;
        }
    }
    if let Some(done) = stretch {
        sorter.push(done.0)?;
        push_stretch(&mut o, done)?;
    }
    drop(o);
    let by_id = crate::describe::track_def_id(&origins.by_source);
    let mut b = w.add_events_track_noted(&origins.by_source, StoreNote::OriginBySource { map: by_id, of: id })?;
    let at = Tick(first_start.unwrap_or(0));
    sorter.finish(&mut |s| b.push(at, at, 0, &s.to_ww_bytes_owned().map_err(StoreError::Encode)?))
}

/// Stretch `s`, from the start of its first item to that of its last, as an item of an origin map.
fn push_stretch(o: &mut EventsWriter, (s, first, last): (OriginStretch, i64, i64)) -> Result<(), StoreError> {
    o.push(Tick(first), Tick(last), 0, &s.to_ww_bytes_owned().map_err(StoreError::Encode)?)
}

/// A stretch as the sort keeps it: its source as an index into [Sorter::sources].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stretch {
    source: u32,
    source_first: u64,
    first: u64,
    count: u64,
}

/// Bytes of a [Stretch] in a spilled batch.
const STRETCH_BYTES: usize = 4 + 8 + 8 + 8;

impl Stretch {
    fn encode(&self) -> [u8; STRETCH_BYTES] {
        let mut out = [0u8; STRETCH_BYTES];
        let parts: [&[u8]; 4] = [
            &self.source.to_le_bytes(),
            &self.source_first.to_le_bytes(),
            &self.first.to_le_bytes(),
            &self.count.to_le_bytes(),
        ];
        let mut at = 0;
        for p in parts {
            out.get_mut(at..at + p.len()).expect("the parts fill the record").copy_from_slice(p);
            at += p.len();
        }
        out
    }

    fn decode(b: &[u8; STRETCH_BYTES]) -> Self {
        let u64_at = |at: usize| u64::from_le_bytes(b.get(at..at + 8).and_then(|s| s.try_into().ok()).expect("8 bytes in the record"));
        Self {
            source: u32::from_le_bytes(b.get(..4).and_then(|s| s.try_into().ok()).expect("4 bytes in the record")),
            source_first: u64_at(4),
            first: u64_at(12),
            count: u64_at(20),
        }
    }
}

/// Stretches sorted by source run, then source ordinal, in memory up to `cap` of them and in spilled batches past it.
struct Sorter {
    /// Where batches spill; None keeps them all in memory
    dir: Option<PathBuf>,
    cap: usize,
    /// The source runs, in order of first sight; a stretch names its source by place here
    sources: Vec<RunId>,
    /// Each source's place in `sources` by run id order: what the sort compares
    rank: Vec<u32>,
    buf: Vec<Stretch>,
    files: Vec<PathBuf>,
    made: usize,
}

impl Sorter {
    fn new(dir: PathBuf, cap: usize) -> Self {
        Self { dir: Some(dir), cap: cap.max(1), ..Self::in_memory() }
    }

    /// A sorter that never spills: every stretch stays in memory.
    fn in_memory() -> Self {
        Self {
            dir: None,
            cap: usize::MAX,
            sources: Vec::new(),
            rank: Vec::new(),
            buf: Vec::new(),
            files: Vec::new(),
            made: 0,
        }
    }

    fn push(&mut self, s: OriginStretch) -> Result<(), StoreError> {
        let source = if let Some(i) = self.sources.iter().position(|r| *r == s.source) {
            i
        } else {
            self.sources.push(s.source);
            let mut order: Vec<usize> = (0..self.sources.len()).collect();
            order.sort_by_key(|i| self.sources.get(*i).copied());
            self.rank = vec![0; order.len()];
            for (rank, i) in order.into_iter().enumerate() {
                *self.rank.get_mut(i).expect("one rank per source") = u32::try_from(rank).expect("few sources");
            }
            self.sources.len() - 1
        };
        let source = u32::try_from(source).expect("a run has few backfill runs");
        self.buf.push(Stretch {
            source,
            source_first: s.source_first,
            first: s.first,
            count: s.count,
        });
        if self.buf.len() >= self.cap {
            let file = self.spill()?;
            self.files.push(file);
        }
        Ok(())
    }

    fn key(&self, s: &Stretch) -> (u32, u64) {
        (*self.rank.get(s.source as usize).expect("a stretch names a known source"), s.source_first)
    }

    /// Sort the stretches in memory and write them to a new file of `dir`.
    fn spill(&mut self) -> Result<PathBuf, StoreError> {
        let mut buf = std::mem::take(&mut self.buf);
        buf.sort_unstable_by_key(|s| self.key(s));
        let path = self.next_path()?;
        let mut out = BufWriter::new(std::fs::File::create(&path).map_err(io("making a sort file", &path))?);
        for s in &buf {
            out.write_all(&s.encode()).map_err(io("writing a sort file", &path))?;
        }
        out.flush().map_err(io("writing a sort file", &path))?;
        Ok(path)
    }

    fn next_path(&mut self) -> Result<PathBuf, StoreError> {
        let dir = self.dir.as_ref().expect("only a sorter with a folder spills: its cap is reached");
        std::fs::create_dir_all(dir).map_err(io("making the sort folder", dir))?;
        self.made += 1;
        Ok(dir.join(format!("{}.bin", self.made)))
    }

    /// Hand every stretch to `f`, sorted.
    fn finish(mut self, f: &mut dyn FnMut(OriginStretch) -> Result<(), StoreError>) -> Result<(), StoreError> {
        let to_stretch = |sorter: &Self, s: Stretch| OriginStretch {
            first: s.first,
            count: s.count,
            source: *sorter.sources.get(s.source as usize).expect("a stretch names a known source"),
            source_first: s.source_first,
        };
        if self.files.is_empty() {
            let mut buf = std::mem::take(&mut self.buf);
            buf.sort_unstable_by_key(|s| self.key(s));
            return buf.into_iter().try_for_each(|s| f(to_stretch(&self, s)));
        }
        if !self.buf.is_empty() {
            let file = self.spill()?;
            self.files.push(file);
        }
        while self.files.len() > ORIGIN_SORT_FILES_MAX {
            let mut merged = Vec::new();
            let files = std::mem::take(&mut self.files);
            for group in files.chunks(ORIGIN_SORT_FILES_MAX) {
                let path = self.next_path()?;
                let mut out = BufWriter::new(std::fs::File::create(&path).map_err(io("making a sort file", &path))?);
                self.merge(group, &mut |s| out.write_all(&s.encode()).map_err(io("writing a sort file", &path)))?;
                out.flush().map_err(io("writing a sort file", &path))?;
                for g in group {
                    std::fs::remove_file(g).map_err(io("removing a sort file", g))?;
                }
                merged.push(path);
            }
            self.files = merged;
        }
        let files = std::mem::take(&mut self.files);
        self.merge(&files, &mut |s| f(to_stretch(&self, s)))
    }

    /// Merge the sorted files `files` into `f`.
    fn merge(&self, files: &[PathBuf], f: &mut dyn FnMut(Stretch) -> Result<(), StoreError>) -> Result<(), StoreError> {
        let mut readers = Vec::with_capacity(files.len());
        let mut heads = BinaryHeap::new();
        for (i, path) in files.iter().enumerate() {
            let mut r = BufReader::new(std::fs::File::open(path).map_err(io("opening a sort file", path))?);
            if let Some(s) = read_stretch(&mut r, path)? {
                heads.push(Reverse((self.key(&s), i, s.first)));
                readers.push((r, Some(s)));
            } else {
                readers.push((r, None));
            }
        }
        while let Some(Reverse((_, i, _))) = heads.pop() {
            let (r, head) = readers.get_mut(i).expect("heads name readers");
            let s = head.take().expect("a reader in the heap has a head");
            f(s)?;
            let path = files.get(i).expect("one path per reader");
            if let Some(n) = read_stretch(r, path)? {
                heads.push(Reverse((self.key(&n), i, n.first)));
                *head = Some(n);
            }
        }
        Ok(())
    }
}

/// The next stretch of a sort file; None at its end.
fn read_stretch(r: &mut impl Read, path: &Path) -> Result<Option<Stretch>, StoreError> {
    let mut b = [0u8; STRETCH_BYTES];
    match r.read_exact(&mut b) {
        Ok(()) => Ok(Some(Stretch::decode(&b))),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(io("reading a sort file", path)(e)),
    }
}

/// A chunk of an origin track, `at` in run `run`'s track `map`, as the cache keys it.
type ChunkKey = (RunId, TrackId, usize);

/// What the cache keeps of a chunk: its stretches, or only its first, what a binary search probes.
#[derive(Debug, Clone)]
enum Kept {
    Chunk(Arc<[OriginStretch]>),
    Head(OriginStretch),
}

impl Kept {
    /// The bytes it takes, its key and place in the cache included.
    fn bytes(&self) -> usize {
        let stretches = match self {
            Self::Chunk(c) => c.len(),
            Self::Head(_) => 1,
        };
        stretches * core::mem::size_of::<OriginStretch>() + core::mem::size_of::<(ChunkKey, bool, Self, u64)>()
    }
}

/// Decoded chunks of origin tracks and the first stretches of chunks a search probed, let go past a byte budget:
/// chunks first, the least recently used first.
#[derive(Debug, Default)]
pub(crate) struct OriginCache {
    /// By chunk and whether it is a head
    kept: BTreeMap<(ChunkKey, bool), (Kept, u64)>,
    bytes: usize,
    clock: u64,
}

impl OriginCache {
    fn get(&mut self, key: ChunkKey, head: bool) -> Option<Kept> {
        self.clock += 1;
        let clock = self.clock;
        self.kept.get_mut(&(key, head)).map(|(k, used)| {
            *used = clock;
            k.clone()
        })
    }

    /// Keep `kept` under `key`; past `bytes_max`, let go of the least recently used other chunks, then heads: a head
    /// spares a search a decode for a few bytes.
    fn put(&mut self, key: ChunkKey, kept: Kept, bytes_max: usize) {
        self.clock += 1;
        let at = (key, matches!(kept, Kept::Head(_)));
        self.bytes += kept.bytes();
        if let Some((old, _)) = self.kept.insert(at, (kept, self.clock)) {
            self.bytes -= old.bytes();
        }
        while self.bytes > bytes_max {
            let others = self.kept.iter().filter(|(k, _)| **k != at);
            let Some(oldest) = others.min_by_key(|((_, head), (_, used))| (*head, *used)).map(|(k, _)| *k) else {
                break;
            };
            if let Some((k, _)) = self.kept.remove(&oldest) {
                self.bytes -= k.bytes();
            }
        }
    }

    /// Bytes it holds now.
    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }
}

/// Which origin track of an events track a lookup searches.
#[derive(Clone, Copy)]
enum Order {
    /// The origin map, by straightened ordinal
    Map,
    /// The stretches by source
    BySource,
}

impl Store {
    /// The item that item `item` of a straightened run came from: of the run straightened or one of its backfill
    /// runs ([StoreNote::OriginMap]). None when its run is no straightened run or has no such item.
    ///
    /// # Errors
    ///
    /// When the run doesn't read, or doesn't read whole ([RunRefused::NotWhole] names it and the file), or a chunk
    /// of its origin map doesn't ([RunRefused::Unreadable]).
    pub fn item_origin(&self, item: ItemRef) -> Result<Option<ItemRef>, StoreError> {
        let ordinal = item.ordinal;
        let Some(s) = self.find_stretch(item.run, item.track, Order::Map, &|s| s.first <= ordinal)? else {
            return Ok(None);
        };
        let within = s.first.checked_add(s.count).is_some_and(|end| ordinal < end);
        let source = within.then(|| s.source_first.checked_add(ordinal - s.first)).flatten();
        Ok(source.map(|ordinal| ItemRef { run: s.source, track: item.track, ordinal }))
    }

    /// The item of the straightened run that item `item` of a run or of one of its backfill runs became: the
    /// reference taken before a [straighten](Self::straighten), resolved after it through the straightened run's note
    /// ([StoreNote::Straightened]) and its origin tracks ([StoreNote::OriginBySource]): it needs nothing of the run,
    /// which may be hidden. None when no straighten of the run completed, the straightened run is hidden or gone, or it
    /// holds no such item.
    ///
    /// # Errors
    ///
    /// When the straightened run doesn't read, or doesn't read whole ([RunRefused::NotWhole] names it and the file),
    /// or a chunk of its origin track doesn't ([RunRefused::Unreadable]).
    pub fn item_straightened(&self, item: ItemRef) -> Result<Option<ItemRef>, StoreError> {
        let Some(id) = self.inner.straightened_into(item.run) else {
            return Ok(None);
        };
        let key = (item.run, item.ordinal);
        let Some(s) = self.find_stretch(id, item.track, Order::BySource, &|s| (s.source, s.source_first) <= key)? else {
            return Ok(None);
        };
        let within = s.source == item.run && s.source_first.checked_add(s.count).is_some_and(|end| item.ordinal < end);
        let ordinal = within.then(|| s.first.checked_add(item.ordinal - s.source_first)).flatten();
        Ok(ordinal.map(|ordinal| ItemRef { run: id, track: item.track, ordinal }))
    }

    /// Bytes the origin lookups hold decoded now, at most about
    /// [StoreOptions::origin_cache_bytes_max](crate::StoreOptions::origin_cache_bytes_max).
    pub fn origin_cache_bytes(&self) -> usize {
        self.inner.lock_origin_cache().bytes()
    }

    /// The last stretch of origin track `order` of events track `track` of run `run` for which `before` holds: the
    /// track is in order of it. None when the run has no such origin track, or `before` holds for none.
    fn find_stretch(
        &self,
        run: RunId,
        track: TrackId,
        order: Order,
        before: &dyn Fn(&OriginStretch) -> bool,
    ) -> Result<Option<OriginStretch>, StoreError> {
        let index = self.inner.run_index(run)?;
        let events = &index.reader.events;
        // lost blocks take chunks and notes out of what reads: a search over the rest would answer "no such item"
        if events.described().notes.iter().any(|n| matches!(n, StoreNote::Straightened { .. })) {
            crate::straighten::check_whole(&index.reader, run)?;
        }
        let Some(map) = events.described().notes.iter().find_map(|n| match (n, order) {
            (StoreNote::OriginMap { map, of }, Order::Map) | (StoreNote::OriginBySource { map, of }, Order::BySource) if *of == track => {
                Some(*map)
            }
            _ => None,
        }) else {
            return Ok(None);
        };
        let chunks = events.chunks(map);
        // the last chunk whose first stretch comes before, found probing the chunks' first stretches
        let (mut lo, mut hi) = (0usize, chunks.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if self.origin_head(run, map, mid)?.is_some_and(|s| before(&s)) {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let Some(at) = lo.checked_sub(1) else { return Ok(None) };
        let c = self.origin_chunk(run, map, at)?;
        let i = c.partition_point(|s| before(s));
        Ok(i.checked_sub(1).and_then(|i| c.get(i)).copied())
    }

    /// The first stretch of chunk `at` of origin track `map` of run `run`, through the cache: kept apart from the
    /// chunk, so the chunks a search probes need not stay decoded.
    fn origin_head(&self, run: RunId, map: TrackId, at: usize) -> Result<Option<OriginStretch>, StoreError> {
        let cached = self.inner.lock_origin_cache().get((run, map, at), true);
        if let Some(Kept::Head(s)) = cached {
            return Ok(Some(s));
        }
        let Some(first) = self.origin_chunk(run, map, at)?.first().copied() else {
            return Ok(None);
        };
        let bytes_max = self.inner.options.origin_cache_bytes_max;
        self.inner.lock_origin_cache().put((run, map, at), Kept::Head(first), bytes_max);
        Ok(Some(first))
    }

    /// Chunk `at` of origin track `map` of run `run`, decoded, through the cache.
    fn origin_chunk(&self, run: RunId, map: TrackId, at: usize) -> Result<Arc<[OriginStretch]>, StoreError> {
        let cached = self.inner.lock_origin_cache().get((run, map, at), false);
        if let Some(Kept::Chunk(c)) = cached {
            return Ok(c);
        }
        let index = self.inner.run_index(run)?;
        let events = &index.reader.events;
        let unreadable = StoreError::Runs(RunRefused::Unreadable { run });
        let Some(c) = events.chunks(map).get(at) else {
            return Err(unreadable);
        };
        let Ok(items) = events.chunk_columns(map, c, 0, None, &|_| true)? else {
            return Err(unreadable);
        };
        let mut out = Vec::with_capacity(items.len());
        for i in 0..items.len() {
            out.push(OriginStretch::from_ww_bytes(&items.item(i).payload).map_err(StoreError::Encode)?);
        }
        let chunk: Arc<[OriginStretch]> = out.into();
        let bytes_max = self.inner.options.origin_cache_bytes_max;
        self.inner.lock_origin_cache().put((run, map, at), Kept::Chunk(Arc::clone(&chunk)), bytes_max);
        Ok(chunk)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(n: u8) -> RunId {
        RunId { record: [n; 16], nonce: 0 }
    }

    #[test]
    fn stretches_sort_by_source_whether_spilled_or_not() {
        let mut x = 5u64;
        let stretches: Vec<OriginStretch> = (0..5000u64)
            .map(|first| {
                x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
                // a source's ordinals are its own, never two alike
                let source_first = (x >> 40) * 8192 + first;
                OriginStretch {
                    first,
                    count: 1,
                    source: run(3 - ((x >> 60) % 3) as u8),
                    source_first,
                }
            })
            .collect();
        let mut want = stretches.clone();
        want.sort_by_key(|s| (s.source, s.source_first));
        let scratch = tempfile::tempdir().expect("scratch");
        // in memory; spilled in batches of 7, merged in passes of ORIGIN_SORT_FILES_MAX
        for cap in [usize::MAX, 7] {
            let mut sorter = Sorter::new(scratch.path().join(cap.to_string()), cap);
            for s in &stretches {
                sorter.push(*s).expect("push");
            }
            let mut got = Vec::new();
            sorter
                .finish(&mut |s| {
                    got.push(s);
                    Ok(())
                })
                .expect("finish");
            assert_eq!(got, want, "cap {cap}");
        }
    }

    #[test]
    fn the_cache_lets_go_of_the_least_recently_used() {
        let s = OriginStretch { first: 0, count: 1, source: run(1), source_first: 0 };
        let chunk = |n: usize| Kept::Chunk(vec![s; n].into());
        let key = |at| (run(1), TrackId(1), at);
        let one = chunk(100).bytes();
        let mut c = OriginCache::default();
        c.put(key(0), chunk(100), 2 * one);
        c.put(key(1), chunk(100), 2 * one);
        assert!(c.get(key(0), false).is_some());
        c.put(key(2), chunk(100), 2 * one);
        assert_eq!(c.bytes(), 2 * one);
        assert!(c.get(key(1), false).is_none(), "the least recently used went");
        assert!(c.get(key(0), false).is_some());
        c.put(key(0), Kept::Head(s), 2 * one);
        assert!(c.get(key(0), true).is_some(), "a head is kept apart from its chunk");
        c.put(key(3), chunk(1000), one);
        assert_eq!(c.bytes(), chunk(1000).bytes(), "one chunk larger than the budget is kept alone");
    }
}
