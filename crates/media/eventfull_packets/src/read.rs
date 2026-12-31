//! A run's packet track read in place: its sealed chunks as the store lists them, their items through a mapping of
//! the track's stream file, or from the chunk itself, read whole: of a store in memory, and where no file can be mapped.

use std::any::Any;
use std::path::PathBuf;
use std::sync::Arc;

use eventfull_core::{PACKET_PADDING, Packet, RunId, TrackId};
#[cfg(any(unix, windows))]
use eventfull_store::MapChunk;
use eventfull_store::{
    ChunkCache, ChunkLoc, ChunkRef, HeldRun, ItemBytes, SealedChunk, Store, StoreError, StoreFiles, StoreSnapshot, StreamChunks, layout,
};
use shrink_wrap::prelude::*;
#[cfg(any(unix, windows))]
use ww_tape_fs::mapped::MappedBytes;

use crate::error::PacketTrackError;
#[cfg(any(unix, windows))]
use crate::mapped::Mapping;

/// How far past the open chunk packets are brought before their use, in ticks of the media clock: 2 s.
const AHEAD_TICKS: i64 = 2_000_000_000;
/// The most bytes brought so.
const AHEAD_BYTES_MAX: u64 = 8 << 20;

/// A sealed chunk of the track, as the store lists it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChunkAt {
    /// Where its block starts in the stream file.
    offset: u64,
    first_item: u64,
    count: u64,
    /// The start of its first item and of its last.
    first_tick: i64,
    last_tick: i64,
    latest_end: i64,
}

impl From<&ChunkLoc> for ChunkAt {
    fn from(c: &ChunkLoc) -> Self {
        Self {
            offset: c.offset,
            first_item: c.first_item,
            count: c.count,
            first_tick: c.first_tick,
            last_tick: c.last_tick,
            latest_end: c.latest_end,
        }
    }
}

impl ChunkAt {
    fn end_item(&self) -> u64 {
        self.first_item.saturating_add(self.count)
    }
}

/// A chunk opened, with its items' starts.
struct Opened {
    /// Its place in [TrackFile::chunks].
    at: usize,
    /// Its first item: what it is found by once chunks before it were dropped.
    first_item: u64,
    chunk: OpenChunk,
    starts: Vec<i64>,
}

/// A chunk's items, wherever they lie.
enum OpenChunk {
    #[cfg(any(unix, windows))]
    Mapped(Box<dyn MapChunk>),
    Held(SealedChunk),
}

/// Where the track's chunks lie.
enum Home {
    /// A stream file of its own, mapped.
    #[cfg(any(unix, windows))]
    File(Mapping),
    /// A stream file of its own, its chunks read whole.
    Read(Box<Pieces>),
    /// The pieces of a store in memory, the oldest of which its bound drops.
    Memory {
        cache: Arc<ChunkCache>,
        /// Each of [TrackFile::chunks] where it lies
        places: Vec<ChunkLoc>,
    },
}

/// A stream file whose chunks are read whole: how a page reads it, which maps no file.
struct Pieces {
    files: Arc<dyn StoreFiles>,
    path: PathBuf,
    cache: Arc<ChunkCache>,
    /// The run once it is closed, which holds what reads its chunks
    closed: Option<HeldRun>,
    /// Each of [TrackFile::chunks] where it lies
    places: Places,
}

/// Where the chunks of a [Pieces] lie.
enum Places {
    /// In the pieces of the run's writer or of its follower.
    Written(Vec<ChunkLoc>),
    /// In the chain of [Pieces::closed].
    Closed(Vec<ChunkRef>),
}

impl Pieces {
    /// Chunk `at` of the track `track`; None where the store lists none there.
    fn chunk(&self, track: TrackId, at: usize) -> Result<Option<SealedChunk>, StoreError> {
        match (&self.places, &self.closed) {
            (Places::Written(places), _) => places.get(at).map(|c| SealedChunk::read(&self.cache, track, c)).transpose(),
            (Places::Closed(places), Some(run)) => {
                let chain = run.chain_of(track);
                places.get(at).map(|c| SealedChunk::of_chain(chain, track, c)).transpose()
            }
            (Places::Closed(_), None) => Ok(None),
        }
    }

    /// Where the last chunk ends in the stream file.
    fn sealed(&self) -> Option<u64> {
        let (offset, len) = match &self.places {
            Places::Written(places) => places.last().map(|c| (c.offset, c.len)),
            Places::Closed(places) => places.last().map(|c| (c.offset, c.len)),
        }?;
        offset.checked_add(u64::from(len))
    }
}

/// The bytes of an item where they lie: a slice of a mapped stream file, or of a chunk in memory.
#[derive(Debug, Clone)]
pub enum HeldBytes {
    /// In the mapping of a stream file.
    #[cfg(any(unix, windows))]
    Mapped(MappedBytes),
    /// In a chunk read whole, held apart from the store's pieces.
    Memory(ItemBytes),
}

