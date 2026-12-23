//! What was counted of one field, channel or grid value: [Spread].

use crate::bins::{Bins, Shown, pow2};
use crate::quantiles::Quantiles;

/// What the sum is kept at, so the sum of the largest numbers stays finite: `2^SUM_EXP` of the values.
const SUM_EXP: i32 = -64;

/// How the bins lie along the values.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scale {
    /// Bins of one width.
    Linear,
    /// Bins of one ratio, over the positive values; the others are [Spread::not_positive].
    Log,
}

/// One bin: the values from `least` up to, and without, `end`. The one bin of values that are all the same has that
/// value for both.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bin {
    /// Where it starts.
    pub least: f64,
    /// Where the next one starts.
    pub end: f64,
    /// Values in it.
    pub count: u64,
}

/// A number known to lie from `least` to `most`; exact where the two are equal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Near {
    /// The least it can be.
    pub least: f64,
    /// The most it can be.
    pub most: f64,
}

impl Near {
    /// Whether the number is known exactly.
    pub fn is_exact(&self) -> bool {
        self.least == self.most
    }

    /// The number, or the middle of where it lies.
    pub fn value(&self) -> f64 {
        if self.is_exact() {
            self.least
        } else {
            self.least / 2.0 + self.most / 2.0
        }
    }
}

/// The values counted of one field, one channel of a series or one value of a grid's cells.
///
/// Least, most, the counts and the bins are exact. The mean is a compensated sum's. A quantile is known to within a
/// 512th, and exactly for whole numbers under 1024.
#[derive(Debug, Clone, Default)]
pub struct Spread {
    count: u64,
    least: f64,
    most: f64,
    /// Whether a value is no whole number
    fraction: bool,
    sum: f64,
    /// What the sum lost by rounding
    lost: f64,
    linear: Bins,
    log: Bins,
    not_positive: u64,
    quantiles: Quantiles,
    nan: u64,
    below: u64,
    above: u64,
    absent: u64,
    unread: u64,
}

impl Spread {
    /// Count `value` once.
    pub fn add(&mut self, value: f64) {
        self.add_many(value, 1);
    }

    /// Count `value` `times` times.
    #[expect(clippy::cast_precision_loss, reason = "a count under 2^53")]
    pub fn add_many(&mut self, value: f64, times: u64) {
        if times == 0 {
            return;
        }
        if !value.is_finite() {
            let n = match value {
                f64::INFINITY => &mut self.above,
                f64::NEG_INFINITY => &mut self.below,
                _ => &mut self.nan,
            };
            *n += times;
            return;
        }
        // -0 is 0
        let value = value + 0.0;
        if self.count == 0 {
            (self.least, self.most) = (value, value);
        } else {
            self.least = self.least.min(value);
            self.most = self.most.max(value);
        }
        self.count += times;
        self.fraction |= value.fract() != 0.0;
        let (part, n) = (value * pow2(SUM_EXP), times as f64);
        let product = part * n;
        self.sum_up(product);
        if times > 1 {
            self.sum_up(libm::fma(part, n, -product));
        }
        self.linear.add(value, times);
        if value > 0.0 {
            self.log.add(libm::log2(value), times);
        } else {
            self.not_positive += times;
        }
        self.quantiles.add(value, times);
    }

    /// Neumaier's sum: what each addition rounds away is kept apart.
    fn sum_up(&mut self, x: f64) {
        let sum = self.sum + x;
        self.lost += if self.sum.abs() >= x.abs() {
            (self.sum - sum) + x
        } else {
            (x - sum) + self.sum
        };
        self.sum = sum;
    }

    /// Count `times` items that hold no such field.
    pub(crate) fn add_absent(&mut self, times: u64) {
        self.absent += times;
    }

    /// Count `times` values that did not read.
    pub(crate) fn add_unread(&mut self, times: u64) {
        self.unread += times;
    }

    /// Finite values counted: those the bins and the numbers are of.
    pub fn count(&self) -> u64 {
        self.count
    }

