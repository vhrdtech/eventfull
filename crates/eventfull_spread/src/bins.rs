//! Bins that find their own range: a power of two wide, on multiples of their width, at most [BINS_MAX] of them.

/// Bins held at most: a value further out makes every bin twice as wide until they fit.
pub const BINS_MAX: usize = 512;

/// The least and the greatest exponent of a bin's width: from the least normal `f64` to where the largest one takes
/// under [BINS_MAX] bins.
const EXP_MIN: i32 = -1022;
const EXP_MAX: i32 = 1023;

/// 2 to the power of `exp`, exact; `exp` from [EXP_MIN] to [EXP_MAX].
pub(crate) fn pow2(exp: i32) -> f64 {
    let biased = exp.clamp(EXP_MIN, EXP_MAX) + 1023;
    f64::from_bits(u64::from(biased.unsigned_abs()) << 52)
}

/// The bin of width `2^exp` that holds `x`: `floor(x / 2^exp)`.
#[expect(
    clippy::cast_possible_truncation,
    reason = "one past an i64 saturates, and the bins grow until it fits"
)]
fn index(x: f64, exp: i32) -> i64 {
    let at = x * pow2(-exp);
    if at == 0.0 && x < 0.0 {
        // so small that the product is 0: still in the bin below it
        return -1;
    }
    at.floor() as i64
}

/// The first width to try for bins that hold both `a` and `b`: never wider than needed.
fn first_exp(a: f64, b: f64) -> i32 {
    // halves, so the distance of the two largest numbers stays finite
    let half = (a / 2.0 - b / 2.0).abs();
    if half == 0.0 {
        return EXP_MIN;
    }
    // of half a distance from 2^e up, the two lie 512 bins of 2^(e - 8) apart or more
    (libm::ilogb(half) - 8).max(EXP_MIN)
}

/// Values counted into bins.
///
/// The width and the counts depend on the values alone, never on their order: the width is the least power of two at
/// which [BINS_MAX] bins hold them all.
#[derive(Debug, Clone, Default)]
pub(crate) struct Bins {
    /// The width's exponent, once two values differ
    exp: i32,
    /// The index of the first bin held
    first: i64,
    /// Empty while every value was the same
    counts: Vec<u64>,
    /// The one value so far, and how often it came
    same: Option<(f64, u64)>,
}

/// Bins as a picture shows them, joined until few enough.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Shown {
    None,
    /// Every value was this one
    Same(f64, u64),
    /// Bins of width `2^exp`, the first from `first * 2^exp`
    Bins {
        exp: i32,
        first: i64,
        counts: Vec<u64>,
    },
}

impl Bins {
    /// Count the finite `value` `times` times.
    pub fn add(&mut self, value: f64, times: u64) {
        if self.counts.is_empty() {
            match &mut self.same {
                None => {
                    self.same = Some((value, times));
                    return;
                }
                Some((same, count)) if *same == value => {
                    *count += times;
                    return;
                }
                Some((same, count)) => {
                    let (same, count) = (*same, *count);
                    self.exp = first_exp(same, value);
                    self.first = index(same, self.exp);
                    self.counts.push(count);
                }
            }
        }
        loop {
            let at = index(value, self.exp);
            let last = self.first + (signed(self.counts.len()) - 1);
            let (low, high) = (self.first.min(at), last.max(at));
            let len = high.saturating_sub(low);
            if len < signed(BINS_MAX) {
                if at < self.first {
                    let more = self.first.abs_diff(at) as usize;
                    self.counts.splice(0..0, std::iter::repeat_n(0, more));
                    self.first = at;
                }
                let slot = at.abs_diff(self.first) as usize;
                if slot >= self.counts.len() {
                    self.counts.resize(slot + 1, 0);
                }
                if let Some(c) = self.counts.get_mut(slot) {
                    *c += times;
                }
                return;
            }
            (self.first, self.counts) = joined(self.first, &self.counts);
            self.exp += 1;
        }
    }

    /// At most `bins_max` bins (2 at least), none narrower than `2^exp_min`.
    pub fn shown(&self, bins_max: usize, exp_min: Option<i32>) -> Shown {
        if self.counts.is_empty() {
            return self.same.map_or(Shown::None, |(v, n)| Shown::Same(v, n));
        }
        let (mut exp, mut first, mut counts) = (self.exp, self.first, self.counts.clone());
        while counts.len() > bins_max.max(2) || exp_min.is_some_and(|min| exp < min) {
            (first, counts) = joined(first, &counts);
            exp += 1;
        }
        Shown::Bins { exp, first, counts }
    }
}

/// A number of bins as an index.
fn signed(bins: usize) -> i64 {
    i64::try_from(bins).unwrap_or(i64::MAX)
}

