//! A series lane's reads: the window as sample ranges per stretch, summary nodes and raw samples folded into
//! columns a point wide, raw samples as points.

use std::num::NonZeroU64;
use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_store::SummaryNode;
use eventfull_store::{Answered, ChainReader, ColumnStats, PieceSources, StoreError};
use exact_units::Ratio64;
use ww_tape::{Element, Sample, SeriesStretch};

use super::{Column, Off, TracePoint};

/// A stretch's samples inside the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Visible {
    /// The stretch's index in the timeline.
    pub stretch: usize,
    /// Its samples from the last at or before the window's start to the first after its end.
    pub range: Range<u64>,
}

/// Steps of `period` from `t0` to `t`, rounded down; None past i64.
fn steps_floor(period: Ratio64, t0: i64, t: i64) -> Option<i64> {
    let (n, d) = period.parts();
    let x = (i128::from(t) - i128::from(t0)).checked_mul(i128::from(d))?;
    i64::try_from(x.div_euclid(i128::from(n))).ok()
}

/// The index of the sample of `s` at or before tick `t`, held to the stretch.
pub(super) fn index_at(s: &SeriesStretch, period: Ratio64, t: i64) -> u64 {
    let Some(k) = steps_floor(period, s.grid.grid_tick, t) else {
        return if t < s.grid.grid_tick { s.first_item } else { last(s) };
    };
    let i = i128::from(s.grid.grid_index) + i128::from(k);
    u64::try_from(i.clamp(i128::from(s.first_item), i128::from(last(s)))).expect("held to the stretch's indices")
}

/// Tick of sample `i` of stretch `s`; None past i64.
pub(super) fn tick(s: &SeriesStretch, period: Ratio64, i: u64) -> Option<i64> {
    s.grid.tick(period, i)
}

/// The stretches of `stretches` with samples between ticks `lo` and `hi`, each with its samples from the last at or
/// before `lo` to the first after `hi`, at most `max` of them; and the first tick past them when `max` cut the list.
pub(super) fn visible(stretches: &[SeriesStretch], period: Ratio64, lo: i64, hi: i64, max: usize) -> (Vec<Visible>, Option<i64>) {
    let last_tick = |s: &SeriesStretch| tick(s, period, last(s)).unwrap_or(i64::MAX);
    let from = stretches.partition_point(|s| last_tick(s) < lo);
    let mut out = Vec::new();
    for (k, s) in stretches.iter().enumerate().skip(from) {
        let first = tick(s, period, s.first_item).unwrap_or(i64::MAX);
        if first > hi {
            break;
        }
        if out.len() >= max {
            return (out, Some(first));
        }
        let a = index_at(s, period, lo);
        let b = (index_at(s, period, hi) + 2).min(s.end_item);
        out.push(Visible { stretch: k, range: a..b });
    }
    (out, None)
}

/// One column's statistics per channel while folding.
#[derive(Debug, Clone, Copy)]
struct Acc {
    min: f64,
    max: f64,
    sum: f64,
    n: f64,
    /// Samples marked, by [Off] as an index: left out, or past the range.
    off: [u64; 3],
    /// Whether nodes past the range were folded in, by [Off] as an index: their samples past it are not counted.
    unsure: [bool; 3],
}

impl Acc {
    const EMPTY: Self = Self {
        min: f64::INFINITY,
        max: f64::NEG_INFINITY,
        sum: 0.0,
        n: 0.0,
        off: [0; 3],
        unsure: [false; 3],
    };

    fn add(&mut self, (min, max, sum, n): (f64, f64, f64, f64)) {
        self.min = self.min.min(min);
        self.max = self.max.max(max);
        self.sum += sum;
        self.n += n;
    }

    /// Adds a sample as read, `x` times `scale`: a number to the statistics, and counted where it lies past
    /// `range`; anything else to the samples left out.
    fn sample(&mut self, x: f64, (scale, (lo, hi)): (f64, (f64, f64))) {
        if x.is_finite() {
            self.min = self.min.min(x);
            self.max = self.max.max(x);
            self.sum += x;
            self.n += 1.0;
            let v = x * scale;
            if v > hi {
                self.count(Off::Above, 1);
            } else if v < lo {
                self.count(Off::Below, 1);
            }
        } else {
            self.count(off_of(x), 1);
        }
    }

    fn count(&mut self, off: Off, n: u64) {
        *self.off.get_mut(off as usize).expect("an index of Off") += n;
    }

