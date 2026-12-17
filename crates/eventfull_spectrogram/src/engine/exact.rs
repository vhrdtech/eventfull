//! The exact engine: [eventfull_dsp]'s radix-2 FFT, the same bits on every platform and any number of threads.

use eventfull_dsp::ShortTime;

use super::{Engine, FramePower, Samples, steps_on_threads};
use crate::settings::{Settings, SettingsError};

impl FramePower for ShortTime {
    fn power(&mut self, samples: Samples<'_>, at: usize, out: &mut [f32]) {
        let n = self.len();
        match samples {
            Samples::Real(v) => self.power_real(v.get(at..at + n).expect("a ready frame"), out),
            Samples::Complex(v) => self.power_complex(v.get(at..at + n).expect("a ready frame"), out),
        }
    }
}

/// The spectra by [ShortTime]: twiddles and windows from libm, the transform in f32 in one fixed order, no SIMD.
///
/// Its results have the same bits on every platform, in every build and on any number of threads, so a spectrum
/// computed elsewhere with [eventfull_dsp] agrees to the bit.
pub struct ExactEngine {
    settings: Settings,
    complex: bool,
    /// One analysis a thread
    analyses: Vec<ShortTime>,
}

impl ExactEngine {
    /// The exact engine of `settings` over a real or a `complex` input, computing on up to `threads` threads (at least
    /// one).
    pub fn new(settings: &Settings, complex: bool, threads: usize) -> Result<Self, SettingsError> {
        settings.check()?;
        let window = settings.window.window().ok_or(SettingsError::Window)?;
        let st = ShortTime::new(settings.fft as usize, window);
        Ok(Self { settings: *settings, complex, analyses: vec![st; threads.max(1)] })
    }
}

impl Engine for ExactEngine {
    fn compute(&mut self, samples: Samples<'_>, out: &mut [f32]) {
        assert_eq!(samples.complex(), self.complex, "samples of the engine's input kind");
        steps_on_threads(&self.settings, &mut self.analyses, samples, out);
    }
}
