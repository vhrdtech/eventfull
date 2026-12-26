//! The flags of a grid's time steps (CORE-242).
//!
//! A time step's flags are those of all its cells. The writer completes the chunks of every tile for the same steps and
//! writes the same flag runs into each, so the chunks of the first tile hold them all: a read decodes no cells and
//! reads no other tile. The open steps keep theirs as a series' open frames do.

use std::ops::Range;

use eventfull_core::TrackId;
use ww_tape::FlagRunsError;

use super::{GridShape, TileRef};
use crate::error::StoreError;
use crate::read::series_flags::Joined;
use crate::read::{ChainReader, Damage, ReadMode};
use crate::sources::PieceSources;
use crate::verdicts::TileBlocks;

/// What a chunk's flags column gave.
enum ChunkFlags {
    /// Its runs, each by its first time step
    Runs(Vec<(Range<u64>, u32)>),
    /// A codec this build doesn't know, or bytes a salvage found bad: the cells may read all the same
    Unread,
}

impl<P: PieceSources> ChainReader<P> {
    /// Whether track `track` is a grid; false for one the chain doesn't hold.
    pub(in crate::read) fn is_grid(&self, track: TrackId) -> bool {
        self.described.track_by_id(track).and_then(GridShape::of).is_some()
    }

    /// [visit_flags](Self::visit_flags) of a grid, into `runs`, whose last run it leaves held.
    pub(in crate::read) fn grid_flag_runs(&self, track: TrackId, range: Range<u64>, runs: &mut Joined<'_>) -> Result<(), StoreError> {
        let index = self.grid_index(track)?;
        let prefix = self.mode == ReadMode::Prefix;
        // flags may lie where no block was listed: a prefix read can't say there are none
        if let Some((source, _)) = index.unlisted.first().filter(|_| prefix) {
            return Err(StoreError::Damaged(Damage::new(*source, 0, 0)));
        }
        let mut next = range.start;
        if let Some((_, list)) = index.chunks.first().and_then(|tiles| tiles.first_key_value()) {
            let from = list.partition_point(|b| b.chunk.end_item() <= range.start);
            for b in list.iter_from(from).take_while(|b| b.chunk.first_item < range.end) {
                // a copy of steps read already gives nothing new
                let steps = b.chunk.first_item.max(next)..b.chunk.end_item().min(range.end);
                if steps.is_empty() {
                    continue;
                }
                match self.tile_flags(track, b) {
                    Ok(ChunkFlags::Runs(found)) => {
                        for (run, flags) in found {
                            runs.push_within(run, flags, &steps);
                        }
                    }
                    Ok(ChunkFlags::Unread) if prefix => return Err(StoreError::Damaged(self.chunk_damage(&b.chunk))),
                    Err(e) if prefix || !matches!(e, StoreError::Damaged(_)) => return Err(e),
                    Ok(ChunkFlags::Unread) | Err(_) => continue,
                }
                next = steps.end;
            }
        }
        if let Some(open) = self.open.get(&track) {
            open.visit_flags(next..range.end, &mut |run, flags| runs.push(run, flags));
        }
        Ok(())
    }

    /// The flags of the time steps of `b`, a chunk of cells as written of grid `track`. A chunk whose runs say what no
    /// writer writes is damaged, and kept as such.
    fn tile_flags(&self, track: TrackId, b: &TileRef) -> Result<ChunkFlags, StoreError> {
        let mut buf = Vec::new();
        let mut found = ChunkFlags::Unread;
        self.judged((track, TileBlocks::Cells(0)), b, || {
            let damaged = || StoreError::Damaged(self.chunk_damage(&b.chunk));
            let block = self.tile_block(b, &mut buf)?;
            let chunk = block.chunk().filter(|c| c.head().tile == b.tile && c.head().level == 0).ok_or_else(damaged)?;
            found = match crate::read::chunk::flag_runs(&chunk, block.is_intact()) {
                Some(Ok(runs)) => {
                    let first = b.chunk.first_item;
                    let run = |r: ww_tape::FlagRun| {
                        let from = first.saturating_add(u64::from(r.first));
                        (from..from.saturating_add(u64::from(r.count)), r.flags)
                    };
                    ChunkFlags::Runs(runs.iter().map(run).collect())
                }
                None | Some(Err(FlagRunsError::Codec(_))) => ChunkFlags::Unread,
                Some(Err(_)) => return Err(damaged()),
            };
            Ok(block.is_intact())
        })?;
        Ok(found)
    }
}
