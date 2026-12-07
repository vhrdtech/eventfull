//! Reads of one series track by its chunks' verdicts: samples, summary nodes and checks answer from what reads found
//! of each chunk's bytes, as event reads do ([verdicts](crate::verdicts)).
//!
//! Samples are read chunk by chunk through the one check ([read_checked](super::check::read_checked)); a chunk whose
//! verdict answers damage gives it without a read. Summary nodes come from the summary blocks, which the writer made
//! from the samples as they were written: a node over a chunk found bad would say what the bytes no longer hold. A
//! query judges only the chunks of its range, at every level, as a read of its samples would: the damage it gives is
//! theirs, as reads found it; an overview reads no chunk. A node over a chunk found bad (its bytes, its head, or a
//! refusal by the series timeline, recorded when a timeline is built) is left out wherever that chunk lies, its
//! part of the range uncovered for the caller to read. Chunks of the range under its nodes that no read checked yet
//! are counted ([SummaryRead::unread]): [ChunkChecks::Overview] takes them so, unread; [ChunkChecks::Strict] checks
//! them first. [SeriesReads::verify] reads a range of chunks again now.

use std::ops::Range;
use std::sync::Arc;

use eventfull_core::TrackId;
use ww_tape::Sample;
use ww_tape_summary::LEVEL_MAX;

use super::explain::{self, BlockFacts, ChunksExplain, Columns, EXPLAIN_COLUMNS_MAX, Holding, LevelBlocks, Rung};
use super::held::Held;
use super::paged_dir::{PagedDir, PagedView, TrackPages};
use super::residency::{ResidencyRead, ResidencyVersion, column, column_all, column_spans};
use super::series_summaries::{KeptBlock, NodeView, SummaryRead};
use super::{ChainReader, ChunkChecks, ChunkRef, Damage, ReadMode, SamplesRead, Verified};
use crate::error::StoreError;
use crate::sources::PieceSources;
use crate::sync::Guarded;
use crate::verdicts::{Answer, Verdict};

/// Reads of series track `track` of a chain, see the module docs of `read/series_reads.rs`.
pub struct SeriesReads<'a, P: PieceSources> {
    chain: &'a ChainReader<P>,
    track: TrackId,
    dir: Arc<PagedDir>,
    /// What opens the directory's groups
    pages: TrackPages<'a, P>,
    /// The track's summary blocks by level, from 0 to [LEVEL_MAX]
    summaries: [&'a Held<ChunkRef>; LEVELS],
    salvage: bool,
    checks: ChunkChecks,
}

/// Summary levels a series track may have.
const LEVELS: usize = LEVEL_MAX as usize + 1;

/// The summary blocks of track `track` in `chain`, by level.
fn summaries_of<P: PieceSources>(chain: &ChainReader<P>, track: TrackId) -> Result<[&Held<ChunkRef>; LEVELS], StoreError> {
    static NONE: Held<ChunkRef> = Held::new();
    let mut out = [&NONE; LEVELS];
    for (l, slot) in (0..=LEVEL_MAX).zip(&mut out) {
        *slot = chain.summary_refs(track, l)?;
    }
    Ok(out)
}

impl<'a, P: PieceSources> SeriesReads<'a, P> {
    pub(super) fn new(chain: &'a ChainReader<P>, track: TrackId) -> Result<Self, StoreError> {
        Ok(SeriesReads {
            chain,
            track,
            dir: chain.paged_dir(track)?,
            pages: TrackPages { chain, track },
            summaries: summaries_of(chain, track)?,
            salvage: chain.mode == ReadMode::Salvage,
            checks: ChunkChecks::default(),
        })
    }

