//! A series lane's reads: the window as sample ranges per stretch, summary nodes and raw samples folded into
//! columns a point wide, raw samples as points.
//!
//! Every list a read or a fold makes is a buffer the lane keeps from frame to frame ([Pieces], [Chan], [RawBufs]):
//! cleared and refilled, so a frame over blocks and chunks the store keeps allocates nothing.

use std::num::NonZeroU64;
use std::ops::Range;

use eventfull_core::TrackId;
use eventfull_store::{Answered, ChainReader, ColumnStats, LayerStretch, NodeView, PieceSources, SeriesColumns, StoreError, SummaryRead};
use exact_units::Ratio64;
use ww_tape::{Element, Sample, SeriesStretch};

use super::{Column, Off, TracePoint, Wrap};

/// A stretch's samples inside the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Visible {
    /// The stretch's index in the track's stretches.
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
        return if t < s.grid.grid_tick { s.first_item.get() } else { last(s) };
    };
    let i = i128::from(s.grid.grid_index) + i128::from(k);
    u64::try_from(i.clamp(i128::from(s.first_item.get()), i128::from(last(s)))).expect("held to the stretch's indices")
}

/// Tick of sample `i` of stretch `s`; None past i64.
pub(super) fn tick(s: &SeriesStretch, period: Ratio64, i: u64) -> Option<i64> {
    s.grid.tick(period, ww_tape::ItemNum::new(i))
}

/// The stretches of `stretches` with samples between ticks `lo` and `hi` into `out`, each with its samples from the
/// last at or before `lo` to the first after `hi`, at most `max` of them; the first tick past them when `max` cut the
/// list.
pub(super) fn visible(stretches: &[LayerStretch], (lo, hi): (i64, i64), max: usize, out: &mut Vec<Visible>) -> Option<i64> {
    out.clear();
    let from = stretches.partition_point(|s| s.last_tick().unwrap_or(i64::MAX) < lo);
    for (k, ls) in stretches.iter().enumerate().skip(from) {
        let first = ls.first_tick().unwrap_or(i64::MAX);
        if first > hi {
            break;
        }
        if out.len() >= max {
            return Some(first);
        }
        let s = &ls.stretch;
        let a = index_at(s, ls.period, lo);
        let b = (index_at(s, ls.period, hi) + 2).min(s.end_item.get());
        out.push(Visible { stretch: k, range: a..b });
    }
    None
}

/// One column's statistics per channel while folding.
#[derive(Debug, Clone, Copy)]
pub(super) struct Acc {
    min: f64,
    max: f64,
    sum: f64,
    n: f64,
    /// Samples marked, by [Off] as an index: left out, or past the range.
    off: [u64; 3],
    /// Whether nodes past the range were folded in, by [Off] as an index: their samples past it are not counted.
    unsure: [bool; 3],
    /// A wrapping series' first value folded, unwrapped: the turn the column is entered from. NaN before one.
    first: f64,
}

impl Default for Acc {
    fn default() -> Self {
        Self::EMPTY
    }
}