    /// The samples of kind `off` folded in.
    fn marked(&self, off: Off) -> Marked {
        let n = self.off.get(off as usize).copied().expect("an index of Off");
        let unsure = self.unsure.get(off as usize).copied().expect("an index of Off");
        match (n, unsure) {
            (_, true) => Marked::Unsure,
            (0, false) => Marked::None,
            (n, false) => Marked::Count(n),
        }
    }
}

/// The samples of one kind folded into a column.
enum Marked {
    /// None of them.
    None,
    /// This many.
    Count(u64),
    /// Some, not counted.
    Unsure,
}

/// Where a sample that is not a finite number is marked.
fn off_of(x: f64) -> Off {
    if x.is_nan() {
        Off::NotANumber
    } else if x > 0.0 {
        Off::Above
    } else {
        Off::Below
    }
}

/// A run of one channel's samples of one kind left out of its columns or line, along the lane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct OffRun {
    pub off: Off,
    pub along0: f64,
    pub along1: f64,
    /// How many, where read one by one.
    pub count: Option<u64>,
    /// The column or sample that extends it.
    next: u64,
}

/// Adds `count` samples of kind `off` at `along`, in column or sample `k`, to `runs`: to the last run of that kind
/// where `k` follows it, else as a run of its own. Runs of the three kinds interleave, so the last of a kind is among
/// the last three.
fn mark(runs: &mut Vec<OffRun>, (off, count): (Off, Option<u64>), along: f64, k: u64) {
    if let Some(r) = runs.iter_mut().rev().take(3).find(|r| r.off == off)
        && r.next == k
    {
        r.along1 = along;
        r.next = k + 1;
        r.count = r.count.zip(count).map(|(a, b)| a + b);
        return;
    }
    runs.push(OffRun { off, along0: along, along1: along, count, next: k + 1 });
}

/// Samples in columns of `width` samples, a power of two, counted from sample 0 of the track: column `j` holds the
/// samples from `j * width` up to the next column's first. The store's columns lie on the same grid, so a pan moves
/// whole columns and never a sample from one column to another, and a column of a coarser grid is exactly the columns
/// of a finer one under it, whether samples or summaries were read.
#[derive(Debug, Clone, Copy)]
pub(super) struct Grid {
    /// Samples per column, a power of two ([super::column_width]).
    pub width: NonZeroU64,
}

impl Grid {
    /// The first sample of column `j`.
    fn start(self, j: u64) -> u64 {
        j.saturating_mul(self.width.get())
    }

    /// The column holding sample `i`.
    fn of(self, i: u64) -> u64 {
        i / self.width
    }

    /// The samples of the columns holding samples `r`, whole.
    pub fn whole(self, r: Range<u64>) -> Range<u64> {
        if r.is_empty() {
            return r;
        }
        self.start(self.of(r.start))..self.start(self.of(r.end - 1) + 1)
    }
}

/// Folds values into the columns of a [Grid], one run of columns per channel; a column left empty ends a run. A
/// column is drawn at the middle of its samples along, and only within the lane. Samples past the lane's range are
/// marked too: counted where read one by one.
pub(super) struct Columns<'a> {
    grid: Grid,
    len_px: f64,
    /// The lane's range, in the unit.
    range: (f64, f64),
    along: &'a dyn Fn(u64) -> Option<f64>,
    /// The column being folded, with its first and last sample.
    at: Option<(u64, u64, u64)>,
    acc: Vec<Acc>,
    /// Per channel, its runs of columns.
    pub runs: Vec<Vec<Vec<Column>>>,
    /// Per channel, its samples left out.
    pub marks: Vec<Vec<OffRun>>,
}

impl<'a> Columns<'a> {
    /// Columns of `grid` for `channels` channels in a lane `len_px` long; `along` places a sample.
    pub fn new(grid: Grid, len_px: f64, channels: usize, along: &'a dyn Fn(u64) -> Option<f64>, range: (f64, f64)) -> Self {
        Columns {
            grid,
            len_px,
            range,
            along,
            at: None,
            acc: vec![Acc::EMPTY; channels],
            runs: vec![vec![Vec::new()]; channels],
            marks: vec![Vec::new(); channels],
        }
    }

