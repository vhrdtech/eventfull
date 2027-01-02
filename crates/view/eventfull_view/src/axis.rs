//! The time axis a view draws along: linear pieces of true time side by side, folded idle stretches between them.
//!
//! The axis has no direction: positions are points "along" it from its start edge, and a painter turns them into
//! x (time across) or y (time down) by [Orientation].

use eventfull_time::{AxisAnchor, Clock, FloatSecs, Moment, Rounding, Tick, TickSpan};
use shrink_wrap::prelude::*;

use crate::exact::{Grid, Instant};
use crate::spans::{Spans, gallop, within};
use crate::window::{Viewport, Window, WindowError};

/// The length along the axis a folded idle stretch takes, in points.
pub const FOLD_ALONG_PX: f64 = 22.0;
/// An idle stretch folds only when true time would draw it at least this long, in points: a shorter one saves
/// little room and hides its length.
pub const FOLD_MIN_PX: f64 = 2.0 * FOLD_ALONG_PX;
/// Folds take at most this share of the axis; the longest idle stretches fold first.
pub const FOLD_SHARE_MAX: f64 = 0.5;
/// Folds draw the true time left at most this many times as wide as the window would without folds.
pub const FOLD_STRETCH_MAX: f64 = 8.0;
/// Past [FOLD_MIN_PX], a fold closes over this many more points of its idle stretch in view.
///
/// Its band shrinks from the stretch's true length to [FOLD_ALONG_PX] as the stretch slides in, so panning never snaps
/// the scale.
pub const FOLD_RAMP_PX: f64 = 44.0;

/// How idle stretches fold (S4 folded): the knobs of [TimeAxis::with_folds], [FoldOptions::default] the design's.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoldOptions {
    /// Points a folded stretch takes, [FOLD_ALONG_PX].
    pub along_px: f64,
    /// Points of true time an idle stretch needs in view to start folding, [FOLD_MIN_PX].
    pub min_px: f64,
    /// Points more over which a fold closes, [FOLD_RAMP_PX]; 0 snaps.
    pub ramp_px: f64,
    /// The most of the axis folds take, [FOLD_SHARE_MAX].
    pub share_max: f64,
    /// How many times as wide folds may draw the true time left, [FOLD_STRETCH_MAX].
    pub stretch_max: f64,
}

impl Default for FoldOptions {
    fn default() -> Self {
        Self {
            along_px: FOLD_ALONG_PX,
            min_px: FOLD_MIN_PX,
            ramp_px: FOLD_RAMP_PX,
            share_max: FOLD_SHARE_MAX,
            stretch_max: FOLD_STRETCH_MAX,
        }
    }
}

impl FoldOptions {
    /// How closed a fold is whose idle stretch true time draws `px` long: 0 under `min_px`, rising linearly to 1
    /// over `ramp_px`.
    pub fn closed(&self, px: f64) -> f64 {
        if px < self.min_px {
            0.0
        } else if self.ramp_px <= 0.0 {
            1.0
        } else {
            ((px - self.min_px) / self.ramp_px).clamp(0.0, 1.0)
        }
    }
}

/// Which way time runs on screen (S1). The view model's layouts never use it; painters and the window's arrangement
/// map along and across by it. Saved in a layout; it has two values for good, so a newer layout cannot add one.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4, no_future_version)]
pub enum Orientation {
    /// Time runs left to right; along is x, across is y.
    #[default]
    Horizontal,
    /// Time runs top to bottom; along is y, across is x.
    Vertical,
}

/// How a view shows stretches where no track has data (S4, OQ7): session state in `ViewState`, not saved in a
/// view's layout.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum IdleMode {
    /// Each long idle stretch becomes a [FOLD_ALONG_PX] band with its length; time around it keeps one scale.
    #[default]
    Folded,
    /// Time stays proportional; the ruler offers a pill that skips the stretch.
    TrueTime,
}

/// Points a pan may move the view before [TimeAxis::pan_anchor] picks the next time: long enough never to
/// change within a drag, short enough to keep its distance from the window exact in an `f64`.
const PAN_ANCHOR_SPAN_PX: f64 = 1_048_576.0;

/// A stretch of true time drawn at one scale: `t0` to `t1` from the anchor over `along0` to `along1`.
#[derive(Debug, Clone, Copy)]
pub struct Piece {
    /// The time from the anchor at the piece's start.
    pub t0: FloatSecs,
    /// The time from the anchor at its end.
    pub t1: FloatSecs,
    /// Points along the axis at its start.
    pub along0: f64,
    /// Points along the axis at its end.
    pub along1: f64,
}

