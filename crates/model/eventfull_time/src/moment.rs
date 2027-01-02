//! Exact points of time between the ticks of a clock: [Moment], their differences [ExactTicks], and their way through
//! clock maps.

use core::fmt;

use exact_units::Ratio64;

use crate::clock::ClockKey;
use crate::fraction::{Fraction, Wide, common_divisor};
use crate::map::{ClockMap, ConvertError, MapSegment};
use crate::tick::{Tick, Ticks};

/// An exact point of time on a clock: a tick and a fraction of a tick after it. Named so because a moment has no length,
/// while a tick, a sample and an item may be read as having one.
///
/// A tick of a fast clock lies between two of a slow one, and a [Tick] of the slow clock can't say where. Which clock it
/// is on is said by the context, as for a [Tick].
///
/// - Order, equality and hash go by the value: 2/4 of a tick is 1/2 of it.
/// - [MapSegment::map_moment] and [ClockMap::convert_moment] take it to another clock, [MapSegment::unmap_moment] and
///   [ClockMap::convert_moment_back] bring it back. They refuse what the map doesn't hold, and tell where they rounded.
/// - [Self::checked_since] is the exact difference of two, [Self::checked_add] moves one by it.
///
/// ```
/// use eventfull_time::{MapSegment, Moment, Ratio64, Tick};
///
/// // a clock of 1 ps ticks on one of 1 ns
/// let to_ns = MapSegment::new(Tick(-5000), None, Tick(-5), Ratio64::new(1, 1000).unwrap(), 0).unwrap();
/// let edge = to_ns.map_moment(Moment::at(Tick(-1500))).unwrap();
/// assert_eq!(edge.moment, Moment::new(Tick(-2), 1, 2).unwrap());
/// assert_eq!((edge.moment.floor(), edge.moment.ceil()), (Tick(-2), Some(Tick(-1))));
/// assert_eq!(to_ns.unmap_moment(edge.moment).unwrap().moment.tick(), Some(Tick(-1500)));
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Moment {
    // first, as the derived order goes by it
    whole: i64,
    /// In lowest terms, except after [Moment::along_clamped]
    part: Fraction,
}

/// An exact amount of ticks of one clock: the difference of two [Moment]s, as [Ticks] is that of two [Tick]s.
///
/// Below 0 it is a whole number of ticks below it and the fraction up from there: -1/4 is -1 and 3/4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ExactTicks {
    // first, as the derived order goes by it
    whole: i64,
    part: Fraction,
}

/// Why two numbers are no fraction of a tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FractionError {
    /// The denominator is 0.
    ZeroDenominator,
    /// The fraction is 1 or more: its whole ticks belong to the tick.
    NotBelowOne,
}

impl fmt::Display for FractionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::ZeroDenominator => "a fraction of a tick has the denominator 0",
            Self::NotBelowOne => "a fraction of a tick is not below 1",
        })
    }
}

impl core::error::Error for FractionError {}

/// Why a sum or a difference has no exact result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExactError {
    /// The whole ticks leave `i64`.
    Overflow,
    /// The fraction has a denominator past `u128`, in lowest terms too.
    TooFine,
}

impl fmt::Display for ExactError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Overflow => "exact ticks leave i64",
            Self::TooFine => "the fraction of a tick has a denominator past u128",
        })
    }
}

impl core::error::Error for ExactError {}

/// A [Moment] taken to another clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MappedMoment {
    /// The moment on the other clock.
    pub moment: Moment,
    /// Bound of the map's error there, in ticks of that clock.
    pub error: u64,
    /// The exact point has a denominator past `u128`, and `moment` is below it by less than 2^-64 of a tick. Two moments
    /// closer than that may then change their order.
    pub rounded: bool,
}

/// `num / den` checked and in lowest terms.
fn checked_fraction(num: u128, den: u128) -> Result<Fraction, FractionError> {
    if den == 0 {
        return Err(FractionError::ZeroDenominator);
    }
    if num >= den {
        return Err(FractionError::NotBelowOne);
    }
    Ok(Fraction::of_parts(num, den).reduced())
}

/// `a - b`, each whole ticks and a fraction.
fn difference(a: (i64, Fraction), b: (i64, Fraction)) -> Result<(i64, Fraction), ExactError> {
    let (part, below) = a.1.minus(b.1).ok_or(ExactError::TooFine)?;
    let whole = i128::from(a.0) - i128::from(b.0) - i128::from(below);
    Ok((i64::try_from(whole).ok().ok_or(ExactError::Overflow)?, part))
}

