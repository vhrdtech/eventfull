//! Zoomed-out reads of a series track: the stored summary nodes of one level over a range of samples.
//!
//! The writer keeps a tree of summaries per stretch of a series (min, max, sums, clipped count, flags, power), cut
//! at every piece and every scale with no common scale; each level's nodes hold 16 times the samples of the level
//! below. [ChainReader::series_summaries] reads the nodes of one level that cover a range. A stretch too short to
//! have that level gives its highest node instead, so the range is covered whole wherever summaries were written.
//! The blocks read are those of the level in the range, found by binary search in the chain's directory: the cost of
//! a read follows the nodes it returns, not the length of the track. [ChainReader::series_level] picks the level for
//! a number of samples per node, a pixel's worth.

use std::ops::Range;

use eventfull_core::TrackId;
use ww_tape::summary::SeriesNode;

use super::{ChainReader, ChunkBlock, ChunkRef, Damage};
use crate::error::StoreError;
use crate::sources::PieceSources;

/// Most levels a series tree has: level-0 nodes of 2^4 samples and up, 16 times more per level, at most 2^60.
const SERIES_LEVELS_MAX: u8 = 15;

/// One stored summary node: the samples it covers and their statistics per channel.
#[derive(Debug, Clone, PartialEq)]
pub struct SummaryNode {
    /// The level the node is from: the level asked for, or a lower one for a stretch that has no node there.
    pub level: u8,
    /// Index of the first sample the node covers.
    pub first_item: u64,
    /// Samples it covers, 1 and up.
    pub items: u64,
    /// The statistics at the node's scale.
    pub node: SeriesNode,
}

/// The summary nodes a read found, in sample order, and where a [ReadMode::Prefix](super::ReadMode::Prefix) read
/// stopped at damage.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SummaryRead {
    pub nodes: Vec<SummaryNode>,
    /// Summary blocks read.
    pub blocks: usize,
    /// The first bad block; None when every block read.
    pub stopped: Option<Damage>,
}

impl<P: PieceSources> ChainReader<P> {
    /// The levels of series track `track`'s summaries in this chain, each with the samples a node of it holds.
    pub fn series_levels(&self, track: TrackId) -> Vec<(u8, u64)> {
        let mut levels = Vec::new();
        let mut buf = Vec::new();
        for level in 0..=SERIES_LEVELS_MAX {
            // the first block of a level says its node size; one read per level
            let Some(first) = self.summary_refs(track, level).first() else {
                continue;
            };
            let Ok(ChunkBlock::Read(block)) = self.read_block(first, &mut buf) else {
                continue;
            };
            if let Some(s) = block.summary() {
                let shift = s.head().node_shift;
                levels.push((level, 1u64.checked_shl(u32::from(shift)).unwrap_or(u64::MAX)));
            }
        }
        levels
    }

    /// The highest level of `track` whose nodes hold at most `samples` samples (a pixel's worth); None when even its
    /// level-0 nodes hold more, or it has no summaries.
    pub fn series_level(&self, track: TrackId, samples: u64) -> Option<u8> {
        self.series_levels(track).into_iter().filter(|(_, n)| *n <= samples).map(|(l, _)| l).max()
    }

    /// The summary nodes of `track` at `level` that cover samples `range`, in order; a stretch without nodes at
    /// `level` gives those of its highest level below it. Nodes at the ends may reach past the range.
    pub fn series_summaries(&self, track: TrackId, level: u8, range: Range<u64>) -> Result<SummaryRead, StoreError> {
        self.series_def(track)?;
        let mut read = SummaryRead::default();
        // the parts of the range no node covers yet, ascending
        let mut gaps = vec![range];
        let mut buf = Vec::new();
        for l in (0..=level.min(SERIES_LEVELS_MAX)).rev() {
            let refs = self.summary_refs(track, l);
            // each block reaching into a gap, once: blocks are ascending and don't overlap
            let mut picks: Vec<usize> = Vec::new();
            for gap in &gaps {
                let from = refs.partition_point(|r| r.first_item.saturating_add(r.count) <= gap.start);
                let reaching = refs.get(from..).unwrap_or_default().iter().take_while(|r| r.first_item < gap.end).count();
                let past = picks.last().map_or(0, |last| last + 1);
                picks.extend(from.max(past)..from + reaching);
            }
            let mut found = Vec::new();
            for r in picks.iter().filter_map(|&i| refs.get(i)) {
                if let Err(d) = self.take_nodes(r, l, &gaps, &mut buf, &mut found, &mut read.blocks)? {
                    read.stopped = Some(d);
                    break;
                }
            }
            found.sort_by_key(|n| n.first_item);
            // the same node in a concatenated copy of a piece: the first one stays
            found.dedup_by_key(|n| n.first_item);
            gaps = uncovered(&gaps, &found);
            read.nodes.extend(found);
            if read.stopped.is_some() || gaps.is_empty() {
                break;
            }
        }
        read.nodes.sort_by_key(|n| n.first_item);
        Ok(read)
    }

