//! Clock maps: piecewise linear, strictly increasing maps from the ticks of one clock to those of another, each
//! segment with an exact slope and an error bound.

use alloc::vec::Vec;
use core::fmt;

use exact_units::{Ratio64, Rounding};

use crate::arith::{best_ratio64, div_round, mul_slope, mul_slope_rounded};
use crate::clock::ClockKey;
use crate::tick::{At, Tick, TickSpan};
#[cfg(feature = "shrink_wrap")]
use shrink_wrap::prelude::*;

/// `b = b0 + (a - a0) · slope` for `a` in `[a0, a1)` (`a1` none: to the end), within `± error` ticks of `b`.
///
/// The slope is an exact positive fraction of target ticks per source tick, so a segment is strictly increasing. It
/// is a [Ratio64], not a `Magnitude`: a fitted slope such as `1000000007/999999931` has primes a `Magnitude` can't
/// hold. The fields are those of ww_tape's `MapSegment`, one to one. On the wire an empty segment doesn't decode.
#[cfg_attr(feature = "shrink_wrap", derive_shrink_wrap(borrowed, owned(feature = "std"), validate = MapSegment::validate))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MapSegment {
    a0: Tick,
    a1: Option<Tick>,
    b0: Tick,
    slope: Ratio64,
    error: u64,
}

impl MapSegment {
    #[cfg(feature = "shrink_wrap")]
    fn validate(&self) -> Result<(), shrink_wrap::Error> {
        if self.a1.is_some_and(|a1| a1 <= self.a0) {
            Err(shrink_wrap::Error::SubtypeOutOfRange)
        } else {
            Ok(())
        }
    }

    /// A segment, `None` for an empty range (`a1 <= a0`).
    pub fn new(a0: Tick, a1: Option<Tick>, b0: Tick, slope: Ratio64, error: u64) -> Option<Self> {
        if a1.is_some_and(|a1| a1 <= a0) {
            return None;
        }
        Some(Self { a0, a1, b0, slope, error })
    }

    /// An exact offset from `a0` on, slope 1: `b = b0 + (a - a0)`.
    pub fn offset(a0: Tick, b0: Tick) -> Self {
        Self { a0, a1: None, b0, slope: Ratio64::ONE, error: 0 }
    }

    /// First source tick of the segment.
    pub fn a0(&self) -> Tick {
        self.a0
    }

    /// First source tick after the segment, none for a segment to the end.
    pub fn a1(&self) -> Option<Tick> {
        self.a1
    }

    /// Target tick of `a0`.
    pub fn b0(&self) -> Tick {
        self.b0
    }

    /// Target ticks per source tick.
    pub fn slope(&self) -> Ratio64 {
        self.slope
    }

    /// Bound of the error, in target ticks.
    pub fn error(&self) -> u64 {
        self.error
    }

    /// Whether `a` is in `[a0, a1)`.
    pub fn contains(&self, a: Tick) -> bool {
        a >= self.a0 && self.a1.is_none_or(|a1| a < a1)
    }

    /// The line at `a`, inside the segment or not, as a whole part and a remainder over the slope's denominator.
    fn line(&self, a: i128) -> Option<(i128, u64)> {
        let (w, rem) = mul_slope(a.checked_sub(i128::from(self.a0.0))?, self.slope)?;
        Some((w.checked_add(i128::from(self.b0.0))?, rem))
    }

    /// The line at `a`, rounded up.
    fn line_ceil(&self, a: i128) -> Option<i128> {
        let (w, rem) = self.line(a)?;
        if rem == 0 { Some(w) } else { w.checked_add(1) }
    }

    /// The smallest `a` whose line value is at least `b`.
    fn preimage_ceil(&self, b: i128) -> Option<i128> {
        let d = mul_slope_rounded(b.checked_sub(i128::from(self.b0.0))?, self.slope.recip(), Rounding::Ceil)?;
        d.checked_add(i128::from(self.a0.0))
    }

    /// `a` mapped and rounded by `r`; `None` outside the segment or past `i64`.
    pub fn map(&self, a: Tick, r: Rounding) -> Option<Tick> {
        if !self.contains(a) {
            return None;
        }
        let d = i128::from(a.0) - i128::from(self.a0.0);
        let b = mul_slope_rounded(d, self.slope, r)?.checked_add(i128::from(self.b0.0))?;
        i64::try_from(b).ok().map(Tick)
    }

