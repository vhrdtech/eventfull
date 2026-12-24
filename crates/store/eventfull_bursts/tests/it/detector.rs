//! The detector on synthetic clicks at 1 MS/s, so a microsecond is a sample: counts, gaps, cuts and every feature
//! against a naive computation in f64.

use eventfull_bursts::{Detector, Found, Hysteresis, SampleRate, Settings, SettingsError};
use eventfull_dsp::Complex;
use exact_units::Micros;

use crate::{RATE, clicks, naive, noise, rate, settings};

fn run(s: &Settings, x: &[f32]) -> Vec<Found> {
    let mut d = Detector::<f32>::new(s, rate()).expect("settings");
    d.push(x.iter().copied());
    d.finish();
    d.found().collect()
}

#[test]
fn each_click_is_one_burst_starting_at_its_onset() {
    let at: Vec<usize> = (0..10).map(|k| 60_000 + k * 20_000).collect();
    let x = clicks(300_000, &at, 0.1);
    let found = run(&settings(), &x);
    assert_eq!(found.len(), at.len(), "{found:#?}");
    for (f, a) in found.iter().zip(&at) {
        let a = *a as u64;
        assert!((a..a + 20).contains(&f.start), "a click at {a} starts at {}", f.start);
        // the envelope falls 40 dB from the click's level to the level's off in about 1 ms
        assert!((a + 500..a + 1_500).contains(&f.end), "a click at {a} ends at {}", f.end);
        assert!(!f.burst.cut);
        assert!((0.09..=0.1).contains(&f.burst.peak.get()), "{}", f.burst.peak.get());
        assert!(f.burst.rise.get() < 30e-6, "the first half cycle peaks: {}", f.burst.rise.get());
        assert!((f.burst.centroid.get() - 20e3).abs() < 2e3, "a 20 kHz ring: {}", f.burst.centroid.get());
        assert!(f.burst.ratio.get() > 1e5, "far over the noise: {}", f.burst.ratio.get());
    }
}

#[test]
fn the_features_match_a_naive_computation() {
    let at = [60_000, 75_000, 90_123];
    let x = clicks(100_000, &at, 0.3);
    let found = run(&settings(), &x);
    assert_eq!(found.len(), 3);
    for f in &found {
        let want = naive(&x, f.start, f.end, 256);
        let b = &f.burst;
        assert_eq!(f.peak, want.peak_at, "the peak sample");
        assert_eq!(b.peak.get(), want.peak as f32);
        assert!((f64::from(b.rise.get()) - (want.peak_at - f.start) as f64 / RATE).abs() < 1e-9);
        assert!(
            (f64::from(b.energy.get()) / want.energy - 1.0).abs() < 1e-6,
            "{} against {}",
            b.energy.get(),
            want.energy
        );
        assert!(
            (f64::from(b.centroid.get()) - want.centroid).abs() < 1e-3 * want.centroid,
            "{} against {}",
            b.centroid.get(),
            want.centroid
        );
    }
}

#[test]
fn values_pushed_in_any_pieces_give_the_same_bursts() {
    let at: Vec<usize> = (0..5).map(|k| 55_000 + k * 7_777).collect();
    let x = clicks(100_000, &at, 0.05);
    let whole = run(&settings(), &x);
    let mut d = Detector::<f32>::new(&settings(), rate()).expect("settings");
    let mut rest = &x[..];
    let mut n = 1;
    while !rest.is_empty() {
        let (piece, after) = rest.split_at(n.min(rest.len()));
        d.push(piece.iter().copied());
        rest = after;
        n = n * 7 % 3_001 + 1;
    }
    d.finish();
    assert_eq!(d.found().collect::<Vec<_>>(), whole);
}

#[test]
fn a_click_within_the_gap_of_another_continues_it() {
    // 1 ms gap: a second click 1.2 ms after the first's start is 0.2 ms after its end
    let one = run(&settings(), &clicks(100_000, &[60_000, 61_200], 0.1));
    assert_eq!(one.len(), 1, "{one:#?}");
    assert!(one[0].end > 61_200 + 500, "the burst holds both clicks");
    let two = run(&settings(), &clicks(100_000, &[60_000, 64_000], 0.1));
    assert_eq!(two.len(), 2, "a second click 3 ms after the first's end: {two:#?}");
}

/// Noise with a 20 kHz tone from 100 ms to 350 ms: longer than two longest bursts of 100 ms.
fn long_tone() -> Vec<f32> {
    let mut x = noise(400_000, 1e-4);
    for (i, v) in x.iter_mut().enumerate().take(350_000).skip(100_000) {
        *v += 0.1 * libm::sin(2.0 * core::f64::consts::PI * 20e3 * i as f64 / RATE) as f32;
    }
    x
}

