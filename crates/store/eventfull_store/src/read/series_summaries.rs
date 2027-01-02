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
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;
use ww_tape::Magnitude;
use ww_tape::{Block, SummaryError, TrackKindOwned};
use ww_tape_summary::Summary;
use ww_tape_summary::{BitStats, ChannelStats, FANOUT_SHIFT, LEVEL_MAX, Layout, SeriesNode, SeriesSummarySpec, Stat, Value};

use super::held::Held;
use super::{ChainReader, ChunkBlock, ChunkRef, Damage, ReadMode};
use crate::error::{CodecError, Refused, StoreError};
use crate::sources::PieceSources;
use crate::verdicts::{TrackVerdicts, Verdict, VerdictCell};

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
    /// The read's own buffers, kept for a read into the same value again.
    pub(super) scratch: NodeScratch,
}

/// Bytes of decoded series summary blocks a reader keeps: about 170 000 node-channels, the top levels of a long
/// three-channel series and the level a zoomed-out lane reads.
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
    /// The statistics of each channel, at `scale`; none for a series of bits.
    pub channels: &'b [ChannelStats],
    /// The bits of each channel of a series of bits; none for a series of numbers.
    pub bits: &'b [BitStats],
}

impl NodeView<'_> {
    /// The node as an owned [SummaryNode].
    pub fn to_node(&self) -> SummaryNode {
        SummaryNode {
            level: self.level,
            first_item: self.first_item,
            items: self.items,
            node: SeriesNode {
                scale: self.scale,
                channels: self.channels.to_vec(),
                bits: self.bits.to_vec(),
            },
        }
    }
}

/// A series summary block as a read decoded it.
#[derive(Debug)]
pub(super) struct SeriesBlock {
    level: u8,
    /// Its nodes hold `2^shift` samples
    shift: u8,
    scale: Magnitude,
    channels: usize,
    /// First sample and samples of each node
    places: Vec<(u64, u64)>,
    /// The statistics of each node, its channels side by side; empty in a block of bits
    stats: Vec<ChannelStats>,
    /// The bits of each node, its channels side by side; empty in a block of numbers
    bits: Vec<BitStats>,
    /// Its nodes merged in groups of `2^g` node numbers, `g` from 1 to [GROUP_SHIFT_MAX], made when a read first
    /// asks for them
    groups: [std::sync::OnceLock<Grouped>; GROUP_SHIFT_MAX as usize],
}

/// A block's nodes merged in aligned groups: places and statistics as a block's.
#[derive(Debug)]
struct Grouped {
    places: Vec<(u64, u64)>,
    stats: Vec<ChannelStats>,
    bits: Vec<BitStats>,
}

/// The largest group of nodes a block keeps merged, as a shift: 8 nodes, half a level's fan-out. A read asking for a
/// larger group ([SeriesReads::visit_grouped](super::SeriesReads::visit_grouped)) gets this one.
pub const GROUP_SHIFT_MAX: u8 = FANOUT_SHIFT - 1;

impl SeriesBlock {
    /// A block of no node yet of `level` (nodes of `2^shift` samples), at `scale`, of `channels` channels: a series
    /// tail's ([series_tail](super::series_tail)).
    pub(super) fn empty((level, shift): (u8, u8), scale: Magnitude, channels: usize) -> Self {
        Self {
            level,
            shift,
            scale,
            channels,
            places: Vec::new(),
            stats: Vec::new(),
            bits: Vec::new(),
            groups: Default::default(),
        }
    }

    /// Its nodes.
    pub(super) fn nodes(&self) -> usize {
        self.places.len()
    }

    /// Whether a node at `scale` of `channels` channels goes into it.
    pub(super) fn takes(&self, scale: Magnitude, channels: usize) -> bool {
        self.scale == scale && self.channels == channels
    }

    /// The samples its nodes cover, from its first node's first to its last node's end.
    pub(super) fn span(&self) -> Range<u64> {
        self.places.first().map_or(0, |p| p.0)..self.end()
    }

    /// The end of its last node; 0 with none.
    pub(super) fn end(&self) -> u64 {
        self.places.last().map_or(0, |p| p.0.saturating_add(p.1))
    }

    /// A copy of its nodes, no group made.
    pub(super) fn copied(&self) -> Self {
        Self {
            places: self.places.clone(),
            stats: self.stats.clone(),
            bits: self.bits.clone(),
            ..Self::empty((self.level, self.shift), self.scale, self.channels)
        }
    }

    /// Add `node` over samples `first..first + items` after its last; the groups made so far are dropped.
    pub(super) fn push(&mut self, (first, items): (u64, u64), node: &SeriesNode) {
        self.places.push((first, items));
        self.stats.extend_from_slice(&node.channels);
        self.bits.extend_from_slice(&node.bits);
        self.groups = Default::default();
    }

