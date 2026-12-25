//! Sampled signals: frame 4's three-phase motor currents at 48 kHz and its microphone level, as stretches of raw
//! `i16` counts between restarts.
//!
//! Every sample is a pure function of the seed and its index, so any range of a long run can be made on its own:
//! a 10 h run streams in blocks without holding it whole. Waves go through libm, so the same seed gives the same
//! counts on every target.

use core::f64::consts::TAU;

use eventfull_time::FloatSecs;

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
/// Load steps repeat every this long, from these times into the period to these.
const LOAD_PERIOD: FloatSecs = FloatSecs::of(10.0);
const LOAD_STEPS: [(FloatSecs, FloatSecs); 2] = [(FloatSecs::of(2.6), FloatSecs::of(3.4)), (FloatSecs::of(7.6), FloatSecs::of(8.4))];
/// The noise on every phase current, amperes peak.
const PHASE_NOISE_A: f64 = 0.15;

/// A stretch of samples between restarts and rescales: where it starts and its raw counts, channels interleaved.
#[derive(Clone, Debug)]
pub struct Stretch {
    /// Its first sample's time after a restart, from the run's start; None where it follows the previous stretch on
    /// its time grid, only the count's worth changed (a rescale).
    pub start: Option<FloatSecs>,
    /// What one count is worth in the signal's unit, numerator and denominator.
    pub per_count: (u32, u32),
    /// Counts, `channels` per sample.
    pub counts: Vec<i16>,
}