#[test]
fn a_burst_at_the_longest_is_cut_and_the_level_alone_starts_the_next() {
    let found = run(&Settings { ratio: None, ..settings() }, &long_tone());
    let spans: Vec<(u64, u64, bool)> = found.iter().map(|f| (f.start, f.end, f.burst.cut)).collect();
    assert_eq!(spans.len(), 3, "{spans:?}");
    assert_eq!((spans[0].1 - spans[0].0, spans[0].2), (100_000, true));
    assert_eq!(
        (spans[1].0, spans[1].1 - spans[1].0, spans[1].2),
        (spans[0].1, 100_000, true),
        "starts where the cut is"
    );
    assert!(!spans[2].2 && (350_000..351_000).contains(&spans[2].1), "ends with the tone: {spans:?}");
}

#[test]
fn after_a_cut_the_background_learns_the_long_sound() {
    let found = run(&settings(), &long_tone());
    let spans: Vec<(u64, u64, bool)> = found.iter().map(|f| (f.start, f.end, f.burst.cut)).collect();
    assert_eq!(spans.len(), 1, "the tone over its own background is no burst: {spans:?}");
    assert_eq!((spans[0].1 - spans[0].0, spans[0].2), (100_000, true));
}

#[test]
fn the_ratio_alone_waits_for_the_background() {
    let s = Settings { level: None, ..settings() };
    // the background takes 50 ms: a click at 20 ms is not found, one at 80 ms is
    let found = run(&s, &clicks(100_000, &[20_000, 80_000], 0.1));
    assert_eq!(found.iter().map(|f| f.start / 1_000).collect::<Vec<_>>(), [80]);
    // the first click raised the background it fell into
    assert!(found[0].burst.ratio.get() > 100.0, "{found:#?}");
}

#[test]
fn the_level_alone_finds_a_click_from_the_first_sample() {
    let s = Settings { ratio: None, ..settings() };
    let found = run(&s, &clicks(100_000, &[20_000, 80_000], 0.1));
    assert_eq!(found.iter().map(|f| f.start / 1_000).collect::<Vec<_>>(), [20, 80]);
    assert!(found.iter().all(|f| f.burst.ratio.get() == 0.0), "no ratio without its criterion");
}

#[test]
fn a_restart_or_the_finish_closes_an_open_burst_cut() {
    let x = clicks(100_000, &[60_000], 0.1);
    let mut d = Detector::<f32>::new(&settings(), rate()).expect("settings");
    d.push(x[..60_300].iter().copied());
    d.restart(1_000_000);
    let cut: Vec<Found> = d.found().collect();
    assert_eq!(cut.len(), 1);
    assert_eq!((cut[0].end, cut[0].burst.cut), (60_300, true));
    d.push(x[60_300..].iter().copied());
    d.finish();
    let after: Vec<Found> = d.found().collect();
    assert!(after.is_empty(), "the click's tail is no burst while the background is not ready: {after:#?}");
    assert_eq!(d.next(), 1_000_000 + 100_000 - 60_300);
}

#[test]
fn a_complex_burst_has_a_signed_centroid() {
    let mut d = Detector::<Complex>::new(&settings(), rate()).expect("settings");
    let x = noise(100_000, 1e-4);
    d.push(x.iter().enumerate().map(|(i, n)| {
        let t = i as f64 / RATE;
        let a = if (60_000..61_000).contains(&i) {
            0.1 * libm::exp(-(t - 0.06) / 200e-6)
        } else {
            0.0
        };
        let ph = -2.0 * core::f64::consts::PI * 30e3 * t;
        Complex {
            re: (a * libm::cos(ph)) as f32 + n,
            im: (a * libm::sin(ph)) as f32,
        }
    }));
    d.finish();
    let found: Vec<Found> = d.found().collect();
    assert_eq!(found.len(), 1);
    assert!((found[0].burst.centroid.get() + 30e3).abs() < 2e3, "{}", found[0].burst.centroid.get());
}

#[test]
fn settings_out_of_range_are_refused() {
    let refused = |s: Settings| Detector::<f32>::new(&s, rate()).err();
    let s = settings();
    assert_eq!(refused(Settings { level: None, ratio: None, ..s }), Some(SettingsError::Criteria));
    assert_eq!(refused(Settings { ratio: Some(Hysteresis::db(6, 12)), ..s }), Some(SettingsError::Hysteresis));
    assert_eq!(refused(Settings { short: s.long, ..s }), Some(SettingsError::Averages));
    assert_eq!(refused(Settings { longest: s.gap, ..s }), Some(SettingsError::Durations));
    assert_eq!(refused(Settings { fft: 100, ..s }), Some(SettingsError::Fft));
    assert_eq!(refused(Settings { fft: 8, ..s }), Some(SettingsError::Fft));
    assert_eq!(
        Detector::<f32>::new(&Settings { short: Micros::new(1), ..s }, SampleRate::try_new(100e3).expect("a rate")).err(),
        Some(SettingsError::Rate)
    );
    let past = SampleRate::try_new(1e12).expect("a rate");
    assert_eq!(Detector::<f32>::new(&s, past).err(), Some(SettingsError::Rate), "the longest past 2^32 samples");
    assert_eq!(Settings::default().check(), Ok(()));
}
