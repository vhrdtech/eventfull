//! Sound played faster at its own pitch (TL-154): WSOLA, waveform-similarity overlap-add.
//!
//! Sound played `times` faster by taking every `times`-th sample rises in pitch, as a tape run fast does. WSOLA keeps
//! the pitch: it cuts the sound into short frames, takes one frame of the source each `times` half frames, and lays the
//! frames half over each other at the device's pace, each faded in and out so their sum keeps the level. A frame laid
//! where the source says would meet the frame before out of phase and the overlap would flutter; so each frame's
//! start moves by up to the seek window to where its waveform best matches how the frame before goes on in the source.
//! Each frame is a piece of the source at real time; it is taken centred on where the sound is due at the frame's
//! middle, so the sound heard runs on either side of the clock by turns, never behind it all along.
//!
//! Speech at 2 times stays clear; from about 6 times words break into syllables a few frames apart. Output sample `n`
//! is the source's sample `n * times`, give or take the seek window: the player's clock counts the samples heard
//! times the speed, so the picture keeps to the sound.

/// A stream of interleaved sound made `times` shorter at its own pitch.
#[derive(Debug)]
pub(crate) struct Stretch {
    channels: usize,
    times: u64,
    /// Samples a frame starts after the one before in the output: half a frame.
    hop: usize,
    /// Samples a frame's start may move either way from where the source says.
    seek: usize,
    /// The fade over a whole frame, `2 * hop` samples: its two halves add up to 1.
    window: Vec<f32>,
    /// The source's interleaved values from its sample `base`.
    input: Vec<f32>,
    base: u64,
    /// Frames laid so far.
    frames: u64,
    /// Where the source goes on after the last frame's first half: the next frame matches its start to it.
    goes_on: u64,
    /// The last frame's second half, faded out, that the next frame's first half is laid over.
    tail: Vec<f32>,
}

impl Stretch {
    /// A stretch of sound of `channels` channels, `times` faster, its frames `2 * hop` samples long and moved by up to
    /// `seek` samples.
    ///
    /// # Panics
    ///
    /// A `channels`, `times` or `hop` of 0.
    pub(crate) fn new(channels: usize, times: u8, hop: usize, seek: usize) -> Self {
        assert!(channels > 0, "a stretch's sound has channels");
        assert!(times > 0, "a stretch plays forward at some speed");
        assert!(hop > 0, "a stretch's frames hold samples");
        Self {
            channels,
            times: u64::from(times),
            hop,
            seek,
            window: hann(2 * hop),
            input: Vec::new(),
            base: 0,
            frames: 0,
            goes_on: 0,
            tail: vec![0.0; hop * channels],
        }
    }

    /// Takes the source's next interleaved `values` and adds to `out` the sound they complete.
    pub(crate) fn push(&mut self, values: &[f32], out: &mut Vec<f32>) {
        self.input.extend_from_slice(values);
        while self.lay(out) {}
    }

    /// Adds to `out` the last frame's faded second half: the source ended.
    pub(crate) fn finish(&mut self, out: &mut Vec<f32>) {
        if self.frames > 0 {
            out.extend_from_slice(&self.tail);
            self.tail.fill(0.0);
        }
    }

    /// Samples of the source the input holds.
    fn held(&self) -> u64 {
        (self.input.len() / self.channels) as u64
    }

    /// Lays the next frame into `out` once the input holds what it needs: whether it did.
    fn lay(&mut self, out: &mut Vec<f32>) -> bool {
        let hop = self.hop as u64;
        let nominal = self.nominal(self.frames);
        let end = self.base + self.held();
        if self.frames == 0 {
            if end < 2 * hop {
                return false;
            }
            // the first frame's first half is laid as it is: nothing fades in before it
            out.extend_from_slice(self.values(0, self.hop));
            self.set_tail(hop);
            self.goes_on = hop;
        } else {
            let need = (nominal + self.seek as u64 + 2 * hop).max(self.goes_on + hop);
            if end < need {
                return false;
            }
            let start = self.best_start(nominal);
            let first: Vec<f32> = self.values(start, self.hop).iter().zip(self.fade_in()).map(|(v, w)| v * w).collect();
            out.extend(self.tail.iter().zip(&first).map(|(t, v)| t + v));
            self.set_tail(start + hop);
            self.goes_on = start + hop;
        }
        self.frames += 1;
        self.trim();
        true
    }

