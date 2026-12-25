//! The view's coordinate: f64 seconds from an anchor tick on a reference clock, and the f64 affine that draws a map
//! segment in it.

use exact_units::units::Second;
use exact_units::{Fixed, MaybeNan, Rounding, prefix::One};

use crate::clock::{Clock, ClockKey};
use crate::map::MapSegment;
use crate::tick::{Tick, TickSpan};

/// Seconds in an `f64` that keeps NaN as `f64` does: positions and lengths on a view's axis and a player's clock.
pub type FloatSecs = Fixed<Second, One, f64, MaybeNan>;

/// How far the anchor may sit from the visible window, in visible spans, before [AxisAnchor::rebased] moves it.
pub const ANCHOR_DISTANCE_SPANS_MAX: i128 = 1_000_000;

/// The origin of a view's axis: a tick on its reference clock. Drawing needs floats; the anchor keeps them precise.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct AxisAnchor {
    /// The reference clock.
    pub clock: ClockKey,
    /// Axis 0 on it.
    pub tick: Tick,
}

/// `x = x0 + (a - a0) · per_tick` seconds from an anchor, for ticks `a` of a track's clock.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine {
    /// The source tick the offset is counted from.
    pub a0: Tick,
    /// Seconds from the anchor at `a0`.
    pub x0: f64,
    /// Seconds per source tick.
    pub per_tick: f64,
}

impl Affine {
    /// Seconds from the anchor at `a`.
    #[expect(clippy::cast_precision_loss, reason = "drawing coordinates are f64 by design")]
    pub fn x(&self, a: Tick) -> f64 {
        let d = i128::from(a.0) - i128::from(self.a0.0);
        self.x0 + d as f64 * self.per_tick
    }
}

impl AxisAnchor {
    /// Axis 0 at `tick` of `clock`.
    pub fn new(clock: ClockKey, tick: Tick) -> Self {
        Self { clock, tick }
    }

    /// The time from the anchor to `t` of the reference clock `clock`; `None` for another clock than the anchor's.
    pub fn offset_of(&self, clock: &Clock, t: Tick) -> Option<FloatSecs> {
        Some(FloatSecs::of(self.same_clock(clock)?.x(t)))
    }

    /// The tick of `clock` at `offset` from the anchor, rounded by `r`; `None` for another clock, a value that is
    /// not finite, or one past `i64`.
    pub fn tick_at(&self, clock: &Clock, offset: FloatSecs, r: Rounding) -> Option<Tick> {
        if clock.key() != self.clock {
            return None;
        }
        let (num, den) = clock.ticks_per_second()?.parts();
        let d = round_f64(offset.get() * ratio_f64(num, den), r)?;
        self.tick.checked_add(crate::Ticks(d))
    }

    /// The affine drawing ticks of the reference clock itself.
    pub fn same_clock(&self, clock: &Clock) -> Option<Affine> {
        if clock.key() != self.clock {
            return None;
        }
        let (num, den) = clock.ticks_per_second()?.parts();
        Some(Affine { a0: self.tick, x0: 0.0, per_tick: ratio_f64(den, num) })
    }

    /// The affine drawing source ticks of `seg`, a segment of a map from a track's clock to the reference clock
    /// `clock`: `x0` is worked out exactly before the one rounding to f64. `None` for another clock.
    #[expect(clippy::cast_precision_loss, reason = "drawing coordinates are f64 by design")]
    pub fn affine(&self, clock: &Clock, seg: &MapSegment) -> Option<Affine> {
        if clock.key() != self.clock {
            return None;
        }
        let (rn, rd) = clock.ticks_per_second()?.parts();
        let (sn, sd) = seg.slope().parts();
        let d = i128::from(seg.b0().0) - i128::from(self.tick.0);
        Some(Affine {
            a0: seg.a0(),
            x0: d as f64 * ratio_f64(rd, rn),
            per_tick: ratio_f64(sn, sd) * ratio_f64(rd, rn),
        })
    }

    /// The anchor to draw `visible` with: this one, or the start of `visible` when this one is more than
    /// [ANCHOR_DISTANCE_SPANS_MAX] visible spans away, so f64 offsets keep their precision at any zoom.
    pub fn rebased(&self, visible: TickSpan) -> Self {
        let span = (i128::from(visible.end().0) - i128::from(visible.start().0)).max(1);
        let distance = (i128::from(visible.start().0) - i128::from(self.tick.0)).abs();
        if distance > span.saturating_mul(ANCHOR_DISTANCE_SPANS_MAX) {
            Self::new(self.clock, visible.start())
        } else {
            *self
        }
    }
}