/// Bins twice as wide: each holds the two whose indexes halve to its own.
fn joined(first: i64, counts: &[u64]) -> (i64, Vec<u64>) {
    let wide = first.div_euclid(2);
    let odd = first.rem_euclid(2) as usize;
    let mut out = vec![0u64; (counts.len() + odd).div_ceil(2)];
    for (i, c) in counts.iter().enumerate() {
        if let Some(o) = out.get_mut(usize::midpoint(i, odd)) {
            *o += c;
        }
    }
    (wide, out)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    fn counted(values: &[f64]) -> Bins {
        let mut b = Bins::default();
        for v in values {
            b.add(*v, 1);
        }
        b
    }

    /// The bins of `values` counted with the range known beforehand: the least width at which they fit.
    fn naive(values: &[f64]) -> (i32, i64, Vec<u64>) {
        let (exp, at) = (EXP_MIN..=EXP_MAX)
            .find_map(|exp| {
                let at: Vec<f64> = values.iter().map(|v| (v * pow2(-exp)).floor()).collect();
                let least = at.iter().copied().fold(f64::INFINITY, f64::min);
                let most = at.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                (most - least < BINS_MAX as f64 && most.abs() < pow2(62)).then_some((exp, at))
            })
            .expect("some width fits");
        let mut by_bin = BTreeMap::new();
        for i in at {
            *by_bin.entry(i as i64).or_insert(0u64) += 1;
        }
        let (first, last) = (*by_bin.keys().next().expect("one"), *by_bin.keys().last().expect("one"));
        (exp, first, (first..=last).map(|i| by_bin.get(&i).copied().unwrap_or(0)).collect())
    }

    fn same_as_naive(values: &[f64]) {
        let (exp, first, counts) = naive(values);
        let expected = Shown::Bins { exp, first, counts };
        assert_eq!(counted(values).shown(BINS_MAX, None), expected, "{values:?}");
        let mut back = values.to_vec();
        back.reverse();
        assert_eq!(counted(&back).shown(BINS_MAX, None), expected, "in any order: {values:?}");
    }

    #[test]
    fn bins_equal_those_of_a_range_known_beforehand() {
        same_as_naive(&[0.0, 1.0]);
        same_as_naive(&[0.0, 511.0, 3.0]);
        same_as_naive(&[0.0, 512.0, 3.0]);
        same_as_naive(&[-1.0, 1e-9, 7.25, -1024.0, 3e5]);
        same_as_naive(&[1e15, 1e15 + 0.125, 1e15 + 1.0]);
        let wave: Vec<f64> = (0..5000).map(|i| f64::from((i * 7919) % 4801 - 2400) * 0.37).collect();
        same_as_naive(&wave);
    }

    #[test]
    fn the_largest_and_the_least_numbers_fit() {
        for values in [[f64::MIN, f64::MAX], [0.0, 5e-324], [-5e-324, f64::MAX], [1.0, 1.0 + f64::EPSILON]] {
            let Shown::Bins { counts, .. } = counted(&values).shown(BINS_MAX, None) else {
                panic!("two values in bins: {values:?}");
            };
            assert_eq!(counts.iter().sum::<u64>(), 2, "{values:?}");
            assert!(counts.len() <= BINS_MAX);
        }
    }

    #[test]
    fn a_tiny_negative_value_stays_below_zero() {
        let Shown::Bins { first, counts, .. } = counted(&[-1e-300, 1e300]).shown(BINS_MAX, None) else {
            panic!("bins");
        };
        assert_eq!((first, counts.first()), (-1, Some(&1)));
    }

    #[test]
    fn one_value_is_no_bin() {
        assert_eq!(counted(&[]).shown(8, None), Shown::None);
        assert_eq!(counted(&[2.5; 3]).shown(8, None), Shown::Same(2.5, 3));
    }

    #[test]
    fn shown_bins_are_joined_to_the_number_and_the_width_asked() {
        let values: Vec<f64> = (0..300).map(f64::from).collect();
        let Shown::Bins { exp, first, counts } = counted(&values).shown(40, None) else {
            panic!("bins");
        };
        assert_eq!((exp, first), (3, 0));
        assert_eq!(counts, [vec![8; 37], vec![4]].concat());
        let whole = counted(&[0.0, 1.0, 1.0]).shown(BINS_MAX, Some(0));
        assert_eq!(whole, Shown::Bins { exp: 0, first: 0, counts: vec![1, 2] });
        let around = counted(&[-1.0, 1.0]).shown(1, None);
        assert!(matches!(around, Shown::Bins { counts, .. } if counts == [1, 1]), "bins either side of 0 never join");
    }
}