    /// The track's directory with the reader that opens it.
    fn view(&self) -> PagedView<'_> {
        PagedView { dir: &self.dir, open: &self.pages }
    }

    /// The first chunk of `chunks` whose verdict answers damage to a read of these reads' mode.
    fn first_damage(&self, chunks: Range<usize>) -> Result<Option<usize>, StoreError> {
        let salvage = self.salvage;
        let skip = |c: &crate::verdicts::CellCounts, _: usize| c.pruned == 0 && if salvage { c.damaged == 0 } else { c.bad == 0 };
        self.view().find(chunks, skip, |v| v.answer(salvage) == Answer::Damage)
    }

    /// The chain read.
    pub(super) fn chain(&self) -> &'a ChainReader<P> {
        self.chain
    }

    /// The track read.
    pub(super) fn track(&self) -> TrackId {
        self.track
    }

    /// These reads checking the chunks under a summary as `checks` says.
    #[must_use]
    pub fn with_checks(mut self, checks: ChunkChecks) -> Self {
        self.checks = checks;
        self
    }

    /// Samples whose indexes are in `range` (all of them for None), see [ChainReader::samples].
    pub fn samples<T: Sample>(&self, range: Option<Range<u64>>) -> Result<SamplesRead<T>, StoreError> {
        self.chain.samples(self.track, range)
    }

    /// The summary nodes at `level` that cover samples `range`, see [ChainReader::series_summaries], by the
    /// verdicts of the chunks under them; only the chunks of the range are judged, at every level, as a read of its
    /// samples judges them, and reads no chunk in [ChunkChecks::Overview]: summary blocks and verdicts only. A
    /// [ReadMode::Prefix] read stops at the first chunk of the range whose verdict answers damage: the nodes before it, and its
    /// damage as [SummaryRead::stopped]. A [ReadMode::Salvage] read gives the damage of the range's chunks it can't
    /// salvage in [SummaryRead::skipped] and goes on. A node over a chunk found bad, salvaged ones too (a refusal by
    /// the series timeline and a bad head are found bad), says what the bytes no longer hold, wherever the chunk lies, even past the range at its edge: it is left out
    /// and its part of the range is in [SummaryRead::uncovered], for the caller to read the samples there. Nodes and
    /// uncovered parts tile the range, up to a stop. Chunks of the range under the nodes no read checked yet are
    /// counted in [SummaryRead::unread], or checked first in [ChunkChecks::Strict].
    pub fn summaries(&self, level: u8, range: Range<u64>) -> Result<SummaryRead, StoreError> {
        let mut nodes = Vec::new();
        let mut read = self.visit(level, range, |n| nodes.push(n.to_node()))?;
        read.nodes = nodes;
        Ok(read)
    }

    /// [Self::summaries] with each node handed to `f` in sample order, borrowed from the summary block the reader
    /// keeps, instead of collected: the read's [SummaryRead::nodes] stay empty, all else is the same.
    pub fn visit(&self, level: u8, range: Range<u64>, f: impl FnMut(&NodeView<'_>)) -> Result<SummaryRead, StoreError> {
        let mut read = SummaryRead::default();
        self.visit_grouped(level, range, 0, &mut read, f)?;
        Ok(read)
    }

    /// [Self::visit] into `read`, which keeps its lists' room and its buffers: a read again of blocks the reader keeps
    /// allocates nothing.
    pub fn visit_into(&self, level: u8, range: Range<u64>, read: &mut SummaryRead, f: impl FnMut(&NodeView<'_>)) -> Result<(), StoreError> {
        self.visit_grouped(level, range, 0, read, f)
    }

    /// [Self::visit] with the nodes of `level` merged in groups of `2^group` node numbers where whole blocks of them
    /// lie in the range, as the nodes of a level of that fan-out would be; one by one where a chunk was found bad or the
    /// read salvages, so a node lost is lost alone. A group past [GROUP_SHIFT_MAX](crate::GROUP_SHIFT_MAX) is that one.
    ///
    /// # Panics
    ///
    /// Never: the chunks it names are its own directory's.
    pub fn visit_grouped(
        &self,
        level: u8,
        range: Range<u64>,
        group: u8,
        read: &mut SummaryRead,
        mut f: impl FnMut(&NodeView<'_>),
    ) -> Result<(), StoreError> {
        let SummaryRead { nodes, uncovered, blocks, skipped, stopped, unread, scratch } = read;
        nodes.clear();
        uncovered.clear();
        skipped.clear();
        let chunks = self.chunks_in(&range)?;
        if self.checks == ChunkChecks::Strict {
            // a chunk's grid is judged against the chunks before it, from their entries and the heads they don't
            // tell, none of their bodies; the check then holds each chunk's head to the grid the timeline took
            self.chain.series_read_to(self.track, range.end)?;
            self.check_unverified(chunks.clone())?;
        }
        let view = self.view();
        // a pruned track's nodes are all there is of its samples: they hold, their chunks are gone, not bad
        let pruned = self.chain.is_pruned();
        let mut end = range.end;
        let mut damage_stop = None;
        if !self.salvage
            && !pruned
            && let Some(ci) = self.first_damage(chunks.clone())?
            && let Some(e) = view.try_entry(ci)?
        {
            end = e.first_item.max(range.start);
            damage_stop = Some(e.damage());
        }
        let any_bad = self.dir.any_bad();
        // a node holds when every chunk under it is: none found bad, and a salvaging read, which finds
        // chunks by their blocks, found the chunks of all its samples
        let holds = |span: &Range<u64>| -> Result<bool, StoreError> {
            if !any_bad && !self.salvage {
                return Ok(true);
            }
            let under = self.chunks_in(span)?;
            let good = !any_bad || view.try_first_bad(under.clone())?.is_none();
            Ok(good && (!self.salvage || self.held(under, span)?))
        };
        // the parts of the range lost are gathered in `uncovered`, joined at the end
        let lost = uncovered;
        // the parts of the range under the nodes given, joined as they come in sample order, and their unread chunks
        let mut under = Unread::default();
        // the first failure to open a group of the directory, given after the visit
        let mut failed = None;
        let group = if any_bad || self.salvage { 0 } else { group };
        let visit = self.chain.visit_series_nodes(self.track, (level, range.clone(), group), (scratch, skipped), |n| {
            let span = n.first_item..n.first_item.saturating_add(n.items);
            let part = span.start.max(range.start)..span.end.min(end);
            if part.is_empty() || failed.is_some() {
                return;
            }
            match holds(&span).and_then(|h| h.then(|| under.add(self, part.clone())).transpose()) {
                Ok(Some(())) => f(n),
                Ok(None) => lost.push(part),
                Err(e) => failed = Some(e),
            }
        })?;
        if let Some(e) = failed {
            return Err(e);
        }
        cut(scratch.uncovered(), end..u64::MAX, lost);
        join(lost);
        if self.salvage {
            let mut at = chunks.start;
            while let Some(ci) = self.first_damage(at..chunks.end)? {
                skipped.extend(view.try_entry(ci)?.map(|e| e.damage()));
                at = ci + 1;
            }
        }
        *blocks = visit.blocks;
        *stopped = visit.stopped.or(damage_stop);
        *unread = under.done(self)?;
        Ok(())
    }

    /// Check now the blocks of the chunks holding samples `range`, as [EventReads::verify](super::EventReads::verify)
    /// does: each chunk whose verdict doesn't answer damage already is read again from its backing, an intact one
    /// too, and what was found recorded for every reader of the track's verdicts. The series timeline judges a chunk by
    /// the chunks before it, so verify first builds it up to the range's end, from the index entries and the heads they
    /// don't tell, never a body, once per reader ([ChainReader::series_timeline] gives the cost); a refusal, or a head
    /// that says another grid than the one the timeline took, is recorded as the chunk failing. A chunk of the range
    /// that this timeline fails counts as checked: its verdict did not answer damage when the verify began.
    ///
    /// # Panics
    ///
    /// Never: the chunks it names are its own directory's.
    pub fn verify(&self, range: Range<u64>) -> Result<Verified, StoreError> {
        let view = self.view();
        let chunks = self.chunks_in(&range)?;
        let unanswered = chunks
            .clone()
            .map(|ci| Ok(view.answer(ci, self.salvage)? == Answer::Read))
            .collect::<Result<Vec<bool>, StoreError>>()?;
        // the timeline first: the check holds each chunk's head to the grid it took
        self.chain.series_read_to(self.track, range.end)?;
        let mut checked = 0;
        for (ci, unanswered) in chunks.clone().zip(unanswered) {
            if !unanswered {
                continue;
            }
            // a chunk the timeline failed just now was read by the one check: nothing is left to read of it
            if view.answer(ci, self.salvage)? == Answer::Read {
                self.check_only(ci)?;
            }
            checked += 1;
        }
        // a pruned chunk is not damage: its payload is gone on purpose, its summaries hold
        let mut damaged: Vec<Damage> = Vec::new();
        let salvage = self.salvage;
        let skip = |c: &crate::verdicts::CellCounts, _: usize| if salvage { c.damaged == 0 } else { c.bad == 0 };
        let mut at = chunks.start;
        while let Some(ci) = view.find(at..chunks.end, skip, |v| v.answer(salvage) == Answer::Damage && v != Verdict::Pruned)? {
            damaged.extend(view.try_entry(ci)?.map(|e| e.damage()));
            at = ci + 1;
        }
        // the summary blocks over the range are data too: read again and checked now, what was found shared
        for (level, r) in self.chain.series_blocks_in(self.track, &range)? {
            damaged.extend(self.chain.check_series_block(self.track, &r, level)?);
        }
        Ok(Verified { checked, damaged })
    }

    /// What [Self::residency] depends on: the track's verdicts alone; the series chunks a reader keeps parsed are not
    /// counted as held.
    pub fn residency_version(&self) -> ResidencyVersion {
        ResidencyVersion { verdicts: self.dir.verdicts().changes(), held: 0 }
    }

    /// Where the samples `range` are, in `columns` columns of equal samples (`read/residency.rs`): a chunk
    /// counts in the columns its samples reach. The series chunks a reader keeps parsed are not counted as held: on
    /// disk checked, unread or damaged, all in RAM when the pieces are in memory. Reads no chunk: O(log chunks) a column,
    /// the cells' counts of whole groups of the directory, its groups at the columns' ends opened.
    pub fn residency(&self, range: Range<u64>, columns: usize) -> ResidencyRead {
        let version = self.residency_version();
        let all = self.chain.sources.in_memory();
        let view = self.view();
        let span = i128::from(range.start)..i128::from(range.end);
        let columns = column_spans(span, columns)
            .map(|s| {
                let at = |x: i128| u64::try_from(x.max(0)).unwrap_or(u64::MAX);
                // a group of the directory that doesn't open counts as holding nothing
                let chunks = self.chunks_in(&(at(s.start)..at(s.end))).unwrap_or(0..0);
                if all {
                    column_all(&view, chunks)
                } else {
                    column(&view, chunks, std::iter::empty())
                }
            })
            .collect();
        ResidencyRead { columns, version }
    }

    /// The chunks holding samples `range`, what is wrong with them and the summary blocks over them, at the
    /// resolution of `columns` columns of equal samples, each block with what this chain's reader keeps of it decoded
    /// and its read stamp (`read/explain.rs`): reads nothing, from the directory, the verdicts, the chain's
    /// block lists and the blocks kept; stamps no block. A chunk or block is in the column its first sample is in,
    /// one starting before the range in the first.
    ///
    /// # Panics
    ///
    /// When a panic poisoned the chain's lock on the series blocks.
    pub fn explain(&self, range: Range<u64>, columns: usize) -> ChunksExplain {
        let n = columns.clamp(1, EXPLAIN_COLUMNS_MAX);
        let view = self.view();
        // a group of the directory that doesn't open counts as holding nothing
        let chunks = self.chunks_in(&range).unwrap_or(0..0);
        let span = i128::from(range.start)..i128::from(range.end);
        let starts: Vec<u64> = column_spans(span, n).map(|s| u64::try_from(s.start.max(0)).unwrap_or(u64::MAX)).collect();
        let starting = |s: u64| {
            let i = view.ending_after(s).unwrap_or(chunks.end);
            (i + usize::from(view.try_entry(i).ok().flatten().is_some_and(|e| e.first_item < s))).clamp(chunks.start, chunks.end)
        };
        let mut cols = Columns { chunks: vec![chunks.start], ordinals: vec![range.start] };
        for s in starts.iter().skip(1) {
            cols.chunks.push(starting(*s));
            cols.ordinals.push(*s);
        }
        cols.chunks.push(chunks.end);
        cols.ordinals.push(range.end);
        let none = |_: Range<usize>| Vec::new();
        let no_sums = |_: Range<usize>| Vec::new();
        let codec = |_: usize| None;
        let holding = Holding {
            all: self.chain.sources.in_memory(),
            held: &none,
            codec: &codec,
            sums: &no_sums,
        };
        let mut out = explain::chunks(&view, &cols, &holding);
        // what the reader keeps, copied out under its lock: one look per block kept
        let kept: Vec<KeptBlock> = self.chain.series_blocks.held("no panic holds the series blocks").each().collect();
        out.span = (i128::from(range.start), i128::from(range.end));
        for (l, refs) in (0..=LEVEL_MAX).zip(&self.summaries) {
            out.levels.extend(series_level(refs, l, &cols, &range, kept.iter().filter(|k| k.level == l)));
        }
        explain::count_memory(&mut out);
        // the blocks of this track kept, any range: each found among its level's blocks
        out.track_held_bytes = kept
            .iter()
            .filter(|k| {
                let Some(refs) = self.summaries.get(usize::from(k.level)) else {
                    return false;
                };
                refs.get(refs.partition_point(|r| r.first_item < k.first))
                    .is_some_and(|r| (r.piece, r.offset) == k.key)
            })
            .map(|k| k.bytes)
            .sum();
        out
    }

    /// The last read stamp this chain's reader gave a summary block: a block of an explain whose
    /// [BlockFacts::stamp] is above the stamp taken before a frame was taken by a read of that frame.
    ///
    /// # Panics
    ///
    /// When a panic poisoned the chain's lock on the series blocks.
    pub fn stamp(&self) -> u64 {
        self.chain.series_blocks.held("no panic holds the series blocks").stamp()
    }

    /// Whether chunks `under` of the directory hold every sample of `span`, end to end.
    fn held(&self, under: Range<usize>, span: &Range<u64>) -> Result<bool, StoreError> {
        let mut next = span.start;
        for e in self.view().entries(under)? {
            if e.first_item > next {
                return Ok(false);
            }
            next = next.max(e.end_item());
        }
        Ok(next >= span.end)
    }

    /// Check each chunk of `chunks` no read checked whole yet, and in a salvaging read each one failed that no salvage
    /// tried.
    fn check_unverified(&self, chunks: Range<usize>) -> Result<(), StoreError> {
        let view = self.view();
        let mut at = chunks.start;
        while let Some(ci) = view.first_unchecked_whole(at..chunks.end)? {
            self.check_only(ci)?;
            at = ci + 1;
        }
        if self.salvage && self.dir.any_bad() {
            let mut at = chunks.start;
            while let Some(ci) = view.find(at..chunks.end, |c, _| c.bad == 0, |v| v == Verdict::Failed)? {
                self.check_only(ci)?;
                at = ci + 1;
            }
        }
        Ok(())
    }

    /// Check chunk `ci` of the directory from its backing, keeping nothing: what was found moves its verdict.
    fn check_only(&self, ci: usize) -> Result<(), StoreError> {
        match self.view().chunk(ci)? {
            Some(c) => self.chain.check_chunk(self.track, &c),
            None => Ok(()),
        }
    }

    /// The chunks holding samples `range`.
    fn chunks_in(&self, range: &Range<u64>) -> Result<Range<usize>, StoreError> {
        self.view().chunks_holding(range)
    }
}

/// The chunks under the parts of a range a read's nodes cover, given in order, whose verdict is still unverified,
/// each counted once.
#[derive(Default)]
struct Unread {
    /// The parts given so far that touch, joined, not yet counted
    run: Option<Range<u64>>,
    /// Past the last chunk counted
    past: usize,
    unread: usize,
}

impl Unread {
    /// Add `part`, which starts at or after the parts added before.
    fn add<P: PieceSources>(&mut self, reads: &SeriesReads<'_, P>, part: Range<u64>) -> Result<(), StoreError> {
        match &mut self.run {
            Some(run) if part.start <= run.end => run.end = run.end.max(part.end),
            _ => {
                self.count(reads)?;
                self.run = Some(part);
            }
        }
        Ok(())
    }

    /// Count the chunks of the run held.
    fn count<P: PieceSources>(&mut self, reads: &SeriesReads<'_, P>) -> Result<(), StoreError> {
        if let Some(run) = self.run.take() {
            let chunks = reads.chunks_in(&run)?;
            let from = chunks.start.max(self.past);
            if from < chunks.end {
                self.unread += reads.view().try_tally(from..chunks.end)?.unverified;
            }
            self.past = self.past.max(chunks.end);
        }
        Ok(())
    }

    /// The chunks counted, all parts added.
    fn done<P: PieceSources>(mut self, reads: &SeriesReads<'_, P>) -> Result<u32, StoreError> {
        self.count(reads)?;
        Ok(u32::try_from(self.unread).unwrap_or(u32::MAX))
    }
}

/// `ranges`, ascending, with `cut` taken out, added to `out`.
fn cut(ranges: &[Range<u64>], cut: Range<u64>, out: &mut Vec<Range<u64>>) {
    for r in ranges {
        if r.start < cut.start {
            out.push(r.start..r.end.min(cut.start));
        }
        if r.end > cut.end {
            out.push(r.start.max(cut.end)..r.end);
        }
    }
}

/// `ranges` sorted, those that touch or overlap joined, empty ones left out, in place.
fn join(ranges: &mut Vec<Range<u64>>) {
    ranges.retain(|r| !r.is_empty());
    ranges.sort_unstable_by_key(|r| r.start);
    let mut kept: usize = 0;
    for i in 0..ranges.len() {
        let r = ranges.get(i).cloned().expect("i is below the length");
        match kept.checked_sub(1).and_then(|k| ranges.get_mut(k)) {
            Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
            _ => {
                *ranges.get_mut(kept).expect("kept is at most i") = r;
                kept += 1;
            }
        }
    }
    ranges.truncate(kept);
}

/// The blocks `refs` of series level `l` (by first sample, not overlapping) reaching into `range` as columns `cols`
/// see them, `kept` the blocks of the level the reader keeps (of any track): listed one by one while they are no
/// more than the columns, else joined per column. Binary searches per column and per block kept.
fn series_level<'k>(
    refs: &Held<ChunkRef>,
    l: u8,
    cols: &Columns,
    range: &Range<u64>,
    kept: impl Iterator<Item = &'k KeptBlock>,
) -> Option<LevelBlocks> {
    let lo = refs.partition_point(|r| r.first_item.saturating_add(r.count) <= range.start);
    let hi = refs.partition_point(|r| r.first_item < range.end).max(lo);
    if hi == lo {
        return None;
    }
    let column_of = |i: usize| refs.get(i).map_or(0, |r| cols.of(r.first_item));
    let listed = hi - lo <= cols.len();
    let mut blocks: Vec<BlockFacts> = if listed {
        (lo..hi)
            .filter_map(|i| refs.get(i).map(|r| block(column_of(i), r, 1, Some(u64::from(r.len)))))
            .collect()
    } else {
        (0..cols.len())
            .filter_map(|c| {
                let from = if c == 0 {
                    lo
                } else {
                    refs.partition_point(|r| r.first_item < cols.ordinals(c).start).max(lo)
                };
                let to = refs.partition_point(|r| r.first_item < cols.ordinals(c).end).clamp(from, hi);
                let (a, b) = (refs.get(from)?, refs.get(to.checked_sub(1)?)?);
                let mut f = block(c, a, to - from, None);
                f.ordinals.1 = b.first_item.saturating_add(b.count);
                Some(f)
            })
            .collect()
    };
    for k in kept {
        // a kept block of this track's level: its first sample finds it among `refs`
        let i = refs.partition_point(|r| r.first_item < k.first);
        if !(lo..hi).contains(&i) || refs.get(i).is_none_or(|r| (r.piece, r.offset) != k.key) {
            continue;
        }
        let at = if listed {
            i - lo
        } else {
            blocks.partition_point(|b| b.column < column_of(i))
        };
        if let Some(b) = blocks.get_mut(at) {
            b.held += 1;
            b.held_bytes += k.bytes;
            b.stamp = b.stamp.max(k.stamp);
        }
    }
    LevelBlocks::of(Rung::Series(l), blocks)
}

/// `count` blocks from `r` starting in column `column`, none held yet.
fn block(column: usize, r: &ChunkRef, count: usize, stored: Option<u64>) -> BlockFacts {
    BlockFacts {
        column,
        ordinals: (r.first_item, r.first_item.saturating_add(r.count)),
        ticks: None,
        joined: count,
        held: 0,
        held_bytes: 0,
        stored,
        stamp: 0,
    }
}
