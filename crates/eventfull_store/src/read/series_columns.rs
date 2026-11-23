//! A series read for drawing: a range of samples cut into the columns asked for, each column's statistics per channel
//! folded from the summary nodes of the level a column holds ([SeriesReads::columns]).
//!
//! The level is the highest whose nodes hold at most the samples of a column asked for, from the range's length and
//! the columns alone; no level that fine means the caller reads samples. The columns lie on a grid of that level:
//! each is a power-of-two count of its nodes wide ([SeriesColumns::width]), the largest not above the samples per
//! column asked, and column edges are multiples of the width counted from sample 0, wherever the range starts. So a
//! read gives between the columns asked and twice as many, for the caller to fold or draw as it likes, and the grids
//! nest: a column of a coarser grid is exactly the fold of the two finer columns under it, so zooming a step moves no
//! column edge. A column folds the nodes starting in it, whole, and says
//! which samples they hold ([SeriesColumns::spans]): every column is the exact fold of its own samples, and a pan
//! changes which columns come back, never a column's values. So the first and the last column may reach past the
//! range asked for: the caller clips them. A column holds 1 to 8 nodes. The reader keeps each decoded summary block's
//! nodes merged in aligned groups of 2, 4 and 8 node numbers, as a level of that fan-out would hold them
//! ([ChannelStats::merge]), and a column folds the group of its width where whole blocks lie in the range: about one
//! group a column, whatever the range's length, once the blocks are decoded (P2555#19nov-0757). A column's sums are
//! taken in stored units and scaled once per scale, so for integer samples a group and its nodes one by one sum to the
//! same bits; float sums may differ in the last bits. Its minimum, maximum, counts and flags are the same. Where a chunk was found bad or the read salvages, the
//! nodes come one by one, so a node lost is lost alone. The nodes and what they say come as [SeriesReads::summaries]
//! gives them, by the same verdicts; an overview reads no chunk.

use std::ops::Range;

use ww_tape::Magnitude;
use ww_tape_summary::{ChannelStats, Stat};

use super::explain::Answered;
use super::series_summaries::{GROUP_SHIFT_MAX, NodeView, SummaryRead};
use super::{Damage, SeriesReads};
use crate::error::StoreError;
use crate::sources::PieceSources;

/// The statistics of one channel over the nodes of one column, as drawn: values in the sample type's unit, as `f64`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ColumnStats {
    /// Samples of the nodes folded in; 0 for a column no node starts in.
    pub samples: u64,
    /// Smallest and largest value per component (I, Q; the second NaN for a real element); NaN when none is known.
    /// As the summary nodes hold them: NaN samples left out, infinities taken, so a column holding an infinity has it
    /// as its extreme.
    pub min: [f64; 2],
    pub max: [f64; 2],
    /// Sum of the values per component, and of their squares, in the unit and its square; the second 0 for a real
    /// element. Every sample is in the nodes' sums: an infinity makes them infinite, a NaN makes them NaN.
    pub sum: [f64; 2],
    pub sum_sq: [f64; 2],
    /// Samples at the clip limits, or NaN: for floats with no clip range declared, the infinities and NaN, so a
    /// column whose sums are not finite says how many samples made them so.
    pub clipped: u64,
    /// The OR of the nodes' flags.
    pub flags: u32,
    /// Sums in stored steps of the nodes folded since the scale last changed, and that scale's step in the unit: a
    /// column's sums are scaled once per scale, so nodes folded one by one or merged sum to the same.
    steps: [f64; 2],
    steps_sq: [f64; 2],
    step: f64,
}

impl ColumnStats {
    /// The statistics of no samples.
    pub const EMPTY: Self = Self {
        samples: 0,
        min: [f64::NAN; 2],
        max: [f64::NAN; 2],
        sum: [0.0; 2],
        sum_sq: [0.0; 2],
        clipped: 0,
        flags: 0,
        steps: [0.0; 2],
        steps_sq: [0.0; 2],
        step: 1.0,
    };

