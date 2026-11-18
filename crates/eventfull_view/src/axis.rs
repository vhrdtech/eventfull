//! The time axis a view draws along: linear pieces of true time side by side, folded idle stretches between them.
//!
//! The axis has no direction: positions are points "along" it from its start edge, and a painter turns them into
//! x (time across) or y (time down) by [Orientation].

use eventfull_time::{AxisAnchor, Clock, Tick, TickSpan};

use crate::window::{Viewport, Window, WindowError};

/// The length along the axis a folded idle stretch takes, in points.
pub const FOLD_ALONG_PX: f64 = 22.0;
/// An idle stretch folds only when true time would draw it at least this long, in points: a shorter one saves
/// little room and hides its length.
pub const FOLD_MIN_PX: f64 = 2.0 * FOLD_ALONG_PX;
/// Folds take at most this share of the axis; the longest idle stretches fold first.
pub const FOLD_SHARE_MAX: f64 = 0.5;

/// Which way time runs on screen. The view model never uses it; painters and the widget map along and across by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Orientation {
    /// Time runs left to right; along is x, across is y.
    #[default]
    Horizontal,
    /// Time runs top to bottom; along is y, across is x.
    Vertical,
}

/// How a view shows stretches where no track has data (S4, OQ7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum IdleMode {
    /// Each long idle stretch becomes a [FOLD_ALONG_PX] band with its length; time around it keeps one scale.
    #[default]
    Folded,
    /// Time stays proportional; the ruler offers a pill that skips the stretch.
    TrueTime,
}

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
    /// Seconds from the anchor where the idle stretch starts.
    pub t0_s: f64,
    /// Seconds from the anchor where it ends.
    pub t1_s: f64,
    /// Points along the axis at the band's start.
    pub along0: f64,
    /// Points along the axis at its end.
    pub along1: f64,
}

/// A view's time axis: pieces of true time and folds, built from a [Window], the [Viewport]'s length and the idle
/// stretches (frame 12, OQ7).
#[derive(Debug, Clone, PartialEq)]
pub struct TimeAxis {
    anchor: AxisAnchor,
    /// Whole nanoseconds from the clock's origin to the anchor, rounded down.
    anchor_ns: i128,
    /// What the anchor lies past `anchor_ns`, in seconds: below one nanosecond.
    anchor_frac_s: f64,
    len_px: f64,
    mode: IdleMode,
    pieces: Vec<Piece>,
    folds: Vec<Fold>,
}

impl TimeAxis {
    /// The axis showing `window` of `clock` over `vp`. In [IdleMode::Folded], the `idle` stretches drawn at least
    /// [FOLD_MIN_PX] long fold, the longest first, up to [FOLD_SHARE_MAX] of the axis.
    pub fn new(clock: &Clock, window: Window, vp: Viewport, idle: &[TickSpan], mode: IdleMode) -> Result<TimeAxis, WindowError> {
        let anchor = window.anchor();
        let (anchor_ns, anchor_frac_s) = tick_ns(clock, anchor.tick).ok_or(WindowError::Overflow)?;
        let (t0, t1, len) = (window.start_s(), window.end_s(), vp.len_px());
        let mut axis = TimeAxis {
            anchor,
            anchor_ns,
            anchor_frac_s,
            len_px: len,
            mode,
            pieces: vec![Piece { t0_s: t0, t1_s: t1, along0: 0.0, along1: len }],
            folds: Vec::new(),
        };
        if mode == IdleMode::TrueTime {
            return Ok(axis);
        }
        let per_s = len / window.span_s();
        let mut stretches: Vec<(f64, f64)> = Vec::new();
        for s in idle {
            let (Ok(a), Ok(b)) = (window.seconds_of(clock, s.start()), window.seconds_of(clock, s.end())) else {
                continue;
            };
            let (a, b) = (a.max(t0), b.min(t1));
            if (b - a) * per_s >= FOLD_MIN_PX {
                stretches.push((a, b));
            }
        }
        stretches.sort_by(|x, y| (y.1 - y.0).total_cmp(&(x.1 - x.0)));
        let most = ((len * FOLD_SHARE_MAX) / FOLD_ALONG_PX).floor() as usize;
        let mut kept: Vec<(f64, f64)> = Vec::new();
        for s in stretches {
            if kept.len() >= most {
                break;
            }
            if kept.iter().all(|k| s.1 <= k.0 || s.0 >= k.1) {
                kept.push(s);
            }
        }
        if kept.is_empty() {
            return Ok(axis);
        }
        kept.sort_by(|x, y| x.0.total_cmp(&y.0));
        let folded_s: f64 = kept.iter().map(|k| k.1 - k.0).sum();
        let scale = (len - kept.len() as f64 * FOLD_ALONG_PX) / (window.span_s() - folded_s);
        let (mut pieces, mut folds) = (Vec::new(), Vec::new());
        let (mut t, mut along) = (t0, 0.0);
        for (a, b) in kept {
            if a > t {
                let end = along + (a - t) * scale;
                pieces.push(Piece { t0_s: t, t1_s: a, along0: along, along1: end });
                along = end;
            }
            folds.push(Fold { t0_s: a, t1_s: b, along0: along, along1: along + FOLD_ALONG_PX });
            along += FOLD_ALONG_PX;
            t = b;
        }
        if t1 > t {
            pieces.push(Piece { t0_s: t, t1_s: t1, along0: along, along1: len });
        }
        axis.pieces = pieces;
        axis.folds = folds;
        Ok(axis)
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

    /// The stretches of true time, in order; at least one unless folds take the whole window.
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
        self.pieces.first().map_or(f64::MAX, |p| (p.t1_s - p.t0_s) / (p.along1 - p.along0))
    }

    /// Points along the axis at `s` seconds from the anchor; `None` outside the axis or inside a fold.
    pub fn along_at(&self, s: f64) -> Option<f64> {
        self.pieces.iter().find(|p| p.holds(s)).map(|p| p.along(s))
    }

    /// Points along the axis at `s`, held to the axis: a time inside a fold is drawn at the fold's middle.
    pub fn along_clamped(&self, s: f64) -> f64 {
        if let Some(a) = self.along_at(s) {
            return a;
        }
        if let Some(f) = self.folds.iter().find(|f| s >= f.t0_s && s <= f.t1_s) {
            return (f.along0 + f.along1) / 2.0;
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

    /// Nanoseconds from the clock's origin at `s` seconds from the anchor, rounded down.
    pub fn ns_floor(&self, s: f64) -> i128 {
        self.anchor_ns + ((s + self.anchor_frac_s) * 1e9).floor() as i128
    }

    /// Nanoseconds from the clock's origin at `s` seconds from the anchor, rounded up.
    pub fn ns_ceil(&self, s: f64) -> i128 {
        self.anchor_ns + ((s + self.anchor_frac_s) * 1e9).ceil() as i128
    }

    /// Seconds from the anchor at `ns` nanoseconds from the clock's origin.
    pub fn seconds_of_ns(&self, ns: i128) -> f64 {
        (ns - self.anchor_ns) as f64 * 1e-9 - self.anchor_frac_s
    }
}

/// Whole nanoseconds from `clock`'s origin to `t`, rounded down, and the rest in seconds; `None` past `i128`.
pub fn tick_ns(clock: &Clock, t: Tick) -> Option<(i128, f64)> {
    let (num, den) = clock.ticks_per_second().parts();
    let x = i128::from(t.0).checked_mul(i128::from(den))?.checked_mul(1_000_000_000)?;
    let num = i128::from(num);
    Some((x.div_euclid(num), x.rem_euclid(num) as f64 / num as f64 * 1e-9))
}