impl Acc {
    const EMPTY: Self = Self {
        min: f64::INFINITY,
        max: f64::NEG_INFINITY,
        sum: 0.0,
        n: 0.0,
        off: [0; 3],
        unsure: [false; 3],
        first: f64::NAN,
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

/// Adds `count` samples of kind `off` at `along`, in the grid's columns or samples `i` to `k`, to `runs`: to the last
/// run of that kind where `i` follows it, else as a run of its own. Runs of the three kinds interleave, so the last of a kind is among
/// the last three.
fn mark(runs: &mut Vec<OffRun>, (off, count): (Off, Option<u64>), along: f64, (i, k): (u64, u64)) {
    if let Some(r) = runs.iter_mut().rev().take(3).find(|r| r.off == off)
        && r.next == i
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

/// One channel's fold: its column being folded, and the columns or points made, in runs without a gap; and its samples
/// left out. Kept by the lane from frame to frame.
#[derive(Debug, Default)]
pub(super) struct Chan {
    acc: Acc,
    /// Its columns, folding into an envelope.
    pub columns: Vec<Column>,
    /// Its points, drawing a line.
    pub points: Vec<TracePoint>,
    /// Where each run of columns or points ends, but the last, which ends at the end.
    ends: Vec<usize>,
    /// Its samples left out.
    pub marks: Vec<OffRun>,
    /// A wrapping series' last values folded, unwrapped: the next sample or node moves by whole turns next to them.
    unwrapped: Option<(f64, f64)>,
    /// The turn of a wrapping series' last column drawn: a column piece of another turn starts another run.
    turn: Option<i64>,
}

impl Chan {
    /// Ready for a fold of `channels` channels: each cleared, the room kept.
    pub fn reset(chans: &mut Vec<Self>, channels: usize) {
        chans.resize_with(channels.max(1), Self::default);
        chans.truncate(channels.max(1));
        for c in chans {
            c.acc = Acc::EMPTY;
            c.columns.clear();
            c.points.clear();
            c.ends.clear();
            c.marks.clear();
            (c.unwrapped, c.turn) = (None, None);
        }
    }

    /// Values `min` to `max` of a wrapping series moved by whole turns next to the values folded before them, which
    /// they become; the sum of `n` values moved with them.
    fn follow(&mut self, w: Wrap, (min, max, sum, n): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
        let shift = self.unwrapped.map_or(0.0, |before| w.shift((min, max), before));
        self.unwrapped = Some((min + shift, max + shift));
        (min + shift, max + shift, sum + shift * n, n)
    }

    /// Ends the run being made at `len` items: what comes next starts another.
    fn end_run(&mut self, len: usize) {
        if self.ends.last().map_or(len > 0, |e| len > *e) {
            self.ends.push(len);
        }
    }

    /// Adds the column `a` folded of a series wrapping in `w`, unwrapped, at `along` over samples `first` to `last`: its
    /// pieces within the range ([Wrap::split]), a piece in another turn than the column before starting another run.
    fn push_pieces(&mut self, w: Wrap, a: &Acc, (along, first, last): (f64, u64, u64)) {
        for p in w.split((a.min, a.max), a.sum / a.n, a.first).into_iter().flatten() {
            if self.turn.is_some_and(|t| t != p.turn) {
                self.end_run(self.columns.len());
            }
            self.columns.push(Column { along, min: p.min, max: p.max, mean: p.mean, first, last });
            self.turn = Some(p.turn);
        }
    }

    /// The runs of `len` items: ranges of its columns or points, none empty.
    pub fn runs(&self, len: usize) -> impl Iterator<Item = Range<usize>> + '_ {
        let last = self.ends.last().copied().unwrap_or(0);
        let tail = (len > last).then_some(last..len);
        self.ends.iter().scan(0, |from, &end| Some(std::mem::replace(from, end)..end)).chain(tail)
    }
}

/// Folds values into the columns of a [Grid], one run of columns per channel ([Chan]); a column left empty ends a run.
/// Neighbouring columns of the grid whose middles fall in one point along fold into one ([Columns::add]), so a lane has
/// at most one column a point. A column is drawn at the middle of its samples along, and only within the lane. Samples past the lane's range are
/// marked too: counted where read one by one.
pub(super) struct Columns<'a> {
    grid: Grid,
    len_px: f64,
    /// The lane's range, in the unit.
    range: (f64, f64),
    along: &'a dyn Fn(u64) -> Option<f64>,
    /// Whether neighbouring columns of the grid whose middles fall in one point along fold into one.
    per_point: bool,
    /// The point along that the points columns fold in are counted from ([Columns::anchored]).
    anchor: f64,
    /// The column being folded: the first and last column of the grid it folds, and its first and last sample.
    at: Option<(u64, u64, u64, u64)>,
    /// Per channel, its fold.
    chans: &'a mut [Chan],
    /// A block's statistics per channel while folding it.
    block: &'a mut Vec<Acc>,
    /// The range a series of angles wraps in: its values fold unwrapped ([Chan::follow]).
    wrap: Option<Wrap>,
}

impl<'a> Columns<'a> {
    /// Columns of `grid` into `chans` ([Chan::reset]), one per channel, in a lane `len_px` long, the grid's columns
    /// folded per point when `per_point`; `along` places a sample.
    pub fn new(
        (grid, per_point): (Grid, bool),
        len_px: f64,
        (chans, block): (&'a mut [Chan], &'a mut Vec<Acc>),
        along: &'a dyn Fn(u64) -> Option<f64>,
        range: (f64, f64),
    ) -> Self {
        Columns {
            grid,
            len_px,
            range,
            along,
            per_point,
            anchor: 0.0,
            at: None,
            chans,
            block,
            wrap: None,
        }
    }