    /// Fold in the first `components` components of `s`, the statistics of `samples` samples worth `k` of the unit
    /// each stored step.
    #[inline]
    fn add(&mut self, s: &ChannelStats, components: usize, samples: u64, k: f64) {
        if k.to_bits() != self.step.to_bits() {
            self.finish();
            self.step = k;
        }
        self.samples += samples;
        let mine = self.min.iter_mut().zip(&mut self.max).zip(self.steps.iter_mut().zip(&mut self.steps_sq));
        let theirs = s.min.iter().zip(&s.max).zip(s.sum.iter().zip(&s.sum_sq));
        for (((min, max), (sum, sum_sq)), ((lo, hi), (add, add_sq))) in mine.zip(theirs).take(components) {
            *min = smaller(*min, lo.as_f64() * k);
            *max = larger(*max, hi.as_f64() * k);
            *sum += add;
            *sum_sq += add_sq;
        }
        self.clipped += s.clipped;
        self.flags |= s.flags;
    }

    /// Moves the sums in stored steps into [Self::sum] and [Self::sum_sq], in the unit.
    fn finish(&mut self) {
        let k = self.step;
        let mine = self.sum.iter_mut().zip(&mut self.sum_sq);
        for ((sum, sum_sq), (steps, steps_sq)) in mine.zip(self.steps.iter_mut().zip(&mut self.steps_sq)) {
            *sum += *steps * k;
            *sum_sq += *steps_sq * k * k;
            (*steps, *steps_sq) = (0.0, 0.0);
        }
    }
}

/// A range of samples cut into columns, see the module docs of `read/series_columns.rs`.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesColumns {
    /// The samples of the grid's columns returned, column `j` holding [Self::column_range]`(j)`: whole columns
    /// around the range asked for.
    pub range: Range<u64>,
    /// Samples a column of the grid holds: a power-of-two count of the level's nodes, so a power of two.
    pub width: u64,
    /// Columns returned: those of the grid the range asked for reaches into, up to about twice the columns asked.
    pub columns: usize,
    /// The samples of the nodes each column folds, from the first's first sample to the last's end; empty for a
    /// column no node starts in. They may reach past the column's grid edge, where a stretch's nodes start off the
    /// grid.
    pub spans: Vec<Range<u64>>,
    /// The level folded; None when even level 0's nodes hold more than a column, or the track keeps no summaries:
    /// then no column holds a node and the range is uncovered, for the caller to read samples.
    pub level: Option<u8>,
    /// Samples a node of the level holds; 0 with no level.
    pub node: u64,
    /// A column folds merged groups of `2^group` nodes where whole blocks lie in the range, else its nodes one by one.
    pub group: u8,
    /// Channels per column.
    pub channels: usize,
    /// Each column's statistics per channel, column after column: `columns × channels`, empty when no node was read.
    pub stats: Vec<ColumnStats>,
    /// Nodes folded: merged groups of `2^g` nodes count one each, so a column of whole blocks folds one.
    pub nodes: usize,
    /// The read's other findings, as [SummaryRead] gives them: no node covers these parts of the range.
    pub uncovered: Vec<Range<u64>>,
    pub blocks: usize,
    pub skipped: Vec<Damage>,
    pub stopped: Option<Damage>,
    pub unread: u32,
    /// The summaries read the columns are folded from, kept for a read into the same value again.
    summary: SummaryRead,
}

impl Default for SeriesColumns {
    fn default() -> Self {
        Self {
            range: 0..0,
            width: 0,
            columns: 0,
            spans: Vec::new(),
            level: None,
            node: 0,
            group: 0,
            channels: 0,
            stats: Vec::new(),
            nodes: 0,
            uncovered: Vec::new(),
            blocks: 0,
            skipped: Vec::new(),
            stopped: None,
            unread: 0,
            summary: SummaryRead::default(),
        }
    }
}

impl SeriesColumns {
    /// The samples of column `j` of the grid: the nodes starting in it are folded.
    pub fn column_range(&self, j: usize) -> Range<u64> {
        let at = self.range.start + j as u64 * self.width;
        at..at + self.width
    }

    /// Which store level answered the columns (`read/explain.rs`).
    pub fn answered(&self) -> Answered {
        match self.level {
            Some(level) => Answered::Nodes { level, group: self.group },
            None => Answered::Samples,
        }
    }

    /// The statistics of channel `c` in column `j`; None when no node was read.
    pub fn get(&self, j: usize, c: usize) -> Option<&ColumnStats> {
        self.stats.get(j.checked_mul(self.channels)?.checked_add(c)?)
    }
}

