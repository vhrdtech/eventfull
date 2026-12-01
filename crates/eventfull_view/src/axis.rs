//! The time axis a view draws along: linear pieces of true time side by side, folded idle stretches between them.
//!
//! The axis has no direction: positions are points "along" it from its start edge, and a painter turns them into
//! x (time across) or y (time down) by [Orientation].

use eventfull_time::{AxisAnchor, Clock, Rounding, Tick, TickSpan};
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

/// A stretch of true time drawn at one scale: `t0_s` to `t1_s` seconds from the anchor over `along0` to `along1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    /// Seconds from the anchor at the piece's start.
    pub t0_s: f64,
    /// Seconds from the anchor at its end.
    pub t1_s: f64,
    /// Points along the axis at its start.
    pub along0: f64,
    /// Points along the axis at its end.
    pub along1: f64,
}

impl Piece {
    /// Points along the axis at `s` seconds from the anchor, on this piece's scale (also outside it).
    pub fn along(&self, s: f64) -> f64 {
        self.along0 + (s - self.t0_s) / (self.t1_s - self.t0_s) * (self.along1 - self.along0)
    }

    /// Seconds from the anchor at `along`, on this piece's scale.
    pub fn seconds(&self, along: f64) -> f64 {
        self.t0_s + (along - self.along0) / (self.along1 - self.along0) * (self.t1_s - self.t0_s)
    }

    fn holds(&self, s: f64) -> bool {
        s >= self.t0_s && s <= self.t1_s
    }
}

/// An idle stretch folded into a band: `t0_s` to `t1_s` seconds from the anchor drawn over `along0` to `along1`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Fold {
    /// The whole idle stretch, also where it runs past the window: the band names its length.
    pub span: TickSpan,
    /// Seconds from the anchor where the idle stretch starts, held to the window.
    pub t0_s: f64,
    /// Seconds from the anchor where it ends, held to the window.
    pub t1_s: f64,
    /// Points along the axis at the band's start.
    pub along0: f64,
    /// Points along the axis at its end.
    pub along1: f64,
    /// How closed it is, 0 to 1: its band shrinks from the stretch's length in true time without folds at 0 to the
    /// fold's size at 1, and its pill fades in with it.
    pub closed: f64,
}

/// A view's time axis: pieces of true time and folds, built from a [Window], the [Viewport]'s length and the idle
/// stretches (frame 12, OQ7).
///
/// Positions are f64 seconds from the anchor; exact times are [Instant]s on the clock's [Grid], for the ruler.
#[derive(Debug, Clone, PartialEq)]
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
}