    /// The columns folded in points counted from `anchor` along, a point that moves with the samples while the view
    /// pans ([TimeAxis::pan_anchor](crate::axis::TimeAxis::pan_anchor)): a pan by any distance, a part of a point too,
    /// folds the same columns of the grid together.
    pub fn anchored(mut self, anchor: f64) -> Self {
        self.anchor = anchor;
        self
    }

    /// The columns of a series that wraps in `wrap`, when it does: each column is folded unwrapped and drawn in pieces
    /// within the range ([Wrap::split]); its nodes span at most [Wrap::span_max].
    pub fn wrapping(mut self, wrap: Option<Wrap>) -> Self {
        self.wrap = wrap;
        self
    }

    /// Adds statistics of channel `c` over samples `first` to `last`: their minimum, maximum, sum and count. They
    /// fall in the column of their middle sample. Calls come in sample order.
    pub fn add(&mut self, (first, last): (u64, u64), c: usize, stats: (f64, f64, f64, f64)) {
        let j = self.grid.of(first + (last - first) / 2);
        self.enter(j, (first, last));
        let (lo, hi) = self.range;
        if let Some(ch) = self.chans.get_mut(c) {
            let stats = self.wrap.map_or(stats, |w| ch.follow(w, stats));
            let a = &mut ch.acc;
            if a.first.is_nan() {
                a.first = stats.0;
            }
            a.add(stats);
            const { assert!(Off::Above as usize == 0, "the order of Off") };
            const { assert!(Off::Below as usize == 1, "the order of Off") };
            let [above, below, _] = &mut a.unsure;
            *above |= stats.1 > hi;
            *below |= stats.0 < lo;
        }
    }

    /// The point from the anchor that the middle of column `j` of the grid falls in.
    fn point_of(&self, j: u64) -> Option<f64> {
        (self.along)(self.grid.start(j) + self.grid.width.get() / 2).map(|a| (a - self.anchor + POINT_SLACK_PX).floor())
    }

    /// Makes column `j` the one folded, holding samples `first` to `last` too. The grid's next column whose middle
    /// falls in the same point from the anchor folds into the same column: a lane draws one column a point, on the
    /// store's grid, and a pan moves no column.
    fn enter(&mut self, j: u64, (first, last): (u64, u64)) {
        let same = |k: u64| self.per_point && j == k + 1 && self.point_of(j).is_some_and(|p| self.point_of(k) == Some(p));
        match self.at {
            Some((i, k, a, b)) if k == j || same(k) => {
                self.at = Some((i, j, a.min(first), b.max(last)));
            }
            prev => {
                self.flush();
                if prev.is_some_and(|(_, k, ..)| j > k + 1) {
                    self.end_runs();
                }
                self.at = Some((j, j, first, last));
            }
        }
    }