    /// The least finite value; None without one.
    pub fn least(&self) -> Option<f64> {
        (self.count > 0).then_some(self.least)
    }

    /// The greatest finite value; None without one.
    pub fn most(&self) -> Option<f64> {
        (self.count > 0).then_some(self.most)
    }

    /// The mean of the finite values; None without one.
    #[expect(clippy::cast_precision_loss, reason = "a count under 2^53")]
    pub fn mean(&self) -> Option<f64> {
        let mean = (self.sum + self.lost) / self.count as f64 * pow2(-SUM_EXP);
        (self.count > 0).then(|| mean.clamp(self.least, self.most))
    }

    /// The value that `per_mille` thousandths of the finite values are at or under: the one of rank
    /// `ceil(count * per_mille / 1000)`, the least for 0; None without a value. `per_mille` over 1000 counts as 1000.
    pub fn quantile(&self, per_mille: u32) -> Option<Near> {
        let rank = (u128::from(self.count) * u128::from(per_mille.min(1000))).div_ceil(1000);
        let (least, most) = self.quantiles.of_rank(u64::try_from(rank).unwrap_or(u64::MAX).max(1))?;
        let (least, most) = if self.fraction {
            (least, most)
        } else {
            (least.ceil(), most.floor())
        };
        Some(Near { least: least.max(self.least), most: most.min(self.most) })
    }

    /// The middle value: half of the values are at or under it. Of an even number of values, the lower of the two.
    pub fn middle(&self) -> Option<Near> {
        self.quantile(500)
    }

    /// Whether every finite value is a whole number.
    pub fn is_whole(&self) -> bool {
        !self.fraction
    }

    /// The values in at most `bins_max` bins, 2 at least, the empty ones among them included; none without a value on
    /// the scale. A linear bin is a power of two wide, and of whole numbers no narrower than 1. A log bin spans a
    /// power of two of the logarithm, as [libm] rounds it.
    ///
    /// More than [BINS_MAX](crate::BINS_MAX) are never held.
    #[expect(clippy::cast_precision_loss, reason = "a bin's index times its width is a value's own size")]
    pub fn bins(&self, scale: Scale, bins_max: usize) -> Vec<Bin> {
        let (bins, exp_min) = match scale {
            Scale::Linear => (&self.linear, self.is_whole().then_some(0)),
            Scale::Log => (&self.log, None),
        };
        let value = |x: f64| match scale {
            Scale::Linear => x,
            Scale::Log => libm::exp2(x),
        };
        match bins.shown(bins_max, exp_min) {
            Shown::None => Vec::new(),
            Shown::Same(_, count) => {
                // with values at or under 0 beside them, the greatest is the one positive value known
                let least = if self.not_positive == 0 || scale == Scale::Linear {
                    self.least
                } else {
                    self.most
                };
                vec![Bin { least, end: self.most, count }]
            }
            Shown::Bins { exp, first, counts } => {
                let edge = |i: i64| value(i as f64 * pow2(exp));
                (first..).zip(counts).map(|(i, count)| Bin { least: edge(i), end: edge(i + 1), count }).collect()
            }
        }
    }

    /// Finite values at or under 0, in no log bin.
    pub fn not_positive(&self) -> u64 {
        self.not_positive
    }

    /// Values that are not a number.
    pub fn nan(&self) -> u64 {
        self.nan
    }

    /// Values of minus infinity.
    pub fn below(&self) -> u64 {
        self.below
    }

    /// Values of infinity.
    pub fn above(&self) -> u64 {
        self.above
    }

    /// Items that hold no such field: of another enum variant, or written before the field was.
    pub fn absent(&self) -> u64 {
        self.absent
    }