/// `a + b`, each whole ticks and a fraction.
fn sum(a: (i64, Fraction), b: (i64, Fraction)) -> Result<(i64, Fraction), ExactError> {
    let (part, carry) = a.1.plus(b.1).ok_or(ExactError::TooFine)?;
    let whole = i128::from(a.0) + i128::from(b.0) + i128::from(carry);
    Ok((i64::try_from(whole).ok().ok_or(ExactError::Overflow)?, part))
}

impl From<Tick> for Moment {
    fn from(tick: Tick) -> Self {
        Self::at(tick)
    }
}

impl From<Ticks> for ExactTicks {
    fn from(ticks: Ticks) -> Self {
        Self { whole: ticks.0, part: Fraction::ZERO }
    }
}

impl ExactTicks {
    /// `whole` ticks and `num / den` of a tick more, for a fraction below 1.
    pub fn new(whole: Ticks, num: u128, den: u128) -> Result<Self, FractionError> {
        Ok(Self { whole: whole.0, part: checked_fraction(num, den)? })
    }

    /// The whole ticks at or below it.
    #[must_use]
    pub const fn floor(self) -> Ticks {
        Ticks(self.whole)
    }

    /// The fraction of a tick above [Self::floor], in lowest terms: numerator and denominator, `(0, 1)` for none.
    #[must_use]
    pub const fn fraction(self) -> (u128, u128) {
        self.part.reduced().parts()
    }

    /// It as whole ticks, `None` where it has a fraction.
    #[must_use]
    pub const fn ticks(self) -> Option<Ticks> {
        if self.part.is_zero() { Some(Ticks(self.whole)) } else { None }
    }
}

impl Moment {
    /// The point `num / den` of a tick after `tick`, for a fraction below 1.
    pub fn new(tick: Tick, num: u128, den: u128) -> Result<Self, FractionError> {
        Ok(Self { whole: tick.0, part: checked_fraction(num, den)? })
    }

    /// The point at `tick` itself.
    #[must_use]
    pub const fn at(tick: Tick) -> Self {
        Self { whole: tick.0, part: Fraction::ZERO }
    }

    /// The last tick at or before it.
    #[must_use]
    pub const fn floor(self) -> Tick {
        Tick(self.whole)
    }

    /// The first tick at or after it, `None` past `i64`.
    #[must_use]
    pub const fn ceil(self) -> Option<Tick> {
        if self.part.is_zero() {
            return Some(Tick(self.whole));
        }
        match self.whole.checked_add(1) {
            Some(next) => Some(Tick(next)),
            None => None,
        }
    }

    /// The fraction of a tick after [Self::floor], in lowest terms: numerator and denominator, `(0, 1)` for none.
    #[must_use]
    pub const fn fraction(self) -> (u128, u128) {
        self.part.reduced().parts()
    }

    /// The tick it is exactly at, `None` between two.
    #[must_use]
    pub const fn tick(self) -> Option<Tick> {
        if self.part.is_zero() { Some(Tick(self.whole)) } else { None }
    }

    /// `self - earlier`, exactly.
    pub fn checked_since(self, earlier: Self) -> Result<ExactTicks, ExactError> {
        let (whole, part) = difference((self.whole, self.part), (earlier.whole, earlier.part))?;
        Ok(ExactTicks { whole, part })
    }

    /// `self + d`, exactly.
    pub fn checked_add(self, d: ExactTicks) -> Result<Self, ExactError> {
        let (whole, part) = sum((self.whole, self.part), (d.whole, d.part))?;
        Ok(Self { whole, part })
    }

    /// `self - d`, exactly.
    pub fn checked_sub(self, d: ExactTicks) -> Result<Self, ExactError> {
        let (whole, part) = difference((self.whole, self.part), (d.whole, d.part))?;
        Ok(Self { whole, part })
    }