    /// Bytes it holds, about, with the groups it may make: at most as many as its nodes.
    fn bytes(&self) -> usize {
        size_of::<Self>()
            + 2 * (self.places.len() * size_of::<(u64, u64)>()
                + self.stats.len() * size_of::<ChannelStats>()
                + self.bits.len() * size_of::<BitStats>())
    }

    /// The nodes merged in groups of `2^g` node numbers, in order: each the merge, in sample order, of the nodes whose
    /// numbers share all bits above the lowest `g`, as a level of fan-out `2^g` above them would hold.
    fn grouped(&self, g: u8) -> &Grouped {
        let slot = self.groups.get(usize::from(g) - 1).expect("a group shift from 1 to GROUP_SHIFT_MAX");
        slot.get_or_init(|| {
            let ch = self.channels.max(1);
            let mut places: Vec<(u64, u64)> = Vec::new();
            let mut stats: Vec<ChannelStats> = Vec::new();
            let mut bits: Vec<BitStats> = Vec::new();
            let mut key = None;
            for (i, &(first, items)) in self.places.iter().enumerate() {
                let node = self.stats.get(i * ch..(i + 1) * ch).unwrap_or_default();
                let node_bits = self.bits.get(i * ch..(i + 1) * ch).unwrap_or_default();
                let k = first >> self.shift >> g;
                match places.last_mut() {
                    Some((_, n)) if key == Some(k) => {
                        let at = stats.len().saturating_sub(node.len());
                        for (m, c) in stats.iter_mut().skip(at).zip(node) {
                            m.merge(c, *n, items);
                        }
                        let at = bits.len().saturating_sub(node_bits.len());
                        for (m, b) in bits.iter_mut().skip(at).zip(node_bits) {
                            m.merge(b, *n, items);
                        }
                        *n += items;
                    }
                    _ => {
                        places.push((first, items));
                        stats.extend_from_slice(node);
                        bits.extend_from_slice(node_bits);
                    }
                }
                key = Some(k);
            }
            Grouped { places, stats, bits }
        })
    }
}

/// The decoded series summary blocks a reader keeps, by piece and offset, oldest first, each with the stamp of the
/// last read that took it.
/// A summary block the chain's reader keeps decoded, see [SeriesBlocks::each].
#[derive(Debug, Clone, Copy)]
pub(super) struct KeptBlock {
    pub key: (usize, u64),
    pub level: u8,
    pub first: u64,
    pub bytes: u64,
    pub stamp: u64,
}

#[derive(Debug, Default)]
pub(super) struct SeriesBlocks {
    kept: HashMap<(usize, u64), (Arc<SeriesBlock>, u64, TrackId)>,
    order: VecDeque<(usize, u64)>,
    bytes: usize,
    /// Of [Self::bytes], those of each track's blocks; none for a track without one
    by_track: BTreeMap<TrackId, usize>,
    /// The last stamp given: one per block a read took
    stamp: u64,
}

impl SeriesBlocks {
    /// Bytes of the blocks kept.
    pub(super) fn held_bytes(&self) -> usize {
        self.bytes
    }

    /// Keep only the blocks of the pieces `held` is true of: the others were dropped from the chain.
    pub(super) fn retain_pieces(&mut self, held: impl Fn(usize) -> bool) {
        self.kept.retain(|(p, _), _| held(*p));
        self.order.retain(|(p, _)| held(*p));
        self.bytes = self.kept.values().map(|(b, ..)| b.bytes()).sum();
        // a sum per track: the order the blocks come in changes nothing
        self.by_track = self.kept.values().fold(BTreeMap::new(), |mut by, (b, _, track)| {
            *by.entry(*track).or_default() += b.bytes();
            by
        });
    }

    /// Bytes of track `track`'s blocks kept decoded.
    pub(super) fn track_bytes(&self, track: TrackId) -> u64 {
        self.by_track.get(&track).map_or(0, |b| *b as u64)
    }

    /// Take `bytes` of track `track`'s off the count.
    fn uncount(&mut self, track: TrackId, bytes: usize) {
        self.bytes -= bytes;
        if let std::collections::btree_map::Entry::Occupied(mut t) = self.by_track.entry(track) {
            *t.get_mut() -= bytes;
            if *t.get() == 0 {
                t.remove();
            }
        }
    }

    /// Drop the block at `key`, found bad.
    fn drop_block(&mut self, key: (usize, u64)) {
        if let Some((b, _, track)) = self.kept.remove(&key) {
            self.uncount(track, b.bytes());
            self.order.retain(|k| *k != key);
        }
    }

    /// The block at `key`, kept, at `level`: stamped as taken by a read.
    fn take(&mut self, key: (usize, u64), level: u8) -> Option<Arc<SeriesBlock>> {
        let (b, stamp, _) = self.kept.get_mut(&key).filter(|(b, ..)| b.level == level)?;
        self.stamp += 1;
        *stamp = self.stamp;
        Some(Arc::clone(b))
    }