    /// Adds raw samples from sample `first` on, `channels` values each, times `scale`. Each column's samples are
    /// folded at once; NaN and infinite samples are left out and counted.
    pub fn add_samples(&mut self, first: u64, block: &[f64], channels: usize, scale: f64) {
        let ch = channels.max(1);
        let m = block.len() / ch;
        let mut i = 0;
        while i < m {
            let index = first + i as u64;
            let j = self.grid.of(index);
            let next = self.grid.start(j + 1);
            let e = usize::try_from(next - first).map_or(m, |e| e.min(m)).max(i + 1);
            self.block.clear();
            self.block.resize(ch, Acc::EMPTY);
            for sample in block.get(i * ch..e * ch).unwrap_or_default().chunks_exact(ch) {
                for ((s, &x), c) in self.block.iter_mut().zip(sample).zip(self.chans.iter_mut()) {
                    match self.wrap {
                        // a wrapping series' sample is wrapped, then unwrapped next to the one before, in the unit
                        Some(w) if x.is_finite() => {
                            let v = w.wrap(x * scale);
                            let (u, ..) = c.follow(w, (v, v, v, 1.0));
                            s.sample(u, (1.0, (f64::NEG_INFINITY, f64::INFINITY)));
                            if s.first.is_nan() {
                                s.first = u;
                            }
                        }
                        _ => s.sample(x, (scale, self.range)),
                    }
                }
            }
            self.enter(j, (index, first + e as u64 - 1));
            // a wrapping series' block is in the unit already
            let k = if self.wrap.is_some() { 1.0 } else { scale };
            for (s, c) in self.block.iter().zip(self.chans.iter_mut()) {
                let a = &mut c.acc;
                if s.n > 0.0 {
                    if a.first.is_nan() {
                        a.first = s.first;
                    }
                    a.add((s.min * k, s.max * k, s.sum * k, s.n));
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
        self.close_column();
        for c in self.chans.iter_mut() {
            c.end_run(c.columns.len());
            (c.unwrapped, c.turn) = (None, None);
        }
    }

    /// Adds the column being folded, the channels' runs going on: the next stretch's columns continue them.
    pub fn close_column(&mut self) {
        self.flush();
        self.at = None;
    }

    fn flush(&mut self) {
        let Some((i, j, first, last)) = self.at else { return };
        let place = match ((self.along)(first), (self.along)(last)) {
            (Some(a), Some(b)) => Some(f64::midpoint(a, b)).filter(|x| *x >= 0.0 && *x <= self.len_px),
            _ => None,
        };
        let wrap = self.wrap;
        for c in self.chans.iter_mut() {
            let a = c.acc;
            if let Some(along) = place {
                if a.n > 0.0 {
                    match wrap {
                        Some(w) => c.push_pieces(w, &a, (along, first, last)),
                        None => c.columns.push(Column { along, min: a.min, max: a.max, mean: a.sum / a.n, first, last }),
                    }
                } else {
                    // a column of no number breaks the channel's line
                    c.end_run(c.columns.len());
                }
                for off in Off::ALL {
                    match a.marked(off) {
                        Marked::None => {}
                        Marked::Count(n) => mark(&mut c.marks, (off, Some(n)), along, (i, j)),
                        Marked::Unsure => mark(&mut c.marks, (off, None), along, (i, j)),
                    }
                }
            }
            c.acc = Acc::EMPTY;
        }
    }
}

/// Typed buffers raw samples are decoded into, one per element, and the samples as f64: kept by the lane.
#[derive(Debug, Default)]
pub(crate) struct RawBufs {
    i8: Vec<i8>,
    i16: Vec<i16>,
    i32: Vec<i32>,
    i64: Vec<i64>,
    u8: Vec<u8>,
    u16: Vec<u16>,
    u32: Vec<u32>,
    u64: Vec<u64>,
    f32: Vec<f32>,
    f64: Vec<f64>,
    bool: Vec<bool>,
    values: Vec<f64>,
}

/// Raw samples `range` as f64 (a bit as 0 or 1), read from the track by its element, handed to `f` part by part in sample order: the
/// first sample's index, and per sample each channel's parts in turn (I, Q).
pub(crate) fn visit_raw<P: PieceSources>(
    chain: &ChainReader<P>,
    (track, element): (TrackId, Element),
    range: Range<u64>,
    bufs: &mut RawBufs,
    f: &mut dyn FnMut(u64, &[f64]),
) -> Result<(), StoreError> {
    fn read<P: PieceSources, T: Sample>(
        chain: &ChainReader<P>,
        (track, range): (TrackId, Range<u64>),
        (buf, values): (&mut Vec<T>, &mut Vec<f64>),
        conv: impl Fn(T) -> f64,
        f: &mut dyn FnMut(u64, &[f64]),
    ) -> Result<(), StoreError> {
        chain.visit_samples(track, Some(range), buf, |first, part, _| {
            values.clear();
            values.extend(part.iter().map(|v| conv(*v)));
            f(first, values);
        })?;
        Ok(())
    }
    let at = (track, range);
    let v = &mut bufs.values;
    #[expect(clippy::cast_precision_loss, reason = "a 64-bit sample drawn")]
    match element.scalar() {
        Element::I8 => read(chain, at, (&mut bufs.i8, v), f64::from, f),
        Element::I16 => read(chain, at, (&mut bufs.i16, v), f64::from, f),
        Element::I32 => read(chain, at, (&mut bufs.i32, v), f64::from, f),
        Element::I64 => read(chain, at, (&mut bufs.i64, v), |x: i64| x as f64, f),
        Element::U8 => read(chain, at, (&mut bufs.u8, v), f64::from, f),
        Element::U16 => read(chain, at, (&mut bufs.u16, v), f64::from, f),
        Element::U32 => read(chain, at, (&mut bufs.u32, v), f64::from, f),
        Element::U64 => read(chain, at, (&mut bufs.u64, v), |x: u64| x as f64, f),
        Element::F32 => read(chain, at, (&mut bufs.f32, v), f64::from, f),
        Element::F64 => read(chain, at, (&mut bufs.f64, v), |x: f64| x, f),
        Element::Bool => read(chain, at, (&mut bufs.bool, v), |x: bool| f64::from(u8::from(x)), f),
        _ => Ok(()),
    }
}

/// Raw samples as points per channel ([Chan::points]), `scale` making a count a value, `along` placing a sample by its
/// index; a part that does not follow the one before starts a new trace. A sample that is not a finite number breaks
/// its channel's trace and is marked instead; one past `range` is marked too. Marks are made only for samples within
/// a lane `len_px` long.
pub(super) struct Lines<'a> {
    pub chans: &'a mut [Chan],
    pub scale: f64,
    pub range: (f64, f64),
    pub along: &'a dyn Fn(u64) -> Option<(f64, i64)>,
    pub len_px: f64,
    /// The range a series of angles wraps in: each value is drawn wrapped into it.
    wrap: Option<Wrap>,
    /// The sample after the last part's.
    next: Option<u64>,
}

impl<'a> Lines<'a> {
    /// Lines into `chans` ([Chan::reset]).
    pub fn new(
        chans: &'a mut [Chan],
        (scale, range): (f64, (f64, f64)),
        along: &'a dyn Fn(u64) -> Option<(f64, i64)>,
        len_px: f64,
    ) -> Self {
        Self { chans, scale, range, along, len_px, wrap: None, next: None }
    }

    /// The lines of a series that wraps in `wrap`, when it does: each value wrapped into its range.
    pub fn wrapping(mut self, wrap: Option<Wrap>) -> Self {
        self.wrap = wrap;
        self
    }

    /// Adds samples from sample `first` on, every channel of each in turn.
    pub fn add(&mut self, first: u64, values: &[f64]) {
        if self.next.is_some_and(|n| n != first) {
            for c in self.chans.iter_mut() {
                c.end_run(c.points.len());
            }
        }
        let (lo, hi) = self.range;
        let mut index = first;
        for sample in values.chunks_exact(self.chans.len()) {
            if let Some((a, tick)) = (self.along)(index) {
                let inside = (0.0..=self.len_px).contains(&a);
                for (&v, c) in sample.iter().zip(self.chans.iter_mut()) {
                    if v.is_finite() {
                        let value = self.wrap.map_or(v * self.scale, |w| w.wrap(v * self.scale));
                        if inside && value > hi {
                            mark(&mut c.marks, (Off::Above, Some(1)), a, (index, index));
                        } else if inside && value < lo {
                            mark(&mut c.marks, (Off::Below, Some(1)), a, (index, index));
                        }
                        c.points.push(TracePoint { along: a, value, index, tick });
                    } else {
                        if inside {
                            mark(&mut c.marks, (off_of(v), Some(1)), a, (index, index));
                        }
                        c.end_run(c.points.len());
                    }
                }
            }
            index += 1;
        }
        self.next = Some(index);
    }
}

/// A middle this close under a whole point counts as in that point: a position's last bits move with where the
/// window starts, and must not move a column to the point before.
const POINT_SLACK_PX: f64 = 1e-6;

/// Index of the last sample of `s`: a stretch of a timeline holds one at least.
pub(super) fn last(s: &SeriesStretch) -> u64 {
    s.end_item.get().saturating_sub(1).max(s.first_item.get())
}

/// A part of a stretch's samples to fold: a column of the store's grid or a summary node inside the stretch, each
/// with per channel its minimum, maximum and sum in the unit, or samples to read raw.
#[derive(Debug, Clone)]
pub(super) enum Piece<'p> {
    /// A column of the store's grid: its samples.
    Column(Range<u64>, &'p [(f64, f64, f64)]),
    /// A node, all its samples in the stretch.
    Node(NodeAt, &'p [(f64, f64, f64)]),
    /// Samples no node of the stretch alone covers.
    Raw(Range<u64>),
}

/// Where a summary node lies: its first sample, its samples, and its level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct NodeAt {
    pub first: u64,
    pub items: u64,
    pub level: u8,
}

/// The pieces of a stretch's samples, columns, nodes and raw ranges apart, kept by the lane from frame to frame.
#[derive(Debug, Default)]
pub(super) struct Pieces {
    /// Parts of a value: 2 for a complex element, else 1.
    parts: usize,
    /// The widest span of values a node or column is taken whole with; a wider one is read from below.
    span_max: f64,
    /// The store's columns: their samples and their statistics in [Self::stats].
    columns: Vec<(Range<u64>, Range<usize>)>,
    /// Nodes: where they lie, and their statistics in [Self::stats].
    nodes: Vec<(NodeAt, Range<usize>)>,
    /// Per channel of each column and node, the minimum, maximum and sum in the unit.
    stats: Vec<(f64, f64, f64)>,
    raw: Vec<Range<u64>>,
    /// The pieces in sample order: first sample, kind (column, node, raw) and index.
    order: Vec<(u64, u8, usize)>,
    /// Parts still to read from a summary level: its index in the levels, and the samples.
    work: Vec<(usize, Range<u64>)>,
}

impl Pieces {
    /// No pieces, for a track whose values have `parts` parts, each node or column spanning at most `span_max` taken
    /// whole: a wrapping series' [Wrap::span_max], else infinity; the room kept.
    pub fn reset(&mut self, parts: usize, span_max: f64) {
        self.parts = parts;
        self.span_max = span_max;
        self.columns.clear();
        self.nodes.clear();
        self.stats.clear();
        self.raw.clear();
        self.order.clear();
        self.work.clear();
    }

    /// Adds samples `r` to read raw.
    pub fn raw_range(&mut self, r: Range<u64>) {
        self.raw.push(r);
    }

    /// Puts the pieces in sample order, for [Self::in_order].
    pub fn sort(&mut self) {
        self.order.clear();
        self.order.extend(self.columns.iter().enumerate().map(|(k, (r, _))| (r.start, 0, k)));
        self.order.extend(self.nodes.iter().enumerate().map(|(k, (n, _))| (n.first, 1, k)));
        self.order.extend(self.raw.iter().enumerate().map(|(k, r)| (r.start, 2, k)));
        self.order.sort_unstable();
    }

    /// The pieces in sample order, as [Self::sort] left them.
    pub fn in_order(&self) -> impl Iterator<Item = Piece<'_>> + '_ {
        let stats = |r: &Range<usize>| self.stats.get(r.clone()).unwrap_or_default();
        self.order.iter().filter_map(move |&(_, kind, k)| match kind {
            0 => self.columns.get(k).map(|(r, s)| Piece::Column(r.clone(), stats(s))),
            1 => self.nodes.get(k).map(|(at, s)| Piece::Node(*at, stats(s))),
            _ => self.raw.get(k).cloned().map(Piece::Raw),
        })
    }
}

/// Whether every statistic of `n`'s first `parts` parts is a finite number, its minimum at most `span_max` under its
/// maximum: the store leaves NaN out of a node's minimum and maximum but not its sum, and keeps infinities.
fn finite(n: &NodeView<'_>, parts: usize, span_max: f64) -> bool {
    node_values(n, parts).all(|(a, b, sum)| a.is_finite() && b.is_finite() && sum.is_finite() && b - a <= span_max)
}

/// The minimum, maximum and sum of each value of node `n`, in the unit: each channel's first `parts` parts in turn
/// (I, then Q of a complex element).
pub(super) fn node_values<'n>(n: &NodeView<'n>, parts: usize) -> impl Iterator<Item = (f64, f64, f64)> + 'n {
    let k = n.scale.to_f64();
    n.channels.iter().flat_map(move |c| {
        c.min
            .iter()
            .zip(&c.max)
            .zip(&c.sum)
            .take(parts)
            .map(move |((a, b), sum)| (a.as_f64() * k, b.as_f64() * k, sum * k))
    })
}

/// What the store's reads for pieces fill: its column read and its summary read, kept by the lane.
pub(super) type StoreReads<'a> = (&'a mut SeriesColumns, &'a mut SummaryRead);

/// The pieces of samples `range` of the stretch holding samples `stretch` in about `columns` columns, from the store's
/// column read ([ChainReader::series_columns_into]): each column whose nodes lie in the stretch and hold finite
/// statistics is one piece, whole; any other column, at the stretch's ends or over samples that are not finite
/// numbers, is read as [pieces] reads it, from the level below the store's. None when no level is coarse enough: the
/// caller reads raw. Returns the nodes read, the samples of a column of the store's grid and the level that answered
/// ([SeriesColumns::answered]).
pub(super) fn column_pieces<P: PieceSources>(
    chain: &ChainReader<P>,
    track: TrackId,
    levels: &[(u8, u64)],
    (range, columns): (Range<u64>, usize),
    stretch: &Range<u64>,
    (out, (read, summary)): (&mut Pieces, StoreReads<'_>),
) -> Result<Option<(usize, NonZeroU64, Answered)>, StoreError> {
    chain.series_columns_into(track, range.clone(), columns, read)?;
    let (Some(level), Some(width)) = (read.level, NonZeroU64::new(read.width)) else {
        return Ok(None);
    };
    let Some(at) = levels.iter().position(|(l, _)| *l == level) else {
        return Ok(None);
    };
    let size = levels.get(at).map_or(1, |(_, n)| (*n).max(1));
    out.raw.extend(read.uncovered.iter().filter_map(|part| within(part, (&range, stretch))));
    let (parts, span_max) = (out.parts, out.span_max);
    let values = |c: &ColumnStats| c.min.into_iter().zip(c.max).zip(c.sum).take(parts).map(|((a, b), sum)| (a, b, sum));
    let mut nodes = 0;
    for (j, span) in read.spans.iter().enumerate() {
        if span.is_empty() {
            continue;
        }
        let inside = span.start >= stretch.start && span.end <= stretch.end;
        let stats = || (0..read.channels).filter_map(|c| read.get(j, c));
        let finite = stats()
            .all(|c| c.samples > 0 && values(c).all(|(a, b, sum)| a.is_finite() && b.is_finite() && sum.is_finite() && b - a <= span_max));
        nodes += usize::try_from((span.end - span.start).div_ceil(size)).unwrap_or(usize::MAX);
        if inside && finite && stats().count() == read.channels {
            let from = out.stats.len();
            out.stats.extend(stats().flat_map(values));
            out.columns.push((span.clone(), from..out.stats.len()));
            continue;
        }
        let part = span.start.max(range.start).max(stretch.start)..span.end.min(range.end).min(stretch.end);
        if part.is_empty() {
            continue;
        }
        match at.checked_sub(1) {
            Some(below) => out.work.push((below, part)),
            None => out.raw.push(part),
        }
    }
    nodes += read_work(chain, track, levels, stretch, (out, summary))?;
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
    (out, summary): (&mut Pieces, &mut SummaryRead),
) -> Result<usize, StoreError> {
    out.work.push((at, range));
    read_work(chain, track, levels, stretch, (out, summary))
}

/// Reads the parts of [Pieces::work] as [pieces] reads them, until none is left. Returns the nodes read.
fn read_work<P: PieceSources>(
    chain: &ChainReader<P>,
    track: TrackId,
    levels: &[(u8, u64)],
    stretch: &Range<u64>,
    (out, summary): (&mut Pieces, &mut SummaryRead),
) -> Result<usize, StoreError> {
    let mut nodes = 0;
    while let Some((at, range)) = out.work.pop() {
        let Some((level, _)) = levels.get(at) else {
            out.raw.push(range);
            continue;
        };
        let Pieces { parts, span_max, nodes: list, stats, raw, work, .. } = out;
        chain.series_visit_into(track, *level, range.clone(), summary, |n| {
            nodes += 1;
            let end = n.first_item + n.items;
            let inside = n.first_item >= stretch.start && end <= stretch.end;
            if inside && finite(n, *parts, *span_max) {
                let from = stats.len();
                stats.extend(node_values(n, *parts));
                list.push((NodeAt { first: n.first_item, items: n.items, level: n.level }, from..stats.len()));
                return;
            }
            // a node over NaN or an infinity is read whole from below: its samples are counted one by one; so is a
            // wrapping series' node wider than half a turn, whose side of the wrap its statistics cannot say
            let part = if inside {
                n.first_item..end
            } else {
                n.first_item.max(range.start).max(stretch.start)..end.min(range.end).min(stretch.end)
            };
            if part.is_empty() {
                return;
            }
            match at.checked_sub(1) {
                Some(below) => work.push((below, part)),
                None => raw.push(part),
            }
        })?;
        out.raw.extend(summary.uncovered.iter().filter_map(|part| within(part, (&range, stretch))));
    }
    Ok(nodes)
}

/// Samples `part` inside both the range read and the stretch, None where nothing is: the store's uncovered parts may
/// reach past the samples written.
fn within(part: &Range<u64>, (range, stretch): (&Range<u64>, &Range<u64>)) -> Option<Range<u64>> {
    let r = part.start.max(range.start).max(stretch.start)..part.end.min(range.end).min(stretch.end);
    (!r.is_empty()).then_some(r)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU64;

    use super::{Chan, Columns, Grid};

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
            let per_point = rng.next_u64().is_multiple_of(2);
            let origin = rng.next_u64() % 50;
            let first = origin + rng.next_u64() % 100;
            let (a0, step) = (rng.unit() * 40.0 - 10.0, 0.01 + rng.unit() * 3.0);
            let along = move |i: u64| Some(a0 + (i as f64 - origin as f64) * step);
            let block: Vec<f64> = (0..m * channels).map(|_| (rng.unit() * 200.0).round() - 100.0).collect();
            let runs = |chans: &[Chan]| -> Vec<Vec<Vec<super::Column>>> {
                chans
                    .iter()
                    .map(|c| c.runs(c.columns.len()).map(|r| c.columns.get(r).unwrap_or_default().to_vec()).collect())
                    .collect()
            };
            let (mut chans, mut acc) = (Vec::new(), Vec::new());
            Chan::reset(&mut chans, channels);
            let mut whole = Columns::new((grid, per_point), 300.0, (&mut chans, &mut acc), &along, (-1e9, 1e9));
            whole.add_samples(first, &block, channels, 0.5);
            whole.end_runs();
            let whole = runs(&chans);
            Chan::reset(&mut chans, channels);
            let mut one = Columns::new((grid, per_point), 300.0, (&mut chans, &mut acc), &along, (-1e9, 1e9));
            for (i, sample) in (first..).zip(block.chunks_exact(channels)) {
                for (c, x) in sample.iter().enumerate() {
                    one.add((i, i), c, (x * 0.5, x * 0.5, x * 0.5, 1.0));
                }
            }
            one.end_runs();
            let at = format!("{channels} channels, {m} samples from {first} on {grid:?}, per point {per_point}");
            assert_eq!(whole, runs(&chans), "{at}");
            // a column folds whole columns of the grid, all with their middles in one point; per point, never two
            // neighbouring columns in one point
            let w = grid.width.get();
            let point = |j: u64| along(grid.start(j) + w / 2).map(|a| (a + super::POINT_SLACK_PX).floor());
            for run in whole.iter().flatten() {
                for k in run {
                    let (a, b) = (grid.of(k.first), grid.of(k.last));
                    assert!((a..=b).all(|j| point(j) == point(a)) || !per_point && a == b, "{at}: {k:?} in one point");
                }
                if per_point {
                    for pair in run.windows(2) {
                        if let [x, y] = pair {
                            assert_ne!(point(grid.of(x.last)), point(grid.of(y.first)), "{at}: {x:?} {y:?} in one point");
                        }
                    }
                }
            }
            // the fold's mean is the samples' own: their sum over their count
            for (c, runs) in whole.iter().enumerate() {
                for k in runs.iter().flatten() {
                    let n = usize::try_from(k.last - k.first + 1).expect("a small column");
                    let from = usize::try_from(k.first - first).expect("in the block");
                    let sum: f64 = block.iter().skip(from * channels + c).step_by(channels).take(n).map(|x| x * 0.5).sum();
                    #[expect(clippy::cast_precision_loss, reason = "a small count")]
                    let mean = sum / n as f64;
                    assert!((k.mean - mean).abs() < 1e-9, "{at}: {k:?} mean {mean}");
                }
            }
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