    /// `a` mapped exactly; `None` outside the segment, where the image is not a whole tick, or past `i64`.
    pub fn map_exact(&self, a: Tick) -> Option<Tick> {
        if !self.contains(a) {
            return None;
        }
        match self.line(i128::from(a.0))? {
            (w, 0) => i64::try_from(w).ok().map(Tick),
            _ => None,
        }
    }

    /// The part of this segment over `[a0, a1)`, a range inside it: its line at `a0` rounded down, the error bound one
    /// tick wider where that rounds. `None` where the image leaves `i64` or the bound `u64`.
    fn cut(&self, a0: Tick, a1: Option<Tick>) -> Option<Self> {
        let (w, rem) = self.line(i128::from(a0.0))?;
        let error = if rem == 0 { self.error } else { self.error.checked_add(1)? };
        Self::new(a0, a1, Tick(i64::try_from(w).ok()?), self.slope, error)
    }

    /// The inverse segment, from the target clock back: exact, with the error bound in source ticks rounded up.
    /// `None` where its range or error leaves `i64` or `u64`.
    pub fn inverse(&self) -> Option<Self> {
        let a1 = match self.a1 {
            Some(a1) => Some(Tick(i64::try_from(self.line_ceil(i128::from(a1.0))?).ok()?)),
            None => None,
        };
        let (num, den) = self.slope.parts();
        let error = div_round(i128::from(self.error).checked_mul(i128::from(den))?, i128::from(num), Rounding::Ceil)?;
        Self::new(self.b0, a1, self.a0, self.slope.recip(), u64::try_from(error).ok()?)
    }
}

/// A point mapped to another clock, with the bound of its error.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Mapped {
    /// The point on the target clock.
    pub at: At,
    /// Bound of the error, in target ticks.
    pub error: u64,
}

/// Why a map was refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapError {
    /// Segment `index` starts before the previous one ends, or follows a segment that runs to the end.
    Unordered {
        /// Index of the segment out of order.
        index: usize,
    },
    /// Segment `index` starts at or below the line of the one before it at that one's last tick: the map would not
    /// increase, and item order would flip. A backward clock step is a gap or a new clock, never a decreasing segment.
    NotIncreasing {
        /// Index of the segment that goes back.
        index: usize,
    },
    /// The inverse of segment `index` leaves `i64` or `u64`.
    Overflow {
        /// Index of the segment.
        index: usize,
    },
}

impl fmt::Display for MapError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unordered { index } => write!(f, "map segment {index} overlaps the one before it"),
            Self::NotIncreasing { index } => write!(f, "map segment {index} starts below the end of the one before it"),
            Self::Overflow { index } => write!(f, "map segment {index} leaves i64"),
        }
    }
}

impl core::error::Error for MapError {}

/// Why a conversion gave no point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertError {
    /// The point is on another clock than the map's source.
    WrongClock {
        /// The map's source clock.
        expected: ClockKey,
        /// The point's clock.
        got: ClockKey,
    },
    /// The tick is in no segment: a gap, before the first or after the last.
    Unmapped {
        /// The tick.
        tick: Tick,
    },
    /// The image leaves `i64`.
    Overflow,
}

impl fmt::Display for ConvertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::WrongClock { expected, got } => {
                write!(f, "point on clock {:#x}, the map is from clock {:#x}", got.0, expected.0)
            }
            Self::Unmapped { tick } => write!(f, "tick {} is not mapped", tick.0),
            Self::Overflow => f.write_str("mapped tick leaves i64"),
        }
    }
}

impl core::error::Error for ConvertError {}

/// What to do when a composed slope has a part past `u64`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refit {
    /// Refuse the composition.
    Refuse,
    /// Take the closest slope of `u64` parts and add what it costs over the segment to the error bound, if that is
    /// at most this many target ticks. A segment to the end can't be refitted: its cost has no bound.
    Within(u64),
}