#[expect(clippy::cast_precision_loss, reason = "drawing coordinates are f64 by design")]
fn ratio_f64(num: u64, den: u64) -> f64 {
    num as f64 / den as f64
}

/// `x` rounded by `r` to an `i64`, without `std`'s float rounding; `None` for a value that is not finite or past `i64`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    reason = "x is checked to lie inside i64 first; the cast truncates toward zero, then the rounding is applied"
)]
fn round_f64(x: f64, r: Rounding) -> Option<i64> {
    // 2^63, exact in f64
    const LIMIT: f64 = -(i64::MIN as f64);
    if !x.is_finite() || x >= LIMIT || x < -LIMIT {
        return None;
    }
    let t = x as i64;
    let frac = x - t as f64;
    if frac == 0.0 {
        return Some(t);
    }
    let up = match r {
        Rounding::Floor => frac < 0.0,
        Rounding::Ceil => frac > 0.0,
        Rounding::Truncate => false,
        Rounding::NearestEven | Rounding::NearestAway | Rounding::NearestCeil => {
            let a = frac.abs();
            if a == 0.5 {
                match r {
                    Rounding::NearestEven => t % 2 != 0,
                    Rounding::NearestAway => true,
                    _ => frac > 0.0,
                }
            } else {
                a > 0.5
            }
        }
    };
    // `up` moves one step away from t in the direction of frac, except Floor which steps down
    if !up {
        return Some(t);
    }
    match r {
        Rounding::Floor => t.checked_sub(1),
        Rounding::Ceil => t.checked_add(1),
        _ if frac > 0.0 => t.checked_add(1),
        _ => t.checked_sub(1),
    }
}

#[cfg(test)]
mod tests {
    use alloc::borrow::ToOwned;

    use exact_units::{Magnitude, Ratio64};

    use super::*;
    use crate::clock::{ClockOrigin, Rate};

    fn ns() -> Clock {
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, Rate::new(Magnitude::pow10(9)), "host".to_owned()).expect("valid")
    }

    #[test]
    fn round_f64_modes() {
        assert_eq!(round_f64(2.5, Rounding::NearestEven), Some(2));
        assert_eq!(round_f64(3.5, Rounding::NearestEven), Some(4));
        assert_eq!(round_f64(-2.5, Rounding::NearestAway), Some(-3));
        assert_eq!(round_f64(-2.5, Rounding::NearestCeil), Some(-2));
        assert_eq!(round_f64(-2.2, Rounding::Floor), Some(-3));
        assert_eq!(round_f64(-2.2, Rounding::Ceil), Some(-2));
        assert_eq!(round_f64(2.2, Rounding::Ceil), Some(3));
        assert_eq!(round_f64(-2.7, Rounding::Truncate), Some(-2));
        assert_eq!(round_f64(f64::NAN, Rounding::Floor), None);
        assert_eq!(round_f64(1e19, Rounding::Floor), None);
    }

    #[test]
    fn picosecond_zoom_an_hour_in_keeps_precision() {
        let ps =
            Clock::with_tick_resolution(ClockKey(2), ClockOrigin::Free, Rate::new(Magnitude::pow10(12)), "ps".to_owned()).expect("valid");
        let anchor = AxisAnchor::new(ClockKey(2), Tick(0));
        let hour = 3_600 * 1_000_000_000_000_i64;
        let visible = TickSpan::new(Tick(hour), Tick(hour + 10)).expect("ordered");
        let a = anchor.rebased(visible);
        assert_eq!(a.tick, Tick(hour), "moved to the window");
        assert!(a.offset_of(&ps, Tick(hour + 3)).is_some_and(|x| (x.get() - 3e-12).abs() < 1e-24));
        assert_eq!(a.tick_at(&ps, FloatSecs::of(3e-12), Rounding::NearestEven), Some(Tick(hour + 3)));
        assert_eq!(a.rebased(visible), a, "stays while the window is near");
        assert!(a.offset_of(&ns(), Tick(0)).is_none(), "another clock");
    }

    #[test]
    fn a_segment_draws_through_its_affine() {
        // a 48 kHz sample clock mapped to ns: 62500/3 ns per sample, sample 0 at 1 s
        let seg = MapSegment::new(Tick(0), None, Tick(1_000_000_000), Ratio64::new(62_500, 3).expect("non-zero"), 0).expect("non-empty");
        let anchor = AxisAnchor::new(ClockKey(1), Tick(500_000_000));
        let f = anchor.affine(&ns(), &seg).expect("same clock");
        assert!((f.x(Tick(0)) - 0.5).abs() < 1e-15);
        assert!((f.x(Tick(48_000)) - 1.5).abs() < 1e-12);
    }
}
