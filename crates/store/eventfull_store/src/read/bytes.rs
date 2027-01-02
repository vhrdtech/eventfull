//! What a track or a run takes: bytes held in memory, by what holds them, and bytes in its files (TL-169).
//!
//! Every figure is a counter kept as bytes come and go, an O(1) look at a directory, a track's summary blocks summed
//! once per refresh, a grid's blocks counted as its index lists them, or a sum over the chain's pieces, a few:
//! no scan of chunks, so a view may ask each frame.

use std::collections::BTreeSet;
use std::sync::Arc;

use eventfull_core::TrackId;

use super::directory::Directory;
use super::grid::GridBytes;
use super::held::Held;
use super::series_timeline::SeriesRead;
use super::{ChainReader, RunReader, chunk_list};
use crate::describe::{is_grid, track_def_id};
use crate::error::{Refused, StoreError};
use crate::held_bytes::{of_list, of_map, of_map_with, of_nodes, shared};
use crate::live::OpenChunk;
use crate::read::pyramid::Block;
use crate::sources::PieceSources;
use crate::sync::Mutex;

/// Bytes a track takes in memory, by what holds them, and in its file; a run's are the sum of its tracks'.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrackBytes {
    /// Bytes of its items or samples in memory: the chunks a cache keeps parsed and their times apart, the items or
    /// samples not sealed yet, and a run in memory's chunk blocks, the only copy.
    pub data_ram: u64,
    /// Bytes of its summaries in memory: an events track's item tree and its reads' sums, a series' summary blocks
    /// kept decoded, and a run in memory's summary blocks; a grid's space overviews count as summaries.
    pub summaries_ram: u64,
    /// Bytes of its blocks in its file: chunks and summaries, or a stream file of its own whole, its index and
    /// definitions too; None for a run kept in memory, which has no file.
    pub disk: Option<u64>,
}

impl TrackBytes {
    /// Bytes in memory, data and summaries.
    pub const fn ram(&self) -> u64 {
        self.data_ram.saturating_add(self.summaries_ram)
    }

    /// The bytes of both: in memory added, on disk added where both have a file, else the one that has.
    #[must_use]
    pub fn plus(self, other: Self) -> Self {
        let disk = match (self.disk, other.disk) {
            (Some(a), Some(b)) => Some(a.saturating_add(b)),
            (a, b) => a.or(b),
        };
        Self {
            data_ram: self.data_ram.saturating_add(other.data_ram),
            summaries_ram: self.summaries_ram.saturating_add(other.summaries_ram),
            disk,
        }
    }
}

impl OpenChunk {
    /// Bytes its columns hold: the items not sealed yet, in memory only.
    pub fn held_bytes(&self) -> u64 {
        let column = |n: usize, bytes: usize| (n * bytes) as u64;
        column(self.starts.len(), 8)
            + column(self.ends.len(), 8)
            + column(self.flags.len(), 4)
            + column(self.lengths.len(), 4)
            + self.payload.len() as u64
            + self.relations.iter().map(|r| column(r.len(), 8)).sum::<u64>()
    }
}

impl<P: PieceSources> ChainReader<P> {
    /// About how many bytes the reader takes beside the blocks of the chain: its lists, its definitions' places and what
    /// its reads made so far. Not counted: [Self::described], what other readers share (the pieces' infos, the chunk
    /// cache, the verdicts) and the bytes of a chain kept in memory, which the project holds. A cache in use by another
    /// thread counts nothing now.
    pub(crate) fn held_bytes(&self) -> usize {
        let of_records = |r: &Vec<(i64, Vec<u8>)>| of_list(r) + r.iter().map(|(_, item)| item.len()).sum::<usize>();
        let pieces = self.infos.held_bytes() + self.lens.held_bytes() + self.pieces.held_bytes() + self.record_marks.held_bytes();
        // of each piece the report names its place, how it follows the one before, and its place in the chain
        let report = of_list(&self.report.order) + of_list(&self.report.links);
        let lists = of_map_with(&self.chunks, Held::held_bytes)
            + of_map_with(&self.summaries, Held::held_bytes)
            + of_map_with(&self.paged, chunk_list::ChunkList::held_bytes)
            + of_map(&self.twice);
        let items = of_map_with(&self.records, of_records) + of_list(&self.entry_order) + self.puts.held_bytes() + self.log.held_bytes();
        let definitions = size_of_val(&*self.definitions) + self.known.held_bytes();
        let damage = of_list(&self.damage) + of_list(&self.stretches) + of_list(&self.unread) + of_map(&self.named_end);
        size_of::<Self>() + pieces + report + lists + items + definitions + damage + self.made_bytes()
    }

