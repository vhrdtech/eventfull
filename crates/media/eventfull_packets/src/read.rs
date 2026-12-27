//! A run's packet track read in place: its sealed chunks as the store lists them, their items through a mapping of
//! the track's stream file.

use std::path::PathBuf;
use std::sync::Arc;

use eventfull_core::{Packet, RunId, TrackId};
use eventfull_store::{MapChunk, MapTape, Store, StoreError, StoreFiles, layout};
use shrink_wrap::prelude::*;
use ww_tape_fs::mapped::{MapError, MappedBytes};

use crate::error::PacketTrackError;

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

impl ChunkAt {
    fn end_item(&self) -> u64 {
        self.first_item.saturating_add(self.count)
    }
}

/// A chunk opened through the mapping, with its items' starts.
struct Opened {
    /// Its place in [TrackFile::chunks].
    at: usize,
    chunk: Box<dyn MapChunk>,
    starts: Vec<i64>,
}

/// An item of a packet track read in place: its start, its bytes in the mapping, its packet decoded from them.
pub struct PacketItem {
    /// Its number in the track.
    pub item: u64,
    /// Its decode tick: the item's start.
    pub start: i64,
    /// The item's payload: a [Packet] in its wire form.
    pub bytes: MappedBytes,
}

impl PacketItem {
    /// The packet, borrowed from the bytes.
    pub fn packet(&self) -> Result<Packet<'_>, PacketTrackError> {
        Packet::from_ww_bytes(&self.bytes).map_err(PacketTrackError::Decode)
    }
}

/// A run's packet track, read in place from its stream file while it is written and after.
pub struct TrackFile {
    run: RunId,
    track: TrackId,
    /// What the stream file is mapped through: the files of the store that holds the run
    files: Arc<dyn StoreFiles>,
    path: PathBuf,
    /// None until the stream file exists
    tape: Option<Box<dyn MapTape>>,
    chunks: Vec<ChunkAt>,
    open: Option<Opened>,
    /// The run had a writer at the last look: more may come
    writing: bool,
}

impl core::fmt::Debug for TrackFile {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TrackFile")
            .field("path", &self.path)
            .field("chunks", &self.chunks.len())
            .field("writing", &self.writing)
            .finish_non_exhaustive()
    }
}

impl TrackFile {
    /// Track `track` of run `run` of `store`, which keeps it in a stream file of its own.
    pub fn open(store: &Store, run: RunId, track: TrackId) -> Result<Self, PacketTrackError> {
        // a run of a referenced project is in that project's files ([Store::source])
        let source = store.source(run).map_err(PacketTrackError::Store)?;
        let project = source
            .path()
            .ok_or(PacketTrackError::Track { run, track, not: "in a stream file: the project is in memory" })?;
        let path = layout::stream_file(&layout::files_dir(project), run, track);
        let mut t = Self {
            run,
            track,
            files: Arc::clone(source.files().through()),
            path,
            tape: None,
            chunks: Vec::new(),
            open: None,
            writing: true,
        };
        t.refresh(store)?;
        Ok(t)
    }

    /// The run and the track.
    pub fn place(&self) -> (RunId, TrackId) {
        (self.run, self.track)
    }

    /// Look at the store and the stream file again for chunks sealed since; whether any came.
    pub fn refresh(&mut self, store: &Store) -> Result<bool, PacketTrackError> {
        let (chunks, writing) = self.listed(store)?;
        self.writing = writing;
        if chunks.len() == self.chunks.len() {
            return Ok(false);
        }
        self.chunks = chunks;
        self.map_on()?;
        Ok(true)
    }

    /// The track's sealed chunks as the store lists them, and whether the run has a writer.
    fn listed(&self, store: &Store) -> Result<(Vec<ChunkAt>, bool), PacketTrackError> {
        let (run, track) = (self.run, self.track);
        let snap = store.snapshot()?;
        if let Some(r) = snap.runs.get(&run) {
            let chunks = r.tracks.get(&track).map(|t| {
                t.sealed
                    .iter()
                    .map(|c| ChunkAt {
                        offset: c.offset,
                        first_item: c.first_item,
                        count: c.count,
                        first_tick: c.first_tick,
                        last_tick: c.last_tick,
                        latest_end: c.latest_end,
                    })
                    .collect()
            });
            return Ok((chunks.unwrap_or_default(), true));
        }
        if !snap.closed.contains(&run) {
            return Err(PacketTrackError::Track { run, track, not: "of a run the store holds" });
        }
        let held = store.read_run(run)?;
        let Some(chain) = held.streams.get(&track) else {
            if held.events.described().track_by_id(track).is_some() {
                return Err(PacketTrackError::Track { run, track, not: "in a stream file of its own" });
            }
            // a stream file cut before the track's definition holds no packet of it
            return Ok((Vec::new(), false));
        };
        let chunks = chain
            .chunks(track)?
            .iter()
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

    /// Map the stream file, or look at it again: a file rewritten in place by a seal of its pieces is mapped anew.
    fn map_on(&mut self) -> Result<(), PacketTrackError> {
        match self.tape.as_mut() {
            None if self.is_there()? => self.tape = Some(self.files.map(&self.path)?),
            None => {}
            Some(t) => match t.refresh() {
                Ok(_) => {}
                Err(MapError::Rewritten { .. }) => self.tape = Some(self.files.map(&self.path)?),
                Err(e) => return Err(e.into()),
            },
        }
        Ok(())
    }

    /// Whether the stream file exists.
    fn is_there(&self) -> Result<bool, PacketTrackError> {
        let looked = self.files.try_exists(&self.path);
        looked.map_err(|error| StoreError::looking("looking at the packet track's file", &self.path, error).into())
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

    /// Item `item`; None when it is not sealed (yet).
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
        let bytes = opened.chunk.item(i)?;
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

    /// Chunk `at` of [Self::chunks], opened through the mapping once.
    fn opened(&mut self, at: usize) -> Result<&Opened, PacketTrackError> {
        if self.open.as_ref().is_none_or(|o| o.at != at) {
            let c = *self.chunks.get(at).expect("a listed chunk");
            let chunk = self.chunk_at(c.offset)?;
            let times = chunk.chunk()?;
            let times = ww_tape::times::EventTimes::read(&times).map_err(|source| self.damaged(c.offset, source))?;
            let starts = (0..times.len()).map(|i| times.start(i)).collect();
            self.open = Some(Opened { at, chunk, starts });
        }
        Ok(self.open.as_ref().expect("opened above"))
    }

    /// The chunk at `offset`, mapping the file on where the store listed it before the mapping saw it.
    fn chunk_at(&mut self, offset: u64) -> Result<Box<dyn MapChunk>, PacketTrackError> {
        if self.tape.as_ref().is_none_or(|t| t.sealed() <= offset) {
            self.map_on()?;
        }
        let tape = self
            .tape
            .as_mut()
            .ok_or(PacketTrackError::Track { run: self.run, track: self.track, not: "in its stream file" })?;
        Ok(tape.chunk_at(offset)?)
    }

    fn damaged(&self, offset: u64, source: ww_tape::times::TimesError) -> PacketTrackError {
        PacketTrackError::Damaged { path: self.path.clone(), offset, source }
    }
}