/// Why two maps don't compose.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComposeError {
    /// The first map's target is not the second map's source.
    ClockMismatch {
        /// Target of the first map.
        to: ClockKey,
        /// Source of the second map.
        from: ClockKey,
    },
    /// The product of two slopes has a part past `u64`, and [Refit] did not allow fitting it again.
    SlopeOverflow {
        /// Segment of the first map.
        first: usize,
        /// Segment of the second map.
        second: usize,
    },
    /// A tick or an error bound of the composition leaves `i64` or `u64`.
    Overflow {
        /// Segment of the first map.
        first: usize,
        /// Segment of the second map.
        second: usize,
    },
}

impl fmt::Display for ComposeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ClockMismatch { to, from } => {
                write!(f, "map to clock {:#x} doesn't continue with a map from clock {:#x}", to.0, from.0)
            }
            Self::SlopeOverflow { first, second } => {
                write!(f, "slope of segments {first} and {second} composed passes u64")
            }
            Self::Overflow { first, second } => write!(f, "segments {first} and {second} composed leave i64"),
        }
    }
}

impl core::error::Error for ComposeError {}

/// Where a span of the source clock lands on the target clock.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SpanImage {
    /// Target ticks holding the image of every mapped source tick, rounded outward; none where nothing is mapped.
    pub hull: Option<TickSpan>,
    /// The parts of the span no segment maps, in source ticks, ascending.
    pub unmapped: Vec<TickSpan>,
}

/// A map from clock `from` to clock `to`: segments in ascending, non-overlapping order, strictly increasing.
///
/// A tick in no segment is unmapped, and a conversion says so instead of guessing. A clock jump (an NTP step, a
/// restart, a drift correction) is a new segment. A backward step can't be one, since the map would decrease: it is
/// a gap in the map and a new segment from where the target clock passes its old reading again, or a new clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClockMap {
    from: ClockKey,
    to: ClockKey,
    segments: Vec<MapSegment>,
}

impl ClockMap {
    /// A map, refused where segments overlap or the map would decrease from one segment to the next.
    pub fn new(from: ClockKey, to: ClockKey, segments: Vec<MapSegment>) -> Result<Self, MapError> {
        for (index, pair) in segments.windows(2).enumerate() {
            let [prev, next] = pair else { continue };
            let index = index + 1;
            let Some(a1) = prev.a1 else {
                return Err(MapError::Unordered { index });
            };
            if next.a0 < a1 {
                return Err(MapError::Unordered { index });
            }
            // the line of `prev` at its last tick must stay below next.b0
            let last = prev.line(i128::from(a1.0) - 1).ok_or(MapError::Overflow { index: index - 1 })?;
            if last.0 >= i128::from(next.b0.0) {
                return Err(MapError::NotIncreasing { index });
            }
        }
        Ok(Self { from, to, segments })
    }

    /// One exact offset from `a0` on: `b = b0 + (a - a0)`.
    pub fn offset(from: ClockKey, to: ClockKey, a0: Tick, b0: Tick) -> Self {
        Self { from, to, segments: alloc::vec![MapSegment::offset(a0, b0)] }
    }

    /// The source clock.
    pub fn from(&self) -> ClockKey {
        self.from
    }

    /// The target clock.
    pub fn to(&self) -> ClockKey {
        self.to
    }

    /// The segments, ascending.
    pub fn segments(&self) -> &[MapSegment] {
        &self.segments
    }

    /// This map with the `manual` segments in force over their ranges: each replaces the estimated segments where it
    /// lies, and an estimated segment is cut at its ends. A cut piece whose first tick maps to no whole tick starts
    /// at that image rounded down, its error bound one tick wider. Refused as [ClockMap::new] refuses a map, where
    /// the manual segments overlap or the result would not increase.
    pub fn with_manual(&self, manual: &[MapSegment]) -> Result<Self, MapError> {
        let mut segments = Vec::with_capacity(self.segments.len() + manual.len());
        for (index, s) in self.segments.iter().enumerate() {
            let mut pieces = alloc::vec![(s.a0, s.a1)];
            for m in manual {
                pieces = pieces.into_iter().flat_map(|p| outside(p, (m.a0, m.a1))).collect();
            }
            for (a0, a1) in pieces {
                segments.push(s.cut(a0, a1).ok_or(MapError::Overflow { index })?);
            }
        }
        segments.extend_from_slice(manual);
        segments.sort_by_key(|s| s.a0);
        Self::new(self.from, self.to, segments)
    }

