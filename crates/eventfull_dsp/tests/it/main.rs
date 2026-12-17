//! The FFT, the windows and the short-time power spectrum against what a tone, noise and Parseval say.

use eventfull_dsp::{Complex, Fft, ShortTime, Window};

/// A sine of `cycles` per `n` samples at amplitude `a`.
fn tone(cycles: f64, n: usize, a: f64) -> Vec<f32> {
    (0..n)
        .map(|i| (a * libm::sin(2.0 * core::f64::consts::PI * cycles * i as f64 / n as f64)) as f32)
        .collect()
}

/// Uniform noise in -1..1 from a fixed linear congruential generator.
fn noise(n: usize, seed: u64) -> Vec<f32> {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((x >> 40) as f32 / (1u64 << 24) as f32) * 2.0 - 1.0
        })
        .collect()
}

#[test]
fn a_cosine_lands_in_its_bin() {
    let n = 64;
    let fft = Fft::new(n);
    let mut x: Vec<Complex> = (0..n)
        .map(|i| Complex {
            re: libm::cosf(2.0 * core::f32::consts::PI * 5.0 * i as f32 / n as f32),
            im: 0.0,
        })
        .collect();
    fft.run(&mut x);
    let p: Vec<f32> = x.iter().map(|c| c.power()).collect();
    let peak = p.iter().enumerate().take(n / 2).max_by(|a, b| a.1.total_cmp(b.1)).map(|(k, _)| k);
    assert_eq!(peak, Some(5), "the cosine's bin");
    let bin = x.get(5).expect("64 bins");
    assert!((bin.re - n as f32 / 2.0).abs() < 1e-3, "{bin:?}");
    assert!(
        p.iter().enumerate().filter(|(k, _)| *k != 5 && *k != n - 5).all(|(_, v)| *v < 1e-6),
        "nothing elsewhere"
    );
}

#[test]
fn a_full_scale_sine_reads_half_in_its_bins_through_every_window() {
    for window in [Window::Rectangular, Window::Hann, Window::BlackmanHarris] {
        let mut s = ShortTime::new(1024, window);
        let mut out = vec![0.0; s.real_bins()];
        s.power_real(&tone(100.0, 1024, 1.0), &mut out);
        let band: f32 = out.get(94..=106).expect("bins about the tone").iter().sum();
        assert!((band - 0.5).abs() < 1e-4, "{window:?}: {band}");
        let total: f32 = out.iter().sum();
        assert!((total - band).abs() < 1e-5, "{window:?}: all of it near the tone, {total}");
    }
}

#[test]
fn the_bins_of_noise_sum_to_its_window_weighted_mean_square() {
    let n = 4096;
    let x = noise(n, 7);
    for window in [Window::Rectangular, Window::Hann, Window::BlackmanHarris] {
        let mut s = ShortTime::new(n, window);
        let w = s.window().to_vec();
        let weighted: f64 =
            x.iter().zip(&w).map(|(v, w)| f64::from(v * w).powi(2)).sum::<f64>() / w.iter().map(|w| f64::from(*w).powi(2)).sum::<f64>();
        let mut out = vec![0.0; s.real_bins()];
        s.power_real(&x, &mut out);
        let total: f64 = out.iter().map(|p| f64::from(*p)).sum();
        assert!((total / weighted - 1.0).abs() < 1e-4, "{window:?}: Parseval, {total} against {weighted}");
        let c: Vec<Complex> = x.iter().map(|&re| Complex { re, im: 0.0 }).collect();
        let mut two = vec![0.0; n];
        s.power_complex(&c, &mut two);
        let total: f64 = two.iter().map(|p| f64::from(*p)).sum();
        assert!((total / weighted - 1.0).abs() < 1e-4, "{window:?}: Parseval both sides, {total} against {weighted}");
    }
}

#[test]
fn a_complex_tone_lands_on_its_side_of_zero() {
    let n = 256;
    let mut s = ShortTime::new(n, Window::Hann);
    // bin j is j - n/2 cycles: 128 is 0 Hz
    let mut out = vec![0.0; n];
    for cycles in [-40i32, 0, 17, 127] {
        let x: Vec<Complex> = (0..n)
            .map(|i| {
                let a = 2.0 * core::f64::consts::PI * f64::from(cycles) * i as f64 / n as f64;
                Complex { re: libm::cos(a) as f32, im: libm::sin(a) as f32 }
            })
            .collect();
        s.power_complex(&x, &mut out);
        let peak = out
            .iter()
            .enumerate()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map(|(j, _)| i32::try_from(j).expect("256 bins"));
        assert_eq!(peak, Some(cycles + 128), "bin j is j - n/2 cycles");
        let band: f32 = out.iter().sum();
        assert!((band - 1.0).abs() < 1e-4, "a unit phasor's mean square is 1: {band}");
    }
}

#[test]
fn a_spectrum_has_the_same_bits_as_ever() {
    // pins the arithmetic Zyablik's spectra share: a change of order or of a constant changes these bits
    let mut s = ShortTime::new(64, Window::Hann);
    let mut out = vec![0.0; s.real_bins()];
    s.power_real(&noise(64, 3), &mut out);
    let bits: Vec<u32> = out.iter().take(6).map(|p| p.to_bits()).collect();
    assert_eq!(
        bits,
        [
            989_363_795,
            1_005_341_781,
            1_024_802_593,
            1_011_249_187,
            1_016_358_926,
            1_003_587_163
        ],
        "{out:?}"
    );
    assert_eq!(s.norm().to_bits(), 4_563_647_622_400_690_747, "the norm: {}", s.norm());
}

#[test]
#[should_panic(expected = "a radix-2 FFT of a power of two")]
fn an_fft_of_another_size_is_refused() {
    let _ = Fft::new(48);
}
