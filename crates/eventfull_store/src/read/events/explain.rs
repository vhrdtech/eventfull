//! An [EventReads]' explain (`read/explain.rs`): what its reads stand on, reading nothing.

use std::ops::Range;

use eventfull_time::TickSpan;
use ww_tape::bitpack::GROUP;
use ww_tape::chunk::EndMode;

use super::{EventReads, FINE_SHIFT, Ram};
use crate::read::explain::{self, BlockFacts, ChunkCodec, ChunksExplain, Holding, LevelBlocks, Rung};
use crate::read::pyramid::{Block, level_shift};

impl EventReads<'_> {
    /// The chunks whose starts reach ticks `range` and what is wrong with them (`read/explain.rs`): reads
    /// nothing, counts nothing, from the directory, the verdicts and what is held.
    pub fn explain(&self, range: TickSpan) -> ChunksExplain {
        let chunks = self.dir.reaching_start(range.start().0)..self.dir.starting_from(range.end().0);
        let held = |r: Range<usize>| {
            let mut all: Vec<usize> = self.parsed.held_in(r.clone()).collect();
            if let Ram::Cache { held, .. } = &self.ram {
                held(r, &mut |i| all.push(i));
                all.sort_unstable();
                all.dedup();
            }
            all
        };
        let codec = |i: usize| {
            let p = self.parsed.peek(i)?;
            let head = p.0.head()?;
            Some(ChunkCodec {
                time_mode: head.time_mode,
                ends: head.end_mode != EndMode::Absent,
                lz4_bytes: p.0.lz4_bytes() as u64,
                held_bytes: p.0.held_bytes() as u64,
            })
        };
        let sums_bytes = |i: usize| self.sums.peek(i).map_or(0, |k| k.bytes() as u64);
        let holding = Holding {
            all: matches!(self.ram, Ram::All),
            held: &held,
            codec: &codec,
            sums_bytes: &sums_bytes,
        };
        let mut out = explain::chunks(&self.dir, chunks.clone(), &holding);
        out.levels = self.explain_levels(chunks);
        let o = &self.open;
        if let (Some(a), Some(b)) = (o.starts.first(), o.starts.last())
            && *a < range.end().0
            && *b >= range.start().0
        {
            out.open = Some((o.len() as u64, *a, *b));
        }
        out
    }

    /// The summary levels over chunks `chunks` for an explain: the sums of 16 and of 128 items each chunk has in
    /// memory (parsed, or kept apart from its body), a block a chunk's set of them, and the item tree's blocks over
    /// the chunks' ordinals, made from the directory, all in memory. Reads nothing, makes no sums.
    fn explain_levels(&self, chunks: Range<usize>) -> Vec<LevelBlocks> {
        let mut out = Vec::new();
        for (rung, shift) in [(Rung::Sums16, FINE_SHIFT), (Rung::Sums128, GROUP.ilog2())] {
            let mut held: Vec<usize> = self.parsed.held_in(chunks.clone()).collect();
            if rung == Rung::Sums128 {
                held.extend(self.sums.held_in(chunks.clone()));
                held.sort_unstable();
                held.dedup();
            }
            let facts: Vec<BlockFacts> = held
                .into_iter()
                .filter_map(|i| {
                    let e = self.dir.entry(i)?;
                    let parsed = self.parsed.peek(i).and_then(|p| p.0.block_sums_made()).map_or(0, |b| b.bytes_of(shift));
                    let kept = match rung {
                        Rung::Sums128 => self.sums.peek(i).map_or(0, |k| k.bytes()),
                        _ => 0,
                    };
                    let bytes = (parsed + kept) as u64;
                    (bytes > 0).then_some(BlockFacts {
                        ordinals: (e.first_item, e.end_item()),
                        ticks: Some((e.first_tick, e.last_tick)),
                        joined: 1,
                        held: 1,
                        bytes,
                        held_bytes: bytes,
                        stamp: 0,
                    })
                })
                .collect();
            out.extend(LevelBlocks::of(rung, facts.len(), facts.into_iter()));
        }
        let (Some(first), Some(last)) = (self.dir.entry(chunks.start), chunks.end.checked_sub(1).and_then(|i| self.dir.entry(i))) else {
            return out;
        };
        let ordinals = first.first_item..last.end_item();
        let tree = self.dir.pyramid();
        let block_bytes = size_of::<Block>() as u64;
        for j in 0..tree.levels() {
            let total = tree.blocks_in(j, &ordinals).count();
            let facts = tree.blocks_in(j, &ordinals).map(|(at, b)| BlockFacts {
                ordinals: (at, at.saturating_add(1 << level_shift(j))),
                ticks: Some((b.summary.first_tick, b.summary.last_tick)),
                joined: 1,
                held: 1,
                bytes: block_bytes,
                held_bytes: block_bytes,
                stamp: 0,
            });
            out.extend(LevelBlocks::of(Rung::Tree(u8::try_from(j).unwrap_or(u8::MAX)), total, facts));
        }
        out
    }
}
