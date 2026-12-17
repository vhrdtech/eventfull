//! The engine alone: a real input's one-sided bins against a naive DFT, the same bits on one thread and on several,
//! and samples fed in pieces giving what they give at once.

#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use eventfull_spectrogram::{Engine, Settings, SettingsError, WindowKind};

fn real(n: usize) -> Vec<f32> {
    (0..n)
        .map(|i| {
            let t = i as f64 / 48_000.0;
            (0.5 * libm::sin(2.0 * core::f64::consts::PI * 3_000.0 * t) + 0.1 * libm::sin(2.0 * core::f64::consts::PI * 11_000.0 * t)) as f32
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
    let mut e = Engine::new(Settings::stft(256, 128), false, 1).expect("an engine");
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
    let settings = Settings { window: WindowKind::BlackmanHarris, ..Settings::averaged(512, 2_000, 128) };
    let mut one = Engine::new(settings, false, 1).expect("an engine");
    one.feed_real(x.iter().copied());
    let mut a = Vec::new();
    one.compute(u64::MAX, &mut a);
    let mut many = Engine::new(settings, false, 5).expect("an engine");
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