    /// Adds statistics of channel `c` over samples `first` to `last`: their minimum, maximum, sum and count. They
    /// fall in the column of their middle sample. Calls come in sample order.
    pub fn add(&mut self, (first, last): (u64, u64), c: usize, stats: (f64, f64, f64, f64)) {
        let j = self.grid.of(first + (last - first) / 2);
        self.enter(j, (first, last));
        let (lo, hi) = self.range;
        if let Some(a) = self.acc.get_mut(c) {
            a.add(stats);
            const { assert!(Off::Above as usize == 0, "the order of Off") };
            const { assert!(Off::Below as usize == 1, "the order of Off") };
            let [above, below, _] = &mut a.unsure;
            *above |= stats.1 > hi;
            *below |= stats.0 < lo;
        }
    }

    /// Makes column `j` the one folded, holding samples `first` to `last` too.
    fn enter(&mut self, j: u64, (first, last): (u64, u64)) {
        match self.at {
            Some((k, a, b)) if k == j => self.at = Some((j, a.min(first), b.max(last))),
            prev => {
                self.flush();
                if prev.is_some_and(|(k, ..)| j > k + 1) {
                    self.end_runs();
                }
                self.at = Some((j, first, last));
            }
        }
    }

    /// Adds raw samples from sample `first` on, `channels` values each, times `scale`. Each column's samples are
    /// folded at once; NaN and infinite samples are left out and counted.
    pub fn add_samples(&mut self, first: u64, block: &[f64], channels: usize, scale: f64) {
        let ch = channels.max(1);
        let m = block.len() / ch;
        let mut acc = vec![Acc::EMPTY; ch];
        let mut i = 0;
        while i < m {
            let index = first + i as u64;
            let j = self.grid.of(index);
            let next = self.grid.start(j + 1);
            let e = usize::try_from(next - first).map_or(m, |e| e.min(m)).max(i + 1);
            acc.fill(Acc::EMPTY);
            for sample in block.get(i * ch..e * ch).unwrap_or_default().chunks_exact(ch) {
                for (s, &x) in acc.iter_mut().zip(sample) {
                    s.sample(x, (scale, self.range));
                }
            }
            self.enter(j, (index, first + e as u64 - 1));
            for (s, a) in acc.iter().zip(&mut self.acc) {
                if s.n > 0.0 {
                    a.add((s.min * scale, s.max * scale, s.sum * scale, s.n));
                }
                for (o, n) in a.off.iter_mut().zip(s.off) {
                    *o += n;
                }
            }
            i = e;
        }
    }

    /// Ends every channel's run: a gap or a stretch's end comes next.
    pub fn end_runs(&mut self) {
        self.flush();
        self.at = None;
        for r in &mut self.runs {
            if r.last().is_some_and(|l| !l.is_empty()) {
                r.push(Vec::new());
            }
        }
    }

    fn flush(&mut self) {
        let Some((j, first, last)) = self.at else { return };
        let place = match ((self.along)(first), (self.along)(last)) {
            (Some(a), Some(b)) => Some(f64::midpoint(a, b)).filter(|x| *x >= 0.0 && *x <= self.len_px),
            _ => None,
        };
        for ((a, runs), marks) in self.acc.iter_mut().zip(&mut self.runs).zip(&mut self.marks) {
            if let Some(along) = place {
                if a.n > 0.0
                    && let Some(r) = runs.last_mut()
                {
                    r.push(Column { along, min: a.min, max: a.max, mean: a.sum / a.n, first, last });
                } else if runs.last().is_some_and(|r| !r.is_empty()) {
                    // a column of no number breaks the channel's line
                    runs.push(Vec::new());
                }
                for off in Off::ALL {
                    match a.marked(off) {
                        Marked::None => {}
                        Marked::Count(n) => mark(marks, (off, Some(n)), along, j),
                        Marked::Unsure => mark(marks, (off, None), along, j),
                    }
                }
            }
            *a = Acc::EMPTY;
        }
    }
}

