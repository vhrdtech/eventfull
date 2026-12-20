//! The engine alone: a real input's one-sided bins against a naive DFT, the same bits on one thread and on several,
//! and samples fed in pieces giving what they give at once.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use eventfull_dsp::Complex;
use eventfull_spectrogram::{EngineKind, Settings, SettingsError, Stepper, WindowKind};

use crate::threads;

fn real(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let t = i as f64 / 48_000.0;
            (0.5 * libm::sin(2.0 * core::f64::consts::PI * 3_000.0 * t) + 0.1 * libm::sin(2.0 * core::f64::consts::PI * 11_000.0 * t))
                as f32
        })
        .collect()
}

/// One-sided power of a Hann-windowed frame by its definition, 0 Hz and half the rate counted once.
fn naive(x: &[f32]) -> Vec<f64> {
    let n = x.len();
    let w: Vec<f64> = (0..n).map(|i| 0.5 - 0.5 * libm::cos(2.0 * core::f64::consts::PI * i as f64 / n as f64)).collect();
    let norm = 1.0 / (n as f64 * w.iter().map(|w| w * w).sum::<f64>());
    (0..=n / 2)
        .map(|k| {
            let (mut re, mut im) = (0.0, 0.0);
            for (i, (v, wi)) in x.iter().zip(&w).enumerate() {
                let a = -2.0 * core::f64::consts::PI * (k * i) as f64 / n as f64;
                re += wi * f64::from(*v) * libm::cos(a);
                im += wi * f64::from(*v) * libm::sin(a);
            }
            let twice = if k == 0 || k == n / 2 { 1.0 } else { 2.0 };
            (re * re + im * im) * norm * twice
        })
        .collect()
}

#[test]
fn a_real_input_reads_its_one_sided_bins() {
    let mut e = Stepper::new(Settings::stft(256, 128), false, threads(1)).expect("an engine");
    assert_eq!(e.bins(), 129);
    let x = real(256 * 8);
    e.feed_real(x.iter().copied());
    assert_eq!(e.ready(), 15, "steps of 128 over 2048 samples, 256 each");
    let mut out = Vec::new();
    assert_eq!(e.compute(u64::MAX, &mut out), 15);
    for (s, got) in out.chunks(129).enumerate() {
        let want = naive(&x[s * 128..s * 128 + 256]);
        let peak = want.iter().fold(0.0f64, |a, b| a.max(*b));
        for (k, (g, w)) in got.iter().zip(&want).enumerate() {
            assert!((f64::from(*g) - w).abs() <= 1e-5 * peak, "step {s} bin {k}: {g} against {w}");
        }
    }
    assert_eq!(e.next_start(), 15 * 128);
}

#[test]
fn threads_and_pieces_give_the_same_bits() {
    let x = real(48_000);
    let settings = Settings {
        window: WindowKind::BlackmanHarris,
        ..Settings::averaged(512, 2_000, 128)
    };
    let mut one = Stepper::new(settings, false, threads(1)).expect("an engine");
    one.feed_real(x.iter().copied());
    let mut a = Vec::new();
    one.compute(u64::MAX, &mut a);
    let mut many = Stepper::new(settings, false, threads(5)).expect("an engine");
    let mut b = Vec::new();
    for piece in x.chunks(3_001) {
        many.feed_real(piece.iter().copied());
        many.compute(7, &mut b);
    }
    many.compute(u64::MAX, &mut b);
    assert_eq!(a.len(), 24 * 257, "24 steps of 2000, each 1664 samples long, over 48000");
    assert!(a.iter().zip(&b).all(|(x, y)| x.to_bits() == y.to_bits()) && a.len() == b.len(), "the same bits");
}

#[test]
fn settings_out_of_range_are_refused() {
    let ok = Settings::stft(1024, 512);
    assert_eq!(ok.check(), Ok(()));
    assert_eq!(Settings { fft: 1000, ..ok }.check(), Err(SettingsError::Fft));
    assert_eq!(Settings { overlap: 1024, ..Settings::averaged(1024, 4096, 0) }.check(), Err(SettingsError::Overlap));
    assert_eq!(Settings { step: 0, ..ok }.check(), Err(SettingsError::Step));
    assert_eq!(Settings { tile_bins: 0, ..ok }.check(), Err(SettingsError::TileBins));
    // 125 MS/s, a step of 1 ms: 122 frames of 1024 a step
    assert_eq!(Settings::averaged(1024, 125_000, 0).frames(), 122);
}

#[test]
fn an_axis_takes_the_fewest_places_that_make_its_step_exact() {
    use eventfull_spectrogram::FrequencyAxis;
    use exact_units::{Magnitude, Ratio64};
    let rate = Ratio64::int(192_000).expect("a rate");
    let a = FrequencyAxis::of(&Settings::stft(1024, 512), rate, false).expect("an axis");
    assert_eq!(
        (a.bins, a.origin, a.step, a.scale, a.rounded),
        (513, 0, 1_875, Magnitude::pow10(-1), false),
        "187.5 Hz"
    );
    let period = Ratio64::new(1_000_000_000, 192_000).expect("a period");
    let rate = Ratio64::int(1_000_000_000).expect("1 ns ticks").checked_div(period).expect("a rate");
    assert_eq!(rate.parts(), (192_000, 1), "{rate:?}");
}