    /// Where frame `frame` starts in the source before the seek moves it. Frame `k` is laid over the output's
    /// `[k * hop, (k + 2) * hop)`, whose middle is due at the source's `(k + 1) * hop * times`; the frame's own middle
    /// is `hop` after its start. The first frame starts where the sound does.
    fn nominal(&self, frame: u64) -> u64 {
        let hop = self.hop as u64;
        if frame == 0 {
            0
        } else {
            frame * hop * self.times + hop * (self.times - 1)
        }
    }

    /// The window's first half, each weight once per channel.
    fn fade_in(&self) -> impl Iterator<Item = f32> + '_ {
        let c = self.channels;
        self.window.iter().take(self.hop).flat_map(move |&w| std::iter::repeat_n(w, c))
    }

    /// Takes the source's `hop` samples from `from`, faded out, as the tail.
    fn set_tail(&mut self, from: u64) {
        let c = self.channels;
        let half = self.window.get(self.hop..).unwrap_or_default();
        let tail: Vec<f32> = self
            .values(from, self.hop)
            .iter()
            .zip(half.iter().flat_map(|&w| std::iter::repeat_n(w, c)))
            .map(|(v, w)| v * w)
            .collect();
        self.tail = tail;
    }

    /// The interleaved values of the source's `samples` samples from sample `from`, which the input holds.
    fn values(&self, from: u64, samples: usize) -> &[f32] {
        debug_assert!(from >= self.base, "a frame reads only the source the input still holds");
        let at = usize::try_from(from - self.base).unwrap_or(usize::MAX).saturating_mul(self.channels);
        let len = samples * self.channels;
        self.input.get(at..at.saturating_add(len)).unwrap_or_default()
    }

    /// The source's sample in `nominal ± seek` where `hop` samples best match how the last frame goes on.
    fn best_start(&self, nominal: u64) -> u64 {
        let lo = nominal.saturating_sub(self.seek as u64).max(self.base);
        let hi = nominal + self.seek as u64;
        let reference = self.mono(self.goes_on, self.hop);
        let score = |s: u64| similarity(&reference, &self.mono(s, self.hop));
        // a coarse pass every few samples, then the samples about the best of it
        let mut best = (lo, f32::NEG_INFINITY);
        let mut s = lo;
        while s <= hi {
            let v = score(s);
            if v > best.1 {
                best = (s, v);
            }
            s += SEEK_COARSE_STEP;
        }
        let (from, to) = (best.0.saturating_sub(SEEK_COARSE_STEP - 1).max(lo), (best.0 + SEEK_COARSE_STEP - 1).min(hi));
        for s in from..=to {
            let v = score(s);
            if v > best.1 {
                best = (s, v);
            }
        }
        best.0
    }

    /// The channels' sum of `samples` samples from `from`.
    fn mono(&self, from: u64, samples: usize) -> Vec<f32> {
        self.values(from, samples).chunks_exact(self.channels).map(|s| s.iter().sum()).collect()
    }

    /// Drops the input no later frame reads.
    fn trim(&mut self) {
        let next = self.nominal(self.frames);
        let keep = next.saturating_sub(self.seek as u64).min(self.goes_on);
        if keep > self.base {
            let drop = usize::try_from(keep - self.base).unwrap_or(usize::MAX).saturating_mul(self.channels);
            self.input.drain(..drop.min(self.input.len()));
            self.base = keep;
        }
    }
}

/// Samples the seek's coarse pass steps by.
const SEEK_COARSE_STEP: u64 = 4;

