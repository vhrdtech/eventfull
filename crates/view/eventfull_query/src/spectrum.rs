//! The spectrum of a range of samples: its strongest peaks and its level by band.

use std::ops::{ControlFlow, Range};

use eventfull_dsp::{Complex, ShortTime, Window};
use serde::{Deserialize, Serialize};

use crate::error::QueryError;
use crate::moments::real;
use crate::names::TrackName;
use crate::page::up_to;
use crate::pick::{channel, tick_worth};
use crate::range::Span;
use crate::read::{Part, PartEnd, Tail, not_sealed, pieces, series};
use crate::source::View;
use crate::times::Times;

/// The most samples read for one spectrum.
const SAMPLES_MAX: u64 = 1 << 23;
/// Samples of a frame: the least, the most, and the most unless the question says.
const FFT_MIN: usize = 8;
const FFT_MAX: usize = 1 << 20;
const FFT_USUAL_MAX: usize = 1 << 16;
/// Frames that fit into the longest stretch without a gap, unless the question says how long one is.
const FRAMES_USUAL: u64 = 4;
/// Peaks and bands unless the question says how many, and the most.
const PEAKS: (u32, u32) = (10, 100);
const BANDS: (u32, u32) = (50, 1000);
/// Bins on each side of a peak that are its own: a Hann window spreads one tone over them.
const PEAK_SIDE: usize = 2;

/// Which range of which channel.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpectrumArgs {
    /// The track.
    pub track: String,
    /// Only this run of it.
    pub run: Option<String>,
    /// The clock of the range and of the answer's times. Without it that of the source
    /// ([Source::on_clock](crate::Source::on_clock)), else the track's own.
    pub clock: Option<String>,
    /// The channel; the first one unless given.
    pub field: Option<String>,
    /// Where the range starts.
    pub from: Option<String>,
    /// Where it ends.
    pub to: Option<String>,
    /// Samples of a frame, a power of two.
    pub fft: Option<u32>,
    /// The most peaks.
    pub peaks: Option<u32>,
    /// The most bands.
    pub bands: Option<u32>,
}

/// The answer to the question `spectrum`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SpectrumAnswer {
    /// The track.
    pub track: TrackName,
    /// The channel.
    pub field: String,
    /// Its unit; empty for none.
    pub unit: String,
    /// The clock its times are on.
    pub clock: String,
    /// The range asked for.
    pub range: Span,
    /// Samples read.
    pub count: u64,
    /// Samples a second.
    pub rate: f64,
    /// Samples of a frame.
    pub fft: u64,
    /// Frames averaged: Hann windows, each half over the one before.
    pub frames: u64,
    /// The hertz from a bin to the next.
    pub step: f64,
    /// The RMS of the whole spectrum; the mean of real samples is taken off before.
    pub rms: f64,
    /// The RMS of a bin in the middle of all of them by strength: the noise floor of a signal of a few tones.
    pub floor: f64,
    /// The strongest peaks, the strongest first.
    pub peaks: Vec<PeakRow>,
    /// The spectrum in bands of one width, from the lowest.
    pub bands: Vec<BandRow>,
    /// Where reading stopped at its limit: ask again with it as `from`. None when all was read.
    pub cut_at: Option<i64>,
    /// What the answer lacks, a sentence each.
    pub trouble: Vec<String>,
}

/// A peak: a tone, or the middle of a narrow band.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PeakRow {
    /// Its hertz, between two bins; of complex samples negative below the middle.
    pub frequency: f64,
    /// Its RMS in the unit.
    pub rms: f64,
    /// The same in dB over 1 of the unit.
    pub level: f64,
    /// Its strongest bin in dB over the floor; none over a floor of nothing.
    pub over_floor: Option<f64>,
}

/// A band of the spectrum.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct BandRow {
    /// The hertz of its first bin.
    pub from: f64,
    /// The hertz of the first bin after it.
    pub to: f64,
    /// Its RMS in the unit.
    pub rms: f64,
}