    /// `self - origin` in ticks, rounded to an `f64`: only for drawing. A small
    /// distance keeps its digits wherever both lie, except where [Self::checked_since] is too fine: it is then off by up to
    /// 2^-52 of a tick.
    #[must_use]
    #[expect(clippy::cast_precision_loss, reason = "lossy by name")]
    pub fn lossy_since(self, origin: Self) -> f64 {
        // the later one first, so that a small distance below 0 is not -1 and nearly 1
        let (late, early) = if self < origin { (origin, self) } else { (self, origin) };
        let whole = i128::from(late.whole) - i128::from(early.whole);
        let far = match late.part.minus(early.part) {
            Some((part, below)) => (whole - i128::from(below)) as f64 + part.lossy(),
            None => (whole as f64 + (late.part.lossy() - early.part.lossy())).max(0.0),
        };
        if self < origin { -far } else { far }
    }

    /// It on the line of `segment`, inside the segment or not, for an order of many moments that refuses none.
    ///
    /// - One past the ticks an `i64` holds is the first or the last tick. Nothing tells so.
    /// - Once the numbers of the rates on its way multiply past 2^128, the fraction is rounded to within about 2^-63 of a
    ///   tick of its own clock. Nothing tells so. All moments that started at ticks and came along the same segments are rounded alike, so
    ///   they keep their order; an equal moment made another way may be rounded differently.
    ///
    /// [MapSegment::map_moment] is the conversion that tells.
    #[must_use]
    pub fn along_clamped(self, segment: &MapSegment) -> Self {
        let (up, down) = segment.slope().parts();
        let (up, down) = (u128::from(up), u128::from(down));
        let Some((whole, num, den)) = self.scaled(i128::from(segment.a0().0), up, down) else {
            return Self::at(Tick(if self.whole < segment.a0().0 { i64::MIN } else { i64::MAX }));
        };
        match whole.checked_add(i128::from(segment.b0().0)).map(i64::try_from) {
            Some(Ok(whole)) => Self { whole, part: Fraction::of_parts(num, den) },
            _ => Self::at(Tick(if whole < 0 { i64::MIN } else { i64::MAX })),
        }
    }

    /// The time since tick `from`, times `up / down`: whole ticks, and the fraction after them. None past `i128`.
    fn scaled(self, from: i128, up: u128, down: u128) -> Option<(i128, u128, u128)> {
        // the whole ticks: their product with `up` may take 129 bits, so what `down` divides goes first
        let ticks = i128::from(self.whole).checked_sub(from)?;
        let divisor = i128::try_from(down).ok()?;
        let whole = ticks.checked_div_euclid(divisor)?.checked_mul(i128::try_from(up).ok()?)?;
        let left = u128::try_from(ticks.checked_rem_euclid(divisor)?).ok()?.checked_mul(up)?;
        let (more, left) = (left.checked_div(down)?, left.checked_rem(down)?);

        let (num, den) = self.part.parts();
        let exact = Rest::new(num, den, up);
        // `num` is below the denominator it had before the division
        let fits = exact.den.checked_mul(down).is_some() && den.checked_mul(exact.up).is_some();
        let rest = if fits { exact } else { Rest::coarse(num, den, up) };

        // (left + num * up / den) / down, over one denominator
        let den = rest.den.checked_mul(down)?;
        let first = left.checked_mul(rest.den)?;
        let second = rest.num.checked_mul(rest.up)?;
        let (third, second) = (second.checked_div(den)?, second.checked_rem(den)?);
        // both are below `den`, their sum may be past 2^128
        let room = den.checked_sub(second)?;
        let (carry, num) = if first >= room {
            (1, first.checked_sub(room)?)
        } else {
            (0, first.checked_add(second)?)
        };
        let whole = whole.checked_add(i128::try_from(more).ok()?)?.checked_add(i128::try_from(third).ok()?)?;
        Some((whole.checked_add(carry)?, num, den))
    }
}

/// A fraction of a tick to be multiplied by `up`, what both have in common divided out of `den` and `up`.
struct Rest {
    num: u128,
    den: u128,
    up: u128,
}

impl Rest {
    /// What is divided out goes by `den` and `up` alone, never by `num`: two times on the same maps keep one denominator.
    fn new(num: u128, den: u128, up: u128) -> Self {
        let common = common_divisor(den, up).max(1);
        Self { num, den: den / common, up: up / common }
    }

    /// The same with `den` below 2^64, `num` rounded down.
    fn coarse(num: u128, den: u128, up: u128) -> Self {
        let excess = den.bit_width().saturating_sub(u64::BITS);
        let den = (den >> excess).max(1);
        Self::new((num >> excess).min(den - 1), den, up)
    }
}

