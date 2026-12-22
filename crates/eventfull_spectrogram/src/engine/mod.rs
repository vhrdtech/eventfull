//! The spectrogram's arithmetic over contiguous samples, no store: an [Engine] computes whole time steps of power per
//! bin, and a [Stepper] keeps the samples as they come and hands an engine the time steps they make.

mod exact;
mod fast;
mod threads;

use eventfull_dsp::Complex;

pub use exact::ExactEngine;
pub use fast::RustFftEngine;
pub use threads::{ThreadSource, Threads, ThreadsError};

use crate::settings::{EngineKind, Settings, SettingsError};

/// Contiguous samples of one input, from the first sample of the first time step computed on.
#[derive(Debug, Clone, Copy)]
pub enum Samples<'a> {
    /// Samples of a real input.
    Real(&'a [f32]),
    /// Samples of a complex input.
    Complex(&'a [Complex]),
}

impl Samples<'_> {
    /// Whether the samples are complex.
    pub fn complex(&self) -> bool {
        matches!(self, Self::Complex(_))
    }
}

/// The arithmetic of a spectrogram's time steps over contiguous samples: one implementation per engine.
///
/// Time step `j` reads the samples from `j * step` on: [Settings::frames] frames of `fft` samples, each
/// [Settings::hop] after the one before, windowed and transformed. Its bins are the mean of its frames' powers, averaged
/// in f64: [eventfull_dsp::ShortTime::power_real]'s (one-sided, `fft / 2 + 1` bins from 0 Hz) or
/// [eventfull_dsp::ShortTime::power_complex]'s (`fft` bins from minus half the rate). Each engine keeps that window and
/// scaling; how close its bits come to [ExactEngine]'s is its own documentation's.
pub trait Engine: Send {
    /// Compute `out.len() / bins` time steps over `samples`, [bins] powers each.
    ///
    /// # Panics
    ///
    /// When `samples` are of another kind than the engine's, `out` is not a whole number of time steps, or `samples`
    /// end before the last time step's last frame.
    fn compute(&mut self, samples: Samples<'_>, out: &mut [f32]);
}

/// Bins of a time step of `settings` over a real or a `complex` input: `fft` of a complex input, `fft / 2 + 1` of a
/// real one.
pub fn bins(settings: &Settings, complex: bool) -> usize {
    let fft = settings.fft as usize;
    if complex { fft } else { fft / 2 + 1 }
}

/// The power of each bin of one frame, as an engine computes it on one of its threads.
trait FramePower: Send + Clone {
    /// The powers of the frame of `fft` samples from `at` on into `out`, [bins] of them.
    fn power(&mut self, samples: Samples<'_>, at: usize, out: &mut [f32]);
}

/// What one job of a batch computes with, kept from batch to batch: its frames' arithmetic and buffers, a frame's
/// powers and their sums over a time step's frames.
#[derive(Clone)]
struct Slot<F> {
    frames: F,
    power: Vec<f32>,
    acc: Vec<f64>,
}

impl<F: FramePower> Slot<F> {
    fn new(frames: F, bins: usize) -> Self {
        Self { frames, power: vec![0.0; bins], acc: vec![0.0; bins] }
    }

    /// The time steps of `out` from step `first` on.
    fn steps(&mut self, (step, hop, count): (usize, usize, usize), samples: Samples<'_>, first: usize, out: &mut [f32]) {
        let bins = self.power.len();
        for (j, slot) in out.chunks_exact_mut(bins).enumerate() {
            self.acc.fill(0.0);
            for f in 0..count {
                self.frames.power(samples, (first + j) * step + f * hop, &mut self.power);
                for (a, p) in self.acc.iter_mut().zip(&self.power) {
                    *a += f64::from(*p);
                }
            }
            for (o, a) in slot.iter_mut().zip(&self.acc) {
                *o = (*a / count as f64) as f32;
            }
        }
    }
}

/// An engine's jobs: the threads it computes on and a [Slot] for each job it has run, made as batches need them.
struct Jobs<F> {
    settings: Settings,
    threads: Threads,
    bins: usize,
    /// The first slot's frames, cloned for every further one
    frames: F,
    slots: Vec<Slot<F>>,
}

impl<F: FramePower> Jobs<F> {
    fn new(settings: &Settings, complex: bool, threads: Threads, frames: F) -> Self {
        let bins = bins(settings, complex);
        Self { settings: *settings, threads, bins, frames, slots: Vec::new() }
    }

    /// The time steps of `out` computed over `samples`, split into one job for each of the threads, at most one a
    /// step, each job's steps through its own [Slot]: the same bits on any number of threads.
    fn compute(&mut self, samples: Samples<'_>, out: &mut [f32]) {
        let bins = self.bins;
        assert!(out.len().is_multiple_of(bins), "whole time steps of {bins} bins, not {} powers", out.len());
        let n = out.len() / bins;
        if n == 0 {
            return;
        }
        let jobs = self.threads.width().min(n);
        while self.slots.len() < jobs {
            self.slots.push(Slot::new(self.frames.clone(), bins));
        }
        let s = &self.settings;
        let shape = (s.step as usize, s.hop() as usize, s.frames() as usize);
        let per = n.div_ceil(jobs);
        let mut work: Vec<_> = out
            .chunks_mut(per * bins)
            .zip(self.slots.iter_mut())
            .enumerate()
            .map(|(k, (chunk, slot))| move || slot.steps(shape, samples, k * per, chunk))
            .collect();
        let mut jobs: Vec<&mut (dyn FnMut() + Send)> = work.iter_mut().map(|w| w as &mut (dyn FnMut() + Send)).collect();
        self.threads.run(&mut jobs);
    }
}

/// The engine `settings` name over a real or a `complex` input, computing on `threads`.
pub fn engine_of(settings: &Settings, complex: bool, threads: Threads) -> Result<Box<dyn Engine>, SettingsError> {
    Ok(match settings.engine {
        EngineKind::Exact => Box::new(ExactEngine::new(settings, complex, threads)?),
        EngineKind::RustFft => Box::new(RustFftEngine::new(settings, complex, threads)?),
        EngineKind::Unknown(_) => return Err(SettingsError::Engine),
    })
}

/// The samples kept from the start of the next time step on.
enum Buf {
    Real(Vec<f32>),
    Complex(Vec<Complex>),
}

impl Buf {
    fn len(&self) -> usize {
        match self {
            Self::Real(v) => v.len(),
            Self::Complex(v) => v.len(),
        }
    }

