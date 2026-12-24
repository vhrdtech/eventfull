//! A time between two ticks, to order items of several clocks.

use std::cmp::Ordering;

use eventfull_time::MapSegment;

/// A time in ticks of a clock, with the part of a tick after it as an exact fraction.
///
/// A tick of a fast clock lies between two of a slow one: rounded, two items of the fast clock would count as equal. The
/// fraction stays exact over any two maps, and over more of them as long as the numbers of their rates multiply to less than
/// 2^128. Past that it is rounded down to about 2^-63 of a tick, the same way for all times on the same maps.
#[derive(Debug, Clone, Copy)]
pub(super) struct Moment {
    whole: i64,
    /// Less than `den`
    num: u128,
    /// Never 0
    den: u128,
}

impl Moment {
    /// The time of `tick`.
    pub(super) const fn at(tick: i64) -> Self {
        Self { whole: tick, num: 0, den: 1 }
    }

    /// The last tick at or before it.
    pub(super) const fn whole(self) -> i64 {
        self.whole
    }

    /// It on the line of `segment`, inside the segment or not. A time that no tick has room for is the first or the last.
    pub(super) fn along(self, segment: &MapSegment) -> Self {
        let (up, down) = segment.slope().parts();
        let (up, down) = (u128::from(up), u128::from(down));
        let Some((whole, num, den)) = self.scaled(i128::from(segment.a0().0), up, down) else {
            return Self::at(if self.whole < segment.a0().0 { i64::MIN } else { i64::MAX });
        };
        match whole.checked_add(i128::from(segment.b0().0)).map(i64::try_from) {
            Some(Ok(whole)) => Self { whole, num, den },
            _ => Self::at(if whole < 0 { i64::MIN } else { i64::MAX }),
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

        let exact = Rest::new(self.num, self.den, up);
        // `num` is below the denominator it had before the division
        let fits = exact.den.checked_mul(down).is_some() && self.den.checked_mul(exact.up).is_some();
        let rest = if fits { exact } else { Rest::coarse(self.num, self.den, up) };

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
        let excess = (u128::BITS - den.leading_zeros()).saturating_sub(u64::BITS);
        let den = (den >> excess).max(1);
        Self::new((num >> excess).min(den - 1), den, up)
    }
}

/// The greatest divisor of both; the other where one is 0.
const fn common_divisor(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// `a / b` against `c / d`, exactly: their products may take 256 bits. No denominator is 0.
fn compare(mut a: u128, mut b: u128, mut c: u128, mut d: u128) -> Ordering {
    loop {
        let (left, right) = (a % b, c % d);
        let whole = (a / b).cmp(&(c / d));
        if whole.is_ne() || left == 0 || right == 0 {
            return whole.then(left.min(1).cmp(&right.min(1)));
        }
        // `left / b` against `right / d` is `d / right` against `b / left`
        (a, b, c, d) = (d, right, b, left);
    }
}

impl Ord for Moment {
    fn cmp(&self, other: &Self) -> Ordering {
        self.whole.cmp(&other.whole).then_with(|| compare(self.num, self.den, other.num, other.den))
    }
}

impl PartialOrd for Moment {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Moment {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Moment {}

#[cfg(test)]
mod tests {
    use eventfull_time::Tick;
    use ww_tape::Ratio64;

    use super::*;

    fn line(a0: i64, b0: i64, up: u64, down: u64) -> MapSegment {
        MapSegment::new(Tick(a0), None, Tick(b0), Ratio64::new(up, down).expect("a rate"), 0).expect("a segment")
    }

    fn moment(whole: i64, num: u128, den: u128) -> Moment {
        Moment { whole, num, den }
    }

    #[test]
    fn a_map_keeps_the_part_of_a_tick() {
        let to_slow = line(100, 7, 1, 1000);
        assert_eq!(Moment::at(1600).along(&to_slow), moment(8, 1, 2), "1500 ticks after the start");
        assert_eq!(Moment::at(99).along(&to_slow), moment(6, 999, 1000), "before the start");
        let to_fast = line(7, 100, 1000, 1);
        for tick in [-5, 0, 99, 1600, 1601] {
            let there = Moment::at(tick).along(&to_slow);
            assert_eq!(there.along(&to_fast), Moment::at(tick), "tick {tick} there and back");
        }
    }

    #[test]
    fn fractions_compare_exactly_past_what_a_product_holds() {
        let max = u128::MAX;
        // they differ by 1 / (max * (max - 1))
        assert!(moment(0, max - 2, max - 1) < moment(0, max - 1, max), "the products take 256 bits");
        assert_eq!(moment(0, 1, 3), moment(0, max / 3, max), "a third, twice");
        assert!(moment(0, 0, 1) < moment(0, 1, max), "nothing and next to nothing");
        assert!(moment(0, max - 1, max) < Moment::at(1), "below the next tick");
    }

    #[test]
    fn times_keep_their_order_over_many_maps() {
        // each rate has a denominator of 64 bits, so three of them are more than a fraction holds
        let rates = [u64::MAX, u64::MAX - 2, u64::MAX - 4, u64::MAX - 6].map(|down| line(0, 0, down - 1, down));
        let mapped = |tick: i64| rates.iter().fold(Moment::at(tick), |at, segment| at.along(segment));
        for tick in [i64::MIN + 9, -1_000_000_007, -2, -1, 0, 1, 1_000_000_007, i64::MAX - 9] {
            assert!(mapped(tick) < mapped(tick + 1), "tick {tick} and the next");
        }
    }

    #[test]
    fn a_time_past_the_last_tick_is_the_last() {
        let fast = line(0, 0, u64::MAX, 1);
        assert_eq!(Moment::at(i64::MAX).along(&fast), Moment::at(i64::MAX), "too late");
        assert_eq!(Moment::at(i64::MIN).along(&fast), Moment::at(i64::MIN), "too early");
        assert_eq!(Moment::at(2).along(&fast), Moment::at(i64::MAX), "within i128, not within a tick");
        assert_eq!(Moment::at(-2).along(&fast), Moment::at(i64::MIN), "the same before 0");
    }
}
