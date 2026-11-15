//! Exact integer helpers: division with a named rounding, a value on a line, the best fraction of `u64` parts.

use exact_units::{Ratio64, Rounding};

/// `n / d` rounded by `r`, for `d > 0`; `None` only for `d <= 0`.
pub(crate) fn div_round(n: i128, d: i128, r: Rounding) -> Option<i128> {
    if d <= 0 {
        return None;
    }
    let q = n.div_euclid(d);
    let rem = n.rem_euclid(d);
    if rem == 0 {
        return Some(q);
    }
    // q <= n/d < q + 1; `twice` against d says where the quotient sits between them
    let up = match r {
        Rounding::Floor => false,
        Rounding::Ceil => true,
        Rounding::Truncate => n < 0,
        Rounding::NearestEven | Rounding::NearestAway | Rounding::NearestCeil => {
            let twice = rem.checked_mul(2)?;
            match twice.cmp(&d) {
                core::cmp::Ordering::Less => false,
                core::cmp::Ordering::Greater => true,
                core::cmp::Ordering::Equal => match r {
                    Rounding::NearestEven => q.rem_euclid(2) != 0,
                    Rounding::NearestAway => n > 0,
                    _ => true,
                },
            }
        }
    };
    if up { q.checked_add(1) } else { Some(q) }
}

/// `d · slope` exactly, as a whole part and a remainder in `[0, den)`: `d · num = whole · den + rem`.
pub(crate) fn mul_slope(d: i128, slope: Ratio64) -> Option<(i128, u64)> {
    let (num, den) = slope.parts();
    let p = d.checked_mul(i128::from(num))?;
    let den = i128::from(den);
    let rem = u64::try_from(p.rem_euclid(den)).ok()?;
    Some((p.div_euclid(den), rem))
}

/// `d · slope` rounded by `r`.
pub(crate) fn mul_slope_rounded(d: i128, slope: Ratio64, r: Rounding) -> Option<i128> {
    let (num, den) = slope.parts();
    div_round(d.checked_mul(i128::from(num))?, i128::from(den), r)
}

/// The closest fraction to `num / den` whose parts both fit `u64`, by continued fractions, with a bound on how far
/// it is: `|num/den - p/q| < 1 / (q · bound_den)`. `bound_den` is `None` when the fraction is exact (`p/q` is
/// `num/den`), else the denominator of the next convergent, saturated at `u128::MAX`.
pub(crate) fn best_ratio64(num: u128, den: u128) -> Option<(Ratio64, Option<u128>)> {
    if num == 0 || den == 0 {
        return None;
    }
    // convergents h/k: h_{-1} = 1, h_{-2} = 0; k_{-1} = 0, k_{-2} = 1
    let (mut h0, mut h1) = (0u128, 1u128);
    let (mut k0, mut k1) = (1u128, 0u128);
    let (mut x, mut y) = (num, den);
    let mut best: Option<(u128, u128)> = None;
    while y != 0 {
        let a = x / y;
        (x, y) = (y, x % y);
        let h = a.checked_mul(h1).and_then(|v| v.checked_add(h0));
        let k = a.checked_mul(k1).and_then(|v| v.checked_add(k0));
        let fits = |v: Option<u128>| v.is_some_and(|v| v <= u128::from(u64::MAX));
        if !fits(h) || !fits(k) {
            // the next convergent's denominator bounds the error of the last one that fits
            let next_den = k.unwrap_or(u128::MAX);
            let (p, q) = best?;
            return Some((Ratio64::new(u64::try_from(p).ok()?, u64::try_from(q).ok()?)?, Some(next_den)));
        }
        let (Some(h), Some(k)) = (h, k) else { return None };
        (h0, h1) = (h1, h);
        (k0, k1) = (k1, k);
        best = Some((h, k));
    }
    let (p, q) = best?;
    Some((Ratio64::new(u64::try_from(p).ok()?, u64::try_from(q).ok()?)?, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn div_round_modes() {
        assert_eq!(div_round(7, 2, Rounding::Floor), Some(3));
        assert_eq!(div_round(-7, 2, Rounding::Floor), Some(-4));
        assert_eq!(div_round(-7, 2, Rounding::Ceil), Some(-3));
        assert_eq!(div_round(-7, 2, Rounding::Truncate), Some(-3));
        assert_eq!(div_round(5, 2, Rounding::NearestEven), Some(2));
        assert_eq!(div_round(7, 2, Rounding::NearestEven), Some(4));
        assert_eq!(div_round(-5, 2, Rounding::NearestAway), Some(-3));
        assert_eq!(div_round(-5, 2, Rounding::NearestCeil), Some(-2));
        assert_eq!(div_round(7, 3, Rounding::NearestEven), Some(2));
        assert_eq!(div_round(8, 3, Rounding::NearestEven), Some(3));
        assert_eq!(div_round(6, 3, Rounding::Ceil), Some(2));
        assert_eq!(div_round(1, 0, Rounding::Floor), None);
    }

    #[test]
    fn best_ratio_exact_and_approximate() {
        let (r, bound) = best_ratio64(60_000, 1001).expect("fits");
        assert_eq!(r.parts(), (60_000, 1001));
        assert_eq!(bound, None);
        // a product of two slopes near 1 whose parts pass u64: approximated, with a bound
        let num = u128::from(u64::MAX) * u128::from(u64::MAX - 2);
        let den = u128::from(u64::MAX - 1) * u128::from(u64::MAX - 4);
        let (r, bound) = best_ratio64(num, den).expect("approximates");
        let (p, q) = r.parts();
        let bound = bound.expect("not exact");
        #[expect(clippy::cast_precision_loss, reason = "a test of closeness")]
        let gap = (p as f64 / q as f64 - num as f64 / den as f64).abs();
        assert!(gap < 1e-15, "close to the true value: {gap}");
        assert!(bound > u128::from(q), "the next convergent is finer");
    }
}
