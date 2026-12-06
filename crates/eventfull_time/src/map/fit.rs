//! A clock map fitted to observed pairs of ticks: where a source tick was seen on the target clock.
//!
//! A capture sees each frame's presentation tick on its media clock arrive at a host tick, and a device's timestamp
//! arrive at the host's. [MapFit] turns such pairs, taken in order, into a continuous map: each segment starts where
//! the one before it ends, on its line, so the map is strictly increasing and inverts. A segment keeps every pair it
//! covers within the error bound; a pair no slope can keep closes it, and the next segment starts at the last pair
//! the closed one covers.

use exact_units::{Ratio64, Rounding};

use crate::arith::{best_ratio64, mul_slope_rounded};
use crate::map::MapSegment;
use crate::tick::Tick;

/// A slope bound, `num / den` target ticks per source tick, `den > 0`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bound {
    num: i128,
    den: i128,
}

impl Bound {
    /// The slope from the anchor `(a0, b0)` to `(a, b)`, `a > a0`.
    fn through((a0, b0): (Tick, i128), (a, b): (Tick, i128)) -> Option<Self> {
        let den = i128::from(a.0).checked_sub(i128::from(a0.0)).filter(|d| *d > 0)?;
        Some(Self { num: b.checked_sub(b0)?, den })
    }

    /// Whether `self < other`; none past `i128`.
    fn less(self, other: Self) -> Option<bool> {
        Some(self.num.checked_mul(other.den)? < other.num.checked_mul(self.den)?)
    }

    /// The slope as an exact positive ratio, where it is one.
    fn ratio(self) -> Option<Ratio64> {
        let num = u128::try_from(self.num).ok().filter(|n| *n > 0)?;
        let den = u128::try_from(self.den).ok()?;
        best_ratio64(num, den).map(|(r, _)| r)
    }

    fn of(r: Ratio64) -> Self {
        let (num, den) = r.parts();
        Self { num: i128::from(num), den: i128::from(den) }
    }
}

/// The open segment: its anchor, the slopes that keep its pairs in bound, its last pair's source tick.
#[derive(Debug, Clone, Copy)]
struct Open {
    a0: Tick,
    b0: Tick,
    /// The least and greatest slope keeping every pair within the bound; none while the anchor is the only pair.
    slopes: Option<(Bound, Bound)>,
    last: Tick,
}

impl Open {
    /// The slopes keeping the pairs and `(a, b)` within `error` of the line; none when no positive slope does.
    fn narrowed(&self, (a, b): (Tick, Tick), error: u64) -> Result<Option<(Bound, Bound)>, FitError> {
        let anchor = (self.a0, i128::from(self.b0.0));
        let e = i128::from(error);
        let lo = Bound::through(anchor, (a, i128::from(b.0) - e)).ok_or(FitError::Range)?;
        let hi = Bound::through(anchor, (a, i128::from(b.0) + e)).ok_or(FitError::Range)?;
        let (lo, hi) = match self.slopes {
            None => (lo, hi),
            Some((l, h)) => {
                let lo = if l.less(lo).ok_or(FitError::Range)? { lo } else { l };
                let hi = if hi.less(h).ok_or(FitError::Range)? { hi } else { h };
                (lo, hi)
            }
        };
        let empty = hi.less(lo).ok_or(FitError::Range)? || hi.num <= 0;
        Ok((!empty).then_some((lo, hi)))
    }
}

/// Why a pair was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FitError {
    /// The pair's source tick is not after the last pair's.
    Order {
        /// The pair's source tick.
        at: Tick,
        /// The last pair's.
        after: Tick,
    },
    /// The pair's target tick lies so far before the line at the last pair that no increasing map reaches it: a
    /// backward step of the target clock, which is a gap or a new clock.
    Backward {
        /// The pair's source tick.
        at: Tick,
    },
    /// The ticks' arithmetic leaves `i128`, or a slope `u64` parts.
    Range,
}

impl core::fmt::Display for FitError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Order { at, after } => write!(f, "pair at source tick {} is not after the last one at {}", at.0, after.0),
            Self::Backward { at } => write!(f, "pair at source tick {} goes back on the target clock", at.0),
            Self::Range => f.write_str("the pairs' ticks leave the range of a map"),
        }
    }
}

impl core::error::Error for FitError {}