/// Parts of a series without a gap between them.
struct Stretch {
    parts: Range<usize>,
    samples: u64,
}

fn stretches(parts: &[Part<'_>]) -> Vec<Stretch> {
    let mut all: Vec<Stretch> = Vec::new();
    let mut before: Option<Tail> = None;
    for (i, part) in parts.iter().enumerate() {
        let samples = part.samples.end - part.samples.start;
        match all.last_mut().filter(|_| before.as_ref().is_some_and(|b| part.follows(b))) {
            Some(last) => {
                last.parts.end = i + 1;
                last.samples += samples;
            }
            None => all.push(Stretch { parts: i..i + 1, samples }),
        }
        before = Some(part.tail());
    }
    all
}

/// The mean power of each bin over frames of samples.
struct Frames {
    transform: ShortTime,
    complex: bool,
    held: Vec<(f64, f64)>,
    power: Vec<f64>,
    out: Vec<f32>,
    frames: u64,
    /// Samples that are no number, or infinite
    broken: u64,
}

impl Frames {
    fn new(fft: usize, complex: bool) -> Self {
        let transform = ShortTime::new(fft, Window::Hann);
        let bins = if complex { fft } else { transform.real_bins() };
        Self {
            transform,
            complex,
            held: Vec::with_capacity(fft),
            power: vec![0.0; bins],
            out: vec![0.0; bins],
            frames: 0,
            broken: 0,
        }
    }

    fn add(&mut self, re: f64, im: f64) {
        if !re.is_finite() || !im.is_finite() {
            self.broken += 1;
            self.held.clear();
            return;
        }
        self.held.push((re, im));
        if self.held.len() == self.transform.len() {
            self.frame();
            self.held.drain(..self.transform.len() / 2);
        }
    }

    #[expect(
        clippy::cast_possible_truncation,
        reason = "the transform is in f32: 24 bits are more than its noise"
    )]
    fn frame(&mut self) {
        if self.complex {
            let frame: Vec<Complex> = self.held.iter().map(|&(re, im)| Complex { re: re as f32, im: im as f32 }).collect();
            self.transform.power_complex(&frame, &mut self.out);
        } else {
            let mean = self.held.iter().map(|x| x.0).sum::<f64>() / real(self.held.len() as u64);
            let frame: Vec<f32> = self.held.iter().map(|x| (x.0 - mean) as f32).collect();
            self.transform.power_real(&frame, &mut self.out);
        }
        self.frames += 1;
        for (sum, p) in self.power.iter_mut().zip(&self.out) {
            *sum += f64::from(*p);
        }
    }
}

/// How long a frame is: as asked, else as fits a few times into `longest` samples.
fn frame_length(asked: Option<u32>, longest: u64) -> Result<usize, QueryError> {
    let wrong = |why| Err(QueryError::Argument { name: "fft", why });
    let Some(asked) = asked else {
        if longest < FFT_MIN as u64 {
            return Err(QueryError::Nothing(format!(
                "a spectrum needs {FFT_MIN} samples without a gap; the range has {longest}"
            )));
        }
        let fits = usize::try_from(longest / FRAMES_USUAL).unwrap_or(usize::MAX).clamp(FFT_MIN, FFT_USUAL_MAX);
        return Ok(if fits.is_power_of_two() {
            fits
        } else {
            fits.next_power_of_two() / 2
        });
    };
    let asked = asked as usize;
    if !asked.is_power_of_two() || !(FFT_MIN..=FFT_MAX).contains(&asked) {
        return wrong(format!("it is a power of two, {FFT_MIN} to {FFT_MAX}"));
    }
    if asked as u64 > longest {
        return wrong(format!("the range has {longest} samples without a gap"));
    }
    Ok(asked)
}

/// What was read.
struct Read {
    frames: Frames,
    count: u64,
    rate: f64,
    cut: Option<i64>,
    trouble: Vec<String>,
}

