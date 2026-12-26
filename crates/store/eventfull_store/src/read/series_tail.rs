//! A series track's newest samples summarised by its reader: the tail no stored summary block covers yet (TL-290).
//!
//! A run being written stores the summaries of a sample only once a summary block of level 0 fills: until then its
//! nodes wait in the writer's tree, and the open frames have none at all. A zoomed-out lane reads such samples raw
//! within its budget, from the oldest on, so its wave ends short of the newest sample. [ChainReader::fold_series_tail]
//! reads the samples past the stored level-0 blocks once, as many as a caller's budget allows, and folds them into
//! nodes as the writer would: level 0 by ww_tape_summary's [SeriesLeaves], each level above the merge, in sample order,
//! of the 16 aligned nodes below it. A node of a level above 0 is made once its group ends; until then the level below
//! answers for its samples. Nodes are cut where a stretch ends and where the samples read do not follow on.
//!
//! A summary read ([ChainReader::series_summaries], [ChainReader::series_columns]) takes the tail's nodes where no stored node covers the range, level by level
//! after the stored blocks, only a node that lies inside what is left uncovered, so no sample is counted twice when
//! stored blocks catch up. The tail holds the newest [TAIL_NODES_MAX] level-0 nodes' samples at most; what the stored
//! blocks cover is let go at the next fold. A tail's nodes carry the flags of their samples, as stored nodes do. A fold holds
//! the chain's tails while it reads, so a summary read of the same chain on another thread waits for it.

use std::any::Any;
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;
use ww_tape::samples::Scalar as SampleScalar;
use ww_tape::{Sample, SampleShape, SeriesStretch};
use ww_tape_summary::{BuildError, LEVEL_MAX, Scalar, SeriesLeaf, SeriesLeaves, SeriesNode, SeriesSummarySpec};

use super::series_summaries::{SeriesBlock, node_shift};
use super::{ChainReader, ChunkRef};
use crate::error::{CodecError, StoreError};
use crate::sources::PieceSources;
use crate::sync::Guarded;

/// Most level-0 nodes of samples a tail holds; the samples further back are left to the stored blocks.
///
/// A recorder's stored blocks trail its newest sample by its open chunk and a level-0 block of nodes: a few thousand.
pub const TAIL_NODES_MAX: u64 = 1 << 14;

/// Most nodes in one block of a tail's level.
const TAIL_BLOCK_NODES: usize = 1024;

/// Each series track's tail, by track.
#[derive(Default)]
pub(super) struct Tails(BTreeMap<TrackId, Tail>);

/// One track's tail: the pass over its samples and the nodes made so far.
#[derive(Default)]
struct Tail {
    /// The next sample to fold.
    next: u64,
    /// The first sample of the stretch [Self::pass] folds.
    stretch: u64,
    /// The level-0 pass of the stretch, a [Pass] of the track's scalar; None between stretches.
    pass: Option<Box<dyn Any + Send>>,
    /// The samples the track had when a fold last reached its end: a fold of no more does nothing.
    folded_to: u64,
    /// Each level's nodes, from level 0.
    levels: Vec<Level>,
}

/// The level-0 pass over samples of scalar `T` and the lists its reads decode into.
struct Pass<T: Scalar> {
    leaves: SeriesLeaves<T>,
    buf: Vec<T>,
    /// The flagged runs of the samples read
    runs: Vec<(Range<u64>, u32)>,
}

impl<T: Scalar> Pass<T> {
    fn new(leaves: SeriesLeaves<T>) -> Self {
        Self { leaves, buf: Vec::new(), runs: Vec::new() }
    }
}

/// Push `part`, whole samples of `lanes` values from sample `first` on, to `leaves`, each with its flags of `runs`, in
/// order and apart.
fn push_part<T: Scalar>(
    leaves: &mut SeriesLeaves<T>,
    (first, part): (u64, &[T]),
    lanes: usize,
    runs: &[(Range<u64>, u32)],
) -> Result<(), BuildError> {
    let end = first + (part.len() / lanes) as u64;
    let (mut at, mut rest) = (first, part);
    let from = runs.partition_point(|(run, _)| run.end <= first);
    for (run, flags) in runs.get(from..).unwrap_or_default().iter().take_while(|(run, _)| run.start < end) {
        // those before the run, then the run
        for (to, word) in [(run.start.max(at), 0), (run.end.min(end), *flags)] {
            let count = usize::try_from(to - at).expect("no more than the part holds");
            let (now, later) = rest.split_at(count * lanes);
            if !now.is_empty() {
                leaves.push(now, word)?;
            }
            (at, rest) = (to, later);
        }
    }
    if rest.is_empty() { Ok(()) } else { leaves.push(rest, 0) }
}

