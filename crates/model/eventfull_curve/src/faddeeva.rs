//! The Faddeeva function `w(z) = exp(-z²) erfc(-i·z)`, whose real part is the shape of a Voigt band.
//!
//! Near the origin it is Weideman's rational series (1994) with 40 terms, farther out a continued fraction. Held
//! against scipy's `wofz` it is right to 1e-13 of the value.

use core::ops::{Add, Div, Mul, Sub};

/// 2 / √π.
const TWO_OVER_SQRT_PI: f64 = core::f64::consts::FRAC_2_SQRT_PI;

/// The scale of Weideman's series for 40 terms, √(40 / √2).
const SCALE: f64 = 5.3182958969449885;

/// The factors of the series from the highest power down: the Fourier coefficients of `exp(-t²) (L² + t²)` over
/// `t = L tan(θ/2)`.
const SERIES: [f64; 40] = [
    -1.7356980998791865e-15,
    1.201674910759281e-15,
    1.1519170220749485e-14,
    -5.231716366324404e-15,
    -7.071088022159408e-14,
    1.3778224047664046e-14,
    4.5341448909434655e-13,
    1.203330952919568e-13,
    -2.90771851041427e-12,
    -2.7277735625830245e-12,
    1.771418567386718e-11,
    3.4727420938907015e-11,
    -9.055138860958323e-11,
    -3.5632350403602684e-10,
    2.1085990731251058e-10,
    3.017780425551564e-09,
    3.249746582945079e-09,
    -1.8315616834296834e-08,
    -6.351773483015411e-08,
    1.419864237295343e-08,
    5.912136953029057e-07,
    1.4835661133172014e-06,
    -1.066013898416273e-06,
    -1.8007447144723407e-05,
    -5.5913092642348794e-05,
    -3.939363145483805e-05,
    0.000439807015986967,
    0.002705405633073729,
    0.010048186242783535,
    0.02920291647124188,
    0.07182361779074328,
    0.15504263802479504,
    0.2998943799615006,
    0.5266528988277086,
    0.8472174576593815,
    1.2563815675765133,
    1.7253830848179779,
    2.201513794878312,
    2.6160541527618597,
    2.899624509389705,
];

/// Terms of the continued fraction.
const FRACTION_TERMS: usize = 16;

/// A complex number.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Complex {
    pub re: f64,
    pub im: f64,
}

impl Complex {
    pub const fn new(re: f64, im: f64) -> Self {
        Self { re, im }
    }

    fn norm(self) -> f64 {
        self.re * self.re + self.im * self.im
    }

    fn times(self, factor: f64) -> Self {
        Self::new(self.re * factor, self.im * factor)
    }
}

impl Add for Complex {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self::new(self.re + other.re, self.im + other.im)
    }
}

impl Sub for Complex {
    type Output = Self;
    fn sub(self, other: Self) -> Self {
        Self::new(self.re - other.re, self.im - other.im)
    }
}

impl Mul for Complex {
    type Output = Self;
    fn mul(self, other: Self) -> Self {
        Self::new(self.re * other.re - self.im * other.im, self.re * other.im + self.im * other.re)
    }
}

impl Div for Complex {
    type Output = Self;
    fn div(self, other: Self) -> Self {
        let norm = other.norm();
        Self::new((self.re * other.re + self.im * other.im) / norm, (self.im * other.re - self.re * other.im) / norm)
    }
}

/// `w(z)` and its derivative, for an imaginary part of 0 or more.
pub(crate) fn faddeeva(z: Complex) -> (Complex, Complex) {
    let w = if z.norm() < 49.0 { series(z) } else { fraction(z) };
    // w' = 2i/√π - 2zw; far out the two nearly cancel, so the asymptotic series takes over.
    let slope = if z.norm() < 900.0 {
        Complex::new(0.0, TWO_OVER_SQRT_PI) - (z * w).times(2.0)
    } else {
        far_slope(z)
    };
    (w, slope)
}