pub(crate) fn answer(view: &View<'_>, args: &SpectrumArgs) -> Result<SpectrumAnswer, QueryError> {
    let chosen = view.track(&args.track, args.run.as_deref())?;
    let channel = channel(&chosen, args.field.as_deref())?;
    if matches!(&chosen.def.kind, ww_tape::TrackKindOwned::Series(g) if !g.axes.is_empty()) {
        return Err(QueryError::Nothing(
            "a grid has no spectrum; ask for that of the samples it was made from".to_owned(),
        ));
    }
    let times = Times::new(view, &chosen, args.clock.as_deref())?;
    let asked = times.range(view, &chosen, (args.from.as_deref(), args.to.as_deref()))?;
    let (peaks_max, bands_max) = (up_to("peaks", args.peaks, PEAKS)?, up_to("bands", args.bands, BANDS)?);
    let (tick, "s") = tick_worth(&chosen) else {
        return Err(QueryError::Nothing(
            "the track's clock is not known or counts no time, so there are no frequencies".to_owned(),
        ));
    };
    // the real part of a complex channel, whichever of the two was named
    let index = if channel.complex { channel.index / 2 * 2 } else { channel.index };
    let mut read = None;
    series(view, &chosen, asked, &mut |parts| {
        let all = stretches(parts);
        let Some(longest) = all.iter().max_by_key(|s| s.samples) else {
            return Err(QueryError::Nothing("the track has no samples in this range".to_owned()));
        };
        let step = parts.get(longest.parts.start).map_or(1.0, Part::step);
        let mut frames = Frames::new(frame_length(args.fft, longest.samples)?, channel.complex);
        let max = SAMPLES_MAX.min(view.budget().samples(channel.width));
        let (mut left, mut cut, mut other) = (max, None, 0);
        'all: for stretch in &all {
            frames.held.clear();
            for part in parts.get(stretch.parts.clone()).unwrap_or_default() {
                if (part.step() - step).abs() > f64::EPSILON * step {
                    other += part.samples.end - part.samples.start;
                    continue;
                }
                let end = pieces(view, &chosen, part, &mut left, &mut |_, numbers| {
                    for sample in numbers.chunks_exact(channel.width) {
                        let of = |i: usize| sample.get(i).map_or(0.0, |v| part.value(*v));
                        frames.add(of(index), if channel.complex { of(index + 1) } else { 0.0 });
                    }
                    ControlFlow::Continue(())
                })?;
                if let PartEnd::Cut(at) = end {
                    cut = at;
                    break 'all;
                }
            }
        }
        let mut trouble = Vec::new();
        if other > 0 {
            trouble.push(format!("{other} samples of another rate are left out."));
        }
        if frames.broken > 0 {
            trouble.push(format!("{} samples are no finite number; no frame has one of them.", frames.broken));
        }
        let rate = 1.0 / (step * tick);
        read = Some(Read { frames, count: max - left, rate, cut, trouble });
        Ok(())
    })?;
    let Some(mut read) = read.filter(|r| r.frames.frames > 0) else {
        return Err(QueryError::Nothing("no stretch of finite samples is as long as a frame".to_owned()));
    };
    let frames = real(read.frames.frames);
    read.frames.power.iter_mut().for_each(|p| *p /= frames);
    read.trouble.extend(not_sealed(view, &chosen));
    let fft = read.frames.transform.len();
    let bins = Bins {
        power: &read.frames.power,
        step: read.rate / real(fft as u64),
        zero: if channel.complex { fft / 2 } else { 0 },
        complex: channel.complex,
    };
    let floor = bins.floor();
    Ok(SpectrumAnswer {
        field: channel.name,
        unit: channel.unit,
        clock: times.name(),
        range: times.span(asked),
        count: read.count,
        rate: read.rate,
        fft: fft as u64,
        frames: read.frames.frames,
        step: bins.step,
        rms: bins.power.iter().sum::<f64>().sqrt(),
        floor: floor.sqrt(),
        peaks: bins.peaks(peaks_max, floor),
        bands: bins.bands(bands_max),
        cut_at: read.cut.and_then(|t| times.tick(t)),
        trouble: read.trouble,
        track: chosen.name,
    })
}