/// One level of a tail: its nodes in blocks, in sample order.
#[derive(Default)]
struct Level {
    blocks: Vec<Arc<SeriesBlock>>,
    /// The next node starts a block: after a cut.
    cut: bool,
    /// The node of this level being merged from the nodes of the level below: its first sample, its samples and the
    /// statistics so far.
    open: Option<(u64, u64, SeriesNode)>,
}

fn summary_err(e: BuildError) -> StoreError {
    StoreError::Codec(CodecError::Summary(e))
}

impl Level {
    /// Add node `node` of level `level` (nodes of `2^shift` samples) over samples `first..first + items`.
    fn push(&mut self, (level, shift): (u8, u8), (first, items): (u64, u64), node: &SeriesNode) {
        let channels = if node.bits.is_empty() {
            node.channels.len()
        } else {
            node.bits.len()
        };
        let fits = |b: &Arc<SeriesBlock>| b.nodes() < TAIL_BLOCK_NODES && b.takes(node.scale, channels);
        if self.cut || !self.blocks.last().is_some_and(fits) {
            self.blocks.push(Arc::new(SeriesBlock::empty((level, shift), node.scale, channels)));
            self.cut = false;
        }
        let last = self.blocks.last_mut().expect("a block was pushed");
        if Arc::get_mut(last).is_none() {
            // a visit holds the block: the tail goes on with a copy
            *last = Arc::new(last.copied());
        }
        Arc::get_mut(last).expect("a block of its own").push((first, items), node);
    }
}

impl Tail {
    /// Start again at sample `at`: no node, no pass.
    fn reset(&mut self, at: u64) {
        *self = Self { next: at, folded_to: self.folded_to, ..Self::default() };
    }

    /// Let go of the blocks whose nodes all end at or before sample `covered`.
    fn trim(&mut self, covered: u64) {
        for l in &mut self.levels {
            let done = l.blocks.iter().take_while(|b| b.end() <= covered).count();
            l.blocks.drain(..done);
        }
    }

    /// Add node `node` of level `l` over samples `first..first + items`, and merge it into the node of the level above.
    fn add(&mut self, base_shift: u8, l: u8, (first, items): (u64, u64), node: SeriesNode) -> Result<(), StoreError> {
        let Some(shift) = node_shift(base_shift, l) else { return Ok(()) };
        let at = usize::from(l);
        if self.levels.len() <= at + 1 {
            self.levels.resize_with(at + 2, Level::default);
        }
        self.levels.get_mut(at).expect("levels grown").push((l, shift), (first, items), &node);
        let up = l + 1;
        let Some(up_shift) = node_shift(base_shift, up).filter(|_| up <= LEVEL_MAX) else {
            return Ok(());
        };
        let above = &mut self.levels.get_mut(at + 1).expect("levels grown").open;
        let closed = match above {
            Some((f, n, merged)) if *f >> up_shift == first >> up_shift && *f + *n == first => {
                merged.merge(&node, *n, items).map_err(|e| summary_err(BuildError::Scale(e)))?;
                *n += items;
                None
            }
            open => open.replace((first, items, node)),
        };
        match closed {
            Some((f, n, merged)) => self.add(base_shift, up, (f, n), merged),
            None => Ok(()),
        }
    }

    /// End every level's node being merged: at a cut, the end of a stretch or samples that don't follow on.
    fn close(&mut self, base_shift: u8) -> Result<(), StoreError> {
        let mut l = 1;
        while let Some(level) = self.levels.get_mut(usize::from(l)) {
            if let Some((f, n, merged)) = level.open.take() {
                self.add(base_shift, l, (f, n), merged)?;
            }
            l += 1;
        }
        for level in &mut self.levels {
            level.cut = true;
        }
        Ok(())
    }