/// How much `b` matches `a`: their correlation over `b`'s energy, so a loud stretch does not win for its loudness.
fn similarity(a: &[f32], b: &[f32]) -> f32 {
    let (dot, energy) = a.iter().zip(b).fold((0.0_f32, 0.0_f32), |(d, e), (x, y)| (d + x * y, e + y * y));
    if energy > 0.0 { dot / energy.sqrt() } else { 0.0 }
}

/// A periodic Hann window of `len` samples: its two halves, laid over each other, add up to 1.
fn hann(len: usize) -> Vec<f32> {
    (0..len)
        .map(|i| (0.5 - 0.5 * libm::cos(core::f64::consts::TAU * i as f64 / len as f64)) as f32)
        .collect()
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]
mod tests {
    use super::*;

    fn sine(samples: usize, period: f64) -> Vec<f32> {
        (0..samples).map(|i| libm::sin(core::f64::consts::TAU * i as f64 / period) as f32).collect()
    }

    fn run(stretch: &mut Stretch, input: &[f32], piece: usize) -> Vec<f32> {
        let mut out = Vec::new();
        for p in input.chunks(piece) {
            stretch.push(p, &mut out);
        }
        stretch.finish(&mut out);
        out
    }

    /// Samples between the first and the last upward zero crossing over the crossings between: the period.
    fn period_of(s: &[f32]) -> f64 {
        let ups: Vec<usize> = s.windows(2).enumerate().filter(|(_, w)| w[0] < 0.0 && w[1] >= 0.0).map(|(i, _)| i).collect();
        let (first, last) = (ups[0], ups[ups.len() - 1]);
        (last - first) as f64 / (ups.len() - 1) as f64
    }

    #[test]
    fn the_sound_is_times_shorter_at_its_own_pitch() {
        let input = sine(48_000, 100.0);
        for times in [2_u8, 3, 4, 8] {
            let mut s = Stretch::new(1, times, 960, 240);
            let out = run(&mut s, &input, 1024);
            let want = input.len() / usize::from(times);
            assert!(
                out.len().abs_diff(want) <= 2 * 960 * usize::from(times),
                "{times}: {} samples for {want}",
                out.len()
            );
            let p = period_of(&out[960..out.len() - 960]);
            assert!((p - 100.0).abs() < 0.5, "{times}: the period is {p} samples, not 100");
        }
    }

    #[test]
    fn the_level_holds_through_the_overlaps() {
        let input = sine(48_000, 96.0);
        let mut s = Stretch::new(1, 2, 960, 240);
        let out = run(&mut s, &input, 4096);
        let body = &out[960..out.len() - 960];
        let peak = body.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        let trough = body.chunks(96).map(|c| c.iter().fold(0.0_f32, |m, v| m.max(v.abs()))).fold(1.0_f32, f32::min);
        assert!(peak < 1.05, "no overlap adds above the source's level: {peak}");
        assert!(trough > 0.9, "no overlap cancels: every period peaks near 1, the least {trough}");
    }

    #[test]
    fn stereo_channels_stay_apart() {
        let left = sine(24_000, 80.0);
        let input: Vec<f32> = left.iter().flat_map(|&l| [l, 0.0]).collect();
        let mut s = Stretch::new(2, 3, 480, 120);
        let out = run(&mut s, &input, 700);
        assert!(out.len().is_multiple_of(2), "whole samples of both channels");
        assert!(out.iter().skip(1).step_by(2).all(|&r| r == 0.0), "the silent right channel stays silent");
        assert!(out.iter().step_by(2).any(|&l| l.abs() > 0.5), "the left channel plays");
    }

    #[test]
    fn the_output_does_not_depend_on_how_the_input_comes() {
        let input = sine(30_000, 123.0);
        let a = run(&mut Stretch::new(1, 3, 960, 240), &input, 1);
        let b = run(&mut Stretch::new(1, 3, 960, 240), &input, 30_000);
        assert_eq!(a, b);
    }
}