    /// The segment holding `a`.
    pub fn segment_at(&self, a: Tick) -> Option<&MapSegment> {
        let i = self.segments.partition_point(|s| s.a0 <= a).checked_sub(1)?;
        self.segments.get(i).filter(|s| s.contains(a))
    }

    /// `at` on the target clock, rounded by `r`, with its error bound.
    pub fn convert(&self, at: At, r: Rounding) -> Result<Mapped, ConvertError> {
        if at.clock != self.from {
            return Err(ConvertError::WrongClock { expected: self.from, got: at.clock });
        }
        let s = self.segment_at(at.tick).ok_or(ConvertError::Unmapped { tick: at.tick })?;
        let tick = s.map(at.tick, r).ok_or(ConvertError::Overflow)?;
        Ok(Mapped { at: At::new(self.to, tick), error: s.error })
    }

    /// The inverse map, from `to` back to `from`, exact.
    pub fn inverse(&self) -> Result<Self, MapError> {
        let mut segments = self
            .segments
            .iter()
            .enumerate()
            .map(|(index, s)| s.inverse().ok_or(MapError::Overflow { index }))
            .collect::<Result<Vec<_>, _>>()?;
        // a slope over 1 leaves target ticks past a segment's last image that no source tick reaches; the next
        // segment owns those from its start on
        let starts: Vec<Tick> = segments.iter().skip(1).map(|s| s.a0).collect();
        for (s, next) in segments.iter_mut().zip(starts) {
            s.a1 = s.a1.map(|a1| a1.min(next));
        }
        Self::new(self.to, self.from, segments)
    }

    /// Where `span` lands on the target clock, rounded outward (floor for the start, ceil for the end), so a query
    /// converted this way never misses an item; the unmapped parts are listed.
    ///
    /// A query in a view's clock converts to a track's clock through the inverse map: `map.inverse()?.image(q)`.
    pub fn image(&self, span: TickSpan) -> SpanImage {
        let mut out = SpanImage::default();
        let mut cursor = span.start();
        let first = self.segments.partition_point(|s| s.a1.is_some_and(|a1| a1 <= span.start()));
        for s in self.segments.iter().skip(first) {
            if span.is_instant() {
                if s.contains(span.start()) {
                    out.hull = instant_image(s, span.start());
                }
                break;
            }
            if s.a0 >= span.end() {
                break;
            }
            let lo = span.start().max(s.a0);
            let hi = s.a1.map_or(span.end(), |a1| a1.min(span.end()));
            if lo > cursor {
                out.unmapped.extend(TickSpan::new(cursor, lo));
            }
            cursor = hi;
            if let Some(piece) = piece_image(s, lo, hi) {
                out.hull = Some(out.hull.map_or(piece, |h| h.hull(piece)));
            }
        }
        if span.is_instant() {
            if out.hull.is_none() {
                out.unmapped.push(span);
            }
        } else if cursor < span.end() {
            out.unmapped.extend(TickSpan::new(cursor, span.end()));
        }
        out
    }

    /// `self` then `next`: a map from `self.from()` to `next.to()`.
    ///
    /// Segments compose as lines: the domain of a composed segment is where the first line lands in the second
    /// segment, its intercept is the composed line rounded to the nearest tick, and its error bound is the second
    /// error, plus the first scaled by the second slope, plus that rounding, rounded up. A composed slope with a
    /// part past `u64` is refused or refitted as `refit` says, never rounded silently.
    pub fn then(&self, next: &Self, refit: Refit) -> Result<Self, ComposeError> {
        if self.to != next.from {
            return Err(ComposeError::ClockMismatch { to: self.to, from: next.from });
        }
        let mut segments: Vec<MapSegment> = Vec::new();
        for (i, s) in self.segments.iter().enumerate() {
            for (j, n) in next.segments.iter().enumerate() {
                let overflow = ComposeError::Overflow { first: i, second: j };
                let Some(c) = compose_segments(s, n, refit).map_err(|e| e.at(i, j))? else {
                    continue;
                };
                push_increasing(&mut segments, c).ok_or(overflow)?;
            }
        }
        debug_assert!(
            Self::new(self.from, next.to, segments.clone()).is_ok(),
            "composed segments are ordered and increasing"
        );
        Ok(Self { from: self.from, to: next.to, segments })
    }
}