    /// Add the nodes of summary block `r` of `level` that reach into `gaps` to `out`; Err with where when the block
    /// is bad in a [ReadMode::Prefix](super::ReadMode::Prefix) read.
    fn take_nodes(
        &self,
        r: &ChunkRef,
        level: u8,
        gaps: &[Range<u64>],
        buf: &mut Vec<u8>,
        out: &mut Vec<SummaryNode>,
        blocks: &mut usize,
    ) -> Result<Result<(), Damage>, StoreError> {
        let block = match self.read_block(r, buf)? {
            ChunkBlock::Stop(d) => return Ok(Err(d)),
            ChunkBlock::Skip => return Ok(Ok(())),
            ChunkBlock::Read(block) => block,
        };
        *blocks += 1;
        let at = self.pieces.get(r.piece).expect("summary refs name pieces of this reader");
        let bad = Damage { source: at.source, offset: r.offset, len: u64::from(r.len) };
        let Some(s) = block.summary() else { return Ok(Err(bad)) };
        let head = s.head();
        for i in 0..s.node_count() {
            let Some((first_item, items)) = head.node_items(i as u64) else {
                return Ok(Err(bad));
            };
            let end = first_item.saturating_add(items);
            let g = gaps.partition_point(|g| g.end <= first_item);
            if gaps.get(g).is_none_or(|g| g.start >= end) {
                continue;
            }
            let Some(node) = s.series_node(i) else { return Ok(Err(bad)) };
            out.push(SummaryNode { level, first_item, items, node });
        }
        Ok(Ok(()))
    }

    /// The summary blocks of `track` at `level`, by first sample.
    fn summary_refs(&self, track: TrackId, level: u8) -> &[ChunkRef] {
        self.summaries.get(&(track.0, level)).map_or(&[], Vec::as_slice)
    }
}

/// The parts of `gaps` (ascending, disjoint) that no node of `nodes` (ascending) covers.
fn uncovered(gaps: &[Range<u64>], nodes: &[SummaryNode]) -> Vec<Range<u64>> {
    let mut out = Vec::new();
    for gap in gaps {
        let mut at = gap.start;
        let from = nodes.partition_point(|n| n.first_item.saturating_add(n.items) <= gap.start);
        for n in nodes.get(from..).unwrap_or_default().iter().take_while(|n| n.first_item < gap.end) {
            if n.first_item > at {
                out.push(at..n.first_item);
            }
            at = at.max(n.first_item.saturating_add(n.items));
        }
        if at < gap.end {
            out.push(at..gap.end);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ww_tape::summary::ChannelStats;
    use ww_tape::{Element, Magnitude};

    fn node(first_item: u64, items: u64) -> SummaryNode {
        let node = SeriesNode {
            scale: Magnitude::ONE,
            channels: vec![ChannelStats::empty(Element::I16)],
        };
        SummaryNode { level: 0, first_item, items, node }
    }

    #[test]
    fn uncovered_leaves_what_no_node_covers() {
        let all = std::slice::from_ref(&(0..100));
        assert_eq!(uncovered(all, &[]), all);
        assert_eq!(uncovered(all, &[node(0, 16), node(32, 16)]), vec![16..32, 48..100]);
        // nodes reaching past a gap cover only the gap
        assert_eq!(uncovered(&[10..20, 40..50], &[node(0, 16), node(48, 16)]), vec![16..20, 40..48]);
        assert!(uncovered(std::slice::from_ref(&(0..64)), &[node(0, 64)]).is_empty());
    }
}