impl core::ops::Deref for HeldBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        match self {
            #[cfg(any(unix, windows))]
            Self::Mapped(b) => b,
            Self::Memory(b) => b,
        }
    }
}

/// The chunks after one, brought before their use ([StoreFiles::bring_soon]).
struct Ahead {
    /// The chunk they come after, its place in [TrackFile::chunks]
    of: usize,
    /// Chunks listed when they were asked for
    listed: usize,
    /// What keeps them asked for; None for files that are never away
    _asked: Option<Box<dyn Any + Send + Sync>>,
}

/// An item of a packet track read in place: its start, its bytes where they lie, its packet decoded from them.
pub struct PacketItem {
    /// Its number in the track.
    pub item: u64,
    /// Its decode tick: the item's start.
    pub start: i64,
    /// The item's payload: a [Packet] in its wire form.
    pub bytes: HeldBytes,
}

impl PacketItem {
    /// The packet, borrowed from the bytes.
    pub fn packet(&self) -> Result<Packet<'_>, PacketTrackError> {
        Packet::from_ww_bytes(&self.bytes).map_err(PacketTrackError::Decode)
    }
}

/// The bytes of `packet` without their padding; None where they do not end with [PACKET_PADDING] zero bytes.
pub fn packet_bytes<'p>(packet: &'p Packet<'_>) -> Option<&'p [u8]> {
    let (bytes, padding) = packet.padded.as_slice().split_last_chunk::<PACKET_PADDING>()?;
    (*padding == [0; PACKET_PADDING]).then_some(bytes)
}

/// A run's packet track, read in place: from its stream file while it is written and after, or from a store in memory.
///
/// A store in memory drops its oldest packets past its bound ([Store::memory]): the track then starts at a later item, as the
/// last [Self::refresh] saw it ([Self::first_item]), and a read of one dropped since says so
/// ([PacketTrackError::is_dropped]). Its run is opened while it is written.
pub struct TrackFile {
    run: RunId,
    track: TrackId,
    home: Home,
    chunks: Vec<ChunkAt>,
    open: Option<Opened>,
    ahead: Option<Ahead>,
    /// The run had a writer at the last look: more may come
    writing: bool,
}

impl core::fmt::Debug for TrackFile {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TrackFile")
            .field("track", &self.track)
            .field("chunks", &self.chunks.len())
            .field("writing", &self.writing)
            .finish_non_exhaustive()
    }
}

impl TrackFile {
    /// Track `track` of run `run` of `store`, which keeps it in a stream file of its own, or in memory.
    pub fn open(store: &Store, run: RunId, track: TrackId) -> Result<Self, PacketTrackError> {
        Self::open_by(store, run, track, cfg!(any(unix, windows)))
    }

    /// [Self::open] that maps no file, on any system: each chunk is read whole before its items are given. It is how a page
    /// reads a track; elsewhere it serves where a mapping is not wanted.
    pub fn open_read(store: &Store, run: RunId, track: TrackId) -> Result<Self, PacketTrackError> {
        Self::open_by(store, run, track, false)
    }

    fn open_by(store: &Store, run: RunId, track: TrackId, maps: bool) -> Result<Self, PacketTrackError> {
        // a run of a referenced project is in that project's files ([Store::source])
        let source = store.source(run).map_err(PacketTrackError::Store)?;
        let cache = Arc::clone(source.cache());
        let home = match source.path() {
            Some(project) => {
                let files = Arc::clone(source.files().through());
                let path = layout::stream_file(&layout::files_dir(project), run, track);
                Self::home_of(files, path, cache, maps)
            }
            None => Home::Memory { cache, places: Vec::new() },
        };
        let mut t = Self {
            run,
            track,
            home,
            chunks: Vec::new(),
            open: None,
            ahead: None,
            writing: true,
        };
        t.refresh(store)?;
        Ok(t)
    }

    /// The stream file at `path` of `files`: mapped where `maps`, on a system that maps files.
    #[cfg_attr(not(any(unix, windows)), expect(unused_variables, reason = "a page maps no file"))]
    fn home_of(files: Arc<dyn StoreFiles>, path: PathBuf, cache: Arc<ChunkCache>, maps: bool) -> Home {
        #[cfg(any(unix, windows))]
        if maps {
            return Home::File(Mapping::new(files, path));
        }
        Home::Read(Box::new(Pieces {
            files,
            path,
            cache,
            closed: None,
            places: Places::Written(Vec::new()),
        }))
    }

    /// The run and the track.
    pub fn place(&self) -> (RunId, TrackId) {
        (self.run, self.track)
    }

    /// Whether the track lies in a store in memory, which may drop its first items.
    pub fn is_in_memory(&self) -> bool {
        matches!(self.home, Home::Memory { .. })
    }

