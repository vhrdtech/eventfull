//! Sampled signals: frame 4's three-phase motor currents at 48 kHz and its microphone level, as stretches of raw
//! `i16` counts between restarts.
//!
//! Every sample is a pure function of the seed and its index, so any range of a long run can be made on its own:
//! a 10 h run streams in blocks without holding it whole. Waves go through libm, so the same seed gives the same
//! counts on every target.

use core::f64::consts::TAU;

/// The phase currents' rate, samples a second.
pub const PHASE_RATE_HZ: u32 = 48_000;
/// What one count of the phase currents is worth, amperes, as a fraction.
pub const PHASE_AMPERE_PER_COUNT: (u32, u32) = (1, 1000);
/// The phase currents' channels.
pub const PHASE_CHANNELS: usize = 3;
/// The mains frequency of the phase currents, hertz.
const PHASE_HZ: f64 = 50.0;
/// The phase currents' amplitude at rest and during a load step, amperes.
const PHASE_REST_A: f64 = 4.5;
const PHASE_LOAD_A: f64 = 11.0;
/// Load steps repeat every this many seconds, from these seconds into the period to these.
const LOAD_PERIOD_S: f64 = 10.0;
const LOAD_STEPS_S: [(f64, f64); 2] = [(2.6, 3.4), (7.6, 8.4)];
/// The noise on every phase current, amperes peak.
const PHASE_NOISE_A: f64 = 0.15;

/// A stretch of samples between restarts: where it starts and its raw counts, channels interleaved.
#[derive(Clone, Debug, PartialEq)]
pub struct Stretch {
    /// Its first sample's time, seconds from the run's start.
    pub start_s: f64,
    /// What one count is worth in the signal's unit, numerator and denominator.
    pub per_count: (u32, u32),
    /// Counts, `channels` per sample.
    pub counts: Vec<i16>,
}

/// A value in -1 to 1 from the seed and an index: the same for the same pair, wherever a block starts.
fn noise(seed: u64, k: u64) -> f64 {
    let mut x = seed ^ k.wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x >> 30;
    x = x.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x ^= x >> 27;
    x = x.wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 11) as f64 / (1u64 << 52) as f64 - 1.0
}

/// The counts of `value` at `per_count`, held to `i16`.
fn counts(value: f64, per_count: (u32, u32)) -> i16 {
    libm::round(value * f64::from(per_count.1) / f64::from(per_count.0)).clamp(f64::from(i16::MIN), f64::from(i16::MAX)) as i16
}

/// Appends phase current samples `from..from + n` of the run of `seed` to `out`, three channels each, in counts
/// of [PHASE_AMPERE_PER_COUNT]: 50 Hz, 120 degrees apart, at rest or in a load step.
pub fn phase_currents(seed: u64, from: u64, n: usize, out: &mut Vec<i16>) {
    out.reserve(n * PHASE_CHANNELS);
    for k in from..from + n as u64 {
        let t = k as f64 / f64::from(PHASE_RATE_HZ);
        let in_period = t - libm::floor(t / LOAD_PERIOD_S) * LOAD_PERIOD_S;
        let amp = if LOAD_STEPS_S.iter().any(|(a, b)| in_period >= *a && in_period < *b) {
            PHASE_LOAD_A
        } else {
            PHASE_REST_A
        };
        for c in 0..PHASE_CHANNELS as u64 {
            let phase = TAU * PHASE_HZ * t - TAU * c as f64 / 3.0;
            let v = amp * libm::sin(phase) + PHASE_NOISE_A * noise(seed.wrapping_add(c), k);
            out.push(counts(v, PHASE_AMPERE_PER_COUNT));
        }
    }
}

/// Frame 4's restart: the phase currents stop at 10.7 s and come back at 11.9 s.
pub const FRAME4_RESTART_S: (f64, f64) = (10.7, 11.9);
/// Frame 4's run length, seconds.
pub const FRAME4_SPAN_S: f64 = 20.0;

/// Frame 4's phase currents of `seed`: 20 s with two load steps before a restart from 10.7 s to 11.9 s, then the
/// samples from 11.9 s on, as two stretches.
pub fn frame4_phase(seed: u64) -> Vec<Stretch> {
    let rate = f64::from(PHASE_RATE_HZ);
    let stretch = |a_s: f64, b_s: f64| {
        let (from, to) = (libm::round(a_s * rate) as u64, libm::round(b_s * rate) as u64);
        let mut out = Vec::new();
        phase_currents(seed, from, (to - from) as usize, &mut out);
        Stretch { start_s: a_s, per_count: PHASE_AMPERE_PER_COUNT, counts: out }
    };
    vec![stretch(0.0, FRAME4_RESTART_S.0), stretch(FRAME4_RESTART_S.1, FRAME4_SPAN_S)]
}

/// The microphone's rate, samples a second.
pub const MIC_RATE_HZ: u32 = 48_000;
/// The microphone's tone, hertz.
const MIC_HZ: f64 = 400.0;

/// Frame 4's microphone level.
///
/// A 400 Hz tone at full scale for 40 ms, a restart of 10 ms, then the tone at 0.3 of full scale for 40 ms, rescaled so
/// its counts span the same range: one count is 1/30 000 of full scale in the first stretch and 0.3/30 000 in the
/// second.
pub fn frame4_mic() -> Vec<Stretch> {
    let rate = f64::from(MIC_RATE_HZ);
    let tone = |start_s: f64, per_count: (u32, u32)| {
        let amp = 30_000.0 * f64::from(per_count.0) / f64::from(per_count.1);
        let counts = (0..(0.040 * rate) as u64)
            .map(|k| counts(amp * libm::sin(TAU * MIC_HZ * k as f64 / rate), per_count))
            .collect();
        Stretch { start_s, per_count, counts }
    };
    vec![tone(0.0, (1, 30_000)), tone(0.050, (1, 100_000))]
}