    /// Values not read: items whose payload does not decode, and what lies in damaged or lost chunks.
    pub fn unread(&self) -> u64 {
        self.unread
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn counted(values: &[f64]) -> Spread {
        let mut s = Spread::default();
        for v in values {
            s.add(*v);
        }
        s
    }

    #[test]
    fn nothing_counted_has_no_numbers() {
        let s = counted(&[]);
        assert_eq!((s.count(), s.least(), s.most(), s.mean()), (0, None, None, None));
        assert_eq!((s.middle(), s.bins(Scale::Linear, 10), s.bins(Scale::Log, 10)), (None, vec![], vec![]));
    }

    #[test]
    fn no_number_is_counted_apart() {
        let s = counted(&[f64::NAN, 1.0, f64::INFINITY, 3.0, f64::NEG_INFINITY, f64::NAN]);
        assert_eq!((s.count(), s.nan(), s.below(), s.above()), (2, 2, 1, 1));
        assert_eq!((s.least(), s.most(), s.mean()), (Some(1.0), Some(3.0), Some(2.0)));
        let only = counted(&[f64::NAN]);
        assert_eq!((only.mean(), only.middle(), only.nan()), (None, None, 1));
    }

    #[test]
    fn one_value_is_every_number_and_one_bin() {
        let s = counted(&[0.1; 7]);
        let exact = Some(Near { least: 0.1, most: 0.1 });
        assert_eq!(
            (s.least(), s.most(), s.mean(), s.middle(), s.quantile(950)),
            (Some(0.1), Some(0.1), Some(0.1), exact, exact)
        );
        let one = vec![Bin { least: 0.1, end: 0.1, count: 7 }];
        assert_eq!((s.bins(Scale::Linear, 10), s.bins(Scale::Log, 10)), (one.clone(), one));
        let mixed = counted(&[-1.0, 0.1, 0.1]);
        assert_eq!(mixed.bins(Scale::Log, 10), [Bin { least: 0.1, end: 0.1, count: 2 }]);
    }

    #[test]
    fn many_at_once_equal_one_at_a_time() {
        let mut many = Spread::default();
        many.add_many(0.1, 1000);
        many.add_many(-3.0, 10);
        let one = counted(&[vec![0.1; 1000], vec![-3.0; 10]].concat());
        assert_eq!((many.count(), many.mean(), many.middle()), (one.count(), one.mean(), one.middle()));
        assert_eq!(many.bins(Scale::Linear, 100), one.bins(Scale::Linear, 100));
    }

    #[test]
    fn whole_numbers_have_exact_quantiles_and_whole_bins() {
        let values: Vec<f64> = (0..1000).rev().map(f64::from).collect();
        let s = counted(&values);
        assert_eq!(s.middle().map(|m| (m.least, m.most)), Some((499.0, 499.0)));
        assert_eq!(s.quantile(950).map(|m| m.value()), Some(949.0));
        assert_eq!((s.quantile(0).map(|m| m.value()), s.quantile(1000).map(|m| m.value())), (Some(0.0), Some(999.0)));
        let two = counted(&[4.0, 5.0]).bins(Scale::Linear, 100);
        assert_eq!(two, [Bin { least: 4.0, end: 5.0, count: 1 }, Bin { least: 5.0, end: 6.0, count: 1 }]);
    }

    #[test]
    fn log_bins_leave_out_what_has_no_logarithm() {
        let s = counted(&[-1.0, 0.0, -0.0, 1.0, 10.0, 1000.0]);
        assert_eq!(s.not_positive(), 3);
        let bins = s.bins(Scale::Log, 5);
        assert_eq!(bins.iter().map(|b| b.count).sum::<u64>(), 3);
        assert!(bins.len() <= 5);
        assert!(bins.iter().any(|b| b.least <= 1000.0 && 1000.0 < b.end && b.count > 0), "{bins:?}");
        assert!(bins.iter().all(|b| (b.end / b.least).log2().fract() == 0.0), "one ratio: {bins:?}");
    }

    #[test]
    fn the_sum_keeps_small_values_and_the_largest() {
        let s = counted(&[1e16, 1.0, 1.0, -1e16]);
        assert_eq!(s.mean(), Some(0.5));
        assert_eq!(counted(&[f64::MAX, f64::MAX]).mean(), Some(f64::MAX));
    }
}