/// A map along a path of clocks, composed, with the clocks it passed: a conversion through it can say which maps it
/// used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapPath {
    clocks: Vec<ClockKey>,
    map: ClockMap,
}

impl MapPath {
    /// `first`, then each of `rest` in order, composed by [ClockMap::then].
    pub fn compose(first: &ClockMap, rest: &[ClockMap], refit: Refit) -> Result<Self, ComposeError> {
        let mut clocks = alloc::vec![first.from, first.to];
        let mut map = first.clone();
        for next in rest {
            map = map.then(next, refit)?;
            clocks.push(next.to);
        }
        Ok(Self { clocks, map })
    }

    /// The clocks from source to target, every hop included.
    pub fn clocks(&self) -> &[ClockKey] {
        &self.clocks
    }

    /// The composed map.
    pub fn map(&self) -> &ClockMap {
        &self.map
    }
}

/// The outward image of the instant at `a`: `[floor, ceil)` of its line value.
fn instant_image(s: &MapSegment, a: Tick) -> Option<TickSpan> {
    TickSpan::new(s.map(a, Rounding::Floor)?, s.map(a, Rounding::Ceil)?)
}

/// The outward image of `[lo, hi)` inside `s`: `[floor(line(lo)), ceil(line(hi)))`.
fn piece_image(s: &MapSegment, lo: Tick, hi: Tick) -> Option<TickSpan> {
    let (w, _) = s.line(i128::from(lo.0))?;
    let end = s.line_ceil(i128::from(hi.0))?;
    TickSpan::new(tick(w)?, tick(end)?)
}

fn tick(v: i128) -> Option<Tick> {
    i64::try_from(v).ok().map(Tick)
}

/// Where composing two segments failed, before the caller names them.
#[derive(Clone, Copy)]
enum SegmentError {
    Slope,
    Overflow,
}

impl SegmentError {
    fn at(self, first: usize, second: usize) -> ComposeError {
        match self {
            Self::Slope => ComposeError::SlopeOverflow { first, second },
            Self::Overflow => ComposeError::Overflow { first, second },
        }
    }
}

/// `s` then `n`, or none where the line of `s` never lands in `n`.
fn compose_segments(s: &MapSegment, n: &MapSegment, refit: Refit) -> Result<Option<MapSegment>, SegmentError> {
    let ov = SegmentError::Overflow;
    // the domain: a in s with s.line(a) in [n.a0, n.a1)
    let lo = s.preimage_ceil(i128::from(n.a0.0)).ok_or(ov)?.max(i128::from(s.a0.0));
    let hi = match (s.a1, n.a1) {
        (a1, Some(na1)) => {
            let h = s.preimage_ceil(i128::from(na1.0)).ok_or(SegmentError::Overflow)?;
            Some(a1.map_or(h, |a1| h.min(i128::from(a1.0))))
        }
        (a1, None) => a1.map(|a1| i128::from(a1.0)),
    };
    if hi.is_some_and(|hi| hi <= lo) {
        return Ok(None);
    }
    let a0 = tick(lo).ok_or(SegmentError::Overflow)?;
    let a1 = match hi {
        Some(h) => Some(tick(h).ok_or(SegmentError::Overflow)?),
        None => None,
    };
    // the composed line at a0: n.line(s.line(a0)), with s.line(a0) = w + rem/q, so n.line(w) + (rem/q)·(r/sd)
    let (q, (r, sd)) = (s.slope.parts().1, n.slope.parts());
    let (w, rem) = s.line(lo).ok_or(ov)?;
    let (whole, frac) = n.line(w).ok_or(ov)?;
    let scaled_error = u128::from(s.error).checked_mul(u128::from(r)).ok_or(ov)?;
    let (b0, carried) = if rem == 0 {
        // exact: whole + frac/sd, rounded to the nearest tick, the rounding added to the bound
        let up = div_round(i128::from(frac), i128::from(sd), Rounding::NearestEven).ok_or(ov)?;
        let off = i128::from(frac).abs_diff(up * i128::from(sd));
        (whole.checked_add(up).ok_or(ov)?, scaled_error.checked_add(off).ok_or(ov)?.div_ceil(u128::from(sd)))
    } else {
        // off the grid of `s`: whole plus the floor of (rem·r)/(q·sd), the line less than 2 ticks above it
        let extra = (u128::from(rem) * u128::from(r)) / u128::from(q) / u128::from(sd);
        #[expect(
            clippy::map_err_ignore,
            reason = "a TryFromIntError says only out of range, which the overflow error says"
        )]
        let b0 = whole.checked_add(i128::try_from(extra).map_err(|_| ov)?).ok_or(ov)?;
        (b0, scaled_error.div_ceil(u128::from(sd)).checked_add(2).ok_or(ov)?)
    };
    let b0 = tick(b0).ok_or(ov)?;
    let (slope, refit_error) = composed_slope(s.slope, n.slope, lo, hi, refit)?;
    let error = u128::from(n.error)
        .checked_add(carried)
        .and_then(|x| x.checked_add(refit_error))
        .and_then(|x| u64::try_from(x).ok())
        .ok_or(SegmentError::Overflow)?;
    Ok(MapSegment::new(a0, a1, b0, slope, error))
}

