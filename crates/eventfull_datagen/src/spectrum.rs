//! A spectrogram's power spectra: a 192 kHz recording seen through a 1024-point FFT every 512 samples, as a
//! spectrogram producer writes a grid track (one power per frequency bin and time step).
//!
//! A chirp sweeps up and over again with its second harmonic, a weak tone holds, and broadband clicks decay over a
//! few steps above a floor that rises toward low frequencies. Every value is a pure function of the seed, the time step
//! and the bin, through libm, so any range of steps can be made on its own and gives the same bits on every target.

use core::f64::consts::LN_10;
use core::time::Duration;

use crate::series::noise;

/// The recording's rate, samples a second.
pub const SPECTRUM_RATE_HZ: u32 = 192_000;
/// Samples of the FFT behind each spectrum.
pub const SPECTRUM_FFT: u32 = 1024;
/// Frequency bins of each spectrum: 0 Hz to the Nyquist frequency.
pub const SPECTRUM_BINS: u32 = SPECTRUM_FFT / 2 + 1;
/// Samples from one spectrum's window to the next.
pub const SPECTRUM_HOP: u32 = 512;
/// The chirp's lowest and highest frequency, hertz, and the time it takes to sweep.
const CHIRP_HZ: (f64, f64) = (2_000.0, 90_000.0);
const CHIRP: Duration = Duration::from_secs(3);
/// The chirp's power and its second harmonic's, mean square at full scale 1.
const CHIRP_POWER: f64 = 1e-2;
const HARMONIC_POWER: f64 = 1e-4;
/// The tone that holds: its frequency, hertz, and its power.
const TONE_HZ: f64 = 24_000.0;
const TONE_POWER: f64 = 1e-6;
/// The floor's power at high frequencies; it doubles toward 0 Hz below this many hertz.
const FLOOR_POWER: f64 = 1e-9;
const FLOOR_KNEE_HZ: f64 = 4_000.0;
/// A time step starts a click when its noise is above this; the click's power at 0 Hz, how it falls with frequency
/// (hertz to fall by e) and by how much it falls each step after.
const CLICK_ABOVE: f64 = 0.97;
const CLICK_POWER: f64 = 1e-5;
const CLICK_FALL_HZ: f64 = 40_000.0;
const CLICK_DECAY: f64 = 0.3;
/// Steps a click lasts.
const CLICK_STEPS: u64 = 3;
/// The width of a line's main lobe, bins: a Hann window's.
const LOBE_BINS: f64 = 0.9;

/// The frequency of bin `bin`, hertz.
pub fn bin_hz(bin: u32) -> f64 {
    f64::from(bin) * f64::from(SPECTRUM_RATE_HZ) / f64::from(SPECTRUM_FFT)
}

/// The time of step `step`, seconds from the recording's start: its window's centre.
pub fn step_s(step: u64) -> f64 {
    (step as f64 * f64::from(SPECTRUM_HOP) + f64::from(SPECTRUM_FFT / 2)) / f64::from(SPECTRUM_RATE_HZ)
}

/// The chirp's frequency at `t` seconds, hertz: a linear sweep that starts over every 3 s.
pub fn chirp_hz(t: f64) -> f64 {
    let sweep = CHIRP.as_secs_f64();
    let phase = t / sweep - libm::floor(t / sweep);
    CHIRP_HZ.0 + (CHIRP_HZ.1 - CHIRP_HZ.0) * phase
}

/// A line of `power` at `hz` as bin `bin` sees it.
fn line(bin: u32, hz: f64, power: f64) -> f64 {
    let off = (f64::from(bin) - hz * f64::from(SPECTRUM_FFT) / f64::from(SPECTRUM_RATE_HZ)) / LOBE_BINS;
    power * libm::exp(-off * off)
}

/// The click power at step `step`, 0 Hz, of the clicks of `seed` started in the steps before it.
fn click(seed: u64, step: u64) -> f64 {
    (0..CLICK_STEPS.min(step + 1))
        .filter(|back| noise(seed ^ 0xC11C, step - back) > CLICK_ABOVE)
        .map(|back| CLICK_POWER * libm::pow(CLICK_DECAY, back as f64))
        .sum()
}

/// Appends the [SPECTRUM_BINS] powers of time step `step` of the spectrogram of `seed` to `out`, bin 0 first.
pub fn spectrum_step(seed: u64, step: u64, out: &mut Vec<f32>) {
    let t = step_s(step);
    let chirp = chirp_hz(t);
    let clicks = click(seed, step);
    out.reserve(SPECTRUM_BINS as usize);
    for bin in 0..SPECTRUM_BINS {
        let hz = bin_hz(bin);
        let k = step * u64::from(SPECTRUM_BINS) + u64::from(bin);
        let floor = FLOOR_POWER * (1.0 + FLOOR_KNEE_HZ / (hz + FLOOR_KNEE_HZ)) * libm::exp(0.5 * LN_10 * noise(seed, k));
        let p = floor
            + line(bin, chirp, CHIRP_POWER)
            + line(bin, 2.0 * chirp, HARMONIC_POWER)
            + line(bin, TONE_HZ, TONE_POWER)
            + clicks * libm::exp(-hz / CLICK_FALL_HZ);
        out.push(p as f32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chirp_peaks_at_its_frequency_and_the_floor_stays_low() {
        let mut out = Vec::new();
        spectrum_step(1, 100, &mut out);
        assert_eq!(out.len(), SPECTRUM_BINS as usize);
        let peak = out.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).map(|(i, _)| i as f64).expect("bins");
        let want = chirp_hz(step_s(100)) * f64::from(SPECTRUM_FFT) / f64::from(SPECTRUM_RATE_HZ);
        assert!((peak - want).abs() <= 1.0, "peak at bin {peak}, the chirp at {want}");
        let top = out.last().copied().expect("bins");
        assert!(top < 1e-7, "the top bin is floor: {top}");
    }

    #[test]
    fn a_step_is_the_same_wherever_a_range_starts() {
        let (mut a, mut b) = (Vec::new(), Vec::new());
        for s in 0..8 {
            spectrum_step(7, s, &mut a);
        }
        spectrum_step(7, 5, &mut b);
        let n = SPECTRUM_BINS as usize;
        assert_eq!(a.get(5 * n..6 * n), Some(&b[..]));
    }
}
