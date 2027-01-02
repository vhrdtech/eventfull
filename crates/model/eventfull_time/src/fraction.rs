//! Exact fractions of a tick, and the 256-bit integers their sums and products take.

use core::cmp::Ordering;
use core::hash::{Hash, Hasher};

/// A part of a tick: at least 0 and less than 1.
///
/// It need not be in lowest terms: its order, equality and hash go by its value.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Fraction {
    /// Less than `den`
    num: u128,
    /// Never 0
    den: u128,
}

impl Fraction {
    /// Nothing after a whole tick.
    pub(crate) const ZERO: Self = Self { num: 0, den: 1 };

    /// `num / den` as it is, for a `den` that is not 0 and a `num` below it.
    pub(crate) const fn of_parts(num: u128, den: u128) -> Self {
        debug_assert!(num < den, "a part of a tick is less than one");
        Self { num, den }
    }

    /// The numerator and the denominator, as they are.
    pub(crate) const fn parts(self) -> (u128, u128) {
        (self.num, self.den)
    }

    pub(crate) const fn is_zero(self) -> bool {
        self.num == 0
    }

    /// It in lowest terms: one pair of numbers for each value, `0 / 1` for 0.
    pub(crate) const fn reduced(self) -> Self {
        // `den` is not 0, so neither is the divisor
        let common = common_divisor(self.num, self.den);
        Self { num: self.num / common, den: self.den / common }
    }

    /// `self - other`, plus 1 where that is below 0, and whether it was. `None` where the lowest denominator of the result
    /// is past `u128`.
    pub(crate) fn minus(self, other: Self) -> Option<(Self, bool)> {
        let (a, b) = (self.reduced(), other.reduced());
        let common = common_divisor(a.den, b.den);
        let (left, right) = (a.den / common, b.den / common);
        // over `left * right * common`, the lowest denominator of both
        let (x, y) = (Wide::product(a.num, right), Wide::product(b.num, left));
        let below = x < y;
        let apart = if below { y.minus(x) } else { x.minus(y) };
        // what is in `apart` and in `left` or `right` too would be in `a.num` or `b.num`: only `common` can share with it
        let shared = common_divisor(apart.divided(Wide::from(common)).1.lo, common);
        let den = left.checked_mul(right)?.checked_mul(common / shared)?;
        // less than `den`, as the difference is less than 1
        let num = apart.divided(Wide::from(shared)).0.lo;
        Some((Self { num: if below { den - num } else { num }, den }, below))
    }

    /// `self + other`, less 1 where that is 1 or more, and whether it was. `None` where the lowest denominator of the result
    /// is past `u128`.
    pub(crate) fn plus(self, other: Self) -> Option<(Self, bool)> {
        if other.is_zero() {
            return Some((self, false));
        }
        // adding a fraction is taking away what it lacks to 1, and adding that 1
        let rest = Self { num: other.den - other.num, den: other.den };
        self.minus(rest).map(|(sum, below)| (sum, !below))
    }

    /// The closest `f64`, to its precision.
    #[expect(clippy::cast_precision_loss, reason = "the caller names the loss")]
    pub(crate) fn lossy(self) -> f64 {
        self.num as f64 / self.den as f64
    }
}

impl Ord for Fraction {
    fn cmp(&self, other: &Self) -> Ordering {
        compare(self.num, self.den, other.num, other.den)
    }
}

impl PartialOrd for Fraction {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Fraction {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Fraction {}

impl Hash for Fraction {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.reduced().parts().hash(state);
    }
}

/// The greatest divisor of both; the other where one is 0.
pub(crate) const fn common_divisor(mut a: u128, mut b: u128) -> u128 {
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

/// An unsigned integer of 256 bits, for what two `u128` multiply to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Wide {
    // first, as the derived order goes by it
    hi: u128,
    lo: u128,
}

impl From<u128> for Wide {
    fn from(lo: u128) -> Self {
        Self { hi: 0, lo }
    }
}

impl Wide {
    pub(crate) fn product(a: u128, b: u128) -> Self {
        let (lo, hi) = a.carrying_mul(b, 0);
        Self { hi, lo }
    }

