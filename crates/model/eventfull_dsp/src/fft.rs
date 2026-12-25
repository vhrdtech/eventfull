//! A radix-2 FFT with twiddles from libm, so a spectrum has the same bits on every platform.

use alloc::vec::Vec;

/// A complex number.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Complex {
    /// The real part.
    pub re: f32,
    /// The imaginary part.
    pub im: f32,
}

impl Complex {
    /// The squared magnitude.
    pub fn power(self) -> f32 {
        self.re * self.re + self.im * self.im
    }
}

/// An in-place FFT of one power-of-two size.
#[derive(Debug, Clone)]
pub struct Fft {
    twiddles: Vec<Complex>,
}

impl Fft {
    /// The FFT of `n` points.
    ///
    /// # Panics
    ///
    /// When `n` is not a power of two of at least 2.
    // spirit-level: allow(exact-units-plain-number) slice length in the FFT math
    pub fn new(n: usize) -> Self {
        assert!(n >= 2, "an FFT of at least 2 points, not {n}");
        assert!(n.is_power_of_two(), "a radix-2 FFT of a power of two, not {n}");
        let twiddles = (0..n / 2)
            .map(|k| {
                let a = -2.0 * core::f64::consts::PI * k as f64 / n as f64;
                Complex { re: libm::cos(a) as f32, im: libm::sin(a) as f32 }
            })
            .collect();
        Self { twiddles }
    }

    /// The number of points.
    pub fn points(&self) -> usize {
        self.twiddles.len() * 2
    }

    /// Transform `x` in place: `X[k] = sum of x[i] e^(-2 pi i k i / n)`, unscaled.
    ///
    /// # Panics
    ///
    /// When `x` is not [`Self::points`] long.
    pub fn run(&self, x: &mut [Complex]) {
        let n = self.points();
        assert_eq!(x.len(), n, "the FFT's input is its length");
        let bits = n.trailing_zeros();
        for i in 0..n {
            let j = i.reverse_bits() >> (usize::BITS - bits);
            if j > i {
                x.swap(i, j);
            }
        }
        let mut size = 2;
        while size <= n {
            let half = size / 2;
            let step = n / size;
            for block in x.chunks_exact_mut(size) {
                let (lo, hi) = block.split_at_mut(half);
                for (k, (a, b)) in lo.iter_mut().zip(hi.iter_mut()).enumerate() {
                    let w = self.twiddles.get(k * step).copied().unwrap_or_default();
                    let t = Complex { re: b.re * w.re - b.im * w.im, im: b.re * w.im + b.im * w.re };
                    *b = Complex { re: a.re - t.re, im: a.im - t.im };
                    *a = Complex { re: a.re + t.re, im: a.im + t.im };
                }
            }
            size *= 2;
        }
    }
}