/// Raw samples as f64, read from the track by its element: per sample each channel's parts in turn (I, Q).
pub(super) fn samples<P: PieceSources>(
    chain: &ChainReader<P>,
    track: TrackId,
    element: Element,
    range: Range<u64>,
) -> Result<Vec<(u64, Vec<f64>)>, StoreError> {
    fn read<P: PieceSources, T: Sample>(
        chain: &ChainReader<P>,
        track: TrackId,
        range: Range<u64>,
        f: impl Fn(T) -> f64,
    ) -> Result<Vec<(u64, Vec<f64>)>, StoreError> {
        let r = chain.samples::<T>(track, Some(range))?;
        Ok(r.runs.into_iter().map(|run| (run.first_index, run.values.into_iter().map(&f).collect())).collect())
    }
    #[expect(clippy::cast_precision_loss, reason = "a 64-bit sample drawn")]
    match element.scalar() {
        Element::I8 => read(chain, track, range, |v: i8| f64::from(v)),
        Element::I16 => read(chain, track, range, |v: i16| f64::from(v)),
        Element::I32 => read(chain, track, range, |v: i32| f64::from(v)),
        Element::I64 => read(chain, track, range, |v: i64| v as f64),
        Element::U8 => read(chain, track, range, |v: u8| f64::from(v)),
        Element::U16 => read(chain, track, range, |v: u16| f64::from(v)),
        Element::U32 => read(chain, track, range, |v: u32| f64::from(v)),
        Element::U64 => read(chain, track, range, |v: u64| v as f64),
        Element::F32 => read(chain, track, range, |v: f32| f64::from(v)),
        Element::F64 => read(chain, track, range, |v: f64| v),
        _ => Ok(Vec::new()),
    }
}

/// Raw sample runs as points per channel, `scale` making a count a value, `along` placing a sample by its index; a
/// run that does not follow the one before starts a new trace. A sample that is not a finite number breaks its
/// channel's trace and is marked instead; one past `range` is marked too. Marks are made only for samples within a
/// lane `len_px` long.
pub(super) fn points(
    runs: &[(u64, Vec<f64>)],
    channels: usize,
    (scale, (lo, hi)): (f64, (f64, f64)),
    along: &dyn Fn(u64) -> Option<(f64, i64)>,
    len_px: f64,
) -> (Vec<Vec<Vec<TracePoint>>>, Vec<Vec<OffRun>>) {
    let mut out: Vec<Vec<Vec<TracePoint>>> = vec![Vec::new(); channels];
    let mut marks: Vec<Vec<OffRun>> = vec![Vec::new(); channels];
    let mut next = None;
    for (first, values) in runs {
        if next != Some(*first) {
            for o in &mut out {
                o.push(Vec::new());
            }
        }
        let mut index = *first;
        for sample in values.chunks_exact(channels.max(1)) {
            if let Some((a, tick)) = along(index) {
                let inside = (0.0..=len_px).contains(&a);
                for ((&v, o), m) in sample.iter().zip(&mut out).zip(&mut marks) {
                    if !v.is_finite() {
                        if inside {
                            mark(m, (off_of(v), Some(1)), a, index);
                        }
                        if o.last().is_some_and(|t| !t.is_empty()) {
                            o.push(Vec::new());
                        }
                    } else if let Some(t) = o.last_mut() {
                        let value = v * scale;
                        if inside && value > hi {
                            mark(m, (Off::Above, Some(1)), a, index);
                        } else if inside && value < lo {
                            mark(m, (Off::Below, Some(1)), a, index);
                        }
                        t.push(TracePoint { along: a, value, index, tick });
                    }
                }
            }
            index += 1;
        }
        next = Some(index);
    }
    for o in &mut out {
        o.retain(|t| !t.is_empty());
    }
    (out, marks)
}

/// Index of the last sample of `s`: a stretch of a timeline holds one at least.
pub(super) fn last(s: &SeriesStretch) -> u64 {
    s.end_item.saturating_sub(1).max(s.first_item)
}

/// A part of a stretch's samples to fold: a summary node inside the stretch, or samples to read raw.
#[derive(Debug, Clone)]
#[expect(clippy::large_enum_variant, reason = "made one at a time while folding, never stored")]
pub(super) enum Piece {
    /// A column of the store's grid, its samples and per channel their minimum, maximum and sum in the unit.
    Column(Range<u64>, ColumnFold),
    /// A node, all its samples in the stretch.
    Node(SummaryNode),
    /// Samples no node of the stretch alone covers.
    Raw(Range<u64>),
}

/// Per channel, a column's minimum, maximum and sum, in the unit.
pub(super) type ColumnFold = Vec<(f64, f64, f64)>;

/// The pieces of a stretch's samples, columns, nodes and raw ranges apart.
#[derive(Debug)]
pub(super) struct Pieces {
    /// Parts of a value: 2 for a complex element, else 1.
    parts: usize,
    /// The store's columns: their samples and per channel the minimum, maximum and sum, in the unit.
    columns: Vec<(Range<u64>, ColumnFold)>,
    nodes: Vec<SummaryNode>,
    raw: Vec<Range<u64>>,
}

impl Pieces {
    /// No pieces yet, of a track whose values have `parts` parts.
    pub fn new(parts: usize) -> Self {
        Self { parts, columns: Vec::new(), nodes: Vec::new(), raw: Vec::new() }
    }

