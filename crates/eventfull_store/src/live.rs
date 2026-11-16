//! A result while it is written: what readers in the writer's process see of it, without the writer's help.
//!
//! Each events track of a [ResultWriter](crate::ResultWriter) keeps its open chunk in a [LiveTrack]: items not yet
//! sealed, sorted by start, behind a short lock. A sealed chunk is written to its piece first and then, in one short
//! critical section, leaves the open chunk and joins the track's list of sealed chunks, so a reader sees every item
//! exactly once. [LiveResult::snapshot] takes each track's lock once: it copies the list of sealed chunks (shared
//! segments, not the chunks) and the open chunk (shared until the track changes). Queries on a [ResultSnapshot] take
//! no lock of the writer: sealed chunks are read from their pieces through a [ChunkCache] of chunk bytes as read.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_core::{ResultId, TrackId};
use eventfull_time::TickSpan;
use ww_tape::{Block, ByteSource, TrackDefOwned};

use crate::error::StoreError;
use crate::notify::{Attached, Notify};
use crate::read::{Damage, EventItem, ItemsRead, overlaps, read_items};
use crate::sources::OpenFiles;

/// Chunks in one shared segment of a track's list of sealed chunks: a seal copies at most this many entries.
const SEGMENT_CHUNKS: usize = 1024;

/// Default of [ChunkCache::budget_bytes]: 64 MiB of chunk bytes.
pub const CHUNK_CACHE_BYTES_DEFAULT: usize = 64 << 20;

/// A piece of a chain: its folder and number; its file is `<seq>.wwt` once finished, `<seq>.wwt.partial` before.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PieceLoc {
    pub result: ResultId,
    /// The chain's number: 0 for the events chain, the track id for a series chain.
    pub chain: u64,
    pub dir: PathBuf,
    pub seq: u64,
}

impl PieceLoc {
    /// The piece's path, finished or not, whichever is there.
    fn path(&self) -> PathBuf {
        let done = self.dir.join(ww_tape::piece::piece_name(self.seq));
        if done.exists() {
            done
        } else {
            ww_tape::writer::partial_name(&done)
        }
    }
}

/// One sealed chunk of a track: where its block is and what it holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkLoc {
    pub piece: Arc<PieceLoc>,
    /// Where the block starts in its piece.
    pub offset: u64,
    pub len: u32,
    pub first_item: u64,
    pub count: u64,
    pub first_tick: i64,
    pub last_tick: i64,
    pub latest_end: i64,
}

impl ChunkLoc {
    fn end_item(&self) -> u64 {
        self.first_item.saturating_add(self.count)
    }
}

/// A track's sealed chunks in order, as shared segments: appending copies only the last segment.
#[derive(Debug, Clone, Default)]
pub struct ChunkList {
    segments: Vec<Arc<Vec<ChunkLoc>>>,
}

impl ChunkList {
    pub(crate) fn push(&mut self, c: ChunkLoc) {
        match self.segments.last_mut() {
            Some(last) if last.len() < SEGMENT_CHUNKS => Arc::make_mut(last).push(c),
            _ => self.segments.push(Arc::new(vec![c])),
        }
    }

    /// The chunks, in order.
    pub fn iter(&self) -> impl Iterator<Item = &ChunkLoc> {
        self.segments.iter().flat_map(|s| s.iter())
    }

    /// Items in the sealed chunks.
    pub fn items(&self) -> u64 {
        self.segments.last().and_then(|s| s.last()).map_or(0, ChunkLoc::end_item)
    }

    pub fn len(&self) -> usize {
        self.segments.iter().map(|s| s.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }
}

/// Items of a track not sealed yet, sorted by start (an item after those with the same start): columns as the
/// chunk codecs take them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OpenChunk {
    pub starts: Vec<i64>,
    pub ends: Vec<i64>,
    pub flags: Vec<u32>,
    pub lengths: Vec<u32>,
    pub payload: Vec<u8>,
}

impl OpenChunk {
    pub fn len(&self) -> usize {
        self.starts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.starts.is_empty()
    }

    /// Each item's payload, in order.
    pub fn payloads(&self) -> impl Iterator<Item = &[u8]> {
        let mut at = 0usize;
        self.lengths.iter().map(move |&len| {
            let from = at;
            at += len as usize;
            self.payload.get(from..at).expect("lengths add up to the payload bytes, pushed together")
        })
    }