fn series(z: Complex) -> Complex {
    let below = Complex::new(SCALE + z.im, -z.re);
    let ratio = Complex::new(SCALE - z.im, z.re) / below;
    let sum = SERIES.iter().fold(Complex::new(0.0, 0.0), |sum, factor| sum * ratio + Complex::new(*factor, 0.0));
    (sum.times(2.0) / below + Complex::new(TWO_OVER_SQRT_PI / 2.0, 0.0)) / below
}

fn fraction(z: Complex) -> Complex {
    let mut below = z;
    for term in (1..=FRACTION_TERMS).rev() {
        below = z - Complex::new(term as f64 / 2.0, 0.0) / below;
    }
    Complex::new(0.0, TWO_OVER_SQRT_PI / 2.0) / below
}

/// The derivative of `i/√π (1/z + 1/(2z³) + 3/(4z⁵) + ...)`.
fn far_slope(z: Complex) -> Complex {
    let inverse = Complex::new(1.0, 0.0) / (z * z);
    let (mut power, mut factor) = (inverse, 1.0);
    let mut sum = Complex::new(0.0, 0.0);
    for term in 0..7 {
        let odd = f64::from(2 * term + 1);
        sum = sum + power.times(-odd * factor);
        factor *= odd / 2.0;
        power = power * inverse;
    }
    Complex::new(0.0, TWO_OVER_SQRT_PI / 2.0) * sum
}

#[cfg(test)]
mod tests {
    use super::{Complex, faddeeva};

    /// `scipy.special.wofz` (scipy 1.18.1): z, then w.
    const WOFZ: [[f64; 4]; 10] = [
        [0.0, 0.0, 1.0, 0.0],
        [0.5, 0.0, 0.7788007830714049, 0.4789251729010434],
        [1.0, 0.001, 0.36796500994105363, 0.6064224679353175],
        [2.0, 2.0, 0.14795275951201586, 0.1311797170842179],
        [4.5, 0.1, 0.003021930264422991, 0.12866191230822943],
        [-3.0, 0.7, 0.049664690833165805, -0.18623921691103404],
        [6.9, 0.5, 0.0060878060348140165, 0.08219778588424635],
        [7.1, 0.5, 0.0057407524938430125, 0.07985901142364425],
        [25.0, 3.0, 0.0026758871263701765, 0.022263806885610943],
        [400.0, 900.0, 0.0005234747795340884, 0.00023265521772017385],
    ];

    #[test]
    fn it_agrees_with_scipy_in_every_range() {
        for [x, y, re, im] in WOFZ {
            let (w, _) = faddeeva(Complex::new(x, y));
            let size = libm::hypot(re, im);
            assert!(libm::hypot(w.re - re, w.im - im) < 1e-13 * size, "at {x} + {y}i: {w:?}");
        }
    }

    #[test]
    fn its_derivative_is_the_slope_of_its_values() {
        for [x, y, ..] in WOFZ {
            let h = 1e-4 * (1.0 + x.abs());
            let (ahead, _) = faddeeva(Complex::new(x + h, y));
            let (behind, _) = faddeeva(Complex::new(x - h, y));
            let slope = (ahead - behind).times(0.5 / h);
            let (_, exact) = faddeeva(Complex::new(x, y));
            assert!((slope - exact).norm() < 1e-12 * (exact.norm() + 1e-6), "at {x} + {y}i: {slope:?}, {exact:?}");
        }
    }

    #[test]
    fn the_two_ways_to_the_derivative_meet_at_30() {
        for angle in [0.0, 0.4, 1.0, 1.5] {
            let at = |size: f64| Complex::new(size * libm::cos(angle), size * libm::sin(angle));
            let (near, far) = (faddeeva(at(30.0 - 1e-9)).1, faddeeva(at(30.0 + 1e-9)).1);
            assert!((near - far).norm() < 1e-14 * far.norm(), "{near:?}, {far:?}");
        }
    }
}