    /// Adds samples `r` to read raw.
    pub fn raw_range(&mut self, r: Range<u64>) {
        self.raw.push(r);
    }

    /// The pieces in sample order.
    pub fn in_order(self) -> impl Iterator<Item = Piece> {
        let mut all: Vec<(u64, Piece)> = Vec::with_capacity(self.columns.len() + self.nodes.len() + self.raw.len());
        all.extend(self.columns.into_iter().map(|(r, st)| (r.start, Piece::Column(r, st))));
        all.extend(self.nodes.into_iter().map(|n| (n.first_item, Piece::Node(n))));
        all.extend(self.raw.into_iter().map(|r| (r.start, Piece::Raw(r))));
        all.sort_by_key(|(at, _)| *at);
        all.into_iter().map(|(_, p)| p)
    }
}

/// Whether every statistic of `n`'s first `parts` parts is a finite number: the store leaves NaN out of a node's
/// minimum and maximum but not its sum, and keeps infinities.
fn finite(n: &SummaryNode, parts: usize) -> bool {
    node_values(n, parts).all(|(a, b, sum)| a.is_finite() && b.is_finite() && sum.is_finite())
}

/// The minimum, maximum and sum of each value of node `n`, in the unit: each channel's first `parts` parts in turn
/// (I, then Q of a complex element).
pub(super) fn node_values(n: &SummaryNode, parts: usize) -> impl Iterator<Item = (f64, f64, f64)> + '_ {
    let k = n.node.scale.to_f64();
    n.node.channels.iter().flat_map(move |c| {
        c.min
            .iter()
            .zip(&c.max)
            .zip(&c.sum)
            .take(parts)
            .map(move |((a, b), sum)| (a.as_f64() * k, b.as_f64() * k, sum * k))
    })
}

/// The pieces of samples `range` of the stretch holding samples `stretch` in about `columns` columns, from the store's
/// column read ([ChainReader::series_columns]): each column whose nodes lie in the stretch and hold finite statistics
/// is one piece, whole; any other column, at the stretch's ends or over samples that are not finite numbers, is read
/// as [pieces] reads it, from the level below the store's. None when no level is coarse enough: the caller reads raw.
/// Returns the nodes read, the samples of a column of the store's grid and the level that answered
/// ([SeriesColumns::answered](eventfull_store::SeriesColumns::answered)).
pub(super) fn column_pieces<P: PieceSources>(
    chain: &ChainReader<P>,
    track: TrackId,
    levels: &[(u8, u64)],
    (range, columns): (Range<u64>, usize),
    stretch: &Range<u64>,
    out: &mut Pieces,
) -> Result<Option<(usize, NonZeroU64, Answered)>, StoreError> {
    let read = chain.series_columns(track, range.clone(), columns)?;
    let (Some(level), Some(width)) = (read.level, NonZeroU64::new(read.width)) else {
        return Ok(None);
    };
    let Some(at) = levels.iter().position(|(l, _)| *l == level) else {
        return Ok(None);
    };
    let size = levels.get(at).map_or(1, |(_, n)| (*n).max(1));
    out.raw.extend(read.uncovered.iter().cloned());
    let mut nodes = 0;
    for (j, span) in read.spans.iter().enumerate() {
        if span.is_empty() {
            continue;
        }
        let inside = span.start >= stretch.start && span.end <= stretch.end;
        let stats: Vec<&ColumnStats> = (0..read.channels).filter_map(|c| read.get(j, c)).collect();
        let parts = out.parts;
        let values = |c: &&ColumnStats| c.min.into_iter().zip(c.max).zip(c.sum).take(parts).map(|((a, b), sum)| (a, b, sum));
        let finite = stats
            .iter()
            .all(|c| c.samples > 0 && values(c).all(|(a, b, sum)| a.is_finite() && b.is_finite() && sum.is_finite()));
        nodes += usize::try_from((span.end - span.start).div_ceil(size)).unwrap_or(usize::MAX);
        if inside && finite && stats.len() == read.channels {
            out.columns.push((span.clone(), stats.iter().flat_map(values).collect()));
            continue;
        }
        let part = span.start.max(range.start).max(stretch.start)..span.end.min(range.end).min(stretch.end);
        if part.is_empty() {
            continue;
        }
        match at.checked_sub(1) {
            Some(below) => nodes += pieces(chain, track, (levels, below), part, stretch, out)?,
            None => out.raw.push(part),
        }
    }
    Ok(Some((nodes, width, read.answered())))
}

