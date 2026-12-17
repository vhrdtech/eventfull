//! The burst detector over one channel's values, without a store: values in, bursts with their features out.

use std::collections::VecDeque;

use eventfull_core::Burst;
use eventfull_dsp::{Complex, ShortTime, Window};
use exact_units::Fixed;

use crate::settings::{SampleRate, Settings, SettingsError};

/// A value of the channel a [Detector] reads: a real or a complex sample at full scale 1.
pub trait Value: Copy + Default {
    /// The squared magnitude.
    // spirit-level: allow(C0033) a power at full scale 1, dimensionless: the per-sample arithmetic of the means
    fn power(self) -> f64;

    /// Bins of an `n`-point frame's spectrum.
    fn bins(n: usize) -> usize;

    /// The power of each bin of `frame`'s spectrum into `out`, [Self::bins] of them.
    fn spectrum(spectrum: &mut ShortTime, frame: &[Self], out: &mut [f32]);

    /// The frequency of bin `k` of an `n`-point spectrum, in bins.
    // spirit-level: allow(C0033) in bins of the frame: hertz only once the centroid is scaled by the rate
    fn frequency(k: usize, n: usize) -> f64;
}

impl Value for f32 {
    fn power(self) -> f64 {
        f64::from(self) * f64::from(self)
    }

    fn bins(n: usize) -> usize {
        n / 2 + 1
    }

    fn spectrum(spectrum: &mut ShortTime, frame: &[Self], out: &mut [f32]) {
        spectrum.power_real(frame, out);
    }

    fn frequency(k: usize, _n: usize) -> f64 {
        k as f64
    }
}

impl Value for Complex {
    fn power(self) -> f64 {
        f64::from(self.re) * f64::from(self.re) + f64::from(self.im) * f64::from(self.im)
    }

    fn bins(n: usize) -> usize {
        n
    }

    fn spectrum(spectrum: &mut ShortTime, frame: &[Self], out: &mut [f32]) {
        spectrum.power_complex(frame, out);
    }

    fn frequency(k: usize, n: usize) -> f64 {
        // the spectrum is centred: bin n / 2 is 0 Hz
        k as f64 - (n / 2) as f64
    }
}

/// A burst found: its samples and its item.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Found {
    /// The input sample the burst starts at.
    pub start: u64,
    /// The input sample after the burst's last.
    pub end: u64,
    /// The input sample of the burst's peak.
    pub peak: u64,
    /// The burst's features.
    pub burst: Burst,
}

/// An exponential mean of a power over a time constant, a cumulative mean while fewer samples than that are in.
#[derive(Debug, Clone, Copy)]
struct Mean {
    value: f64,
    count: u64,
    coefficient: f64,
}

impl Mean {
    fn new(samples: u64) -> Self {
        // the step response reaches 1 - 1/e after `samples`
        Self {
            value: 0.0,
            count: 0,
            coefficient: -libm::expm1(-1.0 / samples as f64),
        }
    }

    // spirit-level: allow(C0033) a power at full scale 1, dimensionless: the per-sample arithmetic of the means
    fn add(&mut self, power: f64) {
        self.count += 1;
        let coefficient = self.coefficient.max(1.0 / self.count as f64);
        self.value += coefficient * (power - self.value);
    }

    fn reset(&mut self) {
        self.value = 0.0;
        self.count = 0;
    }
}

/// A burst open or closing: its values from up to half a frame before its start.
#[derive(Debug)]
struct Open<V> {
    start: u64,
    /// Values before `start` in `values`
    pre: usize,
    values: Vec<V>,
    /// The largest ratio while the burst held
    // spirit-level: allow(C0033) a ratio of two powers, dimensionless: the per-sample arithmetic of the criteria
    ratio: f64,
    /// The largest ratio since it fell under an `off`
    // spirit-level: allow(C0033) a ratio of two powers, dimensionless: the per-sample arithmetic of the criteria
    ratio_off: f64,
    /// The first sample under an `off`, while the gap runs
    off: Option<u64>,
    /// Set when closed: the sample after its last
    end: u64,
    cut: bool,
}

impl<V> Open<V> {
    /// Sample `i` of an open burst, the criteria `(on, off)` at it: where the burst closes and whether it is cut, at
    /// the minimum gap after it fell under an `off` or at the longest burst.
    // spirit-level: allow(C0033) a ratio of two powers, dimensionless: the per-sample arithmetic of the criteria
    fn hold(&mut self, i: u64, (on, off): (bool, bool), ratio: f64, (gap, longest): (u64, u64)) -> Option<(u64, bool)> {
        let length = i + 1 - self.start;
        match self.off {
            None if off => {
                self.off = Some(i);
                self.ratio_off = ratio;
                None
            }
            None => {
                self.ratio = self.ratio.max(ratio);
                (length >= longest).then_some((i + 1, true))
            }
            Some(_) if on => {
                self.off = None;
                self.ratio = self.ratio.max(self.ratio_off).max(ratio);
                (length >= longest).then_some((i + 1, true))
            }
            Some(at) => {
                self.ratio_off = self.ratio_off.max(ratio);
                (i + 1 - at >= gap || length >= longest).then_some((at, false))
            }
        }
    }

