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
//!
//! A reader keeps the series summary blocks it read, decoded: where each node lies and its statistics per channel,
//! up to [SERIES_BLOCKS_KEPT] bytes, the oldest dropped first. A read of kept blocks reads no file and hands out each
//! node borrowed from its block ([NodeView]), with no allocation per node. Summary blocks are data as chunks are:
//! each has a verdict in the run root's table ([verdicts](crate::verdicts)), asked before the kept copy, so a block
//! any reader found bad is bad for every reader and its kept copy is dropped; a verify of a range checks the summary
//! blocks over it again from their backing.

use std::cmp::Reverse;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;
use ww_tape::Magnitude;
use ww_tape::summary::Summary;
use ww_tape::summary::{ChannelStats, FANOUT_SHIFT, LEVEL_MAX, SeriesNode, SeriesSummarySpec};
use ww_tape::{SummaryError, TrackKindOwned};

use super::{ChainReader, ChunkBlock, ChunkRef, Damage, ReadMode};
use crate::error::{CodecError, Refused, StoreError};
use crate::sources::PieceSources;
use crate::verdicts::{Verdict, VerdictCell};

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

/// Bytes of decoded series summary blocks a reader keeps: about 170 000 node-channels, the top levels of a long
/// three-channel series and the level a zoomed-out row reads.
pub const SERIES_BLOCKS_KEPT: usize = 32 << 20;

/// One stored summary node as a read hands it out, borrowed from the decoded block it is in.
#[derive(Debug, Clone, Copy)]
pub struct NodeView<'b> {
    /// The level the node is from: the level asked for, or a lower one for a stretch that has no node there.
    pub level: u8,
    /// Index of the first sample the node covers.
    pub first_item: u64,
    /// Samples it covers, 1 and up.
    pub items: u64,
    /// What a stored number (minimum, maximum, sum) is worth in the sample type's unit.
    pub scale: Magnitude,
    /// The statistics of each channel, at `scale`.
    pub channels: &'b [ChannelStats],
}

impl NodeView<'_> {
    /// The node as an owned [SummaryNode].
    pub fn to_node(&self) -> SummaryNode {
        SummaryNode {
            level: self.level,
            first_item: self.first_item,
            items: self.items,
            node: SeriesNode { scale: self.scale, channels: self.channels.to_vec() },
        }
    }
}

/// A series summary block as a read decoded it.
#[derive(Debug)]
pub(super) struct SeriesBlock {
    level: u8,
    scale: Magnitude,
    channels: usize,
    /// First sample and samples of each node
    places: Vec<(u64, u64)>,
    /// The statistics of each node, its channels side by side
    stats: Vec<ChannelStats>,
}

impl SeriesBlock {
    /// Bytes it holds, about.
    fn bytes(&self) -> usize {
        size_of::<Self>() + self.places.len() * size_of::<(u64, u64)>() + self.stats.len() * size_of::<ChannelStats>()
    }
}

/// The decoded series summary blocks a reader keeps, by piece and offset, oldest first.
#[derive(Debug, Default)]
pub(super) struct SeriesBlocks {
    kept: HashMap<(usize, u64), Arc<SeriesBlock>>,
    order: VecDeque<(usize, u64)>,
    bytes: usize,
}

impl SeriesBlocks {
    /// Drop the block at `key`, found bad.
    fn drop_block(&mut self, key: (usize, u64)) {
        if let Some(b) = self.kept.remove(&key) {
            self.bytes -= b.bytes();
            self.order.retain(|k| *k != key);
        }
    }

    /// Keep `block`, dropping the oldest blocks past [SERIES_BLOCKS_KEPT] bytes.
    fn keep(&mut self, key: (usize, u64), block: &Arc<SeriesBlock>) {
        if self.kept.insert(key, Arc::clone(block)).is_some() {
            return;
        }
        self.order.push_back(key);
        self.bytes += block.bytes();
        while self.bytes > SERIES_BLOCKS_KEPT
            && let Some(old) = self.order.pop_front()
        {
            if let Some(b) = self.kept.remove(&old) {
                self.bytes -= b.bytes();
            }
        }
    }
}

/// What a visit of stored series nodes found besides the nodes: the ranges no node covers and the damage met.
#[derive(Debug, Default)]
pub(super) struct SeriesVisit {
    pub uncovered: Vec<Range<u64>>,
    pub blocks: usize,
    pub skipped: Vec<Damage>,
    pub stopped: Option<Damage>,
}

/// A node picked from a decoded block: its place, the block's index in the visit and its own in the block.
#[derive(Clone, Copy)]
struct Pick {
    first_item: u64,
    items: u64,
    block: usize,
    node: usize,
}

impl Placed for Pick {
    fn first_item(&self) -> u64 {
        self.first_item
    }
    fn items(&self) -> u64 {
        self.items
    }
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

    /// Samples `range` of series track `track` cut into `columns` columns, each folded from summary nodes, see
    /// [SeriesReads::columns](super::SeriesReads::columns).
    pub fn series_columns(&self, track: TrackId, range: Range<u64>, columns: usize) -> Result<super::SeriesColumns, StoreError> {
        self.series_reads(track)?.columns(range, columns)
    }