    /// Keep `block` of track `track`, taken by a read, dropping the oldest blocks past [SERIES_BLOCKS_KEPT] bytes.
    fn keep(&mut self, (track, key): (TrackId, (usize, u64)), block: &Arc<SeriesBlock>) {
        self.stamp += 1;
        if self.kept.insert(key, (Arc::clone(block), self.stamp, track)).is_some() {
            return;
        }
        self.order.push_back(key);
        self.bytes += block.bytes();
        *self.by_track.entry(track).or_default() += block.bytes();
        while self.bytes > SERIES_BLOCKS_KEPT
            && let Some(old) = self.order.pop_front()
        {
            if let Some((b, _, t)) = self.kept.remove(&old) {
                self.uncount(t, b.bytes());
            }
        }
    }

    /// Each block kept: its key, level, first sample, decoded bytes and read stamp, in no order.
    pub(super) fn each(&self) -> impl Iterator<Item = KeptBlock> + '_ {
        self.kept.iter().map(|(key, (b, stamp, _))| KeptBlock {
            key: *key,
            level: b.level,
            first: b.places.first().map_or(0, |p| p.0),
            bytes: b.bytes() as u64,
            stamp: *stamp,
        })
    }

    /// The last stamp given.
    pub(super) fn stamp(&self) -> u64 {
        self.stamp
    }
}

/// Most bytes one prefetch read of neighbouring summary blocks takes.
const PREFETCH_BYTES_MAX: usize = 1 << 20;

/// The bytes of runs of neighbouring summary blocks read at once: piece, offset and bytes of each run.
#[derive(Default)]
struct Prefetch {
    runs: Vec<(usize, u64, Vec<u8>)>,
}

impl Prefetch {
    /// The bytes of block `r`, when a run holds them.
    fn bytes(&self, r: &ChunkRef) -> Option<&[u8]> {
        let i = self.runs.partition_point(|(p, o, _)| (*p, *o) <= (r.piece, r.offset)).checked_sub(1)?;
        let (piece, offset, bytes) = self.runs.get(i)?;
        let from = usize::try_from(r.offset.checked_sub(*offset)?).ok()?;
        (*piece == r.piece).then(|| bytes.get(from..from.checked_add(r.len as usize)?)).flatten()
    }
}

/// What a visit of stored series nodes found besides the nodes, the ranges no node covers ([NodeScratch::uncovered])
/// and the blocks skipped: the blocks read and where a prefix read stopped.
#[derive(Debug, Default)]
pub(super) struct SeriesVisit {
    pub blocks: usize,
    pub stopped: Option<Damage>,
}

/// The buffers of a visit of stored series nodes, kept from one read to the next so that a read of blocks the reader
/// keeps allocates nothing once they have grown. None of it is a result: a copy starts empty and any two are equal.
#[derive(Default)]
pub(crate) struct NodeScratch {
    /// The parts of the range no node covers yet, ascending; after a visit, those no node covers.
    gaps: Vec<Range<u64>>,
    next_gaps: Vec<Range<u64>>,
    /// The blocks of the visit, let go when it ends: the reader keeps them.
    blocks: Vec<Arc<SeriesBlock>>,
    picked: Vec<Pick>,
    found: Vec<Pick>,
    /// The indexes of a level's blocks picked.
    refs: Vec<usize>,
}

impl NodeScratch {
    /// The parts of the last visit's range no node covers, ascending.
    pub(super) fn uncovered(&self) -> &[Range<u64>] {
        &self.gaps
    }
}

impl Clone for NodeScratch {
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl PartialEq for NodeScratch {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl core::fmt::Debug for NodeScratch {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("NodeScratch")
    }
}

/// A node picked from a decoded block: its place, the block's index in the visit and its own in the block.
#[derive(Clone, Copy)]
struct Pick {
    first_item: u64,
    items: u64,
    block: usize,
    node: usize,
    /// The shift of the group `node` numbers in its block, 0 for a node
    group: u8,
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
/// in full wins over the partial one written before the resume. One of quiet chunks of a bank holds no item: it is told
/// apart by its start ([ChunkRef::is_same]).
pub(super) fn keep_fullest(list: &mut Vec<ChunkRef>) {
    list.sort_by_key(|c| (c.first_item, Reverse(c.count)));
    list.dedup_by(|later, kept| later.is_same(kept));
    if list.iter().any(|c| c.count == 0) {
        list.sort_by_key(|c| (c.first_item, c.first_tick));
    }
}

impl<P: PieceSources> ChainReader<P> {
    /// What summaries series track `track` declares; None when it keeps none.
    pub(super) fn summary_spec(&self, track: TrackId) -> Result<Option<SeriesSummarySpec>, StoreError> {
        let def = self
            .described
            .track_by_id(track)
            .ok_or(StoreError::Refused(Refused::UnknownTrackId { id: track }))?;
        match &def.kind {
            TrackKindOwned::Series(s) => Ok(s.summaries),
            _ => Err(StoreError::Refused(Refused::WrongKind { number: def.number.get() })),
        }
    }