/// `image + (at - start) * slope`, and whether that had to be rounded. `None` past `i64`.
fn on_line(at: Moment, start: Tick, image: Tick, slope: Ratio64) -> Option<(Moment, bool)> {
    let (up, down) = slope.parts();
    let (up, down) = (u128::from(up), u128::from(down));
    // the whole ticks first: (ticks * up) / down is `whole + more + left / down`
    let ticks = i128::from(at.whole) - i128::from(start.0);
    let divisor = i128::try_from(down).ok()?;
    let whole = ticks.div_euclid(divisor).checked_mul(i128::try_from(up).ok()?)?;
    let left = u128::try_from(ticks.rem_euclid(divisor)).ok()?.checked_mul(up)?;
    let (more, left) = (left / down, left % down);

    // then the fraction: (left + num * up / den) / down. Once `den` and `up` share nothing, `sum` shares nothing with `den`
    let (num, den) = at.part.reduced().parts();
    let common = common_divisor(den, up);
    let (den, up) = (den / common, up / common);
    let sum = Wide::product(left, den).plus(Wide::product(num, up));
    let shared = common_divisor(sum.divided(Wide::from(down)).1.low(), down);
    let (carry, part, rounded) = if let Some(lowest) = den.checked_mul(down / shared) {
        let (carry, num) = sum.divided(Wide::from(shared)).0.divided(Wide::from(lowest));
        (carry, Fraction::of_parts(num.low(), lowest), false)
    } else {
        let over = Wide::product(den, down);
        let (carry, num) = sum.divided(over);
        (carry, Fraction::of_parts(u128::from(num.first_bits_of(over)), 1 << u64::BITS).reduced(), true)
    };

    // `carry` is at most `up`, as `left` is below `down` and `num` below `den`
    let whole = whole
        .checked_add(i128::try_from(more).ok()?)?
        .checked_add(i128::try_from(carry.low()).ok()?)?
        .checked_add(i128::from(image.0))?;
    let whole = i64::try_from(whole).ok()?;
    Some((Moment { whole, part }, rounded))
}

impl MapSegment {
    /// `a` mapped exactly, or told that it was rounded. Refused outside the segment ([ConvertError::Unmapped]) and past `i64`.
    ///
    /// The last tick of a segment goes on up to [Self::a1], so a moment after it may map past the start of the next segment
    /// of a map. Whole ticks never do.
    pub fn map_moment(&self, a: Moment) -> Result<MappedMoment, ConvertError> {
        if !self.contains(a.floor()) {
            return Err(ConvertError::Unmapped { tick: a.floor() });
        }
        let (moment, rounded) = on_line(a, self.a0(), self.b0(), self.slope()).ok_or(ConvertError::Overflow)?;
        Ok(MappedMoment { moment, error: self.error(), rounded })
    }

    /// The moment that [Self::map_moment] maps to `b`, exactly, or told that it was rounded; its error bound is in source
    /// ticks, rounded up. Refused where the segment holds no such moment ([ConvertError::Unmapped]) and past `i64`.
    pub fn unmap_moment(&self, b: Moment) -> Result<MappedMoment, ConvertError> {
        let unmapped = ConvertError::Unmapped { tick: b.floor() };
        if b < Moment::at(self.b0()) {
            return Err(unmapped);
        }
        let back = self.slope().recip();
        let Some((moment, rounded)) = on_line(b, self.b0(), self.a0(), back) else {
            // past every tick: a segment that ends, ends before
            return Err(if self.a1().is_some() { unmapped } else { ConvertError::Overflow });
        };
        if !self.contains(moment.floor()) {
            return Err(unmapped);
        }
        let (up, down) = back.parts();
        // at most 2^128 - 2^65 + 1, and what it is divided by is not 0
        let error = (u128::from(self.error()) * u128::from(up)).div_ceil(u128::from(down));
        let error = u64::try_from(error).ok().ok_or(ConvertError::Overflow)?;
        Ok(MappedMoment { moment, error, rounded })
    }
}