    /// End the pass of scalar `T`: its last part a node, every level's node being merged ended.
    fn end_pass<T: Scalar + 'static>(&mut self, base_shift: u8) -> Result<(), StoreError> {
        if let Some(mut pass) = self.pass.take() {
            let p = pass.downcast_mut::<Pass<T>>().expect("a tail's pass is of its track's scalar");
            p.leaves.complete().map_err(summary_err)?;
            let made = p.leaves.take_leaves();
            self.add_leaves(base_shift, made)?;
        }
        self.close(base_shift)
    }

    /// Add `leaves`, in sample order, as level-0 nodes.
    fn add_leaves(&mut self, base_shift: u8, leaves: Vec<SeriesLeaf>) -> Result<(), StoreError> {
        for leaf in leaves {
            self.add(base_shift, 0, (leaf.first_item.get(), leaf.samples), leaf.node)?;
        }
        Ok(())
    }
}

/// The stretch of `stretches` (in sample order) holding sample `i`.
fn stretch_of(stretches: &[SeriesStretch], i: u64) -> Option<&SeriesStretch> {
    let at = stretches.partition_point(|s| s.end_item.get() <= i);
    stretches.get(at).filter(|s| s.first_item.get() <= i)
}

impl<P: PieceSources> ChainReader<P> {
    /// Summarise the samples of series track `track` past its stored level-0 summary blocks, reading at most `most`
    /// of them: on from where the last fold stopped, or from the stored blocks' end when they caught up with it. A
    /// zoomed-out read then takes these nodes where no stored node covers its range ([Self::series_summaries],
    /// [Self::series_columns]), so it reaches the newest samples of a run being written without reading them all
    /// again. Returns the samples read. A track without summaries has nothing to fold.
    pub fn fold_series_tail(&self, track: TrackId, most: u64) -> Result<u64, StoreError> {
        let Some(spec) = self.summary_spec(track)? else { return Ok(0) };
        let read = self.series_read(track)?;
        let stretches = read.timeline.stretches();
        let total = stretches.last().map_or(0, |s| s.end_item.get());
        let mut tails = self.tails.held("no panic holds the series tails");
        let tail = tails.0.entry(track).or_default();
        if tail.folded_to == total {
            return Ok(0);
        }
        let node = 1u64 << spec.base_shift;
        let floor = total.saturating_sub(TAIL_NODES_MAX.saturating_mul(node)) / node * node;
        let stored = self.level0_end(track, floor..total)?;
        tail.trim(stored);
        let start = stored.max(floor);
        if tail.next < start || tail.next > total {
            tail.reset(start);
        }
        let (shape, lanes) = self.sample_shape(track)?;
        let fold = (track, (shape, lanes.max(1)), spec);
        let took = match shape.element.scalar() {
            SampleScalar::I8 => self.fold_as::<i8>(fold, tail, (stretches, most)),
            SampleScalar::I16 => self.fold_as::<i16>(fold, tail, (stretches, most)),
            SampleScalar::I32 => self.fold_as::<i32>(fold, tail, (stretches, most)),
            SampleScalar::I64 => self.fold_as::<i64>(fold, tail, (stretches, most)),
            SampleScalar::U8 => self.fold_as::<u8>(fold, tail, (stretches, most)),
            SampleScalar::U16 => self.fold_as::<u16>(fold, tail, (stretches, most)),
            SampleScalar::U32 => self.fold_as::<u32>(fold, tail, (stretches, most)),
            SampleScalar::U64 => self.fold_as::<u64>(fold, tail, (stretches, most)),
            SampleScalar::F32 => self.fold_as::<f32>(fold, tail, (stretches, most)),
            SampleScalar::F64 => self.fold_as::<f64>(fold, tail, (stretches, most)),
            SampleScalar::Bool => self.fold_as::<bool>(fold, tail, (stretches, most)),
        }?;
        if tail.next >= total {
            tail.folded_to = total;
        }
        Ok(took)
    }