impl PartialEq for Piece {
    /// Equal times and points, as `f64` compares them.
    fn eq(&self, o: &Self) -> bool {
        (self.t0.get(), self.t1.get(), self.along0, self.along1) == (o.t0.get(), o.t1.get(), o.along0, o.along1)
    }
}

impl Piece {
    /// Points along the axis at `offset` from the anchor, on this piece's scale (also outside it).
    pub fn along(&self, offset: FloatSecs) -> f64 {
        self.along0 + (offset - self.t0).get() / (self.t1 - self.t0).get() * (self.along1 - self.along0)
    }

    /// The time from the anchor at `along`, on this piece's scale.
    pub fn offset_at(&self, along: f64) -> FloatSecs {
        self.t0 + FloatSecs::of((along - self.along0) / (self.along1 - self.along0) * (self.t1 - self.t0).get())
    }

    fn holds(&self, offset: FloatSecs) -> bool {
        offset.get() >= self.t0.get() && offset.get() <= self.t1.get()
    }
}

/// An idle stretch folded into a band: `t0` to `t1` from the anchor drawn over `along0` to `along1`.
#[derive(Debug, Clone, Copy)]
pub struct Fold {
    /// The whole idle stretch, also where it runs past the window: the band names its length.
    pub span: TickSpan,
    /// The time from the anchor where the idle stretch starts, held to the window.
    pub t0: FloatSecs,
    /// The time from the anchor where it ends, held to the window.
    pub t1: FloatSecs,
    /// Points along the axis at the band's start.
    pub along0: f64,
    /// Points along the axis at its end.
    pub along1: f64,
    /// How closed it is, 0 to 1: its band shrinks from the stretch's length in true time without folds at 0 to the
    /// fold's size at 1, and its pill fades in with it.
    pub closed: f64,
}

impl PartialEq for Fold {
    /// The same stretch, equal times and points, as `f64` compares them.
    fn eq(&self, o: &Self) -> bool {
        self.span == o.span
            && (self.t0.get(), self.t1.get(), self.along0, self.along1, self.closed)
                == (o.t0.get(), o.t1.get(), o.along0, o.along1, o.closed)
    }
}

/// A view's time axis: pieces of true time and folds, built from a [Window], the [Viewport]'s length and the idle
/// stretches (frame 12, OQ7).
///
/// Positions are [FloatSecs] from the anchor; exact times are [Instant]s on the clock's [Grid], for the ruler.
#[derive(Debug, Clone)]
pub struct TimeAxis {
    anchor: AxisAnchor,
    /// The clock's exact unit.
    grid: Grid,
    /// The anchor, exactly.
    anchor_at: Instant,
    len_px: f64,
    /// Seconds per point of true time: the window's span over the length without folds, so the scale never hangs
    /// on where the window sits (TL-64).
    s_per_px: f64,
    mode: IdleMode,
    pieces: Vec<Piece>,
    folds: Vec<Fold>,
    /// The stretches looked at while folding, kept for their room: a warm [Self::renew] allocates nothing.
    scratch: Vec<Candidate>,
}

impl PartialEq for TimeAxis {
    fn eq(&self, o: &Self) -> bool {
        (self.anchor, self.grid, self.anchor_at, self.len_px, self.s_per_px, self.mode)
            == (o.anchor, o.grid, o.anchor_at, o.len_px, o.s_per_px, o.mode)
            && self.pieces == o.pieces
            && self.folds == o.folds
    }
}

/// An idle stretch that may fold: `a` to `b` seconds from the anchor, held to the window, its whole span, then how
/// closed it folds and its band's length.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    a: f64,
    b: f64,
    span: TickSpan,
    closed: f64,
    band: f64,
}