    /// Insert an item after every item that starts at or before it; returns its index.
    pub(crate) fn insert(&mut self, start: i64, end: i64, flags: u32, payload: &[u8]) -> usize {
        let at = self.starts.partition_point(|s| *s <= start);
        if at == self.starts.len() {
            self.starts.push(start);
            self.ends.push(end);
            self.flags.push(flags);
            self.lengths.push(payload.len() as u32);
            self.payload.extend_from_slice(payload);
            return at;
        }
        let byte_at: usize = self.lengths.get(..at).expect("at is within the items").iter().map(|l| *l as usize).sum();
        self.starts.insert(at, start);
        self.ends.insert(at, end);
        self.flags.insert(at, flags);
        self.lengths.insert(at, payload.len() as u32);
        self.payload.splice(byte_at..byte_at, payload.iter().copied());
        at
    }

    /// A copy of the first `n` items.
    pub(crate) fn front(&self, n: usize) -> OpenChunk {
        let lengths = self.lengths.get(..n).expect("n is within the items").to_vec();
        let bytes: usize = lengths.iter().map(|l| *l as usize).sum();
        OpenChunk {
            starts: self.starts.get(..n).expect("n is within the items").to_vec(),
            ends: self.ends.get(..n).expect("n is within the items").to_vec(),
            flags: self.flags.get(..n).expect("n is within the items").to_vec(),
            lengths,
            payload: self.payload.get(..bytes).expect("lengths add up to the payload bytes").to_vec(),
        }
    }

    /// Drop the first `n` items.
    fn drain_front(&mut self, n: usize) {
        let bytes: usize = self.lengths.drain(..n).map(|l| l as usize).sum();
        self.starts.drain(..n);
        self.ends.drain(..n);
        self.flags.drain(..n);
        self.payload.drain(..bytes);
    }

    /// The items overlapping `range` (all for None), numbered from `first_ordinal`.
    pub fn items(&self, first_ordinal: u64, range: Option<TickSpan>, out: &mut Vec<EventItem>) {
        for (i, payload) in self.payloads().enumerate() {
            let (Some(&start), Some(&end), Some(&flags)) = (self.starts.get(i), self.ends.get(i), self.flags.get(i)) else {
                break;
            };
            if !overlaps(start, end, range) {
                continue;
            }
            out.push(EventItem {
                ordinal: first_ordinal + i as u64,
                start,
                end,
                flags,
                payload: payload.to_vec(),
                suspect: false,
            });
        }
    }
}

/// What a track's readers share with its writer.
#[derive(Debug, Default)]
struct TrackState {
    sealed: ChunkList,
    open: OpenChunk,
    /// The open chunk as the last snapshot copied it; None once the track changed since
    open_copy: Option<Arc<OpenChunk>>,
    /// Counts every change
    version: u64,
}

/// One events track of a result being written, see the [module docs](self).
#[derive(Debug)]
pub struct LiveTrack {
    pub def: TrackDefOwned,
    pub id: TrackId,
    state: Mutex<TrackState>,
    /// Its result's hub, raised after each change
    notify: Arc<Notify>,
}

impl LiveTrack {
    fn version_now(&self) -> u64 {
        self.lock().version
    }

    fn lock(&self) -> MutexGuard<'_, TrackState> {
        self.state.lock().expect("a writer that panicked holding a track leaves it in no state to trust")
    }

    /// Insert an item into the open chunk; returns its index there and the open chunk's length after.
    pub(crate) fn insert(&self, start: i64, end: i64, flags: u32, payload: &[u8]) -> (usize, usize) {
        let mut s = self.lock();
        let at = s.open.insert(start, end, flags, payload);
        s.open_copy = None;
        s.version += 1;
        let len = s.open.len();
        drop(s);
        self.notify.raise();
        (at, len)
    }

    /// Run `f` on the open chunk without changing it.
    pub(crate) fn with_open<R>(&self, f: impl FnOnce(&OpenChunk) -> R) -> R {
        f(&self.lock().open)
    }

    /// The first `n` open items leave the open chunk and `chunks` join the sealed ones, at once.
    pub(crate) fn sealed(&self, n: usize, chunks: Vec<ChunkLoc>) {
        let mut s = self.lock();
        s.open.drain_front(n);
        for c in chunks {
            s.sealed.push(c);
        }
        s.open_copy = None;
        s.version += 1;
        drop(s);
        self.notify.raise();
    }

    /// The track as it is now: its sealed chunks and a copy of its open chunk.
    pub fn snapshot(&self) -> TrackSnapshot {
        let mut s = self.lock();
        let open = match &s.open_copy {
            Some(c) => Arc::clone(c),
            None => {
                let c = Arc::new(s.open.clone());
                s.open_copy = Some(Arc::clone(&c));
                c
            }
        };
        TrackSnapshot {
            id: self.id,
            number: self.def.number.0,
            sealed: s.sealed.clone(),
            open,
            version: s.version,
        }
    }
}