    /// [Self::fold_series_tail] of samples of scalar `T` into `tail`, at most `most`, over `stretches`.
    fn fold_as<T: Scalar + Sample + Send + 'static>(
        &self,
        (track, (shape, lanes), spec): (TrackId, (SampleShape, usize), SeriesSummarySpec),
        tail: &mut Tail,
        (stretches, most): (&[SeriesStretch], u64),
    ) -> Result<u64, StoreError> {
        let total = stretches.last().map_or(0, |s| s.end_item.get());
        let mut took = 0;
        while took < most && tail.next < total {
            let Some(s) = stretch_of(stretches, tail.next) else { break };
            if tail.pass.is_none() || tail.stretch != s.first_item.get() {
                tail.end_pass::<T>(spec.base_shift)?;
                let leaves = SeriesLeaves::<T>::new(shape, s.grid.scale, ww_tape::ItemNum::new(tail.next), spec).map_err(summary_err)?;
                tail.pass = Some(Box::new(Pass::new(leaves)));
                tail.stretch = s.first_item.get();
            }
            let to = s.end_item.get().min(tail.next.saturating_add(most - took));
            let Pass { leaves, buf, runs } = tail
                .pass
                .as_mut()
                .and_then(|p| p.downcast_mut::<Pass<T>>())
                .expect("a tail's pass is of its track's scalar");
            runs.clear();
            match self.visit_flags(track, tail.next..to, &mut |run, flags| runs.push((run, flags))) {
                // the samples stop at the same chunk, or read without the flags it can't give
                Ok(()) | Err(StoreError::Damaged(_)) => {}
                Err(e) => return Err(e),
            }
            let (mut next, mut broke, mut failed) = (tail.next, None, None);
            self.visit_samples::<T>(track, Some(tail.next..to), buf, |first, part, _| {
                if broke.is_some() || failed.is_some() {
                    return;
                }
                if first != next {
                    broke = Some(first);
                    return;
                }
                match push_part(leaves, (first, part), lanes, runs) {
                    Ok(()) => next += (part.len() / lanes) as u64,
                    Err(e) => failed = Some(e),
                }
            })?;
            if let Some(e) = failed {
                return Err(summary_err(e));
            }
            let made = leaves.take_leaves();
            tail.add_leaves(spec.base_shift, made)?;
            took += next - tail.next;
            tail.next = next;
            match broke {
                // samples that don't follow on: what was read ends its nodes, the pass starts again where they are
                Some(at) => {
                    tail.end_pass::<T>(spec.base_shift)?;
                    tail.next = at;
                }
                // the read stopped short of `to`: a bad chunk, a prefix read's end
                None if next < to => break,
                None => {}
            }
        }
        Ok(took)
    }

    /// The end of the stored level-0 summary blocks of `track` that start before the end of samples `items`; 0 when
    /// none does.
    fn level0_end(&self, track: TrackId, items: Range<u64>) -> Result<u64, StoreError> {
        let ranged;
        let refs = match self.summary_refs_in(track, 0, &items)? {
            Some(r) => {
                ranged = r;
                &ranged
            }
            None => self.summary_refs(track, 0)?,
        };
        let before = refs.partition_point(|r| r.first_item < items.end);
        Ok(before.checked_sub(1).and_then(|i| refs.get(i)).map_or(0, ChunkRef::end_item))
    }

    /// The blocks of `track`'s tail at level `level` that reach into `gaps` (ascending, disjoint), pushed to `out`.
    pub(super) fn tail_blocks(&self, track: TrackId, level: u8, gaps: &[Range<u64>], out: &mut Vec<Arc<SeriesBlock>>) {
        let tails = self.tails.held("no panic holds the series tails");
        let Some(l) = tails.0.get(&track).and_then(|t| t.levels.get(usize::from(level))) else {
            return;
        };
        let reaching = |b: &&Arc<SeriesBlock>| {
            let span = b.span();
            let g = gaps.partition_point(|g| g.end <= span.start);
            gaps.get(g).is_some_and(|g| g.start < span.end)
        };
        out.extend(l.blocks.iter().filter(reaching).cloned());
    }

    /// The levels of `track`'s tail that hold a node, ascending.
    pub(super) fn tail_levels(&self, track: TrackId) -> Vec<u8> {
        let tails = self.tails.held("no panic holds the series tails");
        let Some(t) = tails.0.get(&track) else { return Vec::new() };
        (0..=LEVEL_MAX)
            .zip(&t.levels)
            .filter(|(_, l)| l.blocks.iter().any(|b| b.nodes() > 0))
            .map(|(l, _)| l)
            .collect()
    }
}
