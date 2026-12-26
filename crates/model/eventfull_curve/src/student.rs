//! Student's distribution: the chance of a value when its error was estimated from few others.

use core::f64::consts::FRAC_1_SQRT_2;

/// Above so many degrees of freedom the normal distribution is as good.
const FREEDOM_MAX: f64 = 1e6;
/// The most rounds of the continued fraction; it takes about 20 near the middle and about the root of the freedom elsewhere.
const FRACTION_ROUNDS_MAX: u32 = 2000;
/// Halvings of a bracket until its two ends are neighbours.
const HALVINGS: u32 = 200;

/// The chance of a value above `t` errors, with the error known from `freedom` independent values.
pub(crate) fn above(t: f64, freedom: f64) -> f64 {
    if freedom > FREEDOM_MAX {
        return 0.5 * libm::erfc(t * FRAC_1_SQRT_2);
    }
    let x = freedom / (freedom + t * t);
    let tail = 0.5 * beta_share(x, freedom / 2.0, 0.5);
    if t < 0.0 { 1.0 - tail } else { tail }
}

/// The number of errors that a value lies above with this `chance`, more than 0 and less than 1.
pub(crate) fn errors_at(chance: f64, freedom: f64) -> f64 {
    let (mut low, mut high) = (-1.0, 1.0);
    while above(high, freedom) > chance && high < f64::MAX / 2.0 {
        high *= 2.0;
    }
    while above(low, freedom) < chance && low > f64::MIN / 2.0 {
        low *= 2.0;
    }
    for _ in 0..HALVINGS {
        let middle = f64::midpoint(low, high);
        if above(middle, freedom) > chance {
            low = middle;
        } else {
            high = middle;
        }
    }
    high
}

/// The regularised incomplete beta function at `x`, by its continued fraction.
fn beta_share(x: f64, a: f64, b: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    let front = libm::exp(libm::lgamma(a + b) - libm::lgamma(a) - libm::lgamma(b) + a * libm::log(x) + b * libm::log1p(-x));
    // the fraction ends soon on this side of the mean, and the other side follows from it
    if x < (a + 1.0) / (a + b + 2.0) {
        front * fraction(x, a, b) / a
    } else {
        1.0 - front * fraction(1.0 - x, b, a) / b
    }
}

/// Lentz's evaluation of the continued fraction.
fn fraction(x: f64, a: f64, b: f64) -> f64 {
    let kept = |value: f64| {
        if value.abs() < f64::MIN_POSITIVE {
            f64::MIN_POSITIVE
        } else {
            value
        }
    };
    let mut c = 1.0;
    let mut d = 1.0 / kept(1.0 - (a + b) * x / (a + 1.0));
    let mut sum = d;
    for round in 1..=FRACTION_ROUNDS_MAX {
        let m = f64::from(round);
        let even = m * (b - m) * x / ((a + 2.0 * m - 1.0) * (a + 2.0 * m));
        let odd = -(a + m) * (a + b + m) * x / ((a + 2.0 * m) * (a + 2.0 * m + 1.0));
        for part in [even, odd] {
            d = 1.0 / kept(1.0 + part * d);
            c = kept(1.0 + part / c);
            sum *= d * c;
        }
        if (d * c - 1.0).abs() < f64::EPSILON {
            break;
        }
    }
    sum
}

#[cfg(test)]
mod tests {
    use super::{above, errors_at};
    use core::f64::consts::PI;

    #[track_caller]
    fn near(a: f64, b: f64, share: f64) {
        assert!((a - b).abs() <= share * b.abs(), "{a} is not {b}");
    }

    #[test]
    fn the_chances_are_those_of_the_tables() {
        // one degree of freedom is the Cauchy distribution
        for t in [0.3, 1.0, 12.7] {
            near(above(t, 1.0), 0.5 - libm::atan(t) / PI, 1e-12);
        }
        // two have a closed form too
        for t in [0.5_f64, 3.0, 9.0] {
            near(above(t, 2.0), 0.5 - t / (2.0 * libm::sqrt(2.0 + t * t)), 1e-11);
        }
        // the printed tables of Student's distribution, 5 % to one side
        for (freedom, t) in [
            (5.0, 2.015_048),
            (10.0, 1.812_461),
            (30.0, 1.697_261),
            (120.0, 1.657_651),
            (1e9, 1.644_854),
        ] {
            near(errors_at(0.05, freedom), t, 1e-6);
        }
        near(above(-2.0, 7.0), 1.0 - above(2.0, 7.0), 1e-14);
        // both sides of the switch to the normal distribution
        near(above(3.0, 0.999e6), above(3.0, 1.001e6), 1e-4);
    }

    #[test]
    fn far_chances_stay_numbers() {
        let far = above(30.0, f64::INFINITY);
        assert!(far > 0.0 && far < 1e-190, "{far}");
        near(errors_at(far, f64::INFINITY), 30.0, 1e-9);
        near(errors_at(0.95, 12.0), -errors_at(0.05, 12.0), 1e-9);
    }
}
