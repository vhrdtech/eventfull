//! The windowed short-time spectrum of one frame and its power per bin.
//!
//! Power is a mean square: the bins of a frame sum to the window-weighted mean square of its samples, so a band's power
//! is the sum of its bins and a full-scale sine reads 1/2 (-3.01 dB) in the bins around its frequency.

use alloc::vec;
use alloc::vec::Vec;

use crate::{Complex, Fft, Window};

/// The analysis of frames of one size: its FFT, its window and the normalisation to a mean square.
#[derive(Debug, Clone)]
pub struct ShortTime {
    fft: Fft,
    window: Vec<f32>,
    /// From a sum of one-sided powers to a mean square: 2 / (N * sum of the squared window).
    norm: f64,
    /// The frame being transformed.
    buf: Vec<Complex>,
}

impl ShortTime {
    /// Frames of `n` samples weighed by `window`.
    ///
    /// # Panics
    ///
    /// When `n` is not a power of two of at least 2.
    // spirit-level: allow(exact-units-plain-number) slice length in the FFT/STFT math
    pub fn new(n: usize, window: Window) -> Self {
        let fft = Fft::new(n);
        let window = window.coefficients(n);
        let sum_sq: f64 = window.iter().map(|w| f64::from(*w) * f64::from(*w)).sum();
        Self {
            fft,
            window,
            norm: 2.0 / (n as f64 * sum_sq),
            buf: vec![Complex::default(); n],
        }
    }

    /// The frame size in samples.
    pub fn len(&self) -> usize {
        self.window.len()
    }

    /// Never: a frame has at least 2 samples.
    pub fn is_empty(&self) -> bool {
        self.window.is_empty()
    }

    /// The window's coefficients.
    pub fn window(&self) -> &[f32] {
        &self.window
    }

    /// From a sum of one-sided powers ([Complex::power] of the bins 0 to n/2) to a mean square: 2 / (n * sum of the
    /// squared window). Half of it for a two-sided sum.
    pub fn norm(&self) -> f64 {
        self.norm
    }

    /// Bins of a real frame's one-sided spectrum: n / 2 + 1, from 0 Hz to half the sample rate.
    pub fn real_bins(&self) -> usize {
        self.len() / 2 + 1
    }

    /// `frame` of a real signal windowed and transformed into `out`.
    ///
    /// # Panics
    ///
    /// When `frame` or `out` is not [Self::len] long.
    pub fn transform_real(&self, frame: &[f32], out: &mut [Complex]) {
        assert_eq!(frame.len(), self.len(), "a frame is the spectrum's length");
        assert_eq!(out.len(), self.len(), "the transform is the spectrum's length");
        for ((o, s), w) in out.iter_mut().zip(frame).zip(&self.window) {
            *o = Complex { re: s * w, im: 0.0 };
        }
        self.fft.run(out);
    }

    /// `frame` of a complex signal windowed and transformed into `out`.
    ///
    /// # Panics
    ///
    /// When `frame` or `out` is not [Self::len] long.
    pub fn transform_complex(&self, frame: &[Complex], out: &mut [Complex]) {
        assert_eq!(frame.len(), self.len(), "a frame is the spectrum's length");
        assert_eq!(out.len(), self.len(), "the transform is the spectrum's length");
        for ((o, s), w) in out.iter_mut().zip(frame).zip(&self.window) {
            *o = Complex { re: s.re * w, im: s.im * w };
        }
        self.fft.run(out);
    }

    /// The power of each bin of real `frame`'s one-sided spectrum into `out`, [Self::real_bins] of them from 0 Hz up:
    /// a mean square, the 0 Hz and half-rate bins counted once, the others with their negative twins.
    ///
    /// # Panics
    ///
    /// When `frame` is not [Self::len] long or `out` not [Self::real_bins].
    pub fn power_real(&mut self, frame: &[f32], out: &mut [f32]) {
        assert_eq!(out.len(), self.real_bins(), "one power per bin of the one-sided spectrum");
        let mut buf = core::mem::take(&mut self.buf);
        self.transform_real(frame, &mut buf);
        let last = out.len() - 1;
        for (k, (o, c)) in out.iter_mut().zip(&buf).enumerate() {
            // exact: a halving of an f64
            let norm = if k == 0 || k == last { self.norm / 2.0 } else { self.norm };
            *o = (f64::from(c.power()) * norm) as f32;
        }
        self.buf = buf;
    }

    /// The power of each bin of complex `frame`'s spectrum into `out`, [Self::len] of them centred: bin `j` is
    /// frequency `j - n / 2` bins, from minus half the sample rate up to just under it. A mean square each.
    ///
    /// # Panics
    ///
    /// When `frame` or `out` is not [Self::len] long.
    pub fn power_complex(&mut self, frame: &[Complex], out: &mut [f32]) {
        assert_eq!(out.len(), self.len(), "one power per bin of the two-sided spectrum");
        let mut buf = core::mem::take(&mut self.buf);
        self.transform_complex(frame, &mut buf);
        let norm = self.norm / 2.0;
        let (neg, pos) = buf.split_at(self.len() / 2);
        for (o, c) in out.iter_mut().zip(pos.iter().chain(neg)) {
            *o = (f64::from(c.power()) * norm) as f32;
        }
        self.buf = buf;
    }
}