    /// Of [Self::held_bytes], what reads made.
    fn made_bytes(&self) -> usize {
        fn of<T>(made: &Mutex<T>, bytes: impl FnOnce(&T) -> usize) -> usize {
            made.try_lock().map_or(0, |m| bytes(&m))
        }
        let of_series = |s: &Arc<SeriesRead>| shared::<SeriesRead>(s.held_bytes());
        of(&self.page_cache, chunk_list::PageCache::bytes)
            + of(&self.timelines, |m| of_map_with(m, of_series))
            + of(&self.directories, |m| of_map_with(m, |d| shared::<Directory>(d.held_bytes())))
            + of(&self.state_reads, super::state_puts::StateReads::held_bytes)
            + of(&self.paged_dirs, |m| of_map_with(m, super::paged_dir::DirKept::held_bytes))
            + of(&self.event_nodes, |m| of_map_with(m, super::event_nodes::NodesKept::held_bytes))
            + of(&self.grids, |m| of_map_with(m, super::grid::GridKept::held_bytes))
            + of(&self.series_blocks, super::series_summaries::SeriesBlocks::held_bytes)
            + of(&self.summary_bytes, of_map)
            + of(&self.relation_bounds, super::relations::BoundsKept::held_bytes)
    }

    /// What track `track` of this chain takes ([TrackBytes]): its blocks, chunks and summaries, in the file, or in
    /// memory for a run kept there; the chunks the reader's cache keeps of it; a series' open frames and summary
    /// blocks kept decoded; an events track's item tree. Its reads' own sums are not the chain's
    /// ([EventReads::bytes](crate::EventReads::bytes)). O(log) once the track's directory is made and its summary blocks
    /// summed; its first ask after a refresh sums them, O(summary blocks of the track), and makes the directory once,
    /// O(chunks of the track). A grid's index is listed instead, on its first ask and on after a refresh.
    pub fn track_bytes(&self, track: TrackId) -> Result<TrackBytes, StoreError> {
        let (chunks, tree_blocks) = self.chunk_bytes_of(track)?;
        let summary_blocks = self.summary_block_bytes(track)?;
        let memory = self.sources.in_memory();
        let here = self.sources.bytes_here();
        let cached = self.cache.as_ref().map_or(0, |(c, p)| c.track_bytes(p.run, track));
        let open = self.open.get(&track).map_or(0, crate::OpenSeries::held_bytes);
        let tree = (tree_blocks * size_of::<Block>()) as u64;
        let series = self.series_blocks.held("no panic holds the series blocks").track_bytes(track);
        let in_memory = |n: u64| if memory { n } else { 0 };
        Ok(TrackBytes {
            data_ram: in_memory(chunks) + here + cached + open,
            summaries_ram: in_memory(summary_blocks) + tree + series,
            disk: (!memory).then_some((chunks + summary_blocks).saturating_sub(here)),
        })
    }

