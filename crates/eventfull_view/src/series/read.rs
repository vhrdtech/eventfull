//! A series row's reads: the window as sample ranges per stretch, summary nodes and raw samples folded into
//! columns a point wide, raw samples as points.

use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_store::SummaryNode;
use eventfull_store::{ChainReader, PieceSources, StoreError};
use exact_units::Ratio64;
use ww_tape::{Element, Sample, SeriesStretch};

use super::{Column, TracePoint};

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
fn index_at(s: &SeriesStretch, period: Ratio64, t: i64) -> u64 {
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
    /// Where its first and last sample lie along.
    from: f64,
    to: f64,
}

impl Acc {
    const EMPTY: Acc = Acc {
        min: f64::INFINITY,
        max: f64::NEG_INFINITY,
        sum: 0.0,
        n: 0.0,
        from: f64::INFINITY,
        to: f64::NEG_INFINITY,
    };

    fn add(&mut self, (from, to): (f64, f64), (min, max, sum, n): (f64, f64, f64, f64)) {
        self.from = self.from.min(from);
        self.to = self.to.max(to);
        self.min = self.min.min(min);
        self.max = self.max.max(max);
        self.sum += sum;
        self.n += n;
    }
}

/// Folds values into columns a point wide, one run of columns per channel; a column left empty ends a run.
pub(super) struct Columns {
    cols: usize,
    at: Option<usize>,
    acc: Vec<Acc>,
    /// Per channel, its runs of columns.
    pub runs: Vec<Vec<Vec<Column>>>,
}

impl Columns {
    /// Columns over `len_px` points for `channels` channels.
    pub fn new(len_px: f64, channels: usize) -> Columns {
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "points of a drawn row")]
        let cols = len_px.max(0.0).ceil() as usize;
        Columns {
            cols,
            at: None,
            acc: vec![Acc::EMPTY; channels],
            runs: vec![vec![Vec::new()]; channels],
        }
    }

    /// Adds statistics of channel `c` over samples from `span.0` to `span.1` along: their minimum, maximum, sum and
    /// count. They fall in the column of their middle, and the column is drawn within them, so none lies in a gap.
    /// Calls come in along order; one outside the row is left out.
    pub fn add(&mut self, span: (f64, f64), c: usize, stats: (f64, f64, f64, f64)) {
        let along = (span.0 + span.1) / 2.0;
        if !(along >= 0.0 && along.is_finite()) {
            return;
        }
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a column of the row, checked")]
        let k = along.floor() as usize;
        if k >= self.cols {
            return;
        }
        if self.at != Some(k) {
            self.flush();
            if let Some(prev) = self.at
                && k > prev + 1
            {
                self.end_runs();
            }
            self.at = Some(k);
        }
        if let Some(a) = self.acc.get_mut(c) {
            a.add(span, stats);
        }
    }

    /// Adds a block of raw samples, `channels` values each, times `scale`: sample `i` lies at `a0 + i * step` along.
    /// Each column's samples are folded at once.
    pub fn add_samples(&mut self, (a0, step): (f64, f64), block: &[f64], channels: usize, scale: f64) {
        let ch = channels.max(1);
        let m = block.len() / ch;
        let at = |i: usize| {
            #[expect(clippy::cast_precision_loss, reason = "an index in a block")]
            let x = a0 + i as f64 * step;
            x
        };
        let mut acc = vec![(f64::INFINITY, f64::NEG_INFINITY, 0.0); ch];
        let mut i = 0;
        while i < m {
            let a = at(i);
            let next = a.floor() + 1.0;
            // the first sample past this column
            let mut e = if step > 0.0 {
                #[expect(
                    clippy::cast_possible_truncation,
                    clippy::cast_sign_loss,
                    reason = "an index in the block, held to it"
                )]
                let e = ((next - a0) / step).ceil().clamp(0.0, m as f64) as usize;
                e.max(i + 1)
            } else {
                m
            };
            while e > i + 1 && at(e - 1) >= next {
                e -= 1;
            }
            while e < m && at(e) < next {
                e += 1;
            }
            acc.fill((f64::INFINITY, f64::NEG_INFINITY, 0.0));
            for sample in block.get(i * ch..e * ch).unwrap_or_default().chunks_exact(ch) {
                for (s, &x) in acc.iter_mut().zip(sample) {
                    *s = (s.0.min(x), s.1.max(x), s.2 + x);
                }
            }
            #[expect(clippy::cast_precision_loss, reason = "a sample count, for a mean")]
            let n = (e - i) as f64;
            for (c, (mn, mx, sum)) in acc.iter().enumerate() {
                self.add((a, at(e - 1)), c, (mn * scale, mx * scale, sum * scale, n));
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
        let Some(k) = self.at else { return };
        #[expect(clippy::cast_precision_loss, reason = "a column of a drawn row")]
        let middle = k as f64 + 0.5;
        for (a, runs) in self.acc.iter_mut().zip(&mut self.runs) {
            if a.n > 0.0
                && let Some(r) = runs.last_mut()
            {
                r.push(Column {
                    along: middle.clamp(a.from, a.to.max(a.from)),
                    min: a.min,
                    max: a.max,
                    mean: a.sum / a.n,
                });
            }
            *a = Acc::EMPTY;
        }
    }
}