/// FNV-1a over the bits of `v`.
fn fingerprint(v: &[f32]) -> u64 {
    v.iter()
        .flat_map(|x| x.to_bits().to_le_bytes())
        .fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

/// The exact engine's bits over every window, a real and a complex input, one frame and several a step.
fn exact_bits() -> Vec<u64> {
    let x = real(20_000);
    let iq: Vec<Complex> = x.iter().zip(x.iter().skip(7)).map(|(re, im)| Complex { re: *re, im: *im }).collect();
    let mut prints = Vec::new();
    for window in [WindowKind::Rectangular, WindowKind::Hann, WindowKind::BlackmanHarris] {
        for settings in [Settings::stft(256, 64), Settings::averaged(128, 1_000, 32)] {
            let settings = Settings { window, ..settings };
            let mut out = Vec::new();
            let mut e = Stepper::new(settings, false, threads(3)).expect("an engine");
            e.feed_real(x.iter().copied());
            e.compute(u64::MAX, &mut out);
            prints.push(fingerprint(&out));
            out.clear();
            let mut e = Stepper::new(settings, true, threads(2)).expect("an engine");
            e.feed_complex(iq.iter().copied());
            e.compute(u64::MAX, &mut out);
            prints.push(fingerprint(&out));
        }
    }
    prints
}

/// The same bits on every platform and in every version: a change here is a change of the exact engine's results.
#[test]
fn the_exact_engine_keeps_its_bits() {
    assert_eq!(
        exact_bits(),
        [
            0x9a06_6d27_ab51_4664,
            0x9c5e_b809_ac80_1f8f,
            0xe356_fd2b_5638_c629,
            0xb159_0a87_8e3f_a4a5,
            0x5618_0ded_d1c7_2286,
            0x9311_7eea_607a_3350,
            0x85de_ec0a_4f3b_fb0c,
            0x9ba0_82b1_bed3_6b29,
            0x7e5b_f746_94a7_bc2e,
            0x2359_a13c_ffc8_0bb7,
            0xaf18_1319_d292_20e2,
            0xcd46_2a12_6b28_0592,
        ]
    );
}

/// A 3 kHz and an 11 kHz tone at 48 kHz with uniform noise of `level`, seeded.
fn noisy(n: usize, level: f64) -> Vec<f32> {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    real(n)
        .into_iter()
        .map(|t| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            t + (level * ((x >> 11) as f64 / (1u64 << 53) as f64 - 0.5)) as f32
        })
        .collect()
}

/// The time steps of `settings` over `x` (as complex samples, its parts 7 samples apart, when `complex`), with their
/// bins.
fn steps(settings: Settings, complex: bool, threads: usize, x: &[f32]) -> (Vec<f32>, usize) {
    let mut e = Stepper::new(settings, complex, crate::threads(threads)).expect("a stepper");
    if complex {
        e.feed_complex(x.iter().zip(x.iter().skip(7)).map(|(re, im)| Complex { re: *re, im: *im }));
    } else {
        e.feed_real(x.iter().copied());
    }
    let mut out = Vec::new();
    e.compute(u64::MAX, &mut out);
    (out, e.bins())
}

/// The rustfft engine's bins agree with the exact engine's within a relative error per bin of 1e-6 times the square
/// root of the time step's peak over the bin: 1e-6 at the peak, 1e-3 at 60 dB below it. Both round in f32, so a bin's
/// amplitude errs by a few ulps of the peak's amplitude; the bound is 5e-7 of it, and a bin of no power in one engine
/// holds at most 2.5e-13 of the peak in the other.
#[test]
fn the_rustfft_engine_agrees_with_the_exact_one() {
    const AMPLITUDE: f64 = 5e-7;
    for level in [1e-1, 1e-3, 1e-5] {
        let x = noisy(1 << 16, level);
        for window in [WindowKind::Rectangular, WindowKind::Hann, WindowKind::BlackmanHarris] {
            for fft in [2, 64, 1024, 16_384] {
                for settings in [Settings::stft(fft, fft / 2), Settings::averaged(fft, fft * 3, fft / 4)] {
                    for complex in [false, true] {
                        let exact = Settings { window, ..settings };
                        let (a, bins) = steps(exact, complex, 3, &x);
                        let (b, _) = steps(Settings { engine: EngineKind::RustFft, ..exact }, complex, 3, &x);
                        assert_eq!(a.len(), b.len(), "as many steps");
                        for (s, (sa, sb)) in a.chunks(bins).zip(b.chunks(bins)).enumerate() {
                            let peak = f64::from(sa.iter().fold(0f32, |m, v| m.max(*v)));
                            for (k, (p, q)) in sa.iter().zip(sb).enumerate() {
                                let (p, q) = (f64::from(*p), f64::from(*q));
                                let why = || format!("{window:?} {settings:?} complex {complex} noise {level}: step {s} bin {k}");
                                if p == 0.0 {
                                    assert!(q <= AMPLITUDE * AMPLITUDE * peak, "{}: {q} for none", why());
                                } else {
                                    let bound = 2.0 * AMPLITUDE * (peak / p).sqrt() + AMPLITUDE * AMPLITUDE * peak / p;
                                    assert!((p - q).abs() / p <= bound, "{}: {q} against {p} of {peak}", why());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn the_rustfft_engine_gives_the_same_bits_on_any_threads() {
    let x = noisy(48_000, 1e-3);
    let settings = Settings {
        engine: EngineKind::RustFft,
        ..Settings::averaged(512, 2_000, 128)
    };
    for complex in [false, true] {
        let (one, _) = steps(settings, complex, 1, &x);
        let (many, _) = steps(settings, complex, 5, &x);
        assert!(
            one.iter().map(|v| v.to_bits()).eq(many.iter().map(|v| v.to_bits())),
            "the same bits, complex {complex}"
        );
    }
}

#[test]
fn an_engine_of_a_newer_revision_is_refused() {
    let settings = Settings { engine: EngineKind::Unknown(9), ..Settings::stft(64, 32) };
    assert_eq!(settings.check(), Err(SettingsError::Engine));
    assert!(matches!(Stepper::new(settings, false, threads(1)), Err(SettingsError::Engine)));
}