/// Fits pairs of ticks, a source tick and the target tick it was seen at, into map segments.
///
/// Every pair a segment covers lies within `error_max` target ticks of its line; the segment's error bound is one
/// tick more, for the rounding of its slope to `u64` parts. A segment's slope is the nominal one (the clocks' rates)
/// where that keeps its pairs in bound, else the middle of the slopes that do: a capture without drift keeps the exact
/// rate. Its first segment starts at the first pair.
#[derive(Debug, Clone)]
pub struct MapFit {
    error_max: u64,
    nominal: Ratio64,
    open: Option<Open>,
}

impl MapFit {
    /// A fit keeping pairs within `error_max` target ticks, its slope `nominal` target ticks per source tick where the
    /// pairs allow.
    pub fn new(error_max: u64, nominal: Ratio64) -> Self {
        Self { error_max, nominal, open: None }
    }

    /// Takes the pair `(a, b)`: source tick `a` seen at target tick `b`. Gives the segment it closes, which ends at the
    /// last pair before it; the next segment starts there.
    ///
    /// # Errors
    ///
    /// `a` is not after the last pair's source tick, `b` lies before the reach of an increasing map, or the ticks leave
    /// the range of a map. A refused pair changes nothing.
    pub fn push(&mut self, a: Tick, b: Tick) -> Result<Option<MapSegment>, FitError> {
        let Some(open) = self.open else {
            self.open = Some(Open { a0: a, b0: b, slopes: None, last: a });
            return Ok(None);
        };
        if a <= open.last {
            return Err(FitError::Order { at: a, after: open.last });
        }
        if let Some(slopes) = open.narrowed((a, b), self.error_max)? {
            self.open = Some(Open { slopes: Some(slopes), last: a, ..open });
            return Ok(None);
        }
        if open.slopes.is_none() {
            return Err(FitError::Backward { at: a });
        }
        let (closed, b0) = self.close(&open, Some(open.last))?;
        let next = Open { a0: open.last, b0, slopes: None, last: open.last };
        let slopes = next.narrowed((a, b), self.error_max)?.ok_or(FitError::Backward { at: a })?;
        self.open = Some(Open { slopes: Some(slopes), last: a, ..next });
        Ok(Some(closed))
    }

    /// The open segment as it stands, running to the end; none before the first pair.
    pub fn current(&self) -> Result<Option<MapSegment>, FitError> {
        self.open.as_ref().map(|o| self.close(o, None).map(|(s, _)| s)).transpose()
    }

    /// The segment over `open`'s pairs ending before `a1`, and the target tick its line reaches at `a1`, rounded up.
    fn close(&self, open: &Open, a1: Option<Tick>) -> Result<(MapSegment, Tick), FitError> {
        let slope = self.slope(open)?;
        let error = self.error_max.checked_add(1).ok_or(FitError::Range)?;
        let segment = MapSegment::new(open.a0, a1, open.b0, slope, error).ok_or(FitError::Range)?;
        let end = match a1 {
            None => open.b0,
            Some(a1) => {
                let d = i128::from(a1.0) - i128::from(open.a0.0);
                let b = mul_slope_rounded(d, slope, Rounding::Ceil).and_then(|v| v.checked_add(i128::from(open.b0.0)));
                b.and_then(|b| i64::try_from(b).ok()).map(Tick).ok_or(FitError::Range)?
            }
        };
        Ok((segment, end))
    }

    /// The slope of `open`: the nominal one where its pairs allow, else the middle of the slopes that keep them.
    fn slope(&self, open: &Open) -> Result<Ratio64, FitError> {
        let Some((lo, hi)) = open.slopes else { return Ok(self.nominal) };
        let nominal = Bound::of(self.nominal);
        let inside = !nominal.less(lo).ok_or(FitError::Range)? && !hi.less(nominal).ok_or(FitError::Range)?;
        if inside {
            return Ok(self.nominal);
        }
        // a least slope at or below 0 bounds nothing: the middle of (0, hi]
        let lo = if lo.num > 0 { lo } else { Bound { num: 0, den: 1 } };
        let num = lo.num.checked_mul(hi.den).zip(hi.num.checked_mul(lo.den)).and_then(|(x, y)| x.checked_add(y));
        let den = lo.den.checked_mul(hi.den).and_then(|d| d.checked_mul(2));
        let mid = Bound {
            num: num.ok_or(FitError::Range)?,
            den: den.ok_or(FitError::Range)?,
        };
        // keep the parts small enough for best_ratio64 where they share a factor
        let g = gcd(mid.num, mid.den);
        let mid = Bound { num: mid.num / g, den: mid.den / g };
        mid.ratio().ok_or(FitError::Range)
    }
}