    /// Values a closed burst holds with its whole post-roll.
    fn wanted(&self, half: usize) -> usize {
        // a burst is at most `longest` samples, under 2^32
        self.pre + (self.end - self.start) as usize + half
    }
}

/// Bursts of one channel's values, found as [Settings] say, in input order.
///
/// Values go in by [Self::push], a break in them by [Self::restart] and the end by [Self::finish]; [Self::found]
/// takes the bursts whose features are known, in start order. A burst is known once the gap after it has passed and
/// half a frame of values after its end is in: a restart or the finish closes what is open, cut.
#[derive(Debug)]
pub struct Detector<V> {
    rate: SampleRate,
    short: Mean,
    long: Mean,
    /// Samples the background takes before the ratio criterion holds
    long_samples: u64,
    level: Option<(f64, f64)>,
    // spirit-level: allow(C0033) ratios of two powers, dimensionless: the per-sample arithmetic of the criteria
    ratio: Option<(f64, f64)>,
    gap: u64,
    longest: u64,
    /// Half a frame of the centroid's spectrum: the frames' hop, the pre-roll and the post-roll
    half: usize,
    spectrum: ShortTime,
    frame: Vec<V>,
    // spirit-level: allow(C0033) powers of the bins at full scale 1, as `ShortTime` writes them
    power: Vec<f32>,
    sum: Vec<f64>,
    /// The input sample of the next value
    next: u64,
    /// The last values before the next, up to `half` of them
    ring: VecDeque<V>,
    open: Option<Open<V>>,
    closing: VecDeque<Open<V>>,
    found: VecDeque<Found>,
}

impl<V: Value> Detector<V> {
    /// A detector of a channel sampled at `rate`, its first value input sample 0.
    pub fn new(settings: &Settings, rate: SampleRate) -> Result<Self, SettingsError> {
        settings.check()?;
        let long_samples = Settings::samples(settings.long, rate)?;
        let n = settings.fft as usize;
        Ok(Self {
            rate,
            short: Mean::new(Settings::samples(settings.short, rate)?),
            long: Mean::new(long_samples),
            long_samples,
            level: settings.level.map(|h| h.powers()),
            ratio: settings.ratio.map(|h| h.powers()),
            gap: Settings::samples(settings.gap, rate)?,
            longest: Settings::samples(settings.longest, rate)?,
            half: n / 2,
            spectrum: ShortTime::new(n, Window::Hann),
            frame: vec![V::default(); n],
            power: vec![0.0; V::bins(n)],
            sum: vec![0.0; V::bins(n)],
            next: 0,
            ring: VecDeque::with_capacity(n / 2),
            open: None,
            closing: VecDeque::new(),
            found: VecDeque::new(),
        })
    }

    /// The input sample of the next value.
    pub fn next(&self) -> u64 {
        self.next
    }

    /// The values from input sample `first` on do not continue those before: what is open closes, cut, and the means
    /// start afresh.
    pub fn restart(&mut self, first: u64) {
        self.finish();
        self.short.reset();
        self.long.reset();
        self.ring.clear();
        self.next = first;
    }

    /// The values that follow those pushed before.
    pub fn push(&mut self, values: impl IntoIterator<Item = V>) {
        for v in values {
            self.step(v);
        }
    }

    /// No values follow: what is open closes, cut where it still holds or its gap has not passed.
    pub fn finish(&mut self) {
        if let Some(mut b) = self.open.take() {
            match b.off {
                Some(off) => b.end = off,
                None => b.end = self.next,
            }
            b.cut = true;
            self.close(b);
        }
        while let Some(b) = self.closing.pop_front() {
            self.emit(&b);
        }
    }