/// The pieces of samples `range` of the stretch holding samples `stretch`, from summary level `levels[at]` down
/// (`levels` ascending): a node reaching past the stretch holds samples of another, maybe on a common scale, so its
/// part in the stretch comes from the level below, and from raw samples under level 0; so does a node over samples
/// that are not finite numbers. Returns the nodes read.
pub(super) fn pieces<P: PieceSources>(
    chain: &ChainReader<P>,
    track: TrackId,
    (levels, at): (&[(u8, u64)], usize),
    range: Range<u64>,
    stretch: &Range<u64>,
    out: &mut Pieces,
) -> Result<usize, StoreError> {
    let Some((level, _)) = levels.get(at) else {
        out.raw.push(range);
        return Ok(0);
    };
    let read = chain.series_summaries(track, *level, range.clone())?;
    let mut nodes = read.nodes.len();
    out.raw.extend(read.uncovered);
    for n in read.nodes {
        let end = n.first_item + n.items;
        let inside = n.first_item >= stretch.start && end <= stretch.end;
        if inside && finite(&n, out.parts) {
            out.nodes.push(n);
            continue;
        }
        // a node over NaN or an infinity is read whole from below: its samples are counted one by one
        let part = if inside {
            n.first_item..end
        } else {
            n.first_item.max(range.start).max(stretch.start)..end.min(range.end).min(stretch.end)
        };
        if part.is_empty() {
            continue;
        }
        match at.checked_sub(1) {
            Some(below) => nodes += pieces(chain, track, (levels, below), part, stretch, out)?,
            None => out.raw.push(part),
        }
    }
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use super::{Columns, Grid};

    /// Folding a block column by column gives the columns of folding its samples one by one.
    #[test]
    fn a_block_folds_as_its_samples_do() {
        let mut rng = eventfull_datagen::Rng::new(11);
        for _ in 0..500 {
            let channels = 1 + (rng.next_u64() % 3) as usize;
            let m = 1 + (rng.next_u64() % 400) as usize;
            let grid = Grid {
                width: NonZeroU64::MIN.saturating_add(1).saturating_pow((rng.next_u64() % 6) as u32),
            };
            let origin = rng.next_u64() % 50;
            let first = origin + rng.next_u64() % 100;
            let (a0, step) = (rng.unit() * 40.0 - 10.0, 0.01 + rng.unit() * 3.0);
            let along = move |i: u64| Some(a0 + (i - origin) as f64 * step);
            let block: Vec<f64> = (0..m * channels).map(|_| (rng.unit() * 200.0).round() - 100.0).collect();
            let mut whole = Columns::new(grid, 300.0, channels, &along, (-1e9, 1e9));
            whole.add_samples(first, &block, channels, 0.5);
            whole.end_runs();
            let mut one = Columns::new(grid, 300.0, channels, &along, (-1e9, 1e9));
            for (i, sample) in (first..).zip(block.chunks_exact(channels)) {
                for (c, x) in sample.iter().enumerate() {
                    one.add((i, i), c, (x * 0.5, x * 0.5, x * 0.5, 1.0));
                }
            }
            one.end_runs();
            assert_eq!(whole.runs, one.runs, "{channels} channels, {m} samples from {first} on {grid:?}");
        }
    }

    /// A column is the samples from its start to the next one's; whole columns cover what they are asked to.
    #[test]
    fn the_grid_numbers_each_sample_once() {
        let mut rng = eventfull_datagen::Rng::new(12);
        for _ in 0..200 {
            let grid = Grid {
                width: NonZeroU64::MIN.saturating_add(1).saturating_pow((rng.next_u64() % 10) as u32),
            };
            for j in 0..300 {
                let (a, b) = (grid.start(j), grid.start(j + 1));
                assert!(a < b, "{grid:?} column {j}");
                assert_eq!((grid.of(a), grid.of(b - 1), grid.of(b)), (j, j, j + 1), "{grid:?} column {j}");
            }
            let lo = rng.next_u64() % 10_000;
            let r = lo..lo + 1 + rng.next_u64() % 10_000;
            let w = grid.whole(r.clone());
            assert!(w.start <= r.start && w.end >= r.end, "{grid:?} {r:?} {w:?}");
            assert_eq!((grid.start(grid.of(w.start)), grid.start(grid.of(w.end))), (w.start, w.end), "{grid:?} {r:?}");
        }
    }
}