/// Puts into `out` the idle stretches of `window` drawn at least `min_px` long at `per_s` points per second, held to
/// the window, with their whole span; not one covering the whole window.
fn foldable(clock: &Clock, window: &Window, (per_s, min_px): (f64, f64), idle: &Spans, out: &mut Vec<Candidate>) {
    out.clear();
    let (t0, t1) = (window.start().get(), window.end().get());
    let anchor = window.anchor();
    let at = |s: f64, r| anchor.tick_at(clock, FloatSecs::of(s), r);
    let (Some(lo), Some(hi)) = (at(t0, Rounding::Floor), at(t1, Rounding::Ceil)) else {
        return;
    };
    let spans = within(idle.as_slice(), lo, hi);
    let mut take = |s: &TickSpan| {
        let (Ok(a), Ok(b)) = (window.offset_of(clock, s.start()), window.offset_of(clock, s.end())) else {
            return;
        };
        let (a, b) = (a.get(), b.get());
        if (a <= t0 && b >= t1) || out.last().is_some_and(|l| l.span == *s) {
            return;
        }
        let (a, b) = (a.max(t0), b.min(t1));
        if (b - a) * per_s >= min_px {
            out.push(Candidate { a, b, span: *s, closed: 0.0, band: 0.0 });
        }
    };
    // a stretch min_px long holds one of the points every half of it
    let step_s = min_px.max(1.0) / 2.0 / per_s;
    let samples = (t1 - t0) / step_s + 1.0;
    if (spans.len() as f64) <= samples {
        spans.iter().for_each(take);
        return;
    }
    let mut i = 0;
    for k in 0..=samples as usize {
        let Some(t) = at(t0 + k as f64 * step_s, Rounding::Floor) else {
            continue;
        };
        i = gallop(spans, i, |s| s.end() <= t);
        if let Some(s) = spans.get(i).filter(|s| s.start() <= t) {
            take(s);
        }
    }
}

impl TimeAxis {
    /// The axis showing `window` of `clock` over `vp`, idle stretches folded as [FoldOptions::default] says. Refused
    /// for a clock whose exact unit passes `i128`.
    pub fn new(clock: &Clock, window: Window, vp: Viewport, idle: &Spans, mode: IdleMode) -> Result<Self, WindowError> {
        Self::with_folds(clock, window, vp, idle, mode, &FoldOptions::default())
    }

    /// The axis showing `window` of `clock` over `vp`. In [IdleMode::Folded], each `idle` stretch true time draws
    /// at least `o.min_px` long folds, the longest first. A fold closes as more of its stretch comes into view
    /// ([FoldOptions::closed]), so its band shrinks from the stretch's true length to `o.along_px` while the rest
    /// of the window stretches to fill the room it frees: the scale beside a fold moves with the pan, it never
    /// jumps. Folds take at most `o.share_max` of the axis and draw the true time left at most `o.stretch_max`
    /// times as wide as without folds: at either limit the last fold stays partly open, so a sliver of true time
    /// never fills the axis. A stretch covering the whole window never folds. Everything is a function of the
    /// window and the options: nothing eases by itself over time.
    ///
    /// The work does not grow with the number of idle stretches: the window's are found by bisection, and only
    /// those under points sampled every half `o.min_px` are looked at.
    pub fn with_folds(
        clock: &Clock,
        window: Window,
        vp: Viewport,
        idle: &Spans,
        mode: IdleMode,
        o: &FoldOptions,
    ) -> Result<Self, WindowError> {
        let s_per_px = window.span().get() / vp.len_px();
        let grid = Grid::of(clock).ok_or(WindowError::Overflow)?.for_zoom(s_per_px);
        let anchor = window.anchor();
        let mut axis = Self {
            anchor,
            grid,
            anchor_at: grid.tick(anchor.tick),
            len_px: vp.len_px(),
            s_per_px,
            mode,
            pieces: Vec::new(),
            folds: Vec::new(),
            scratch: Vec::new(),
        };
        axis.fill(clock, &window, idle, o);
        Ok(axis)
    }

    /// Makes this the axis [Self::new] gives, keeping its room: once warm it allocates nothing.
    ///
    /// # Errors
    ///
    /// As [Self::new]; this axis is left as it was.
    pub fn renew(&mut self, clock: &Clock, window: Window, vp: Viewport, idle: &Spans, mode: IdleMode) -> Result<(), WindowError> {
        let s_per_px = window.span().get() / vp.len_px();
        let grid = Grid::of(clock).ok_or(WindowError::Overflow)?.for_zoom(s_per_px);
        let anchor = window.anchor();
        self.anchor = anchor;
        self.grid = grid;
        self.anchor_at = grid.tick(anchor.tick);
        self.len_px = vp.len_px();
        self.s_per_px = s_per_px;
        self.mode = mode;
        self.fill(clock, &window, idle, &FoldOptions::default());
        Ok(())
    }

