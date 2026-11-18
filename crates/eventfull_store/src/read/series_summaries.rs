//! Zoomed-out reads of a series track: the stored summary nodes of one level over a range of samples.
//!
//! The writer keeps a tree of summaries per stretch of a series (min, max, sums, clipped count, flags, power), cut
//! at every piece and every scale with no common scale; each level's nodes hold 16 times the samples of the level
//! below. [ChainReader::series_summaries] reads the nodes of one level that cover a range. A stretch too short to
//! have that level gives its highest node instead, so the range is covered whole wherever summaries were written.
//! The blocks read are those of the level in the range, found by binary search in the chain's directory: the cost of
//! a read follows the nodes it returns, not the length of the track. [ChainReader::series_level] picks the level for
//! a number of samples per node, a pixel's worth, from the track's definition without a read. What no node covers
//! comes back as [SummaryRead::uncovered], where a caller reads samples.

use std::cmp::Reverse;
use std::ops::Range;

use eventfull_core::TrackId;
use ww_tape::summary::Summary;
use ww_tape::summary::{FANOUT_SHIFT, LEVEL_MAX, SeriesNode, SeriesSummarySpec};
use ww_tape::{SummaryError, TrackKindOwned};

use super::{ChainReader, ChunkBlock, ChunkRef, Damage, ReadMode};
use crate::error::{CodecError, Refused, StoreError};
use crate::sources::PieceSources;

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

/// The summary nodes a read found, in sample order, the ranges no node covers, and the damage met.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SummaryRead {
    pub nodes: Vec<SummaryNode>,
    /// Parts of the range asked for that no node covers, ascending: no summaries were written there (an open chunk,
    /// a series without summaries) or they were lost; a caller reads the samples there instead.
    pub uncovered: Vec<Range<u64>>,
    /// Summary blocks read.
    pub blocks: usize,
    /// Bad summary blocks passed over by a [ReadMode::Salvage] read.
    pub skipped: Vec<Damage>,
    /// The first bad block or chunk, where a [ReadMode::Prefix] read stopped; None when it did not stop.
    pub stopped: Option<Damage>,
    /// Chunks under the nodes that no read checked yet: what the nodes say of them is the writer's, not yet found
    /// in their bytes ([ChunkChecks::Overview](crate::read::ChunkChecks::Overview)).
    pub unread: u32,
}

/// Keep one summary block of each first item: the one covering the most samples, so a block a resumed piece wrote
/// in full wins over the partial one written before the resume.
pub(super) fn keep_fullest(list: &mut Vec<ChunkRef>) {
    list.sort_by_key(|c| (c.first_item, Reverse(c.count)));
    list.dedup_by_key(|c| c.first_item);
}

impl<P: PieceSources> ChainReader<P> {
    /// What summaries series track `track` declares; None when it keeps none.
    fn summary_spec(&self, track: TrackId) -> Result<Option<SeriesSummarySpec>, StoreError> {
        let def = self
            .described
            .track_by_id(track)
            .ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?;
        match &def.kind {
            TrackKindOwned::Series(s) => Ok(s.summaries),
            _ => Err(StoreError::Refused(Refused::WrongKind { number: def.number.0 })),
        }
    }

    /// The levels of series track `track`'s summaries in this chain, each with the samples a node of it holds, from
    /// the chain's directory and the track's definition: no block is read.
    pub fn series_levels(&self, track: TrackId) -> Result<Vec<(u8, u64)>, StoreError> {
        let spec = self.summary_spec(track)?;
        let levels: Vec<u8> = self.summaries.range((track.0, 0)..=(track.0, u8::MAX)).map(|((_, l), _)| *l).collect();
        let Some(spec) = spec else {
            return match levels.is_empty() {
                true => Ok(Vec::new()),
                false => Err(undeclared()),
            };
        };
        levels
            .into_iter()
            .map(|l| Ok((l, 1u64 << node_shift(spec.base_shift, l).ok_or_else(undeclared)?)))
            .collect()
    }

    /// The highest level of `track` whose nodes hold at most `samples` samples (a pixel's worth); None when even its
    /// level-0 nodes hold more, or it has no summaries.
    pub fn series_level(&self, track: TrackId, samples: u64) -> Result<Option<u8>, StoreError> {
        Ok(self.series_levels(track)?.into_iter().filter(|(_, n)| *n <= samples).map(|(l, _)| l).max())
    }

