//! The burst detector on synthetic clicks: its counts and features against a naive computation, then the producer
//! over a store, whole and live.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod detector;
mod producer;

use eventfull_bursts::{Hysteresis, SampleRate, Settings};
use exact_units::Micros;

/// A sample a microsecond: a time in microseconds is as many samples.
const RATE: f64 = 1e6;

/// [RATE] as the detector takes it.
fn rate() -> SampleRate {
    SampleRate::try_new(RATE).expect("a finite rate")
}

/// Envelope 50 us, background 50 ms, -60 dBFS and 12 dB over the background on, -66 dBFS and 6 dB off, a gap of
/// 1 ms, bursts of at most 100 ms, frames of 256.
fn settings() -> Settings {
    Settings {
        channel: 0,
        short: Micros::new(50),
        long: Micros::new(50_000),
        level: Some(Hysteresis::db(-60, -66)),
        ratio: Some(Hysteresis::db(12, 6)),
        gap: Micros::new(1_000),
        longest: Micros::new(100_000),
        fft: 256,
        instance: 0,
        span: None,
    }
}

/// `n` values of uniform noise from `-a` to `a`, the same each call.
fn noise(n: usize, a: f32) -> Vec<f32> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            ((x >> 40) as f32 / (1u64 << 23) as f32 - 1.0) * a
        })
        .collect()
}

/// `n` values of noise at 1e-4 with a click of amplitude `a` at each of `at`: a 20 kHz ring decaying over 200 us, 1 ms
/// long.
fn clicks(n: usize, at: &[usize], a: f64) -> Vec<f32> {
    let mut x = noise(n, 1e-4);
    for &c in at {
        for (k, v) in x.iter_mut().skip(c).take(1_000).enumerate() {
            let t = k as f64 / RATE;
            *v += (a * libm::exp(-t / 200e-6) * libm::sin(2.0 * core::f64::consts::PI * 20e3 * t)) as f32;
        }
    }
    x
}

/// A burst's features computed by their definitions in f64.
struct Naive {
    peak: f64,
    peak_at: u64,
    energy: f64,
    centroid: f64,
}

/// The features of `x[start..end]`; the centroid over Hann frames of `n` centred every `n / 2` from `start` while
/// under `end`, zeros outside `x`, a one-sided power spectrum by a DFT by its definition.
fn naive(x: &[f32], start: u64, end: u64, n: usize) -> Naive {
    let body = &x[start as usize..end as usize];
    let (mut peak, mut peak_at) = (0.0, start);
    for (k, v) in body.iter().enumerate() {
        if f64::from(v.abs()) > peak {
            (peak, peak_at) = (f64::from(v.abs()), start + k as u64);
        }
    }
    let energy = body.iter().map(|v| f64::from(*v) * f64::from(*v)).sum::<f64>() / RATE;
    let w: Vec<f64> = (0..n).map(|i| 0.5 - 0.5 * libm::cos(2.0 * core::f64::consts::PI * i as f64 / n as f64)).collect();
    let mut sum = vec![0.0; n / 2 + 1];
    let mut centre = start as usize;
    while centre < end as usize {
        for (k, s) in sum.iter_mut().enumerate() {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, wi) in w.iter().enumerate() {
                let v = (centre + i).checked_sub(n / 2).and_then(|at| x.get(at)).map_or(0.0, |v| f64::from(*v));
                let a = -2.0 * core::f64::consts::PI * (k * i) as f64 / n as f64;
                re += wi * v * libm::cos(a);
                im += wi * v * libm::sin(a);
            }
            // the 0 Hz and half-rate bins once, the others with their negative twins
            *s += (re * re + im * im) * if k == 0 || k == n / 2 { 0.5 } else { 1.0 };
        }
        centre += n / 2;
    }
    let total: f64 = sum.iter().sum();
    let weighted: f64 = sum.iter().enumerate().map(|(k, s)| k as f64 * s).sum();
    Naive {
        peak,
        peak_at,
        energy,
        centroid: weighted / total * RATE / n as f64,
    }
}
