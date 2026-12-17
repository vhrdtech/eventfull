//! The rustfft engine: rustfft's transforms (realfft's for a real input), SIMD on x86_64 and aarch64.

use std::sync::Arc;

use eventfull_dsp::ShortTime;
use realfft::{RealFftPlanner, RealToComplex};
use rustfft::num_complex::Complex32;
use rustfft::{Fft, FftPlanner};

use super::{Engine, FramePower, Samples, steps_on_threads};
use crate::settings::{Settings, SettingsError};

/// The transform of one frame size, shared by the threads.
#[derive(Clone)]
enum Plan {
    Real(Arc<dyn RealToComplex<f32>>),
    Complex(Arc<dyn Fft<f32>>),
}

/// One thread's frames: the shared transform and window, buffers of its own.
#[derive(Clone)]
struct Frames {
    plan: Plan,
    window: Arc<[f32]>,
    /// From a sum of one-sided powers to a mean square, [ShortTime::norm]'s
    norm: f64,
    /// A real frame windowed: realfft's input, overwritten by the transform
    real: Vec<f32>,
    /// The spectrum: a complex frame windowed and transformed in place, or a real frame's one-sided bins
    spectrum: Vec<Complex32>,
    scratch: Vec<Complex32>,
}

impl FramePower for Frames {
    fn power(&mut self, samples: Samples<'_>, at: usize, out: &mut [f32]) {
        let n = self.window.len();
        match (&self.plan, samples) {
            (Plan::Real(plan), Samples::Real(v)) => {
                let frame = v.get(at..at + n).expect("a ready frame");
                for ((o, s), w) in self.real.iter_mut().zip(frame).zip(self.window.iter()) {
                    *o = s * w;
                }
                plan.process_with_scratch(&mut self.real, &mut self.spectrum, &mut self.scratch)
                    .expect("buffers of the plan's lengths");
                let last = out.len() - 1;
                for (k, (o, c)) in out.iter_mut().zip(&self.spectrum).enumerate() {
                    // exact: a halving of an f64
                    let norm = if k == 0 || k == last { self.norm / 2.0 } else { self.norm };
                    *o = (f64::from(c.re * c.re + c.im * c.im) * norm) as f32;
                }
            }
            (Plan::Complex(plan), Samples::Complex(v)) => {
                let frame = v.get(at..at + n).expect("a ready frame");
                for ((o, s), w) in self.spectrum.iter_mut().zip(frame).zip(self.window.iter()) {
                    *o = Complex32::new(s.re * w, s.im * w);
                }
                plan.process_with_scratch(&mut self.spectrum, &mut self.scratch);
                let norm = self.norm / 2.0;
                let (pos, neg) = self.spectrum.split_at(n / 2);
                for (o, c) in out.iter_mut().zip(neg.iter().chain(pos)) {
                    *o = (f64::from(c.re * c.re + c.im * c.im) * norm) as f32;
                }
            }
            _ => panic!("samples of another kind than the engine's input"),
        }
    }
}

/// The spectra by rustfft: the window and scaling of [super::ExactEngine], the transform rustfft plans for the CPU it
/// runs on (AVX or SSE on x86_64, NEON on aarch64, scalar elsewhere).
///
/// Its results depend on the CPU and rustfft's version. Both engines round in f32, so a bin's amplitude differs from
/// [super::ExactEngine]'s by a few ulps of the time step's peak amplitude: a relative error per bin of at most 1e-6
/// times the square root of the peak over the bin, 1e-6 at the peak and 1e-3 at 60 dB below it. The same machine gives
/// the same bits on any number of threads.
pub struct RustFftEngine {
    settings: Settings,
    /// One thread's frames each
    frames: Vec<Frames>,
}

impl RustFftEngine {
    /// The rustfft engine of `settings` over a real or a `complex` input, computing on up to `threads` threads (at
    /// least one).
    pub fn new(settings: &Settings, complex: bool, threads: usize) -> Result<Self, SettingsError> {
        settings.check()?;
        let window = settings.window.window().ok_or(SettingsError::Window)?;
        let n = settings.fft as usize;
        // the window's coefficients and the norm of the exact engine
        let st = ShortTime::new(n, window);
        let (plan, real, spectrum, scratch) = if complex {
            let plan = FftPlanner::<f32>::new().plan_fft_forward(n);
            let scratch = plan.get_inplace_scratch_len();
            (Plan::Complex(plan), 0, n, scratch)
        } else {
            let plan = RealFftPlanner::<f32>::new().plan_fft_forward(n);
            let (bins, scratch) = (plan.complex_len(), plan.get_scratch_len());
            (Plan::Real(plan), n, bins, scratch)
        };
        let frames = Frames {
            plan,
            window: st.window().into(),
            norm: st.norm(),
            real: vec![0.0; real],
            spectrum: vec![Complex32::default(); spectrum],
            scratch: vec![Complex32::default(); scratch],
        };
        Ok(Self { settings: *settings, frames: vec![frames; threads.max(1)] })
    }
}

impl Engine for RustFftEngine {
    fn compute(&mut self, samples: Samples<'_>, out: &mut [f32]) {
        steps_on_threads(&self.settings, &mut self.frames, samples, out);
    }
}