    /// Look at the store and the stream file again for chunks sealed since, and in memory for those dropped; whether any
    /// came or went.
    pub fn refresh(&mut self, store: &Store) -> Result<bool, PacketTrackError> {
        if self.is_in_memory() {
            return self.refresh_held(store);
        }
        // one look for the list and for where the chunks lie: a writer may close the run between two
        let snap = store.snapshot()?;
        let (chunks, writing) = self.listed(store, &snap)?;
        self.writing = writing;
        let more = chunks.len() != self.chunks.len();
        self.look_on(store, &snap, more)?;
        if more {
            self.chunks = chunks;
        }
        Ok(more)
    }

    /// Look at the stream file again where the store lists `more` chunks, or where a run read by its chunks was closed.
    fn look_on(&mut self, store: &Store, snap: &StoreSnapshot, more: bool) -> Result<(), PacketTrackError> {
        let (run, track, writing) = (self.run, self.track, self.writing);
        match &mut self.home {
            #[cfg(any(unix, windows))]
            Home::File(mapping) if more => mapping.map_on(),
            Home::Read(pieces) if more || (!writing && pieces.closed.is_none()) => {
                if let Some(r) = snap.runs.get(&run) {
                    let sealed = r.tracks.get(&track);
                    pieces.places = Places::Written(sealed.map(|t| t.sealed.iter().cloned().collect()).unwrap_or_default());
                    pieces.closed = None;
                } else {
                    let held = store.read_run(run)?;
                    pieces.places = Places::Closed(held.chain_of(track).chunks(track)?.iter().copied().collect());
                    pieces.closed = Some(held);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// [Self::refresh] of a track in memory. Of a run closed since the last look the chunks seen then stay.
    fn refresh_held(&mut self, store: &Store) -> Result<bool, PacketTrackError> {
        let (run, track) = (self.run, self.track);
        let snap = store.snapshot()?;
        let Some(r) = snap.runs.get(&run) else {
            if self.chunks.is_empty() {
                return Err(PacketTrackError::Track {
                    run,
                    track,
                    not: "of a run that is written: a track in memory is read while it is",
                });
            }
            self.writing = false;
            return Ok(false);
        };
        let listed: Vec<ChunkLoc> = r.tracks.get(&track).map(|t| t.sealed.iter().cloned().collect()).unwrap_or_default();
        let chunks: Vec<ChunkAt> = listed.iter().map(ChunkAt::from).collect();
        if chunks == self.chunks {
            return Ok(false);
        }
        self.chunks = chunks;
        if let Home::Memory { places, .. } = &mut self.home {
            *places = listed;
        }
        let at = |first: u64| self.chunks.binary_search_by_key(&first, |c| c.first_item).ok();
        self.open = self.open.take().and_then(|o| Some(Opened { at: at(o.first_item)?, ..o }));
        Ok(true)
    }

    /// The track's sealed chunks as the store lists them, and whether the run has a writer.
    fn listed(&self, store: &Store, snap: &StoreSnapshot) -> Result<(Vec<ChunkAt>, bool), PacketTrackError> {
        let (run, track) = (self.run, self.track);
        if let Some(r) = snap.runs.get(&run) {
            let chunks = r.tracks.get(&track).map(|t| t.sealed.iter().map(ChunkAt::from).collect());
            return Ok((chunks.unwrap_or_default(), true));
        }
        if !snap.closed.contains(&run) {
            return Err(PacketTrackError::Track { run, track, not: "of a run the store holds" });
        }
        let chunks = match store.stream_chunks(run, track)? {
            StreamChunks::Listed(chunks) => chunks,
            StreamChunks::InProject => return Err(PacketTrackError::Track { run, track, not: "in a stream file of its own" }),
            // a stream file cut before the track's definition holds no packet of it
            StreamChunks::NoFile => Vec::new(),
        };
        let chunks = chunks
            .into_iter()
            .map(|c| ChunkAt {
                offset: c.offset,
                first_item: c.first_item,
                count: c.count,
                first_tick: c.first_tick,
                last_tick: c.last_tick,
                latest_end: c.latest_end,
            })
            .collect();
        Ok((chunks, false))
    }

    /// Items sealed: the next item's number.
    pub fn items(&self) -> u64 {
        self.chunks.last().map_or(0, ChunkAt::end_item)
    }

    /// The first sealed item's number.
    pub fn first_item(&self) -> u64 {
        self.chunks.first().map_or(0, |c| c.first_item)
    }

    /// The latest end of any sealed item; None with none sealed.
    pub fn latest_end(&self) -> Option<i64> {
        self.chunks.iter().map(|c| c.latest_end).max()
    }

    /// Whether the run had a writer at the last look, so more items may come.
    pub fn is_written(&self) -> bool {
        self.writing
    }

    /// Item `item`; None when it is not sealed (yet), or before [Self::first_item], when it was dropped.
    ///
    /// # Panics
    ///
    /// Never: a chunk the store lists holds as many items as its times give starts.
    pub fn item(&mut self, item: u64) -> Result<Option<PacketItem>, PacketTrackError> {
        let at = self.chunks.partition_point(|c| c.end_item() <= item);
        let Some(c) = self.chunks.get(at).copied().filter(|c| c.first_item <= item) else {
            return Ok(None);
        };
        let opened = self.opened(at)?;
        let i = usize::try_from(item - c.first_item).expect("an item of a chunk is in memory's range");
        let bytes = match &opened.chunk {
            #[cfg(any(unix, windows))]
            OpenChunk::Mapped(chunk) => HeldBytes::Mapped(chunk.item(i)?),
            OpenChunk::Held(chunk) => HeldBytes::Memory(chunk.item(i).expect("a chunk read whole holds the items it lists")),
        };
        let start = *opened.starts.get(i).expect("a start per item of the chunk");
        Ok(Some(PacketItem { item, start, bytes }))
    }

    /// The last item whose decode tick is at or before `tick`, among the sealed ones; None before the first.
    ///
    /// # Panics
    ///
    /// Never: the chunk before the partition point is listed.
    pub fn at_or_before(&mut self, tick: i64) -> Result<Option<u64>, PacketTrackError> {
        let at = self.chunks.partition_point(|c| c.first_tick <= tick);
        let Some(at) = at.checked_sub(1) else { return Ok(None) };
        let first = self.chunks.get(at).expect("a chunk before the partition point").first_item;
        let opened = self.opened(at)?;
        let n = opened.starts.partition_point(|s| *s <= tick);
        Ok(n.checked_sub(1).map(|i| first + i as u64))
    }

    /// Bring the chunks after the open one before a read needs them, about 2 s of packets: what a player gives next.
    /// Nothing for files of this PC.
    pub(crate) fn bring_ahead(&mut self) {
        let (files, path, sealed) = match &self.home {
            #[cfg(any(unix, windows))]
            Home::File(m) => (&m.files, &m.path, m.sealed()),
            Home::Read(p) => (&p.files, &p.path, p.sealed()),
            Home::Memory { .. } => return,
        };
        let Some(of) = self.open.as_ref().map(|o| o.at) else { return };
        let listed = self.chunks.len();
        if self.ahead.as_ref().is_some_and(|a| (a.of, a.listed) == (of, listed)) {
            return;
        }
        let (Some(open), Some(next)) = (self.chunks.get(of), self.chunks.get(of + 1)) else {
            return;
        };
        let until = open.last_tick.saturating_add(AHEAD_TICKS);
        // the first chunk past them, the next one brought however long it is
        let after = self.chunks.partition_point(|c| c.first_tick <= until).max(of + 2);
        let max = next.offset.saturating_add(AHEAD_BYTES_MAX);
        let sealed = sealed.unwrap_or(next.offset);
        let end = self.chunks.get(after).map_or(sealed, |c| c.offset).min(max);
        // asked for before the asks for the chunk before are let go: what both want stays wanted
        let asked = (end > next.offset).then(|| files.bring_soon(path, next.offset..end)).flatten();
        self.ahead = Some(Ahead { of, listed, _asked: asked });
    }

    /// What [Self::bring_ahead] asked for is not wanted any more, as after a seek.
    pub(crate) fn drop_ahead(&mut self) {
        self.ahead = None;
    }

    /// Chunk `at` of [Self::chunks], opened once.
    fn opened(&mut self, at: usize) -> Result<&Opened, PacketTrackError> {
        if self.open.as_ref().is_none_or(|o| o.at != at) {
            let c = *self.chunks.get(at).expect("a listed chunk");
            let (run, track) = (self.run, self.track);
            let missing = PacketTrackError::Track { run, track, not: "in its stream file" };
            let (chunk, starts) = match &mut self.home {
                #[cfg(any(unix, windows))]
                Home::File(mapping) => {
                    let (chunk, starts) = mapping.chunk_at(c.offset)?.ok_or(missing)?;
                    (OpenChunk::Mapped(chunk), starts)
                }
                Home::Read(pieces) => held(pieces.chunk(track, at)?.ok_or(missing)?),
                Home::Memory { cache, places } => held(SealedChunk::read(cache, track, places.get(at).expect("a place per listed chunk"))?),
            };
            self.open = Some(Opened { at, first_item: c.first_item, chunk, starts });
        }
        Ok(self.open.as_ref().expect("opened above"))
    }
}

/// A chunk read whole, with its items' starts.
fn held(chunk: SealedChunk) -> (OpenChunk, Vec<i64>) {
    let starts = chunk.starts();
    (OpenChunk::Held(chunk), starts)
}