/// One track as a snapshot holds it: immutable.
#[derive(Debug, Clone)]
pub struct TrackSnapshot {
    pub id: TrackId,
    pub number: u32,
    pub sealed: ChunkList,
    /// Items after the sealed ones, sorted by start; their ordinals follow the sealed items and are final once sealed.
    pub open: Arc<OpenChunk>,
    /// Changes of the track up to this snapshot.
    pub version: u64,
}

impl TrackSnapshot {
    /// Items in the track.
    pub fn len(&self) -> u64 {
        self.sealed.items() + self.open.len() as u64
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Items overlapping `range` (all of them for None), in order: the sealed chunks', read through `cache`, then the
    /// open ones. Stops at the first chunk that doesn't read and says which.
    pub fn items(&self, range: Option<TickSpan>, cache: &ChunkCache) -> Result<ItemsRead, StoreError> {
        let mut items = Vec::new();
        for c in self.sealed.iter() {
            if let Some(r) = range {
                if c.first_tick >= r.end().0 {
                    break;
                }
                if c.latest_end.max(c.last_tick) < r.start().0 {
                    continue;
                }
            }
            let Some(bytes) = cache.chunk(c)? else {
                let stopped = Damage { source: 0, offset: c.offset, len: u64::from(c.len) };
                return Ok(ItemsRead { items, stopped: Some(stopped) });
            };
            let block = Block::read(&bytes).map_err(StoreError::Block)?;
            read_items(&block, 0, range, &mut items)?;
        }
        self.open.items(self.sealed.items(), range, &mut items);
        Ok(ItemsRead { items, stopped: None })
    }
}

/// A result as a snapshot holds it.
#[derive(Debug, Clone)]
pub struct ResultSnapshot {
    pub result: ResultId,
    /// Events tracks by id.
    pub tracks: BTreeMap<TrackId, TrackSnapshot>,
    /// The result late items of this one went to, while it is written.
    pub backfill: Option<Box<ResultSnapshot>>,
}

/// A result being written, as its readers in the writer's process see it.
#[derive(Debug)]
pub struct LiveResult {
    pub result: ResultId,
    tracks: Mutex<BTreeMap<TrackId, Arc<LiveTrack>>>,
    backfill: Mutex<Option<Arc<LiveResult>>>,
    notify: Arc<Notify>,
}

impl LiveResult {
    pub(crate) fn new(result: ResultId) -> Arc<Self> {
        Arc::new(LiveResult {
            result,
            tracks: Mutex::default(),
            backfill: Mutex::default(),
            notify: Arc::default(),
        })
    }

    /// A new track of this result, raising its hub at each change.
    pub(crate) fn add_track(&self, def: TrackDefOwned, id: TrackId) -> Arc<LiveTrack> {
        let t = Arc::new(LiveTrack {
            def,
            id,
            state: Mutex::new(TrackState::default()),
            notify: Arc::clone(&self.notify),
        });
        self.tracks.lock().expect("no panic holds the track map").insert(id, Arc::clone(&t));
        self.notify.raise();
        t
    }

    /// `b` takes this result's late items from now on; the store this result is written in journals its start.
    pub(crate) fn set_backfill(&self, b: Arc<LiveResult>) -> Result<(), StoreError> {
        if let Some(a) = self.notify.attached() {
            a.registry.backfill_started(b.result)?;
            b.attach(a.clone());
        }
        *self.backfill.lock().expect("no panic holds the backfill") = Some(b);
        self.notify.raise();
        Ok(())
    }