impl<P: PieceSources> SeriesReads<'_, P> {
    /// Samples `range` in about `columns` columns (at least 1) on the node grid of the highest summary level whose
    /// nodes hold at most `range`'s samples over `columns`, see the module docs of `read/series_columns.rs`.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the grid holds about the columns asked for.
    pub fn columns(&self, range: Range<u64>, columns: usize) -> Result<SeriesColumns, StoreError> {
        let mut out = SeriesColumns::default();
        self.columns_into(range, columns, &mut out)?;
        Ok(out)
    }

    /// [Self::columns] into `out`, which keeps its lists' room and its buffers: a read again of summary blocks the
    /// reader keeps allocates nothing.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the grid holds about the columns asked for.
    pub fn columns_into(&self, range: Range<u64>, columns: usize, out: &mut SeriesColumns) -> Result<(), StoreError> {
        out.range = range.clone();
        (out.width, out.columns, out.level, out.node, out.group, out.channels, out.nodes) = (0, 0, None, 0, 0, 0, 0);
        out.spans.clear();
        out.stats.clear();
        out.uncovered.clear();
        out.skipped.clear();
        (out.blocks, out.stopped, out.unread) = (0, None, 0);
        let per_column = (range.end.saturating_sub(range.start) / columns.max(1) as u64).max(1);
        let Some((level, node)) = self.chain().series_level_within(self.track(), per_column)? else {
            if !range.is_empty() {
                out.uncovered.push(range);
            }
            return Ok(());
        };
        if range.is_empty() {
            return Ok(());
        }
        // the largest power-of-two count of nodes not above a column asked: grids of powers of two nest
        let width = node << (per_column / node).ilog2();
        let grid = range.start / width * width..range.end.div_ceil(width).saturating_mul(width);
        let count = usize::try_from((grid.end - grid.start) / width).expect("about the columns asked for");
        (out.level, out.width, out.columns, out.range) = (Some(level), width, count, grid.clone());
        out.spans.resize(count, grid.start..grid.start);
        let components = usize::from(Stat::Min.components(self.chain().series_def(self.track())?.1.element)).min(2);
        // a stored step in the unit, for the scale of the nodes before: blocks keep a scale, often the track's
        let mut scaled: Option<(Magnitude, f64)> = None;
        // a column folds `2^group` nodes or more: merged groups of them, kept with their blocks, fold to the same
        let group = (width / node).ilog2().min(u32::from(GROUP_SHIFT_MAX)) as u8;
        (out.node, out.group) = (node, group);
        let SeriesColumns { spans, stats, summary, channels, nodes, .. } = out;
        self.visit_grouped(level, grid.clone(), group, summary, |n: &NodeView<'_>| {
            // a node starting before the grid belongs to a column not returned
            let Some(j) = n.first_item.checked_sub(grid.start).map(|o| (o / width) as usize) else {
                return;
            };
            *nodes += 1;
            if stats.is_empty() {
                *channels = n.channels.len();
                stats.resize(count * *channels, ColumnStats::EMPTY);
            }
            let k = match scaled {
                Some((m, k)) if m == n.scale => k,
                _ => scaled.insert((n.scale, n.scale.to_f64())).1,
            };
            for (s, c) in stats.iter_mut().skip(j * *channels).zip(n.channels) {
                s.add(c, components, n.items, k);
            }
            if let Some(span) = spans.get_mut(j) {
                let end = n.first_item.saturating_add(n.items);
                *span = if span.is_empty() { n.first_item..end } else { span.start..end };
            }
        })?;
        out.stats.iter_mut().for_each(ColumnStats::finish);
        out.uncovered.extend_from_slice(&out.summary.uncovered);
        out.skipped.extend_from_slice(&out.summary.skipped);
        (out.blocks, out.stopped, out.unread) = (out.summary.blocks, out.summary.stopped, out.summary.unread);
        Ok(())
    }
}

/// The smaller of two values, NaN left out.
#[inline]
fn smaller(a: f64, b: f64) -> f64 {
    if a.is_nan() || b < a { b } else { a }
}

/// The larger of two values, NaN left out.
#[inline]
fn larger(a: f64, b: f64) -> f64 {
    if a.is_nan() || b > a { b } else { a }
}