    /// The summary nodes of `track` at `level` that cover samples `range`, in order; a stretch without nodes at
    /// `level` gives those of its highest level below it. Nodes at the ends may reach past the range. The chunks under
    /// them answer by their verdicts ([SeriesReads::summaries](super::SeriesReads::summaries)): found damage stops a
    /// prefix read there, and chunks no read checked are counted unread.
    pub fn series_summaries(&self, track: TrackId, level: u8, range: Range<u64>) -> Result<SummaryRead, StoreError> {
        self.series_reads(track)?.summaries(level, range)
    }

    /// [Self::series_summaries] as the summary blocks say, the chunks' verdicts not asked.
    pub(super) fn stored_series_summaries(&self, track: TrackId, level: u8, range: Range<u64>) -> Result<SummaryRead, StoreError> {
        let spec = self.summary_spec(track)?;
        let Some(spec) = spec else {
            return Ok(SummaryRead { uncovered: vec![range], ..SummaryRead::default() });
        };
        let r = self.stored_nodes(
            track,
            level,
            range,
            |l| node_shift(spec.base_shift, l),
            |s, i, level, first_item, items| Some(SummaryNode { level, first_item, items, node: s.series_node(i)? }),
        )?;
        Ok(SummaryRead {
            nodes: r.nodes,
            uncovered: r.uncovered,
            blocks: r.blocks,
            skipped: r.skipped,
            stopped: r.stopped,
            unread: 0,
        })
    }

    /// The nodes of `track`'s stored tree at `level` covering items `range`, made by `node` from block, node index,
    /// level, first item and items; a stretch without nodes at `level` gives those of its highest level below it.
    /// `shift` gives log2 of the items in a node of a level.
    pub(super) fn stored_nodes<N: Placed>(
        &self,
        track: TrackId,
        level: u8,
        range: Range<u64>,
        shift: impl Fn(u8) -> Option<u8>,
        node: impl Fn(&Summary<'_>, usize, u8, u64, u64) -> Option<N>,
    ) -> Result<NodesRead<N>, StoreError> {
        let mut read = NodesRead {
            nodes: Vec::new(),
            uncovered: Vec::new(),
            blocks: 0,
            skipped: Vec::new(),
            stopped: None,
        };
        // the parts of the range no node covers yet, ascending
        let mut gaps = vec![range];
        let mut buf = Vec::new();
        for l in (0..=level.min(LEVEL_MAX)).rev() {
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
                let Err(d) = self.take_nodes(r, l, shift(l), &gaps, &mut buf, &node, &mut found)? else {
                    read.blocks += 1;
                    continue;
                };
                if self.mode == ReadMode::Prefix {
                    read.stopped = Some(d);
                    break;
                }
                read.skipped.push(d);
            }
            // the same node twice (a concatenated copy, a resumed piece): the one covering the most items stays
            found.sort_by_key(|n| (n.first_item(), Reverse(n.items())));
            found.dedup_by_key(|n| n.first_item());
            gaps = uncovered(&gaps, &found);
            read.nodes.extend(found);
            if read.stopped.is_some() || gaps.is_empty() {
                break;
            }
        }
        read.nodes.sort_by_key(Placed::first_item);
        read.uncovered = gaps;
        Ok(read)
    }