fn gcd(a: i128, b: i128) -> i128 {
    let (mut a, mut b) = (a.unsigned_abs(), b.unsigned_abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    i128::try_from(a.max(1)).unwrap_or(1)
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::*;
    use crate::{ClockKey, ClockMap};

    fn ns_per(num: u64, den: u64) -> Ratio64 {
        Ratio64::new(num, den).expect("positive")
    }

    /// Every pair lies within `error` ticks of `segments`' map.
    fn within(segments: &[MapSegment], pairs: &[(i64, i64)], error: i64) {
        let map = ClockMap::new(ClockKey(1), ClockKey(2), segments.to_vec()).expect("an increasing map");
        for &(a, b) in pairs {
            let s = map.segment_at(Tick(a)).expect("covered");
            let at = s.map(Tick(a), Rounding::NearestEven).expect("maps");
            assert!((at.0 - b).abs() <= error, "pair ({a}, {b}) maps to {}", at.0);
        }
    }

    #[test]
    fn pairs_on_the_nominal_rate_make_one_exact_segment() {
        // 60000/1001 fps on a 1 ns media clock, seen on a 1 ns host clock 5 s later: slope 1
        let mut fit = MapFit::new(1_000, Ratio64::ONE);
        for k in 0..600_i64 {
            let a = k * 1_001_000_000 / 60;
            assert_eq!(fit.push(Tick(a), Tick(a + 5_000_000_000)), Ok(None), "frame {k}");
        }
        let s = fit.current().expect("fits").expect("open");
        assert_eq!((s.a0(), s.b0(), s.slope(), s.a1()), (Tick(0), Tick(5_000_000_000), Ratio64::ONE, None));
    }

    #[test]
    fn a_drifting_jittered_capture_stays_in_bound_and_continuous() {
        // the host's crystal 80 ppm fast; arrivals jitter by up to 300 us
        let mut fit = MapFit::new(1_000_000, Ratio64::ONE);
        let mut segments = Vec::new();
        let mut pairs = Vec::new();
        let mut x: u64 = 7;
        for k in 0..20_000_i64 {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let jitter = i64::try_from(x >> 33).expect("small") % 300_000;
            let a = k * 16_683_333;
            let b = 2_000_000_000 + a + a / 12_500 + jitter;
            pairs.push((a, b));
            segments.extend(fit.push(Tick(a), Tick(b)).expect("in order"));
        }
        segments.extend(fit.current().expect("fits"));
        assert!(segments.len() < 20, "{} segments for 333 s", segments.len());
        assert!(segments.windows(2).all(|w| matches!(w, [p, n] if p.a1() == Some(n.a0()))), "continuous");
        assert!(segments.iter().all(|s| s.error() == 1_000_001));
        within(&segments, &pairs, 1_000_001);
    }

    #[test]
    fn a_step_starts_a_new_segment_at_the_last_pair() {
        let mut fit = MapFit::new(10, ns_per(1000, 1));
        assert_eq!(fit.push(Tick(0), Tick(0)), Ok(None));
        assert_eq!(fit.push(Tick(10), Tick(10_000)), Ok(None));
        // a 1 ms jump forward
        let closed = fit.push(Tick(20), Tick(1_020_000)).expect("taken").expect("closes");
        assert_eq!((closed.a0(), closed.a1(), closed.slope()), (Tick(0), Some(Tick(10)), ns_per(1000, 1)));
        let open = fit.current().expect("fits").expect("open");
        assert_eq!((open.a0(), open.b0()), (Tick(10), Tick(10_000)), "on the closed one's line");
        within(&[closed, open], &[(0, 0), (10, 10_000), (20, 1_020_000)], 11);
    }

    #[test]
    fn pairs_out_of_order_or_going_back_are_refused_and_change_nothing() {
        let mut fit = MapFit::new(5, Ratio64::ONE);
        fit.push(Tick(0), Tick(100)).expect("first");
        fit.push(Tick(10), Tick(110)).expect("second");
        assert_eq!(fit.push(Tick(10), Tick(111)), Err(FitError::Order { at: Tick(10), after: Tick(10) }));
        assert_eq!(fit.push(Tick(20), Tick(50)), Err(FitError::Backward { at: Tick(20) }));
        let open = fit.current().expect("fits").expect("open");
        assert_eq!((open.a0(), open.b0(), open.slope()), (Tick(0), Tick(100), Ratio64::ONE));
        assert_eq!(fit.push(Tick(20), Tick(120)), Ok(None), "the fit goes on");
    }
}