/// The idle stretches of `window` drawn at least `min_px` long at `per_s` points per second, held to the
/// window, with their whole span; not one covering the whole window.
fn foldable(clock: &Clock, window: &Window, per_s: f64, min_px: f64, idle: &Spans) -> Vec<(f64, f64, TickSpan)> {
    let (t0, t1) = (window.start_s(), window.end_s());
    let anchor = window.anchor();
    let (Some(lo), Some(hi)) = (anchor.tick_at(clock, t0, Rounding::Floor), anchor.tick_at(clock, t1, Rounding::Ceil)) else {
        return Vec::new();
    };
    let spans = within(idle.as_slice(), lo, hi);
    let mut out: Vec<(f64, f64, TickSpan)> = Vec::new();
    let mut take = |s: &TickSpan| {
        let (Ok(a), Ok(b)) = (window.seconds_of(clock, s.start()), window.seconds_of(clock, s.end())) else {
            return;
        };
        if (a <= t0 && b >= t1) || out.last().is_some_and(|l| l.2 == *s) {
            return;
        }
        let (a, b) = (a.max(t0), b.min(t1));
        if (b - a) * per_s >= min_px {
            out.push((a, b, *s));
        }
    };
    // a stretch min_px long holds one of the points every half of it
    let step_s = min_px.max(1.0) / 2.0 / per_s;
    let samples = (t1 - t0) / step_s + 1.0;
    if (spans.len() as f64) <= samples {
        spans.iter().for_each(take);
        return out;
    }
    let mut i = 0;
    for k in 0..=samples as usize {
        let Some(t) = anchor.tick_at(clock, t0 + k as f64 * step_s, Rounding::Floor) else {
            continue;
        };
        i = gallop(spans, i, |s| s.end() <= t);
        if let Some(s) = spans.get(i).filter(|s| s.start() <= t) {
            take(s);
        }
    }
    out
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
        let anchor = window.anchor();
        let grid = Grid::of(clock).ok_or(WindowError::Overflow)?;
        let (t0, t1, len) = (window.start_s(), window.end_s(), vp.len_px());
        let mut axis = Self {
            anchor,
            grid,
            anchor_at: grid.tick(anchor.tick),
            len_px: len,
            s_per_px: window.span_s() / len,
            mode,
            pieces: vec![Piece { t0_s: t0, t1_s: t1, along0: 0.0, along1: len }],
            folds: Vec::new(),
        };
        if mode == IdleMode::TrueTime {
            return Ok(axis);
        }
        let per_s = len / window.span_s();
        let mut kept = foldable(clock, &window, per_s, o.min_px, idle);
        kept.sort_by(|x, y| (y.1 - y.0).total_cmp(&(x.1 - x.0)));
        // the room and the true time left beside the folds so far, each band as long as it is closed
        let (mut room, mut rest_s, mut taken) = (len, window.span_s(), 0.0);
        let (budget, most) = (len * o.share_max, o.stretch_max * per_s);
        let mut closed: Vec<(f64, f64, TickSpan, f64, f64)> = Vec::new();
        for (a, b, span) in kept {
            let (d, true_px) = (b - a, (b - a) * per_s);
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
            let band = true_px - k * gain;
            room -= band;
            rest_s -= d;
            taken += k * o.along_px;
            closed.push((a, b, span, k, band));
        }
        if closed.is_empty() {
            return Ok(axis);
        }
        closed.sort_by(|x, y| x.0.total_cmp(&y.0));
        let scale = room / rest_s;
        let (mut pieces, mut folds) = (Vec::new(), Vec::new());
        let (mut t, mut along) = (t0, 0.0);
        for (a, b, span, k, band) in closed {
            if a > t {
                let end = along + (a - t) * scale;
                pieces.push(Piece { t0_s: t, t1_s: a, along0: along, along1: end });
                along = end;
            }
            folds.push(Fold {
                span,
                t0_s: a,
                t1_s: b,
                along0: along,
                along1: along + band,
                closed: k,
            });
            along += band;
            t = b;
        }
        if t1 > t {
            pieces.push(Piece { t0_s: t, t1_s: t1, along0: along, along1: len });
        }
        axis.pieces = pieces;
        axis.folds = folds;
        axis.s_per_px = rest_s / room;
        Ok(axis)
    }

    /// Makes this the axis [Self::new] gives, keeping its room: with no idle stretch to fold it allocates nothing.
    ///
    /// # Errors
    ///
    /// As [Self::new]; this axis is left as it was.
    pub fn renew(&mut self, clock: &Clock, window: Window, vp: Viewport, idle: &Spans, mode: IdleMode) -> Result<(), WindowError> {
        if !idle.is_empty() && mode == IdleMode::Folded {
            *self = Self::new(clock, window, vp, idle, mode)?;
            return Ok(());
        }
        let anchor = window.anchor();
        let grid = Grid::of(clock).ok_or(WindowError::Overflow)?;
        let len = vp.len_px();
        self.anchor = anchor;
        self.grid = grid;
        self.anchor_at = grid.tick(anchor.tick);
        self.len_px = len;
        self.s_per_px = window.span_s() / len;
        self.mode = mode;
        self.pieces.clear();
        self.pieces.push(Piece {
            t0_s: window.start_s(),
            t1_s: window.end_s(),
            along0: 0.0,
            along1: len,
        });
        self.folds.clear();
        Ok(())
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

    /// Seconds from the anchor at the axis' start edge.
    pub fn start_s(&self) -> f64 {
        let p = self.pieces.first().map_or(f64::MAX, |p| p.t0_s);
        let f = self.folds.first().map_or(f64::MAX, |f| f.t0_s);
        p.min(f)
    }

    /// Seconds from the anchor at the axis' end edge.
    pub fn end_s(&self) -> f64 {
        let p = self.pieces.last().map_or(f64::MIN, |p| p.t1_s);
        let f = self.folds.last().map_or(f64::MIN, |f| f.t1_s);
        p.max(f)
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
        p.along((self.start_s() / step_s).round() * step_s)
    }

    /// Points along the axis at `s` seconds from the anchor; `None` outside the axis or inside a fold.
    pub fn along_at(&self, s: f64) -> Option<f64> {
        self.pieces.iter().find(|p| p.holds(s)).map(|p| p.along(s))
    }

    /// Points along the axis at `s`, held to the axis: a time inside a fold is drawn across its band in proportion.
    pub fn along_clamped(&self, s: f64) -> f64 {
        if let Some(a) = self.along_at(s) {
            return a;
        }
        if let Some(f) = self.folds.iter().find(|f| s >= f.t0_s && s <= f.t1_s) {
            return f.along0 + (s - f.t0_s) / (f.t1_s - f.t0_s) * (f.along1 - f.along0);
        }
        if s < self.start_s() { 0.0 } else { self.len_px }
    }

    /// Seconds from the anchor at `along`; inside a fold, the fold's start.
    pub fn seconds_at(&self, along: f64) -> f64 {
        if let Some(f) = self.folds.iter().find(|f| along >= f.along0 && along < f.along1) {
            return f.t0_s;
        }
        let p = self.pieces.iter().find(|p| along <= p.along1).or(self.pieces.last());
        p.map_or(self.start_s(), |p| p.seconds(along))
    }

    /// Seconds from the anchor to tick `t` of `clock`, the axis' clock.
    pub fn seconds_of(&self, clock: &Clock, t: Tick) -> Option<f64> {
        self.anchor.seconds(clock, t)
    }

    /// The clock's exact unit.
    pub fn grid(&self) -> &Grid {
        &self.grid
    }

    /// The anchor as an exact instant.
    pub fn anchor_instant(&self) -> Instant {
        self.anchor_at
    }

    /// The instant `s` seconds from the anchor, rounded down to the grid's unit.
    pub fn instant_floor(&self, s: f64) -> Instant {
        self.grid.offset(self.anchor_at, s, false)
    }

    /// The instant `s` seconds from the anchor, rounded up to the grid's unit.
    pub fn instant_ceil(&self, s: f64) -> Instant {
        self.grid.offset(self.anchor_at, s, true)
    }

    /// Seconds from the anchor at instant `t`.
    pub fn seconds_of_instant(&self, t: Instant) -> f64 {
        self.grid.seconds(t, self.anchor_at)
    }
}
