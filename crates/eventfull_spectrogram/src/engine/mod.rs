//! The spectrogram's arithmetic over contiguous samples, no store: [Engine] takes a stretch of samples as they come
//! and hands out whole time steps of power per bin, each step computed on one of a few threads.

use eventfull_dsp::{Complex, ShortTime};

use crate::settings::{Settings, SettingsError};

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
}

/// Time steps of power per bin over one stretch of contiguous samples at a time.
///
/// Samples come as f32, a complex one as its two parts, at full scale 1 ([crate::Part]). Each time step's bins are the
/// mean over its frames of [ShortTime::power_real] (one-sided, `fft / 2 + 1` bins from 0 Hz) or
/// [ShortTime::power_complex] (`fft` bins from minus half the rate), averaged in f64.
pub struct Engine {
    settings: Settings,
    /// One analysis a thread
    analyses: Vec<ShortTime>,
    buf: Buf,
    /// The input index of the first sample kept
    base: u64,
    /// The input index of the next time step's first sample
    next: u64,
}

impl Engine {
    /// An engine of `settings` over a real or a `complex` signal, computing on up to `threads` threads (at least one).
    ///
    /// # Panics
    ///
    /// Never: checked settings name a known window.
    pub fn new(settings: Settings, complex: bool, threads: usize) -> Result<Self, SettingsError> {
        settings.check()?;
        let window = settings.window.window().expect("checked above");
        let st = ShortTime::new(settings.fft as usize, window);
        let buf = if complex { Buf::Complex(Vec::new()) } else { Buf::Real(Vec::new()) };
        Ok(Self {
            settings,
            analyses: vec![st; threads.max(1)],
            buf,
            base: 0,
            next: 0,
        })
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
        let fft = self.settings.fft as usize;
        if self.complex() { fft } else { fft / 2 + 1 }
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
        let bins = self.bins();
        let n = usize::try_from(steps).expect("ready steps of samples held in memory");
        let from = out.len();
        out.resize(from + n * bins, 0.0);
        let first = usize::try_from(self.next - self.base).expect("an offset into the samples held");
        let s = &self.settings;
        let (step, hop, fft, frames) = (s.step as usize, s.hop() as usize, s.fft as usize, s.frames() as usize);
        let per = n.div_ceil(self.analyses.len());
        let buf = &self.buf;
        let work = |st: &mut ShortTime, j0: usize, chunk: &mut [f32]| {
            let mut acc = vec![0f64; bins];
            let mut power = vec![0f32; bins];
            let mut frame = vec![Complex::default(); if matches!(buf, Buf::Complex(_)) { fft } else { 0 }];
            for (j, slot) in chunk.chunks_exact_mut(bins).enumerate() {
                acc.fill(0.0);
                for f in 0..frames {
                    let at = first + (j0 + j) * step + f * hop;
                    match buf {
                        Buf::Real(v) => st.power_real(v.get(at..at + fft).expect("a ready frame"), &mut power),
                        Buf::Complex(v) => {
                            frame.copy_from_slice(v.get(at..at + fft).expect("a ready frame"));
                            st.power_complex(&frame, &mut power);
                        }
                    }
                    for (a, p) in acc.iter_mut().zip(&power) {
                        *a += f64::from(*p);
                    }
                }
                for (o, a) in slot.iter_mut().zip(&acc) {
                    *o = (*a / frames as f64) as f32;
                }
            }
        };
        let dest = out.get_mut(from..).expect("resized above");
        if self.analyses.len() == 1 || n == 1 {
            let st = self.analyses.first_mut().expect("at least one analysis");
            work(st, 0, dest);
        } else {
            let chunks = dest.chunks_mut(per * bins);
            std::thread::scope(|scope| {
                for ((k, chunk), st) in chunks.enumerate().zip(self.analyses.iter_mut()) {
                    let work = &work;
                    scope.spawn(move || work(st, k * per, chunk));
                }
            });
        }
        self.next += steps * u64::from(s.step);
        let keep = usize::try_from(self.next - self.base).expect("an offset into the samples held");
        self.buf.drain_front(keep);
        self.base = self.next;
        steps
    }
}