    /// Add the nodes of summary block `r` of `level` (nodes of `2^shift` items) that reach into `gaps` to `out`,
    /// all or none; Err with where when the block is bad.
    #[expect(clippy::too_many_arguments, reason = "the state of one level's walk")]
    fn take_nodes<N>(
        &self,
        r: &ChunkRef,
        level: u8,
        shift: Option<u8>,
        gaps: &[Range<u64>],
        buf: &mut Vec<u8>,
        node: &impl Fn(&Summary<'_>, usize, u8, u64, u64) -> Option<N>,
        out: &mut Vec<N>,
    ) -> Result<Result<(), Damage>, StoreError> {
        let at = self.pieces.get(r.piece).expect("summary refs name pieces of this reader");
        let bad = Damage { source: at.source, offset: r.offset, len: u64::from(r.len) };
        let block = match self.read_block(r, buf)? {
            ChunkBlock::Stop(d) => return Ok(Err(d)),
            ChunkBlock::Read(block) if block.is_intact() => block,
            // a summary is only as good as all its bytes: a salvaged one is not used
            ChunkBlock::Read(_) | ChunkBlock::Skip => return Ok(Err(bad)),
        };
        let Some(s) = block.summary() else { return Ok(Err(bad)) };
        let head = s.head();
        if Some(head.node_shift) != shift || head.level != level {
            return Ok(Err(bad));
        }
        let mut nodes = Vec::new();
        for i in 0..s.node_count() {
            let Some((first_item, items)) = head.node_items(i as u64) else {
                return Ok(Err(bad));
            };
            let end = first_item.saturating_add(items);
            let g = gaps.partition_point(|g| g.end <= first_item);
            if gaps.get(g).is_none_or(|g| g.start >= end) {
                continue;
            }
            let Some(n) = node(&s, i, level, first_item, items) else {
                return Ok(Err(bad));
            };
            nodes.push(n);
        }
        out.extend(nodes);
        Ok(Ok(()))
    }

    /// The summary blocks of `track` at `level`, by first sample.
    fn summary_refs(&self, track: TrackId, level: u8) -> &[ChunkRef] {
        self.summaries.get(&(track.0, level)).map_or(&[], Vec::as_slice)
    }
}

/// What a stored tree read found: nodes in item order, the ranges no node covers, and the damage met.
pub(super) struct NodesRead<N> {
    pub nodes: Vec<N>,
    pub uncovered: Vec<Range<u64>>,
    pub blocks: usize,
    pub skipped: Vec<Damage>,
    pub stopped: Option<Damage>,
}

/// A stored node's place among the items.
pub(super) trait Placed {
    fn first_item(&self) -> u64;
    fn items(&self) -> u64;
}

impl Placed for SummaryNode {
    fn first_item(&self) -> u64 {
        self.first_item
    }
    fn items(&self) -> u64 {
        self.items
    }
}

/// Log2 of the items in a node of `level` of a tree whose level-0 nodes hold `2^base_shift`; None past the levels
/// a tree has.
pub(super) fn node_shift(base_shift: u8, level: u8) -> Option<u8> {
    FANOUT_SHIFT
        .checked_mul(level)?
        .checked_add(base_shift)
        .filter(|s| *s <= ww_tape::summary::NODE_SHIFT_MAX)
}

/// Summary blocks the track's definition doesn't declare, or at a level it can't have.
fn undeclared() -> StoreError {
    StoreError::Codec(CodecError::Summary(SummaryError::Invalid("summary blocks the track's definition doesn't declare")))
}

/// The parts of `gaps` (ascending, disjoint) that no node of `nodes` (ascending) covers.
fn uncovered<N: Placed>(gaps: &[Range<u64>], nodes: &[N]) -> Vec<Range<u64>> {
    let mut out = Vec::new();
    for gap in gaps {
        let mut at = gap.start;
        let from = nodes.partition_point(|n| n.first_item().saturating_add(n.items()) <= gap.start);
        for n in nodes.get(from..).unwrap_or_default().iter().take_while(|n| n.first_item() < gap.end) {
            if n.first_item() > at {
                out.push(at..n.first_item());
            }
            at = at.max(n.first_item().saturating_add(n.items()));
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

    fn block(first_item: u64, count: u64) -> ChunkRef {
        ChunkRef {
            piece: 0,
            offset: count,
            len: 1,
            first_item,
            count,
            first_tick: 0,
            last_tick: 0,
            latest_end: 0,
        }
    }

    #[test]
    fn of_two_blocks_at_one_place_the_fullest_stays() {
        // a partial block written at a finish, then the whole one after the piece was resumed, in either order
        for mut list in [
            vec![block(0, 16), block(16, 8), block(16, 32)],
            vec![block(16, 32), block(0, 16), block(16, 8)],
        ] {
            keep_fullest(&mut list);
            assert_eq!(list, vec![block(0, 16), block(16, 32)]);
        }
    }

    #[test]
    fn uncovered_leaves_what_no_node_covers() {
        let all = std::slice::from_ref(&(0..100));
        assert_eq!(uncovered::<SummaryNode>(all, &[]), all);
        assert_eq!(uncovered(all, &[node(0, 16), node(32, 16)]), vec![16..32, 48..100]);
        // nodes reaching past a gap cover only the gap
        assert_eq!(uncovered(&[10..20, 40..50], &[node(0, 16), node(48, 16)]), vec![16..20, 40..48]);
        assert!(uncovered(std::slice::from_ref(&(0..64)), &[node(0, 64)]).is_empty());
    }
}