/// Raw samples as f64: `channels` per sample, read from the track by its element.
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
    match element {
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
/// run that does not follow the one before starts a new trace.
pub(super) fn points(
    runs: &[(u64, Vec<f64>)],
    channels: usize,
    scale: f64,
    along: &dyn Fn(u64) -> Option<(f64, i64)>,
) -> Vec<Vec<Vec<TracePoint>>> {
    let mut out: Vec<Vec<Vec<TracePoint>>> = vec![Vec::new(); channels];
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
                for (c, v) in sample.iter().enumerate() {
                    if let Some(t) = out.get_mut(c).and_then(|o| o.last_mut()) {
                        t.push(TracePoint { along: a, value: v * scale, index, tick });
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
    out
}

/// Index of the last sample of `s`: a stretch of a timeline holds one at least.
pub(super) fn last(s: &SeriesStretch) -> u64 {
    s.end_item.saturating_sub(1).max(s.first_item)
}

/// A part of a stretch's samples to fold: a summary node inside the stretch, or samples to read raw.
#[derive(Debug, Clone)]
#[expect(clippy::large_enum_variant, reason = "made one at a time while folding, never stored")]
pub(super) enum Piece {
    /// A node, all its samples in the stretch.
    Node(SummaryNode),
    /// Samples no node of the stretch alone covers.
    Raw(Range<u64>),
}

/// The pieces of a stretch's samples, nodes and raw ranges apart.
#[derive(Debug, Default)]
pub(super) struct Pieces {
    nodes: Vec<SummaryNode>,
    raw: Vec<Range<u64>>,
}

impl Pieces {
    /// Adds samples `r` to read raw.
    pub fn raw_range(&mut self, r: Range<u64>) {
        self.raw.push(r);
    }

    /// The pieces in sample order.
    pub fn in_order(mut self) -> impl Iterator<Item = Piece> {
        self.nodes.sort_by_key(|n| n.first_item);
        self.raw.sort_by_key(|r| r.start);
        let mut nodes = self.nodes.into_iter().peekable();
        let mut raw = self.raw.into_iter().peekable();
        std::iter::from_fn(move || match (nodes.peek(), raw.peek()) {
            (Some(n), Some(r)) if r.start < n.first_item => raw.next().map(Piece::Raw),
            (Some(_), _) => nodes.next().map(Piece::Node),
            (None, _) => raw.next().map(Piece::Raw),
        })
    }
}

/// The pieces of samples `range` of the stretch holding samples `stretch`, from summary level `levels[at]` down
/// (`levels` ascending): a node reaching past the stretch holds samples of another, maybe on a common scale, so its
/// part in the stretch comes from the level below, and from raw samples under level 0. Returns the nodes read.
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
        if n.first_item >= stretch.start && end <= stretch.end {
            out.nodes.push(n);
            continue;
        }
        let part = n.first_item.max(range.start).max(stretch.start)..end.min(range.end).min(stretch.end);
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
    use super::Columns;

    /// Folding a block column by column gives the columns of folding its samples one by one.
    #[test]
    fn a_block_folds_as_its_samples_do() {
        let mut rng = eventfull_datagen::Rng::new(11);
        for _ in 0..500 {
            let channels = 1 + (rng.next_u64() % 3) as usize;
            let m = 1 + (rng.next_u64() % 400) as usize;
            let (a0, step) = (rng.unit() * 40.0 - 10.0, 0.01 + rng.unit() * 3.0);
            let block: Vec<f64> = (0..m * channels).map(|_| (rng.unit() * 200.0).round() - 100.0).collect();
            let mut whole = Columns::new(300.0, channels);
            whole.add_samples((a0, step), &block, channels, 0.5);
            whole.end_runs();
            let mut one = Columns::new(300.0, channels);
            for (i, sample) in block.chunks_exact(channels).enumerate() {
                let a = a0 + i as f64 * step;
                for (c, x) in sample.iter().enumerate() {
                    one.add((a, a), c, (x * 0.5, x * 0.5, x * 0.5, 1.0));
                }
            }
            one.end_runs();
            assert_eq!(whole.runs, one.runs, "{channels} channels, {m} samples from {a0} by {step}");
        }
    }
}