    /// The stored nodes of series track `track` at `level` that cover samples `range`, each handed to `f` in sample
    /// order, as the summary blocks say, the chunks' verdicts not asked: [Self::series_summaries] without the nodes
    /// collected. A stretch without nodes at `level` gives those of its highest level below it.
    pub(super) fn visit_series_nodes(
        &self,
        track: TrackId,
        level: u8,
        range: Range<u64>,
        mut f: impl FnMut(&NodeView<'_>),
    ) -> Result<SeriesVisit, StoreError> {
        let Some(spec) = self.summary_spec(track)? else {
            return Ok(SeriesVisit { uncovered: vec![range], ..SeriesVisit::default() });
        };
        let mut visit = SeriesVisit::default();
        // the parts of the range no node covers yet, ascending
        let mut gaps = vec![range];
        let mut blocks: Vec<Arc<SeriesBlock>> = Vec::new();
        let mut picked: Vec<Pick> = Vec::new();
        for l in (0..=level.min(LEVEL_MAX)).rev() {
            let refs = self.summary_refs(track, l);
            let mut found = Vec::new();
            for r in picks(refs, &gaps).filter_map(|i| refs.get(i)) {
                let b = match self.series_block(track, r, l, node_shift(spec.base_shift, l))? {
                    Ok(b) => b,
                    Err(d) if self.mode == ReadMode::Prefix => {
                        visit.stopped = Some(d);
                        break;
                    }
                    Err(d) => {
                        visit.skipped.push(d);
                        continue;
                    }
                };
                visit.blocks += 1;
                let block = blocks.len();
                for (node, &(first_item, items)) in b.places.iter().enumerate() {
                    if reaches(&gaps, first_item, items) {
                        found.push(Pick { first_item, items, block, node });
                    }
                }
                blocks.push(b);
            }
            // the same node twice (a concatenated copy, a resumed piece): the one covering the most items stays
            if !found.is_sorted_by(|a, b| a.first_item < b.first_item) {
                found.sort_by_key(|n| (n.first_item, Reverse(n.items)));
                found.dedup_by_key(|n| n.first_item);
            }
            gaps = uncovered(&gaps, &found);
            picked.extend(found);
            if visit.stopped.is_some() || gaps.is_empty() {
                break;
            }
        }
        if !picked.is_sorted_by_key(|p| p.first_item) {
            picked.sort_by_key(|p| p.first_item);
        }
        for p in picked {
            let b = blocks.get(p.block).expect("a pick names a block of the visit");
            let channels = b.stats.chunks_exact(b.channels.max(1)).nth(p.node).unwrap_or_default();
            f(&NodeView {
                level: b.level,
                first_item: p.first_item,
                items: p.items,
                scale: b.scale,
                channels,
            });
        }
        visit.uncovered = gaps;
        Ok(visit)
    }

    /// Summary block `r` of series track `track` at `level` (nodes of `2^shift` samples), decoded: the copy this
    /// reader keeps, or read, checked and kept; Err with where when the block is bad. Its verdict answers first, so a
    /// block any reader of the run root found bad is bad here too, and the kept copy is dropped.
    fn series_block(
        &self,
        track: TrackId,
        r: &ChunkRef,
        level: u8,
        shift: Option<u8>,
    ) -> Result<Result<Arc<SeriesBlock>, Damage>, StoreError> {
        let key = (r.piece, r.offset);
        let lock = || self.series_blocks.lock().expect("no panic holds the series blocks");
        let cell = self.verdicts.summaries_in(self.run, self.generation, track, level).cell(r.first_item);
        if cell.get().is_bad() {
            lock().drop_block(key);
            return Ok(Err(self.block_damage(r)));
        }
        if let Some(b) = lock().kept.get(&key).filter(|b| b.level == level) {
            return Ok(Ok(Arc::clone(b)));
        }
        let read = self.read_series_block(r, level, shift)?;
        match &read {
            Ok(b) => {
                cell.advance(Verdict::Intact);
                lock().keep(key, b);
            }
            Err(_) => cell.advance(Verdict::Failed),
        }
        Ok(read)
    }

    /// Check summary block `r` of series track `track` at `level` now, from its backing, whatever this reader keeps:
    /// what was found moves its verdict, and a bad one's kept copy is dropped. The damage, None when it reads.
    pub(super) fn check_series_block(&self, track: TrackId, r: &ChunkRef, level: u8) -> Result<Option<Damage>, StoreError> {
        let shift = self.summary_spec(track)?.and_then(|spec| node_shift(spec.base_shift, level));
        let cell = self.verdicts.summaries_in(self.run, self.generation, track, level).cell(r.first_item);
        if !cell.get().is_bad() {
            match self.read_series_block(r, level, shift)? {
                Ok(_) => cell.advance(Verdict::Intact),
                Err(_) => cell.advance(Verdict::Failed),
            }
        }
        if !cell.get().is_bad() {
            return Ok(None);
        }
        self.series_blocks.lock().expect("no panic holds the series blocks").drop_block((r.piece, r.offset));
        Ok(Some(self.block_damage(r)))
    }

    /// Summary block `r` read from its backing and decoded, and read once more when it does not read, as a chunk
    /// is: a failure the second read does not repeat is no damage.
    fn read_series_block(&self, r: &ChunkRef, level: u8, shift: Option<u8>) -> Result<Result<Arc<SeriesBlock>, Damage>, StoreError> {
        match self.decode_series_block(r, level, shift)? {
            Ok(b) => Ok(Ok(b)),
            Err(_) => self.decode_series_block(r, level, shift),
        }
    }

    /// Where summary block `r` lies, as its damage.
    fn block_damage(&self, r: &ChunkRef) -> Damage {
        let at = self.pieces.get(r.piece).expect("summary refs name pieces of this reader");
        Damage { source: at.source, offset: r.offset, len: u64::from(r.len) }
    }

    /// Summary block `r` of a series at `level` read from its backing, checked and decoded; Err with where when it
    /// is bad.
    fn decode_series_block(&self, r: &ChunkRef, level: u8, shift: Option<u8>) -> Result<Result<Arc<SeriesBlock>, Damage>, StoreError> {
        let bad = self.block_damage(r);
        let mut buf = Vec::new();
        let block = match self.read_block(r, &mut buf)? {
            ChunkBlock::Stop(d) => return Ok(Err(d)),
            ChunkBlock::Read(block) if block.is_intact() => block,
            // a summary is only as good as all its bytes: a salvaged one is not used
            ChunkBlock::Read(_) | ChunkBlock::Skip => return Ok(Err(bad)),
        };
        let Some(s) = block.summary() else { return Ok(Err(bad)) };
        let head = s.head();
        let Some(scale) = s.scale().filter(|_| Some(head.node_shift) == shift && head.level == level) else {
            return Ok(Err(bad));
        };
        let mut b = SeriesBlock { level, scale, channels: 0, places: Vec::new(), stats: Vec::new() };
        for i in 0..s.node_count() {
            let (Some(place), Some(node)) = (head.node_items(i as u64), s.series_node(i)) else {
                return Ok(Err(bad));
            };
            b.channels = node.channels.len();
            b.places.push(place);
            b.stats.extend(node.channels);
        }
        Ok(Ok(Arc::new(b)))
    }

    /// The summary blocks of series track `track` at every level that reach into samples `range`, with their level.
    pub fn series_blocks_in(&self, track: TrackId, range: &Range<u64>) -> Vec<(u8, ChunkRef)> {
        let mut out = Vec::new();
        for l in 0..=LEVEL_MAX {
            let refs = self.summary_refs(track, l);
            out.extend(picks(refs, std::slice::from_ref(range)).filter_map(|i| refs.get(i)).map(|r| (l, *r)));
        }
        out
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
            let mut found = Vec::new();
            for r in picks(refs, &gaps).filter_map(|i| refs.get(i)) {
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
            if !reaches(gaps, first_item, items) {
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

/// The indexes of the blocks of `refs` (ascending, not overlapping) reaching into `gaps` (ascending), each once.
fn picks(refs: &[ChunkRef], gaps: &[Range<u64>]) -> impl Iterator<Item = usize> {
    let mut picks: Vec<usize> = Vec::new();
    for gap in gaps {
        let from = refs.partition_point(|r| r.first_item.saturating_add(r.count) <= gap.start);
        let reaching = refs.get(from..).unwrap_or_default().iter().take_while(|r| r.first_item < gap.end).count();
        let past = picks.last().map_or(0, |last| last + 1);
        picks.extend(from.max(past)..from + reaching);
    }
    picks.into_iter()
}

/// Whether the node of `items` items from `first_item` reaches into one of `gaps` (ascending, disjoint).
fn reaches(gaps: &[Range<u64>], first_item: u64, items: u64) -> bool {
    let end = first_item.saturating_add(items);
    let g = gaps.partition_point(|g| g.end <= first_item);
    gaps.get(g).is_some_and(|g| g.start < end)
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

    /// The blocks kept stay within [SERIES_BLOCKS_KEPT] bytes, the oldest dropped first.
    #[test]
    fn kept_blocks_stay_within_their_bytes() {
        let stats = SERIES_BLOCKS_KEPT * 2 / 5 / size_of::<ChannelStats>();
        let block = || {
            let stats = vec![ChannelStats::empty(Element::I16); stats];
            Arc::new(SeriesBlock {
                level: 0,
                scale: Magnitude::ONE,
                channels: 1,
                places: Vec::new(),
                stats,
            })
        };
        let mut kept = SeriesBlocks::default();
        for offset in 0..3 {
            kept.keep((0, offset), &block());
            assert!(kept.bytes <= SERIES_BLOCKS_KEPT, "{} bytes", kept.bytes);
        }
        assert!(!kept.kept.contains_key(&(0, 0)), "the oldest dropped");
        assert!(kept.kept.contains_key(&(0, 1)) && kept.kept.contains_key(&(0, 2)));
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