    /// `self + other`, for a sum below 2^256.
    pub(crate) const fn plus(self, other: Self) -> Self {
        let (lo, carry) = self.lo.overflowing_add(other.lo);
        let hi = self.hi.wrapping_add(other.hi).wrapping_add(carry as u128);
        Self { hi, lo }
    }

    /// `self - other`, for an `other` not above it.
    const fn minus(self, other: Self) -> Self {
        let (lo, borrow) = self.lo.overflowing_sub(other.lo);
        let hi = self.hi.wrapping_sub(other.hi).wrapping_sub(borrow as u128);
        Self { hi, lo }
    }

    /// The low 128 bits: the number itself where it is below 2^128.
    pub(crate) const fn low(self) -> u128 {
        self.lo
    }

    /// Twice it and `bit`, for a number below 2^255.
    const fn doubled(self, bit: u128) -> Self {
        Self { hi: self.hi << 1 | self.lo >> 127, lo: self.lo << 1 | bit }
    }

    /// The quotient and the remainder of a division by `divisor`, which is not 0 and below 2^255.
    pub(crate) fn divided(self, divisor: Self) -> (Self, Self) {
        if self.hi == 0 && divisor.hi == 0 {
            return (Self::from(self.lo / divisor.lo), Self::from(self.lo % divisor.lo));
        }
        let (mut quotient, mut left) = (Self::from(0), Self::from(0));
        for part in [self.hi, self.lo] {
            for bit in (0..u128::BITS).rev() {
                left = left.doubled(part >> bit & 1);
                let fits = left >= divisor;
                if fits {
                    left = left.minus(divisor);
                }
                quotient = quotient.doubled(u128::from(fits));
            }
        }
        (quotient, left)
    }

    /// The first 64 bits after the point of `self / divisor`, rounded down, for a `divisor` above `self` and below 2^255.
    pub(crate) fn first_bits_of(self, divisor: Self) -> u64 {
        let (mut bits, mut left) = (0, self);
        for _ in 0..u64::BITS {
            left = left.doubled(0);
            let fits = left >= divisor;
            if fits {
                left = left.minus(divisor);
            }
            bits = bits << 1 | u64::from(fits);
        }
        bits
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAX: u128 = u128::MAX;

    #[test]
    fn a_wide_division_undoes_a_product() {
        for (a, b, rest) in [(MAX, MAX, MAX - 1), (MAX, 3, 2), (1 << 127, 1 << 100, 5), (7, 9, 8), (0, MAX, 1)] {
            let whole = Wide::product(a, b).plus(Wide::from(rest));
            assert_eq!(whole.divided(Wide::from(b)), (Wide::from(a), Wide::from(rest)), "{a} * {b} + {rest}");
        }
        // a divisor past 128 bits
        let divisor = Wide::product(MAX, 1 << 64);
        let whole = Wide::product(MAX, 5 << 64).plus(Wide::from(77));
        assert_eq!(whole.divided(divisor), (Wide::from(5), Wide::from(77)));
    }

    #[test]
    fn the_bits_after_the_point_are_rounded_down() {
        let divisor = Wide::product(MAX, 3);
        assert_eq!(Wide::from(MAX).first_bits_of(divisor), u64::MAX / 3, "a third");
        assert_eq!(Wide::from(1).first_bits_of(divisor), 0, "next to nothing");
        assert_eq!(divisor.minus(Wide::from(1)).first_bits_of(divisor), u64::MAX, "next to one");
    }

    #[test]
    fn a_result_past_the_denominators_is_none() {
        let (a, b) = (Fraction::of_parts(1, MAX), Fraction::of_parts(1, MAX - 1));
        assert_eq!(a.minus(b), None);
        assert_eq!(a.plus(b), None);
        // the denominators are large, that of the result is not
        let (c, d) = (Fraction::of_parts(MAX / 3 + 1, MAX), Fraction::of_parts(1, MAX));
        assert_eq!(c.minus(d), Some((Fraction::of_parts(1, 3), false)));
        assert_eq!(d.minus(c), Some((Fraction::of_parts(2, 3), true)));
        assert_eq!(Fraction::of_parts(MAX - 1, MAX).plus(d), Some((Fraction::ZERO, true)));
    }
}
