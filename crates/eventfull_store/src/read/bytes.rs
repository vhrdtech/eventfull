//! What a track or a run takes: bytes held in memory, by what holds them, and bytes in its files (TL-169).
//!
//! Every figure is a counter kept as bytes come and go, or an O(1) look at a directory: no scan, so a view may ask
//! each frame.

use eventfull_core::TrackId;

use super::{ChainReader, RunReader};
use crate::live::OpenChunk;
use crate::read::pyramid::Block;
use crate::sources::PieceSources;
use crate::sync::Guarded;

/// Bytes a track takes in memory, by what holds them, and in its file; a run's are the sum of its tracks'.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TrackBytes {
    /// Bytes of its items or samples in memory: the chunks a cache keeps parsed and their times apart, the items or
    /// samples not sealed yet, and a run in memory's chunk blocks, the only copy.
    pub data_ram: u64,
    /// Bytes of its summaries in memory: an events track's item tree and its reads' sums, a series' summary blocks
    /// kept decoded.
    pub summaries_ram: u64,
    /// Bytes of its chunk blocks in its file; None for a run kept in memory, which has no file.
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
    /// What track `track` of this chain takes ([TrackBytes]): its chunk blocks in the file, or in memory too for a run
    /// kept there; the chunks the reader's cache keeps of it; a series' open frames and summary blocks kept; an events
    /// track's item tree. Its reads' own sums are not the chain's ([EventReads::bytes](crate::EventReads::bytes)).
    /// O(log) once the track's directory is made; its first ask makes it, O(chunks of the track).
    pub fn track_bytes(&self, track: TrackId) -> TrackBytes {
        let d = self.directory_kept(track);
        let blocks = d.bytes_before(d.len());
        let memory = self.sources.in_memory();
        let cached = self.cache.as_ref().map_or(0, |(c, p)| c.track_bytes(p.run, track));
        let open = self.open.get(&track).map_or(0, crate::OpenSeries::held_bytes);
        let tree = (d.pyramid().blocks_total() * size_of::<Block>()) as u64;
        let series = self.series_blocks.held("no panic holds the series blocks").track_bytes(track);
        TrackBytes {
            data_ram: if memory { blocks } else { 0 } + cached + open,
            summaries_ram: tree + series,
            disk: (!memory).then_some(blocks),
        }
    }

    /// The tracks of this chain with chunks, by id.
    fn track_ids(&self) -> impl Iterator<Item = TrackId> + '_ {
        self.chunks.keys().map(|id| TrackId(*id))
    }
}

impl RunReader {
    /// What the run takes: [ChainReader::track_bytes] of every track of its chains, added up. Makes the directory of
    /// each track not read yet, once.
    pub fn bytes(&self) -> TrackBytes {
        let events = self.events.track_ids().map(|t| self.events.track_bytes(t));
        let streams = self.streams.values().flat_map(|c| c.track_ids().map(|t| c.track_bytes(t)));
        // a run in a file is on disk with no chunk yet
        let start = TrackBytes {
            disk: (!self.events.sources.in_memory()).then_some(0),
            ..TrackBytes::default()
        };
        events.chain(streams).fold(start, TrackBytes::plus)
    }
}