    /// Lays the pieces and folds out over the length and scale already set.
    fn fill(&mut self, clock: &Clock, window: &Window, idle: &Spans, o: &FoldOptions) {
        let (t0, t1, len) = (window.start().get(), window.end().get(), self.len_px);
        let piece = |t0, t1, along0, along1| Piece { t0: FloatSecs::of(t0), t1: FloatSecs::of(t1), along0, along1 };
        self.pieces.clear();
        self.folds.clear();
        self.scratch.clear();
        if self.mode == IdleMode::TrueTime || idle.is_empty() || !self.fold(clock, window, idle, o) {
            self.pieces.push(piece(t0, t1, 0.0, len));
            return;
        }
        let (room, rest_s) = self.scratch.iter().fold((len, window.span().get()), |(r, s), c| (r - c.band, s - (c.b - c.a)));
        let scale = room / rest_s;
        let (mut t, mut along) = (t0, 0.0);
        for c in &self.scratch {
            if c.a > t {
                let end = along + (c.a - t) * scale;
                self.pieces.push(piece(t, c.a, along, end));
                along = end;
            }
            self.folds.push(Fold {
                span: c.span,
                t0: FloatSecs::of(c.a),
                t1: FloatSecs::of(c.b),
                along0: along,
                along1: along + c.band,
                closed: c.closed,
            });
            along += c.band;
            t = c.b;
        }
        if t1 > t {
            self.pieces.push(piece(t, t1, along, len));
        }
        self.s_per_px = rest_s / room;
    }

    /// Picks the folds of `idle` into the scratch, in order of time, each with how closed it is and its band;
    /// whether any folds.
    fn fold(&mut self, clock: &Clock, window: &Window, idle: &Spans, o: &FoldOptions) -> bool {
        let len = self.len_px;
        let per_s = len / window.span().get();
        let kept = &mut self.scratch;
        foldable(clock, window, (per_s, o.min_px), idle, kept);
        kept.sort_by(|x, y| (y.b - y.a).total_cmp(&(x.b - x.a)));
        // the room and the true time left beside the folds so far, each band as long as it is closed
        let (mut room, mut rest_s, mut taken) = (len, window.span().get(), 0.0);
        let (budget, most) = (len * o.share_max, o.stretch_max * per_s);
        for c in kept.iter_mut() {
            let (d, true_px) = (c.b - c.a, (c.b - c.a) * per_s);
            // a band shrinks from `true_px` at 0 to `along_px` at 1; one no shorter saves nothing
            let gain = true_px - o.along_px;
            if gain <= 0.0 || rest_s - d <= 0.0 {
                continue;
            }
            let mut k = o.closed(true_px).min((budget - taken) / o.along_px.max(f64::MIN_POSITIVE));
            // the true time left, (room - band) over (rest - d), stays within the stretch limit
            k = k.min((most * (rest_s - d) - room + true_px) / gain);
            if k <= 0.0 {
                continue;
            }
            c.closed = k;
            c.band = true_px - k * gain;
            room -= c.band;
            rest_s -= d;
            taken += k * o.along_px;
        }
        kept.retain(|c| c.closed > 0.0);
        kept.sort_by(|x, y| x.a.total_cmp(&y.a));
        !kept.is_empty()
    }

    /// The anchor time counts from.
    pub fn anchor(&self) -> AxisAnchor {
        self.anchor
    }

    /// The axis' length in points.
    pub fn len_px(&self) -> f64 {
        self.len_px
    }

    /// How idle time is shown.
    pub fn mode(&self) -> IdleMode {
        self.mode
    }

    /// The stretches of true time, in order; at least one.
    pub fn pieces(&self) -> &[Piece] {
        &self.pieces
    }

    /// The folded idle stretches, in order.
    pub fn folds(&self) -> &[Fold] {
        &self.folds
    }

    /// The time from the anchor at the axis' start edge.
    pub fn start(&self) -> FloatSecs {
        let p = self.pieces.first().map_or(f64::MAX, |p| p.t0.get());
        let f = self.folds.first().map_or(f64::MAX, |f| f.t0.get());
        FloatSecs::of(p.min(f))
    }

    /// The time from the anchor at the axis' end edge.
    pub fn end(&self) -> FloatSecs {
        let p = self.pieces.last().map_or(f64::MIN, |p| p.t1.get());
        let f = self.folds.last().map_or(f64::MIN, |f| f.t1.get());
        FloatSecs::of(p.max(f))
    }

    /// Seconds per point of true time, the same on every piece.
    pub fn s_per_px(&self) -> f64 {
        self.s_per_px
    }

