//! Quantiles of any number of values from counts per bucket: a bucket holds the numbers that share their sign, their
//! exponent and the first [SUB_BITS] bits after it.

/// Bits of the fraction a bucket keeps: a bucket spans at most a 512th of its numbers.
const SUB_BITS: u32 = 9;
/// Buckets of one sign and exponent: a page.
const PAGE: usize = 1 << SUB_BITS;
/// Pages held at most, one for each sign and exponent: 16 MiB if values of every one come. Measured values come from
/// a few tens.
const PAGES_MAX: usize = 4096;
/// Bits below a bucket's.
const REST: u32 = 52 - SUB_BITS;

/// The bits of `x` a bucket and its page go by.
fn slot(x: f64) -> (usize, usize) {
    let bits = x.to_bits() >> REST;
    ((bits >> SUB_BITS) as usize, bits as usize & (PAGE - 1))
}

/// Counts of finite values per bucket.
#[derive(Debug, Clone, Default)]
pub(crate) struct Quantiles {
    /// By sign and exponent, at most [PAGES_MAX]; empty until the first value
    pages: Vec<Option<Box<[u64; PAGE]>>>,
    /// Values that are 0: counted apart, as the bucket of 0 holds the smallest numbers there are too
    zeros: u64,
}

impl Quantiles {
    /// Count the finite `value` `times` times.
    pub fn add(&mut self, value: f64, times: u64) {
        if value == 0.0 {
            self.zeros += times;
            return;
        }
        if self.pages.is_empty() {
            self.pages.resize(PAGES_MAX, None);
        }
        let (page, at) = slot(value);
        if let Some(page) = self.pages.get_mut(page)
            && let Some(c) = page.get_or_insert_with(|| Box::new([0; PAGE])).get_mut(at)
        {
            *c += times;
        }
    }

    /// The least and the greatest number of the bucket that holds the value of rank `rank`, 1 for the least value;
    /// None past the last.
    pub fn of_rank(&self, rank: u64) -> Option<(f64, f64)> {
        let mut passed = 0u64;
        let half = PAGES_MAX / 2;
        // the second half are the negative numbers, which grow as their bits shrink
        for p in (half..PAGES_MAX).rev().chain(0..half) {
            if p == 0 {
                passed += self.zeros;
                if self.zeros > 0 && passed >= rank {
                    return Some((0.0, 0.0));
                }
            }
            let Some(Some(page)) = self.pages.get(p) else {
                continue;
            };
            for i in 0..PAGE {
                let s = if p < half { i } else { PAGE - 1 - i };
                let count = page.get(s).copied().unwrap_or(0);
                passed += count;
                if count > 0 && passed >= rank {
                    let bits = (((p << SUB_BITS) | s) as u64) << REST;
                    let (near, far) = (f64::from_bits(bits), f64::from_bits(bits | ((1 << REST) - 1)));
                    return Some((near.min(far), near.max(far)));
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rank_lies_in_its_bucket() {
        let mut values: Vec<f64> = (-400..400).map(|i| f64::from(i) * 1.37 + 0.01).collect();
        values.extend([0.0, 5e-324, f64::MAX, f64::MIN, -1e-200]);
        let mut q = Quantiles::default();
        for v in &values {
            q.add(*v, 1);
        }
        values.sort_by(f64::total_cmp);
        for (rank, v) in (1..).zip(&values) {
            let (least, most) = q.of_rank(rank).expect("a value of the rank");
            assert!(least <= *v && *v <= most, "rank {rank}: {v} in {least}..={most}");
            let is_subnormal = v.is_subnormal();
            assert!(most - least <= v.abs() / 512.0 || is_subnormal, "rank {rank}: a 512th of {v}");
        }
        assert_eq!(q.of_rank(values.len() as u64 + 1), None);
    }

    #[test]
    fn no_value_has_no_rank() {
        assert_eq!(Quantiles::default().of_rank(1), None);
    }
}