    /// The levels of series track `track`'s summaries in this chain, each with the samples a node of it holds, from
    /// the chain's directory and the track's definition: no block is read.
    pub fn series_levels(&self, track: TrackId) -> Result<Vec<(u8, u64)>, StoreError> {
        let spec = self.summary_spec(track)?;
        let mut levels: Vec<u8> = self.summary_levels(track)?.map(|(l, _)| l).collect();
        levels.extend(self.tail_levels(track));
        levels.sort_unstable();
        levels.dedup();
        let Some(spec) = spec else {
            return if levels.is_empty() { Ok(Vec::new()) } else { Err(undeclared()) };
        };
        levels
            .into_iter()
            .map(|l| Ok((l, 1u64 << node_shift(spec.base_shift, l).ok_or_else(undeclared)?)))
            .collect()
    }

    /// The highest level of `track` whose nodes hold at most `samples` samples, with the samples a node of it holds:
    /// [Self::series_levels] without the list.
    pub(super) fn series_level_within(&self, track: TrackId, samples: u64) -> Result<Option<(u8, u64)>, StoreError> {
        let spec = self.summary_spec(track)?;
        let tail = self.tail_levels(track);
        let mut levels = self.summary_levels(track)?.map(|(l, _)| l).chain(tail).peekable();
        let Some(spec) = spec else {
            return if levels.peek().is_none() { Ok(None) } else { Err(undeclared()) };
        };
        let mut found = None;
        // the directory's levels, then the tail's: not in order
        for l in levels {
            let n = 1u64 << node_shift(spec.base_shift, l).ok_or_else(undeclared)?;
            if n <= samples && found.is_none_or(|(_, m)| m < n) {
                found = Some((l, n));
            }
        }
        Ok(found)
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

    /// [Self::series_columns] into `out`, see [SeriesReads::columns_into](super::SeriesReads::columns_into): a read
    /// again of blocks the reader keeps allocates nothing.
    pub fn series_columns_into(
        &self,
        track: TrackId,
        range: Range<u64>,
        columns: usize,
        out: &mut super::SeriesColumns,
    ) -> Result<(), StoreError> {
        self.series_reads(track)?.columns_into(range, columns, out)
    }

    /// [Self::series_summaries] with each node handed to `f` in sample order instead of collected, into `read`, see
    /// [SeriesReads::visit_into](super::SeriesReads::visit_into): a read again of blocks the reader keeps allocates
    /// nothing.
    pub fn series_visit_into(
        &self,
        track: TrackId,
        level: u8,
        range: Range<u64>,
        read: &mut SummaryRead,
        f: impl FnMut(&NodeView<'_>),
    ) -> Result<(), StoreError> {
        self.series_reads(track)?.visit_into(level, range, read, f)
    }

    /// The stored nodes of series track `track` at `level` that cover samples `range`, each handed to `f` in sample
    /// order, as the summary blocks say, the chunks' verdicts not asked: [Self::series_summaries] without the nodes
    /// collected. A stretch without nodes at `level` gives those of its highest level below it. With `group` above 0,
    /// the nodes of `level` come merged in groups of `2^group` node numbers ([GROUP_SHIFT_MAX] at most) where a block
    /// lies inside the range's parts not covered yet, as the nodes of a level of that fan-out would; else one by one.
    /// Bad blocks passed over go to `skipped`; the parts no node covers are left in `scratch` ([NodeScratch::uncovered]).
    pub(super) fn visit_series_nodes(
        &self,
        track: TrackId,
        (level, range, group): (u8, Range<u64>, u8),
        (scratch, skipped): (&mut NodeScratch, &mut Vec<Damage>),
        mut f: impl FnMut(&NodeView<'_>),
    ) -> Result<SeriesVisit, StoreError> {
        let group = group.min(GROUP_SHIFT_MAX);
        let NodeScratch { gaps, next_gaps, blocks, picked, found, refs: picked_refs, .. } = scratch;
        gaps.clear();
        gaps.push(range.clone());
        blocks.clear();
        picked.clear();
        let Some(spec) = self.summary_spec(track)? else {
            return Ok(SeriesVisit::default());
        };
        let mut visit = SeriesVisit::default();
        for l in (0..=level.min(LEVEL_MAX)).rev() {
            let refs = self.summary_refs(track, l)?;
            let verdicts = self.verdicts.summaries_in(self.run, self.generation, track, l);
            picks(refs, gaps, picked_refs);
            let prefetch = self.prefetch_series_blocks(refs, picked_refs)?;
            found.clear();
            let level_blocks = blocks.len();
            for r in picked_refs.iter().filter_map(|i| refs.get(*i)) {
                let b = match self.series_block((track, &verdicts), r, l, node_shift(spec.base_shift, l), &prefetch)? {
                    Ok(b) => b,
                    Err(d) if self.mode == ReadMode::Prefix => {
                        visit.stopped = Some(d);
                        break;
                    }
                    Err(d) => {
                        skipped.push(d);
                        continue;
                    }
                };
                visit.blocks += 1;
                let block = blocks.len();
                let span = b.places.first().map_or(0, |p| p.0)..b.places.last().map_or(0, |p| p.0.saturating_add(p.1));
                let g = if l == level && group > 0 && inside(gaps, &span) { group } else { 0 };
                pick_nodes(&b, block, g, gaps, found);
                blocks.push(b);
            }
            // the same node twice (a concatenated copy, a resumed piece): the one covering the most items stays,
            // taken one by one, as groups of two copies need not match
            if !found.is_sorted_by(|a, b| a.first_item < b.first_item) {
                found.clear();
                for (block, b) in blocks.iter().enumerate().skip(level_blocks) {
                    pick_nodes(b, block, 0, gaps, found);
                }
                found.sort_unstable_by_key(|n| (n.first_item, Reverse(n.items)));
                found.dedup_by_key(|n| n.first_item);
            }
            uncovered(gaps, found, next_gaps);
            std::mem::swap(gaps, next_gaps);
            picked.extend_from_slice(found);
            if visit.stopped.is_some() || gaps.is_empty() {
                break;
            }
            // the tail's nodes of this level where no stored node is ([series_tail](super::series_tail))
            found.clear();
            let tail_blocks = blocks.len();
            self.tail_blocks(track, l, gaps, blocks);
            for (block, b) in blocks.iter().enumerate().skip(tail_blocks) {
                let g = if l == level && group > 0 && inside(gaps, &b.span()) {
                    group
                } else {
                    0
                };
                pick_inside(b, block, g, (gaps, &range), found);
            }
            if !found.is_empty() {
                uncovered(gaps, found, next_gaps);
                std::mem::swap(gaps, next_gaps);
                picked.extend_from_slice(found);
                if gaps.is_empty() {
                    break;
                }
            }
        }
        if !picked.is_sorted_by_key(|p| p.first_item) {
            picked.sort_unstable_by_key(|p| p.first_item);
        }
        for p in picked.iter() {
            let b = blocks.get(p.block).expect("a pick names a block of the visit");
            let (stats, bits) = match p.group {
                0 => (&b.stats, &b.bits),
                g => {
                    let grouped = b.grouped(g);
                    (&grouped.stats, &grouped.bits)
                }
            };
            let ch = b.channels.max(1);
            let node = p.node * ch..(p.node + 1) * ch;
            f(&NodeView {
                level: b.level,
                first_item: p.first_item,
                items: p.items,
                scale: b.scale,
                channels: stats.get(node.clone()).unwrap_or_default(),
                bits: bits.get(node).unwrap_or_default(),
            });
        }
        blocks.clear();
        Ok(visit)
    }

    /// Summary block `r` of series track `track` at `level` (nodes of `2^shift` samples), decoded: the copy this
    /// reader keeps, or read, checked and kept; Err with where when the block is bad. Its verdict answers first, so a
    /// block any reader of the run root found bad is bad here too, and the kept copy is dropped.
    fn series_block(
        &self,
        (track, verdicts): (TrackId, &Arc<TrackVerdicts>),
        r: &ChunkRef,
        level: u8,
        shift: Option<u8>,
        prefetch: &Prefetch,
    ) -> Result<Result<Arc<SeriesBlock>, Damage>, StoreError> {
        let key = (r.piece, r.offset);
        let lock = || self.series_blocks.held("no panic holds the series blocks");
        let cell = verdicts.cell(r.first_item);
        if cell.get().is_bad() {
            lock().drop_block(key);
            return Ok(Err(self.block_damage(r)));
        }
        if let Some(b) = lock().take(key, level) {
            return Ok(Ok(b));
        }
        // the bytes prefetched first; a block they don't read is read again from its backing
        let read = match prefetch.bytes(r).map(|bytes| self.decode_series_bytes(r, bytes, level, shift)) {
            Some(Ok(b)) => Ok(b),
            _ => self.read_series_block(r, level, shift)?,
        };
        match &read {
            Ok(b) => {
                cell.advance(Verdict::Intact);
                lock().keep((track, key), b);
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
        self.series_blocks.held("no panic holds the series blocks").drop_block((r.piece, r.offset));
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
        Damage::new(at.source, r.offset, u64::from(r.len))
    }

    /// The bytes of the blocks of `refs` not kept yet nor found bad, read in runs of neighbours: one read for each
    /// run of blocks that lie end to end in a piece, up to [PREFETCH_BYTES_MAX] bytes, instead of one per block.
    fn prefetch_series_blocks(&self, refs: &Held<ChunkRef>, picked: &[usize]) -> Result<Prefetch, StoreError> {
        let mut runs: Vec<ChunkRef> = Vec::new();
        {
            let kept = self.series_blocks.held("no panic holds the series blocks");
            let refs = picked.iter().filter_map(|i| refs.get(*i));
            for r in refs.filter(|r| !kept.kept.contains_key(&(r.piece, r.offset))) {
                match runs.last_mut() {
                    Some(run)
                        if run.piece == r.piece
                            && run.offset + u64::from(run.len) == r.offset
                            && run.len as usize + r.len as usize <= PREFETCH_BYTES_MAX =>
                    {
                        run.len += r.len;
                    }
                    _ => runs.push(*r),
                }
            }
        }
        let _asked = self.ask_blocks(&runs);
        let mut out = Prefetch::default();
        for run in runs.into_iter().filter(|run| run.len > 0) {
            let mut buf = Vec::new();
            self.chunk_bytes(&run, &mut buf)?;
            out.runs.push((run.piece, run.offset, buf));
        }
        Ok(out)
    }

    /// Summary block `r` of a series at `level` read from its backing, checked and decoded; Err with where when it
    /// is bad.
    fn decode_series_block(&self, r: &ChunkRef, level: u8, shift: Option<u8>) -> Result<Result<Arc<SeriesBlock>, Damage>, StoreError> {
        let mut buf = Vec::new();
        self.chunk_bytes(r, &mut buf)?;
        Ok(self.decode_series_bytes(r, &buf, level, shift))
    }

    /// Summary block `r` of a series at `level` from its bytes `buf`, checked and decoded; Err with where when it is
    /// bad.
    fn decode_series_bytes(&self, r: &ChunkRef, buf: &[u8], level: u8, shift: Option<u8>) -> Result<Arc<SeriesBlock>, Damage> {
        crate::read_times::parse(self.marks(), || (self.decode_series_untimed(r, buf, level, shift), r.count))
    }

    /// [Self::decode_series_bytes] without counting its time.
    fn decode_series_untimed(&self, r: &ChunkRef, buf: &[u8], level: u8, shift: Option<u8>) -> Result<Arc<SeriesBlock>, Damage> {
        let bad = self.block_damage(r);
        let block = match self.block_of(r, buf) {
            ChunkBlock::Stop(d) => return Err(d),
            ChunkBlock::Read(block) if block.is_intact() => block,
            // a summary is only as good as all its bytes: a salvaged one is not used
            ChunkBlock::Read(_) | ChunkBlock::Skip => return Err(bad),
        };
        let Some(s) = Summary::of_block(&block) else { return Err(bad) };
        let head = s.head();
        if Some(head.node_shift) != shift || head.level != level {
            return Err(bad);
        }
        let nodes = s.node_count();
        let places: Option<Vec<(u64, u64)>> = (0..nodes as u64).map(|i| head.node_items(i)).collect();
        let Some(places) = places else { return Err(bad) };
        let (scale, element, channels) = match head.layout {
            Layout::Series { element, channels, scale, .. } => (scale, element, channels),
            Layout::Bits { channels } => {
                let ch = usize::from(channels);
                let mut bits = Vec::with_capacity(nodes * ch);
                for i in 0..nodes {
                    for c in 0..channels {
                        bits.push(s.bit_stats(c, i).ok_or(bad)?);
                    }
                }
                return Ok(Arc::new(SeriesBlock {
                    level,
                    shift: head.node_shift,
                    scale: Magnitude::ONE,
                    channels: ch,
                    places,
                    stats: Vec::new(),
                    bits,
                    groups: Default::default(),
                }));
            }
            Layout::Events(_) | Layout::Levels { .. } => return Err(bad),
        };
        // column by column: each statistic's column found once, its values read in a run
        let ch = usize::from(channels);
        let mut stats = vec![ChannelStats::empty(element); nodes * ch];
        for c in 0..channels {
            let at = |i: usize| i * ch + usize::from(c);
            for stat in Stat::ALL {
                for k in 0..stat.components(element) {
                    let Some(col) = s.series_column(stat, c, k) else { continue };
                    let k = usize::from(k);
                    for i in 0..nodes {
                        let (Some(v), Some(n)) = (col.get(i), stats.get_mut(at(i))) else {
                            return Err(bad);
                        };
                        put(n, stat, k, v);
                    }
                }
            }
        }
        Ok(Arc::new(SeriesBlock {
            level,
            shift: head.node_shift,
            scale,
            channels: ch,
            places,
            stats,
            bits: Vec::new(),
            groups: Default::default(),
        }))
    }

    /// The summary blocks of series track `track` at every level that reach into samples `range`, with their level.
    pub fn series_blocks_in(&self, track: TrackId, range: &Range<u64>) -> Result<Vec<(u8, ChunkRef)>, StoreError> {
        let (mut out, mut picked) = (Vec::new(), Vec::new());
        for l in 0..=LEVEL_MAX {
            let refs = self.summary_refs(track, l)?;
            picks(refs, std::slice::from_ref(range), &mut picked);
            out.extend(picked.iter().filter_map(|i| refs.get(*i)).map(|r| (l, *r)));
        }
        Ok(out)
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
        let asked = range.clone();
        // the parts of the range no node covers yet, ascending
        let (mut gaps, mut next_gaps) = (vec![range], Vec::new());
        let (mut buf, mut picked) = (Vec::new(), Vec::new());
        for l in (0..=level.min(LEVEL_MAX)).rev() {
            let ranged;
            let refs = match self.summary_refs_in(track, l, &asked)? {
                Some(r) => {
                    ranged = r;
                    &ranged
                }
                None => self.summary_refs(track, l)?,
            };
            let mut found = Vec::new();
            picks(refs, &gaps, &mut picked);
            let _asked = self.ask_blocks(picked.iter().filter_map(|i| refs.get(*i)));
            for r in picked.iter().filter_map(|i| refs.get(*i)) {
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
            uncovered(&gaps, &found, &mut next_gaps);
            std::mem::swap(&mut gaps, &mut next_gaps);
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
        let bad = Damage::new(at.source, r.offset, u64::from(r.len));
        let block = match self.read_block(r, buf)? {
            ChunkBlock::Stop(d) => return Ok(Err(d)),
            ChunkBlock::Read(block) if block.is_intact() => block,
            // a summary is only as good as all its bytes: a salvaged one is not used
            ChunkBlock::Read(_) | ChunkBlock::Skip => return Ok(Err(bad)),
        };
        let taken = crate::read_times::parse(self.marks(), || (take_block_nodes(&block, (level, shift), gaps, node, out), r.count));
        Ok(taken.ok_or(bad))
    }
}

/// Adds the nodes of summary `block` of `level` (nodes of `2^shift` items) that reach into `gaps` to `out`, all or
/// none; None when the block is no such summary.
fn take_block_nodes<N>(
    block: &Block<'_>,
    (level, shift): (u8, Option<u8>),
    gaps: &[Range<u64>],
    node: &impl Fn(&Summary<'_>, usize, u8, u64, u64) -> Option<N>,
    out: &mut Vec<N>,
) -> Option<()> {
    let s = Summary::of_block(block)?;
    let head = s.head();
    if Some(head.node_shift) != shift || head.level != level {
        return None;
    }
    let mut nodes = Vec::new();
    for i in 0..s.node_count() {
        let (first_item, items) = head.node_items(i as u64)?;
        if !reaches(gaps, first_item, items) {
            continue;
        }
        nodes.push(node(&s, i, level, first_item, items)?);
    }
    out.extend(nodes);
    Some(())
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

/// The indexes of the blocks of `refs` (ascending, not overlapping) reaching into `gaps` (ascending), each once, into
/// `picks`.
fn picks(refs: &Held<ChunkRef>, gaps: &[Range<u64>], picks: &mut Vec<usize>) {
    picks.clear();
    for gap in gaps {
        let from = refs.partition_point(|r| r.first_item.saturating_add(r.count) <= gap.start);
        let reaching = refs.iter_in(from..usize::MAX).take_while(|r| r.first_item < gap.end).count();
        let past = picks.last().map_or(0, |last| last + 1);
        picks.extend(from.max(past)..from + reaching);
    }
}

/// Pick the nodes of block `b`, the visit's `block`, that reach into `gaps`: merged in groups of `2^g` node numbers
/// when `g` is above 0.
fn pick_nodes(b: &SeriesBlock, block: usize, g: u8, gaps: &[Range<u64>], found: &mut Vec<Pick>) {
    let places = match g {
        0 => &b.places,
        g => &b.grouped(g).places,
    };
    for (node, &(first_item, items)) in places.iter().enumerate() {
        if reaches(gaps, first_item, items) {
            found.push(Pick { first_item, items, block, node, group: g });
        }
    }
}

/// Pick the nodes of block `b`, the visit's `block`, that lie inside one of `gaps`, or reach past it only where it
/// ends at an end of the range `asked`: merged in groups of `2^g` node numbers when `g` is above 0. A node across the
/// edge of a gap that a picked node left would count its samples twice.
fn pick_inside(b: &SeriesBlock, block: usize, g: u8, (gaps, asked): (&[Range<u64>], &Range<u64>), found: &mut Vec<Pick>) {
    let places = match g {
        0 => &b.places,
        g => &b.grouped(g).places,
    };
    for (node, &(first_item, items)) in places.iter().enumerate() {
        let end = first_item.saturating_add(items);
        let at = gaps.partition_point(|g| g.end <= first_item);
        let fits = gaps
            .get(at)
            .is_some_and(|g| g.start < end && (g.start <= first_item || g.start == asked.start) && (end <= g.end || g.end == asked.end));
        if fits {
            found.push(Pick { first_item, items, block, node, group: g });
        }
    }
}

/// Whether `span` lies inside one of `gaps` (ascending, disjoint).
fn inside(gaps: &[Range<u64>], span: &Range<u64>) -> bool {
    let g = gaps.partition_point(|g| g.end <= span.start);
    gaps.get(g).is_some_and(|g| g.start <= span.start && span.end <= g.end)
}

/// Whether the node of `items` items from `first_item` reaches into one of `gaps` (ascending, disjoint).
fn reaches(gaps: &[Range<u64>], first_item: u64, items: u64) -> bool {
    let end = first_item.saturating_add(items);
    let g = gaps.partition_point(|g| g.end <= first_item);
    gaps.get(g).is_some_and(|g| g.start < end)
}

/// Log2 of the items in a node of `level` of a tree whose level-0 nodes hold `2^base_shift`; None past the levels
/// a tree has.
/// Set statistic `stat`, component `k`, of `n` to `v`, as [Summary::channel_stats] reads it.
fn put(n: &mut ChannelStats, stat: Stat, k: usize, v: Value) {
    let f64_of = |v: Value| match v {
        Value::F64(x) => x,
        _ => 0.0,
    };
    let at = |a: &mut [f64; 2], x: f64| a.get_mut(k).map(|a| *a = x);
    let value_at = |a: &mut [Value; 2], x: Value| a.get_mut(k).map(|a| *a = x);
    match stat {
        Stat::Min => _ = value_at(&mut n.min, v),
        Stat::Max => _ = value_at(&mut n.max, v),
        Stat::Sum => _ = at(&mut n.sum, f64_of(v)),
        Stat::SumSq => _ = at(&mut n.sum_sq, f64_of(v)),
        Stat::Clipped => n.clipped = if let Value::U64(c) = v { c } else { 0 },
        Stat::Flags => n.flags = if let Value::U64(f) = v { f as u32 } else { 0 },
        Stat::PowerMean => n.power_mean = f64_of(v) as f32,
        Stat::PowerMax => n.power_max = f64_of(v) as f32,
    }
}

pub(super) fn node_shift(base_shift: u8, level: u8) -> Option<u8> {
    FANOUT_SHIFT
        .checked_mul(level)?
        .checked_add(base_shift)
        .filter(|s| *s <= ww_tape_summary::NODE_SHIFT_MAX)
}

/// Summary blocks the track's definition doesn't declare, or at a level it can't have.
fn undeclared() -> StoreError {
    StoreError::Codec(CodecError::SummaryBlock(SummaryError::Invalid(
        "summary blocks the track's definition doesn't declare",
    )))
}

/// The parts of `gaps` (ascending, disjoint) that no node of `nodes` (ascending) covers, into `out`.
fn uncovered<N: Placed>(gaps: &[Range<u64>], nodes: &[N], out: &mut Vec<Range<u64>>) {
    out.clear();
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use ww_tape::{Element, Magnitude};
    use ww_tape_summary::ChannelStats;

    fn node(first_item: u64, items: u64) -> SummaryNode {
        let node = SeriesNode {
            scale: Magnitude::ONE,
            channels: vec![ChannelStats::empty(ww_tape::ElementDesc::of(Element::I16))],
            bits: Vec::new(),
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
            range: None,
            relation_break: false,
            grid_start: false,
        }
    }

    /// The blocks kept stay within [SERIES_BLOCKS_KEPT] bytes, the oldest dropped first.
    #[test]
    fn kept_blocks_stay_within_their_bytes() {
        // a block counts its nodes twice, for the groups it may make: 2/5 of the bytes each
        let stats = SERIES_BLOCKS_KEPT / 5 / size_of::<ChannelStats>();
        let block = || {
            let stats = vec![ChannelStats::empty(ww_tape::ElementDesc::of(Element::I16)); stats];
            Arc::new(SeriesBlock {
                level: 0,
                shift: 6,
                scale: Magnitude::ONE,
                channels: 1,
                places: Vec::new(),
                stats,
                bits: Vec::new(),
                groups: Default::default(),
            })
        };
        let mut kept = SeriesBlocks::default();
        for offset in 0..3 {
            kept.keep((TrackId(offset + 1), (0, offset)), &block());
            assert!(kept.bytes <= SERIES_BLOCKS_KEPT, "{} bytes", kept.bytes);
        }
        assert!(!kept.kept.contains_key(&(0, 0)), "the oldest dropped");
        assert!(kept.kept.contains_key(&(0, 1)) && kept.kept.contains_key(&(0, 2)));
        let each = block().bytes() as u64;
        assert_eq!(
            [1, 2, 3].map(|t| kept.track_bytes(TrackId(t))),
            [0, each, each],
            "each track's blocks counted apart"
        );
        kept.drop_block((0, 1));
        kept.retain_pieces(|_| true);
        assert_eq!([2, 3].map(|t| kept.track_bytes(TrackId(t))), [0, each], "a block dropped leaves its track's count");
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
        let of = |gaps: &[Range<u64>], nodes: &[SummaryNode]| {
            let mut out = Vec::new();
            uncovered(gaps, nodes, &mut out);
            out
        };
        assert_eq!(of(all, &[]), all);
        assert_eq!(of(all, &[node(0, 16), node(32, 16)]), vec![16..32, 48..100]);
        // nodes reaching past a gap cover only the gap
        assert_eq!(of(&[10..20, 40..50], &[node(0, 16), node(48, 16)]), vec![16..20, 40..48]);
        assert_eq!(of(std::slice::from_ref(&(0..64)), &[node(0, 64)]), []);
    }
}