    /// Points along the axis of a time near the window that stays put while the view pans: a pan moves it with the
    /// ticks. Painters round lines relative to it, so a comb moves as one, by whole pixels.
    ///
    /// The time is the window's start rounded to the nearest power of two seconds spanning at least
    /// 2^20 points: a window starting on a round time sits half that span from the next change, and
    /// the anchor's distance from the window stays exact.
    pub fn pan_anchor(&self) -> f64 {
        let Some(p) = self.pieces.first() else { return 0.0 };
        let step_s = (self.s_per_px * PAN_ANCHOR_SPAN_PX).log2().ceil().exp2();
        if !step_s.is_finite() || step_s <= 0.0 {
            return 0.0;
        }
        p.along(FloatSecs::of((self.start().get() / step_s).round() * step_s))
    }

    /// Points along the axis at `offset` from the anchor; `None` outside the axis or inside a fold.
    pub fn along_at(&self, offset: FloatSecs) -> Option<f64> {
        self.pieces.iter().find(|p| p.holds(offset)).map(|p| p.along(offset))
    }

    /// Points along the axis at `offset`, held to the axis: a time inside a fold is drawn across its band in
    /// proportion.
    pub fn along_clamped(&self, offset: FloatSecs) -> f64 {
        if let Some(a) = self.along_at(offset) {
            return a;
        }
        let s = offset.get();
        if let Some(f) = self.folds.iter().find(|f| s >= f.t0.get() && s <= f.t1.get()) {
            return f.along0 + (s - f.t0.get()) / (f.t1 - f.t0).get() * (f.along1 - f.along0);
        }
        if s < self.start().get() { 0.0 } else { self.len_px }
    }

    /// The time from the anchor at `along`; inside a fold, the fold's start.
    pub fn offset_at(&self, along: f64) -> FloatSecs {
        if let Some(f) = self.folds.iter().find(|f| along >= f.along0 && along < f.along1) {
            return f.t0;
        }
        let p = self.pieces.iter().find(|p| along <= p.along1).or(self.pieces.last());
        p.map_or(self.start(), |p| p.offset_at(along))
    }

    /// The time from the anchor at `along`; inside a fold, the time across its band in proportion, as
    /// [Self::along_clamped] draws it.
    pub fn offset_through(&self, along: f64) -> FloatSecs {
        match self.folds.iter().find(|f| along >= f.along0 && along < f.along1) {
            Some(f) => f.t0 + FloatSecs::of((along - f.along0) / (f.along1 - f.along0) * (f.t1 - f.t0).get()),
            None => self.offset_at(along),
        }
    }

    /// The fold whose band holds `along`.
    pub fn fold_at(&self, along: f64) -> Option<&Fold> {
        self.folds.iter().find(|f| along >= f.along0 && along < f.along1)
    }

    /// The time from the anchor to tick `t` of `clock`, the axis' clock.
    pub fn offset_of(&self, clock: &Clock, t: Tick) -> Option<FloatSecs> {
        self.anchor.offset_of(clock, t)
    }

    /// The time from the anchor to the exact place `m` of `clock`, the axis' clock (TL-396).
    pub fn offset_of_moment(&self, clock: &Clock, m: Moment) -> Option<FloatSecs> {
        crate::moments::offset_of(self.anchor, clock, m)
    }

    /// The place of `clock`, the axis' clock, at `offset` from the anchor, as fine as the float tells (TL-396); None for
    /// another clock, and past the clock's ticks.
    pub fn moment_at(&self, clock: &Clock, offset: FloatSecs) -> Option<Moment> {
        crate::moments::moment_at(self.anchor, clock, offset)
    }

    /// The clock's exact unit.
    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    /// The anchor as an exact instant.
    pub fn anchor_instant(&self) -> Instant {
        self.anchor_at
    }

    /// The instant `offset` from the anchor, rounded down to the grid's unit.
    pub fn instant_floor(&self, offset: FloatSecs) -> Instant {
        self.grid.offset(self.anchor_at, offset, false)
    }

    /// The instant `offset` from the anchor, rounded up to the grid's unit.
    pub fn instant_ceil(&self, offset: FloatSecs) -> Instant {
        self.grid.offset(self.anchor_at, offset, true)
    }

    /// The time from the anchor at instant `t`.
    pub fn offset_of_instant(&self, t: Instant) -> FloatSecs {
        self.grid.between(t, self.anchor_at)
    }
}