/// The product of two slopes, refitted as `refit` says where a part passes `u64`, with the error the refit adds over
/// `[lo, hi)`.
fn composed_slope(a: Ratio64, b: Ratio64, lo: i128, hi: Option<i128>, refit: Refit) -> Result<(Ratio64, u128), SegmentError> {
    if let Some(p) = a.checked_mul(b) {
        return Ok((p, 0));
    }
    let (Refit::Within(budget), Some(hi)) = (refit, hi) else {
        return Err(SegmentError::Slope);
    };
    let ((an, ad), (bn, bd)) = (a.parts(), b.parts());
    // the product reduced crosswise is in lowest terms
    let (g1, g2) = (gcd(an, bd), gcd(bn, ad));
    let num = u128::from(an / g1) * u128::from(bn / g2);
    let den = u128::from(ad / g2) * u128::from(bd / g1);
    let (slope, Some(next_den)) = best_ratio64(num, den).ok_or(SegmentError::Slope)? else {
        return Err(SegmentError::Slope);
    };
    // |x - p/q| < 1/(q · next_den), so over d < hi - lo ticks the line moves less than (hi - lo - 1)/(q · next_den)
    #[expect(
        clippy::map_err_ignore,
        reason = "a TryFromIntError says only out of range, which the overflow error says"
    )]
    let span = u128::try_from(hi - lo - 1).map_err(|_| SegmentError::Overflow)?;
    let added = match u128::from(slope.parts().1).checked_mul(next_den) {
        Some(qq) => span.div_ceil(qq),
        None => u128::from(span > 0),
    };
    if added > u128::from(budget) {
        return Err(SegmentError::Slope);
    }
    Ok((slope, added))
}

fn gcd(mut a: u64, mut b: u64) -> u64 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Push `c` after the composed segments so far; where rounding left its start at or below the line before it at that
/// one's last tick, lift its intercept one tick above and add the lift to its error bound.
fn push_increasing(segments: &mut Vec<MapSegment>, mut c: MapSegment) -> Option<()> {
    if let Some(prev) = segments.last()
        && let Some(a1) = prev.a1
    {
        let floor = prev.line(i128::from(a1.0) - 1)?.0.checked_add(1)?;
        let b0 = i128::from(c.b0.0);
        if floor > b0 {
            c.b0 = tick(floor)?;
            c.error = c.error.checked_add(u64::try_from(floor - b0).ok()?)?;
        }
    }
    segments.push(c);
    Some(())
}

/// The parts of `[a0, a1)` outside `[m0, m1)`, ends none running to the end: none, one or two ranges.
fn outside((a0, a1): (Tick, Option<Tick>), (m0, m1): (Tick, Option<Tick>)) -> Vec<(Tick, Option<Tick>)> {
    let overlaps = a1.is_none_or(|a1| m0 < a1) && m1.is_none_or(|m1| a0 < m1);
    if !overlaps {
        return alloc::vec![(a0, a1)];
    }
    let mut out = Vec::new();
    if a0 < m0 {
        out.push((a0, Some(m0)));
    }
    if let Some(m1) = m1
        && a1.is_none_or(|a1| m1 < a1)
    {
        out.push((m1.max(a0), a1));
    }
    out
}

#[cfg(test)]
mod tests;