    /// Tell the store `to` of every change of this result and its backfill results from now on.
    pub(crate) fn attach(&self, to: Attached) {
        let backfill = self.backfill.lock().expect("no panic holds the backfill").clone();
        if let Some(b) = backfill {
            b.attach(to.clone());
        }
        self.notify.set(to);
    }

    /// Each track's changes so far, without copying anything; one track's lock at a time.
    pub(crate) fn versions(&self, out: &mut Vec<(TrackId, u64)>) {
        let tracks: Vec<Arc<LiveTrack>> = self.tracks.lock().expect("no panic holds the track map").values().cloned().collect();
        out.extend(tracks.iter().map(|t| (t.id, t.version_now())));
    }

    /// The result late items of this one go to, once there is one.
    pub(crate) fn backfill(&self) -> Option<Arc<LiveResult>> {
        self.backfill.lock().expect("no panic holds the backfill").clone()
    }

    /// Every track as it is now; each track's lock is taken once, one track at a time.
    pub fn snapshot(&self) -> ResultSnapshot {
        let tracks: Vec<Arc<LiveTrack>> = self.tracks.lock().expect("no panic holds the track map").values().cloned().collect();
        let backfill = self.backfill.lock().expect("no panic holds the backfill").clone();
        ResultSnapshot {
            result: self.result,
            tracks: tracks.iter().map(|t| (t.id, t.snapshot())).collect(),
            backfill: backfill.map(|b| Box::new(b.snapshot())),
        }
    }
}

/// Chunk bytes as read from their pieces, the least recently used dropped past a byte budget; shared by readers.
#[derive(Debug)]
pub struct ChunkCache {
    budget_bytes: usize,
    files: Arc<OpenFiles>,
    inner: Mutex<CacheInner>,
}

/// A chunk's place, as the cache keys it.
type ChunkKey = (ResultId, u64, u64, u64);

#[derive(Debug, Default)]
struct CacheInner {
    chunks: BTreeMap<ChunkKey, Arc<[u8]>>,
    /// Least recently used first
    order: VecDeque<ChunkKey>,
    bytes: usize,
}

impl ChunkCache {
    /// A cache of at most `budget_bytes` of chunk bytes, its pieces opened through `files`.
    pub fn new(budget_bytes: usize, files: Arc<OpenFiles>) -> Arc<Self> {
        Arc::new(ChunkCache { budget_bytes, files, inner: Mutex::default() })
    }

    pub fn budget_bytes(&self) -> usize {
        self.budget_bytes
    }

    /// Bytes held now.
    pub fn bytes(&self) -> usize {
        self.lock().bytes
    }

    fn lock(&self) -> MutexGuard<'_, CacheInner> {
        self.inner.lock().expect("a reader that panicked holding the cache leaves it in no state to trust")
    }

    /// The bytes of chunk `c`'s block, read from its piece unless cached; None when they are not a good block.
    pub fn chunk(&self, c: &ChunkLoc) -> Result<Option<Arc<[u8]>>, StoreError> {
        let key = (c.piece.result, c.piece.chain, c.piece.seq, c.offset);
        {
            let mut inner = self.lock();
            if let Some(bytes) = inner.chunks.get(&key).cloned() {
                if let Some(at) = inner.order.iter().position(|k| *k == key) {
                    inner.order.remove(at);
                }
                inner.order.push_back(key);
                return Ok(Some(bytes));
            }
        }
        let file = self.files.get(&c.piece.path())?;
        let mut buf = vec![0u8; c.len as usize];
        file.read_at(c.offset, &mut buf).map_err(|e| StoreError::Read(Box::new(e)))?;
        drop(file);
        if Block::read(&buf).is_err() {
            return Ok(None);
        }
        let bytes: Arc<[u8]> = Arc::from(buf);
        let mut inner = self.lock();
        inner.bytes += bytes.len();
        inner.chunks.insert(key, Arc::clone(&bytes));
        inner.order.push_back(key);
        while inner.bytes > self.budget_bytes
            && let Some(old) = inner.order.pop_front()
        {
            if let Some(b) = inner.chunks.remove(&old) {
                inner.bytes -= b.len();
            }
        }
        Ok(Some(bytes))
    }
}