/// The mean power of each bin.
struct Bins<'p> {
    power: &'p [f64],
    step: f64,
    /// The bin of 0 Hz
    zero: usize,
    complex: bool,
}

impl Bins<'_> {
    fn frequency(&self, bin: usize) -> f64 {
        (real(bin as u64) - real(self.zero as u64)) * self.step
    }

    fn at(&self, bin: usize) -> f64 {
        self.power.get(bin).copied().unwrap_or(0.0)
    }

    /// The power in the middle of all.
    fn floor(&self) -> f64 {
        let mut sorted = self.power.to_vec();
        sorted.sort_by(f64::total_cmp);
        sorted.get(sorted.len() / 2).copied().unwrap_or(0.0)
    }

    fn peaks(&self, max: usize, floor: f64) -> Vec<PeakRow> {
        // what is left of the mean lies in the first bins
        let first = if self.complex { 0 } else { PEAK_SIDE + 1 };
        let before = |k: usize| k.checked_sub(1).map_or(0.0, |k| self.at(k));
        let mut tops: Vec<usize> = (first..self.power.len())
            .filter(|&k| self.at(k) > 0.0 && self.at(k) > before(k) && self.at(k) >= self.at(k + 1))
            .collect();
        tops.sort_by(|a, b| self.at(*b).total_cmp(&self.at(*a)));
        let mut taken: Vec<usize> = Vec::new();
        for k in tops {
            if taken.len() == max {
                break;
            }
            if taken.iter().all(|t| t.abs_diff(k) > PEAK_SIDE) {
                taken.push(k);
            }
        }
        let row = |k: usize| {
            let around = k.saturating_sub(PEAK_SIDE)..(k + PEAK_SIDE + 1).min(self.power.len());
            let power: f64 = around.map(|k| self.at(k)).sum();
            PeakRow {
                frequency: self.frequency(k) + self.between(k) * self.step,
                rms: power.sqrt(),
                level: 10.0 * power.log10(),
                over_floor: (floor > 0.0).then(|| 10.0 * (self.at(k) / floor).log10()),
            }
        };
        taken.into_iter().map(row).collect()
    }

    /// How far the top of a peak is from its strongest bin, in bins: the top of a parabola through three logarithms.
    fn between(&self, k: usize) -> f64 {
        let Some(before) = k.checked_sub(1).map(|k| self.at(k)) else {
            return 0.0;
        };
        let (a, b, c) = (before.ln(), self.at(k).ln(), self.at(k + 1).ln());
        let off = 0.5 * (a - c) / (a - 2.0 * b + c);
        if off.is_finite() { off.clamp(-0.5, 0.5) } else { 0.0 }
    }

    fn bands(&self, max: usize) -> Vec<BandRow> {
        let bins = self.power.len();
        let count = max.min(bins).max(1);
        let edge = |i: usize| i * bins / count;
        let band = |i: usize| BandRow {
            from: self.frequency(edge(i)),
            to: self.frequency(edge(i + 1)),
            rms: (edge(i)..edge(i + 1)).map(|k| self.at(k)).sum::<f64>().sqrt(),
        };
        (0..count).map(band).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_fits_the_range() {
        assert_eq!(frame_length(None, 4000).expect("it fits"), 512);
        assert_eq!(frame_length(None, 8).expect("it fits"), 8);
        assert_eq!(frame_length(None, u64::MAX).expect("it fits"), FFT_USUAL_MAX);
        assert_eq!(frame_length(Some(1024), 1024).expect("it fits"), 1024);
        for (asked, longest) in [
            (None, 7),
            (Some(1000), 4000),
            (Some(4), 4000),
            (Some(2048), 2047),
            (Some(1 << 21), u64::MAX),
        ] {
            assert!(frame_length(asked, longest).is_err(), "{asked:?} {longest}");
        }
    }
}