/// A value in -1 to 1 from the seed and an index: the same for the same pair, wherever a block starts.
pub(crate) fn noise(seed: u64, k: u64) -> f64 {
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
        let period = LOAD_PERIOD.get();
        let in_period = t - libm::floor(t / period) * period;
        let amp = if LOAD_STEPS.iter().any(|(a, b)| in_period >= a.get() && in_period < b.get()) {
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
pub const FRAME4_RESTART: (FloatSecs, FloatSecs) = (FloatSecs::of(10.7), FloatSecs::of(11.9));
/// Frame 4's run length.
pub const FRAME4_SPAN: FloatSecs = FloatSecs::of(20.0);

/// Frame 4's phase currents of `seed`: 20 s with two load steps before a restart from 10.7 s to 11.9 s, then the
/// samples from 11.9 s on, as two stretches.
pub fn frame4_phase(seed: u64) -> Vec<Stretch> {
    let rate = f64::from(PHASE_RATE_HZ);
    let stretch = |a: FloatSecs, b: FloatSecs| {
        let (from, to) = (libm::round(a.get() * rate) as u64, libm::round(b.get() * rate) as u64);
        let mut out = Vec::new();
        phase_currents(seed, from, (to - from) as usize, &mut out);
        Stretch { start: Some(a), per_count: PHASE_AMPERE_PER_COUNT, counts: out }
    };
    vec![
        stretch(FloatSecs::of(0.0), FRAME4_RESTART.0),
        stretch(FRAME4_RESTART.1, FRAME4_SPAN),
    ]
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
        Stretch { start: Some(FloatSecs::of(start_s)), per_count, counts }
    };
    vec![tone(0.0, (1, 30_000)), tone(0.050, (1, 100_000))]
}

/// The autoranging current meter's rate, samples a second.
pub const AUTORANGE_RATE_HZ: u32 = 1000;
/// Its run length.
pub const AUTORANGE_SPAN: FloatSecs = FloatSecs::of(20.0);
/// Where it sleeps: from the first to the second it reads in its microampere range.
pub const AUTORANGE_SLEEP: (FloatSecs, FloatSecs) = (FloatSecs::of(8.0), FloatSecs::of(14.0));
/// What one count is worth in its milliampere range and in its microampere range, amperes.
pub const AUTORANGE_MILLI_PER_COUNT: (u32, u32) = (1, 1_000_000);
pub const AUTORANGE_MICRO_PER_COUNT: (u32, u32) = (1, 100_000_000);

/// An autoranging current meter on a device that sleeps: about 12 mA awake, about 35 µA asleep.
///
/// Awake it reads in its milliampere range (1 µA a count), asleep in its microampere range (10 nA a count). The
/// time grid runs on: each range switch is a rescale, never a restart. Three stretches of one channel.
pub fn autorange_current(seed: u64) -> Vec<Stretch> {
    let rate = f64::from(AUTORANGE_RATE_HZ);
    let at = |t: FloatSecs| libm::round(t.get() * rate) as u64;
    let (sleep, wake) = (at(AUTORANGE_SLEEP.0), at(AUTORANGE_SLEEP.1));
    let value = |k: u64| {
        let t = k as f64 / rate;
        if k < sleep || k >= wake {
            0.012 + 0.006 * libm::sin(TAU * 0.5 * t) + 0.0003 * noise(seed, k)
        } else {
            35e-6 + 10e-6 * libm::sin(TAU * 2.0 * t) + 2e-6 * noise(seed, k)
        }
    };
    let part = |r: core::ops::Range<u64>, start: Option<FloatSecs>, per_count: (u32, u32)| Stretch {
        start,
        per_count,
        counts: r.map(|k| counts(value(k), per_count)).collect(),
    };
    vec![
        part(0..sleep, Some(FloatSecs::of(0.0)), AUTORANGE_MILLI_PER_COUNT),
        part(sleep..wake, None, AUTORANGE_MICRO_PER_COUNT),
        part(wake..at(AUTORANGE_SPAN), None, AUTORANGE_MILLI_PER_COUNT),
    ]
}

/// The heading's rate, samples a second.
pub const HEADING_RATE_HZ: u32 = 1000;
/// Its run length.
pub const HEADING_SPAN: FloatSecs = FloatSecs::of(40.0);
/// Where its parts start: a hold at the wrap with a wobble across it, a spin, then corners.
pub const HEADING_PARTS: [FloatSecs; 3] = [FloatSecs::of(8.0), FloatSecs::of(16.0), FloatSecs::of(24.0)];
/// How far the heading wobbles either side of π in its hold, radians, twice a second.
pub const HEADING_WOBBLE_RAD: f64 = 0.6;
/// The spin's rate, radians a second: about two turns a second, clockwise.
const HEADING_SPIN_RAD_PER_S: f64 = -12.0;
/// A corner's turn, radians, and how long it takes and how long each corner holds.
const CORNER_RAD: f64 = core::f64::consts::FRAC_PI_2;
const CORNER_TURN: FloatSecs = FloatSecs::of(0.3);
const CORNER_EVERY: FloatSecs = FloatSecs::of(2.0);

/// A robot's heading at `t` seconds, unwrapped radians: a slow turn up to π, a hold there wobbling across it, a fast
/// spin, then a quarter turn every 2 s.
fn heading_unwrapped(t: f64) -> f64 {
    let pi = core::f64::consts::PI;
    let [hold, spin, corners] = HEADING_PARTS.map(FloatSecs::get);
    let at_hold = 3.0 * pi;
    if t < hold {
        return at_hold + 0.8 * (t - hold);
    }
    if t < spin {
        return at_hold + HEADING_WOBBLE_RAD * libm::sin(2.0 * TAU * (t - hold));
    }
    let at_corners = at_hold + HEADING_SPIN_RAD_PER_S * (corners - spin);
    if t < corners {
        return at_hold + HEADING_SPIN_RAD_PER_S * (t - spin);
    }
    let (every, turn) = (CORNER_EVERY.get(), CORNER_TURN.get());
    let k = libm::floor((t - corners) / every);
    let x = ((t - corners - k * every) / turn).min(1.0);
    at_corners + CORNER_RAD * (k + x * x * (3.0 - 2.0 * x))
}

/// [HEADING_SPAN] of the heading at [HEADING_RATE_HZ], wrapped into −π to π as a heading sensor reports it.
pub fn heading() -> Vec<f32> {
    let pi = core::f64::consts::PI;
    let n = libm::round(HEADING_SPAN.get() * f64::from(HEADING_RATE_HZ)) as usize;
    (0..n)
        .map(|i| {
            let u = heading_unwrapped(i as f64 / f64::from(HEADING_RATE_HZ));
            (u - TAU * libm::floor((u + pi) / TAU)) as f32
        })
        .collect()
}