impl ClockMap {
    /// `moment` of the clock `clock` on the target clock, exactly, or told that it was rounded.
    ///
    /// Refused for another clock than [Self::from], in a gap, before the first segment and after the last, and past `i64`.
    /// See [MapSegment::map_moment] for a moment after the last tick of a segment.
    pub fn convert_moment(&self, clock: ClockKey, moment: Moment) -> Result<MappedMoment, ConvertError> {
        if clock != self.from() {
            return Err(ConvertError::WrongClock { expected: self.from(), got: clock });
        }
        let segment = self.segment_at(moment.floor()).ok_or(ConvertError::Unmapped { tick: moment.floor() })?;
        segment.map_moment(moment)
    }

    /// `moment` of the target clock `clock` back on the source clock, exactly, or told that it was rounded.
    ///
    /// Refused for another clock than [Self::to], where no source moment maps to it, past `i64`, and for a one-way map
    /// ([ConvertError::OneWay]). A segment owns the target clock from its start on, as in [Self::inverse].
    pub fn convert_moment_back(&self, clock: ClockKey, moment: Moment) -> Result<MappedMoment, ConvertError> {
        if clock != self.to() {
            return Err(ConvertError::WrongClock { expected: self.to(), got: clock });
        }
        if self.is_one_way() {
            return Err(ConvertError::OneWay);
        }
        // a two-way map increases, so its segments are in the order of their images too
        let after = self.segments().partition_point(|s| s.b0() <= moment.floor());
        let segment = after.checked_sub(1).and_then(|i| self.segments().get(i));
        segment.ok_or(ConvertError::Unmapped { tick: moment.floor() })?.unmap_moment(moment)
    }
}

#[cfg(test)]
mod tests {
    use exact_units::Ratio64;

    use super::*;

    fn line(a0: i64, b0: i64, up: u64, down: u64) -> MapSegment {
        MapSegment::new(Tick(a0), None, Tick(b0), Ratio64::new(up, down).expect("a rate"), 0).expect("a segment")
    }

    fn moment(whole: i64, num: u128, den: u128) -> Moment {
        Moment { whole, part: Fraction::of_parts(num, den) }
    }

    fn at(tick: i64) -> Moment {
        Moment::at(Tick(tick))
    }

    #[test]
    fn a_map_keeps_the_part_of_a_tick() {
        let to_slow = line(100, 7, 1, 1000);
        assert_eq!(at(1600).along_clamped(&to_slow), moment(8, 1, 2), "1500 ticks after the start");
        assert_eq!(at(99).along_clamped(&to_slow), moment(6, 999, 1000), "before the start");
        let to_fast = line(7, 100, 1000, 1);
        for tick in [-5, 0, 99, 1600, 1601] {
            let there = at(tick).along_clamped(&to_slow);
            assert_eq!(there.along_clamped(&to_fast), at(tick), "tick {tick} there and back");
        }
    }

    #[test]
    fn fractions_compare_exactly_past_what_a_product_holds() {
        let max = u128::MAX;
        // they differ by 1 / (max * (max - 1))
        assert!(moment(0, max - 2, max - 1) < moment(0, max - 1, max), "the products take 256 bits");
        assert_eq!(moment(0, 1, 3), moment(0, max / 3, max), "a third, twice");
        assert!(moment(0, 0, 1) < moment(0, 1, max), "nothing and next to nothing");
        assert!(moment(0, max - 1, max) < at(1), "below the next tick");
    }

    #[test]
    fn times_keep_their_order_over_many_maps() {
        // each rate has a denominator of 64 bits, so three of them are more than a fraction holds
        let rates = [u64::MAX, u64::MAX - 2, u64::MAX - 4, u64::MAX - 6].map(|down| line(0, 0, down - 1, down));
        let mapped = |tick: i64| rates.iter().fold(at(tick), |m, segment| m.along_clamped(segment));
        for tick in [i64::MIN + 9, -1_000_000_007, -2, -1, 0, 1, 1_000_000_007, i64::MAX - 9] {
            assert!(mapped(tick) < mapped(tick + 1), "tick {tick} and the next");
        }
    }

    #[test]
    fn a_time_past_the_last_tick_is_the_last() {
        let fast = line(0, 0, u64::MAX, 1);
        assert_eq!(at(i64::MAX).along_clamped(&fast), at(i64::MAX), "too late");
        assert_eq!(at(i64::MIN).along_clamped(&fast), at(i64::MIN), "too early");
        assert_eq!(at(2).along_clamped(&fast), at(i64::MAX), "within i128, not within a tick");
        assert_eq!(at(-2).along_clamped(&fast), at(i64::MIN), "the same before 0");
    }
}