    /// The bursts whose features are known, in start order.
    pub fn found(&mut self) -> impl Iterator<Item = Found> + '_ {
        self.found.drain(..)
    }

    fn step(&mut self, v: V) {
        let i = self.next;
        self.next += 1;
        let power = v.power();
        self.short.add(power);
        if self.open.is_none() {
            // the background holds still during a burst
            self.long.add(power);
        }
        self.post_roll(v);
        let ratio = self.ratio_now();
        let (on, off) = self.criteria(ratio);
        let ratio = ratio.unwrap_or(0.0);
        match &mut self.open {
            None if on => {
                let mut values = Vec::with_capacity(self.ring.len() + self.half * 2);
                values.extend(self.ring.iter().copied());
                values.push(v);
                let pre = self.ring.len();
                self.open = Some(Open {
                    start: i,
                    pre,
                    values,
                    ratio,
                    ratio_off: 0.0,
                    off: None,
                    end: 0,
                    cut: false,
                });
            }
            None => {}
            Some(b) => {
                b.values.push(v);
                if let Some((end, cut)) = b.hold(i, (on, off), ratio, (self.gap, self.longest))
                    && let Some(mut b) = self.open.take()
                {
                    b.end = end;
                    b.cut = cut;
                    if cut {
                        // the background follows the long sound from here
                        self.long.reset();
                    }
                    self.close(b);
                }
            }
        }
        if self.ring.len() == self.half {
            self.ring.pop_front();
        }
        if self.half > 0 {
            self.ring.push_back(v);
        }
    }

    /// `v` to the closing bursts short of their post-roll; those complete emitted, in start order.
    fn post_roll(&mut self, v: V) {
        for b in &mut self.closing {
            if b.values.len() < b.wanted(self.half) {
                b.values.push(v);
            }
        }
        while self.closing.front().is_some_and(|b| b.values.len() >= b.wanted(self.half)) {
            if let Some(b) = self.closing.pop_front() {
                self.emit(&b);
            }
        }
    }

    /// The envelope over the background, once the background has taken its time constant's samples.
    // spirit-level: allow(C0033) a ratio of two powers, dimensionless: the per-sample arithmetic of the criteria
    fn ratio_now(&self) -> Option<f64> {
        self.ratio?;
        if self.long.count < self.long_samples {
            return None;
        }
        let (short, long) = (self.short.value, self.long.value);
        Some(if long > 0.0 {
            short / long
        } else if short > 0.0 {
            f64::INFINITY
        } else {
            0.0
        })
    }

    /// Whether every criterion holds its `on`, and whether one is under its `off`. The ratio's criterion holds
    /// neither before the background is ready: no burst starts by the level alone while it waits.
    // spirit-level: allow(C0033) a ratio of two powers, dimensionless: the per-sample arithmetic of the criteria
    fn criteria(&self, ratio: Option<f64>) -> (bool, bool) {
        let (mut on, mut off) = (true, false);
        if let Some((up, down)) = self.level {
            on &= self.short.value >= up;
            off |= self.short.value < down;
        }
        if let Some((up, down)) = self.ratio {
            on &= ratio.is_some_and(|r| r >= up);
            off |= ratio.is_some_and(|r| r < down);
        }
        (on, off)
    }

    fn close(&mut self, mut b: Open<V>) {
        b.values.truncate(b.wanted(self.half));
        self.closing.push_back(b);
    }

    fn emit(&mut self, b: &Open<V>) {
        // a burst is at most `longest` samples, under 2^32
        let length = (b.end - b.start) as usize;
        let body = b.values.get(b.pre..b.pre + length).unwrap_or_default();
        let (mut peak, mut peak_at, mut energy) = (0.0f64, 0usize, 0.0f64);
        for (k, v) in body.iter().enumerate() {
            let p = v.power();
            energy += p;
            if p > peak {
                (peak, peak_at) = (p, k);
            }
        }
        let rate = self.rate.get();
        let burst = Burst {
            peak: Fixed::try_new(libm::sqrt(peak) as f32).unwrap_or_default(),
            rise: Fixed::try_new((peak_at as f64 / rate) as f32).unwrap_or_default(),
            energy: Fixed::try_new((energy / rate) as f32).unwrap_or_default(),
            centroid: Fixed::try_new(self.centroid(b, length) as f32).unwrap_or_default(),
            ratio: Fixed::try_new(b.ratio as f32).unwrap_or_default(),
            cut: b.cut,
        };
        self.found.push_back(Found {
            start: b.start,
            end: b.end,
            peak: b.start + peak_at as u64,
            burst,
        });
    }

    /// The power-weighted mean frequency of frames centred every half frame from the start to the end, in Hz.
    fn centroid(&mut self, b: &Open<V>, length: usize) -> f64 {
        let n = self.frame.len();
        self.sum.fill(0.0);
        let mut centre = 0;
        while centre < length {
            // the frame's centre in `b.values`; zeros where the pre-roll or the post-roll is short
            let at = b.pre + centre;
            for (k, f) in self.frame.iter_mut().enumerate() {
                *f = (at + k).checked_sub(self.half).and_then(|i| b.values.get(i)).copied().unwrap_or_default();
            }
            V::spectrum(&mut self.spectrum, &self.frame, &mut self.power);
            for (s, p) in self.sum.iter_mut().zip(&self.power) {
                *s += f64::from(*p);
            }
            centre += self.half;
        }
        let (mut weighted, mut total) = (0.0, 0.0);
        for (k, s) in self.sum.iter().enumerate() {
            weighted += V::frequency(k, n) * s;
            total += s;
        }
        if total > 0.0 {
            weighted / total * self.rate.get() / n as f64
        } else {
            0.0
        }
    }
}