    /// Bytes of grid track `track`'s blocks, from its index; None for a track that is not a grid the reader reads.
    fn grid_bytes_of(&self, track: TrackId) -> Result<Option<GridBytes>, StoreError> {
        if !self.described.track_by_id(track).is_some_and(is_grid) {
            return Ok(None);
        }
        match self.grid_index(track) {
            Ok(index) => Ok(Some(index.bytes())),
            Err(StoreError::Refused(Refused::WrongKind { .. })) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Bytes of track `track`'s summary blocks in the chain, every level, a grid's space overviews too: summed once
    /// after each refresh, then kept.
    pub fn summary_block_bytes(&self, track: TrackId) -> Result<u64, StoreError> {
        if let Some(grid) = self.grid_bytes_of(track)? {
            return Ok(grid.summaries);
        }
        if let Some(b) = self.summary_bytes.held("no panic holds the summary bytes").get(&track) {
            return Ok(*b);
        }
        let b = self.summary_levels(track)?.flat_map(|(_, refs)| refs.iter()).map(|r| u64::from(r.len)).sum();
        self.summary_bytes.held("no panic holds the summary bytes").insert(track, b);
        Ok(b)
    }

    /// Bytes of the chain's pieces held, up to where each one's good bytes end: every block of the chain, those no
    /// track owns too (the index, the definitions, the records). O(pieces).
    pub fn file_bytes(&self) -> u64 {
        let piece = |at: &super::PieceAt| self.infos.get(at.source).and_then(|p| p.get(at.piece)).map_or(0, |p| p.end - p.start);
        self.pieces.iter().map(piece).sum()
    }

    /// Bytes of track `track`'s blocks in the chain, chunks and summaries.
    fn track_bytes_stored(&self, track: TrackId) -> Result<u64, StoreError> {
        Ok(self.chunk_bytes_of(track)?.0 + self.summary_block_bytes(track)?)
    }

    /// Block bytes of track `track`'s chunks, from its directory or a grid's index, and the blocks over the leaf nodes
    /// kept of an events track's item tree.
    fn chunk_bytes_of(&self, track: TrackId) -> Result<(u64, usize), StoreError> {
        if let Some(grid) = self.grid_bytes_of(track)? {
            return Ok((grid.cells, 0));
        }
        Ok((self.paged_dir(track)?.bytes(), self.node_blocks_kept(track)))
    }

    /// The tracks of this chain with chunks and its grids, by id.
    fn track_ids(&self) -> impl Iterator<Item = TrackId> + '_ {
        let grids = self.described.tracks.values().filter(|t| is_grid(t)).map(track_def_id);
        self.listed_track_ids().into_iter().map(TrackId).chain(grids).collect::<BTreeSet<_>>().into_iter()
    }
}

impl RunReader {
    /// About how many bytes the run's chains take open ([ChainReader::held_bytes]).
    pub(crate) fn held_bytes(&self) -> usize {
        let tracks = self.manifest.values().map(|t| of_nodes(t.len(), size_of::<TrackId>())).sum::<usize>();
        let streams = self.streams.values().map(ChainReader::held_bytes).sum::<usize>();
        let beside = self.beside.as_ref().map_or(0, |b| size_of::<crate::describe::Described>() + b.held_bytes());
        self.events.held_bytes() + streams + tracks + beside + of_map(&self.numbers) + self.banks.held_bytes()
    }

    /// What track `track` of the run takes: [ChainReader::track_bytes] of the chain holding it; for a track in a stream
    /// file of its own, the whole file, its index and definitions too.
    pub fn track_bytes(&self, track: TrackId) -> Result<TrackBytes, StoreError> {
        let Some(own) = self.streams.get(&track) else {
            return self.events.track_bytes(track);
        };
        let mut bytes = own.track_bytes(track)?;
        let blocks = own.file_bytes();
        match &mut bytes.disk {
            Some(disk) => *disk = blocks,
            // a stream kept in memory: what no track owns counts with its data
            None => bytes.data_ram += blocks.saturating_sub(own.track_bytes_stored(track)?),
        }
        Ok(bytes)
    }

    /// What the run takes: [Self::track_bytes] of every track in memory; on disk its files whole, the project file's
    /// blocks no track owns (its index, the definitions, the records, other runs') too. A run in memory counts those
    /// blocks in memory, with its data. Makes the directory of each track not read yet, once.
    pub fn bytes(&self) -> Result<TrackBytes, StoreError> {
        let events: Vec<TrackId> = self.events.track_ids().filter(|t| !self.streams.contains_key(t)).collect();
        let tracks = events.iter().copied().chain(self.streams.keys().copied());
        let mut out = TrackBytes::default();
        for t in tracks {
            out = out.plus(self.track_bytes(t)?);
        }
        let file = self.events.file_bytes();
        if self.events.sources.in_memory() {
            let mut owned = 0u64;
            for t in &events {
                owned += self.events.track_bytes_stored(*t)?;
            }
            out.data_ram += file.saturating_sub(owned);
        } else {
            let streams: u64 = self.streams.values().map(ChainReader::file_bytes).sum();
            out.disk = Some(file + streams);
        }
        Ok(out)
    }
}