    fn clear(&mut self) {
        match self {
            Self::Real(v) => v.clear(),
            Self::Complex(v) => v.clear(),
        }
    }

    fn drain_front(&mut self, n: usize) {
        match self {
            Self::Real(v) => drop(v.drain(..n.min(v.len()))),
            Self::Complex(v) => drop(v.drain(..n.min(v.len()))),
        }
    }

    fn from(&self, at: usize) -> Samples<'_> {
        match self {
            Self::Real(v) => Samples::Real(v.get(at..).unwrap_or_default()),
            Self::Complex(v) => Samples::Complex(v.get(at..).unwrap_or_default()),
        }
    }
}

/// Time steps of power per bin over one stretch of contiguous samples at a time, computed by the [Engine] the
/// settings name.
///
/// Samples come as f32, a complex one as its two parts, at full scale 1: an integer over its type's largest magnitude,
/// a float as is. The stepper keeps them until no later time step reads them and hands its engine the time steps they
/// make.
pub struct Stepper {
    settings: Settings,
    engine: Box<dyn Engine>,
    buf: Buf,
    /// The input index of the first sample kept
    base: u64,
    /// The input index of the next time step's first sample
    next: u64,
}

impl Stepper {
    /// A stepper of `settings` over a real or a `complex` signal, its engine computing on `threads`.
    pub fn new(settings: Settings, complex: bool, threads: Threads) -> Result<Self, SettingsError> {
        let engine = engine_of(&settings, complex, threads)?;
        let buf = if complex { Buf::Complex(Vec::new()) } else { Buf::Real(Vec::new()) };
        Ok(Self { settings, engine, buf, base: 0, next: 0 })
    }

    /// The settings.
    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    /// Whether the input is complex.
    pub fn complex(&self) -> bool {
        matches!(self.buf, Buf::Complex(_))
    }

    /// Bins of a time step: `fft` of a complex input, `fft / 2 + 1` of a real one.
    pub fn bins(&self) -> usize {
        bins(&self.settings, self.complex())
    }

    /// Start a new stretch at input sample `at`: the samples kept are dropped, the next time step starts there.
    pub fn restart(&mut self, at: u64) {
        self.buf.clear();
        self.base = at;
        self.next = at;
    }

    /// The input index of the sample the next [Self::feed_real] or [Self::feed_complex] continues with.
    pub fn end(&self) -> u64 {
        self.base + self.buf.len() as u64
    }

    /// The input index of the next time step's first sample.
    pub fn next_start(&self) -> u64 {
        self.next
    }

    /// Append the samples of a real input that follow [Self::end].
    ///
    /// # Panics
    ///
    /// When the input is complex.
    pub fn feed_real(&mut self, values: impl IntoIterator<Item = f32>) {
        let Buf::Real(v) = &mut self.buf else {
            panic!("samples of a real input fed to a complex one")
        };
        v.extend(values);
    }

    /// Append the samples of a complex input that follow [Self::end].
    ///
    /// # Panics
    ///
    /// When the input is real.
    pub fn feed_complex(&mut self, values: impl IntoIterator<Item = Complex>) {
        let Buf::Complex(v) = &mut self.buf else {
            panic!("samples of a complex input fed to a real one")
        };
        v.extend(values);
    }

    /// Whole time steps the samples kept hold.
    pub fn ready(&self) -> u64 {
        let have = self.end() - self.next;
        let span = self.settings.span();
        if have < span {
            0
        } else {
            (have - span) / u64::from(self.settings.step) + 1
        }
    }

    /// Compute up to `steps` of the [Self::ready] time steps, appending [Self::bins] powers each to `out`; the
    /// samples no later step reads are dropped. Returns the steps computed.
    ///
    /// # Panics
    ///
    /// Only on a broken invariant of this crate: the ready steps' samples are held in memory.
    pub fn compute(&mut self, steps: u64, out: &mut Vec<f32>) -> u64 {
        let steps = steps.min(self.ready());
        if steps == 0 {
            return 0;
        }
        let n = usize::try_from(steps).expect("ready steps of samples held in memory");
        let from = out.len();
        out.resize(from + n * self.bins(), 0.0);
        let first = usize::try_from(self.next - self.base).expect("an offset into the samples held");
        let dest = out.get_mut(from..).expect("resized above");
        self.engine.compute(self.buf.from(first), dest);
        self.next += steps * u64::from(self.settings.step);
        let keep = usize::try_from(self.next - self.base).expect("an offset into the samples held");
        self.buf.drain_front(keep);
        self.base = self.next;
        steps
    }
}
