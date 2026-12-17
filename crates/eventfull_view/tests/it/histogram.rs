//! The distribution histogram's model (AX-2): bins on both scales against a naive count, the complementary cumulative
//! distribution, percentiles, snapping a range to bins, and the power-law fit recovering a known exponent from
//! synthetic power-law values.
#![expect(clippy::indexing_slicing, reason = "the tests index the bins and values they made")]

use std::num::NonZeroU16;

use eventfull_datagen::Rng;
use eventfull_view::histogram::{Bins, Distribution, Fraction, Measure, Range, Scale, Settings};

fn settings(bins: u16, value_scale: Scale) -> Settings {
    Settings {
        bins: NonZeroU16::new(bins).expect("bins"),
        value_scale,
        ..Settings::default()
    }
}

fn power_law(n: usize, lo: f64, alpha: f64, seed: u64) -> Vec<f64> {
    let mut r = Rng::new(seed);
    (0..n).map(|_| r.power_law(lo, alpha)).collect()
}

/// Each bin's count by walking every value, the last bin holding its upper edge.
fn naive_counts(values: &[f64], edges: &[f64]) -> Vec<u64> {
    let last = edges.len() - 2;
    (0..=last)
        .map(|i| {
            values
                .iter()
                .filter(|&&v| edges[i] <= v && (v < edges[i + 1] || (i == last && v == edges[i + 1])))
                .count() as u64
        })
        .collect()
}

#[test]
fn linear_bins_count_every_value_once() {
    let mut r = Rng::new(7);
    let values: Vec<f64> = (0..5000).map(|_| r.unit() * 200.0 - 50.0).collect();
    let d = Distribution::new(values.iter().copied());
    let b = Bins::new(&d, &settings(37, Scale::Linear)).expect("bins");
    assert_eq!(b.edges().len(), 38);
    assert_eq!(b.edges()[0], d.values()[0]);
    assert_eq!(*b.edges().last().expect("edge"), *d.values().last().expect("value"));
    assert_eq!(b.counts(), naive_counts(&values, b.edges()));
    assert_eq!(b.placed(), 5000);
    assert_eq!(b.counts().iter().sum::<u64>(), 5000);
    let widths: Vec<f64> = b.edges().windows(2).map(|w| w[1] - w[0]).collect();
    assert!(widths.iter().all(|w| (w - widths[0]).abs() < 1e-9), "equal widths: {widths:?}");
}

#[test]
fn log_bins_leave_out_values_not_above_zero() {
    let mut values = power_law(4000, 1e-3, 2.0, 11);
    values.extend([0.0, -1.0, -5.0, f64::NAN, f64::INFINITY]);
    let d = Distribution::new(values.iter().copied());
    let skipped = d.skipped();
    assert_eq!((skipped.not_finite, skipped.not_positive), (2, 3));
    let b = Bins::new(&d, &settings(24, Scale::Log)).expect("bins");
    assert_eq!(b.placed(), 4000);
    let finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    assert_eq!(b.counts(), naive_counts(&finite, b.edges()));
    let ratios: Vec<f64> = b.edges().windows(2).map(|w| w[1] / w[0]).collect();
    assert!(ratios.iter().all(|q| (q / ratios[0] - 1.0).abs() < 1e-9), "equal ratios: {ratios:?}");
}

#[test]
fn ccdf_falls_from_one() {
    let values = power_law(3000, 1.0, 2.5, 3);
    let d = Distribution::new(values.iter().copied());
    let s = Settings { measure: Measure::Ccdf, ..settings(30, Scale::Log) };
    let b = Bins::new(&d, &s).expect("bins");
    assert_eq!(b.heights()[0], 1.0);
    for (i, &h) in b.heights().iter().enumerate() {
        let at_or_above = values.iter().filter(|&&v| v >= b.edges()[i]).count() as f64 / 3000.0;
        assert!((h - at_or_above).abs() < 1e-12, "bin {i}: {h} vs {at_or_above}");
    }
    assert!(b.heights().windows(2).all(|w| w[1] <= w[0]), "falling");
}

#[test]
fn one_value_still_has_a_bin() {
    for (scale, v) in [(Scale::Linear, 3.0), (Scale::Linear, 0.0), (Scale::Log, 5.0)] {
        let d = Distribution::new([v, v, v]);
        let b = Bins::new(&d, &settings(10, scale)).expect("bins");
        assert_eq!(b.placed(), 3);
        assert!(b.edges()[0] < v && v < b.edges()[10], "{scale:?}: {v} inside {:?}", b.edges());
    }
    assert!(Bins::new(&Distribution::new([-1.0, 0.0]), &settings(10, Scale::Log)).is_none());
    assert!(Bins::new(&Distribution::default(), &settings(10, Scale::Linear)).is_none());
}

#[test]
fn extend_merges_in_order() {
    let mut r = Rng::new(5);
    let all: Vec<f64> = (0..3000).map(|_| r.unit()).collect();
    let mut d = Distribution::default();
    for (k, part) in all.chunks(250).enumerate() {
        d.extend(part.iter().copied().zip(k as u64 * 250..));
    }
    let mut sorted = all.clone();
    sorted.sort_by(f64::total_cmp);
    assert_eq!(d.values(), sorted.as_slice());
    let range = Range::new(0.25, 0.5).expect("range");
    let tags: Vec<u64> = (0..3000u64).filter(|&i| range.contains(all[i as usize])).collect();
    assert_eq!(d.tags_in(range), tags);
    assert_eq!(d.count_in(range), tags.len() as u64);
}

#[test]
fn percentiles_interpolate_between_neighbours() {
    let d = Distribution::new((1..=101).rev().map(f64::from));
    let p = |q: f64| d.percentile(Fraction::new(q).expect("fraction")).expect("a value");
    assert_eq!(p(0.0), 1.0);
    assert_eq!(p(0.5), 51.0);
    assert_eq!(p(0.99), 100.0);
    assert_eq!(p(1.0), 101.0);
    assert!((p(0.255) - 26.5).abs() < 1e-9);
    assert!(Fraction::new(1.5).is_none());
    assert!(Fraction::new(f64::NAN).is_none());
    assert!(Distribution::default().percentile(Fraction::new(0.5).expect("fraction")).is_none());
}

#[test]
fn snap_covers_whole_bins_and_counts_as_they_do() {
    let mut r = Rng::new(9);
    let values: Vec<f64> = (0..2000).map(|_| r.unit() * 100.0).collect();
    let d = Distribution::new(values.iter().copied());
    let b = Bins::new(&d, &settings(20, Scale::Linear)).expect("bins");
    let (bins, range) = b.snap(Range::new(31.0, 12.0).expect("range")).expect("snapped");
    let (a, z) = (*bins.start(), *bins.end());
    assert_eq!(range.lo, b.edges()[a]);
    assert!(range.lo <= 12.0 && 12.0 < b.edges()[a + 1]);
    assert!(b.edges()[z] <= 31.0 && 31.0 < b.edges()[z + 1]);
    let in_bins: u64 = b.counts()[a..=z].iter().sum();
    assert_eq!(d.count_in(range), in_bins);
    let (all, whole) = b.snap(Range::new(-1e9, 1e9).expect("range")).expect("snapped");
    assert_eq!(all, 0..=19);
    assert_eq!(d.count_in(whole), 2000);
    assert!(b.snap(Range::new(200.0, 300.0).expect("range")).is_none());
}

#[test]
fn fit_recovers_a_known_exponent() {
    for (alpha, seed) in [(1.5, 1), (2.0, 2), (2.7, 3)] {
        let values = power_law(20_000, 1.0, alpha, seed);
        let d = Distribution::new(values.iter().copied());
        let range = Range::new(1.0, 1000.0).expect("range");
        let fit = d.fit(range).expect("a fit");
        assert_eq!(fit.n, d.count_in(range));
        assert!(fit.sigma > 0.0 && fit.sigma < 0.05, "alpha {alpha}: sigma {}", fit.sigma);
        assert!((fit.alpha - alpha).abs() < 4.0 * fit.sigma, "alpha {alpha}: fitted {} +- {}", fit.alpha, fit.sigma);
    }
}

#[test]
fn fit_over_a_part_of_the_range_ignores_the_rest() {
    // A power law above 10, uniform noise below it: a fit over 10 and up sees only the law.
    let mut values = power_law(10_000, 10.0, 1.8, 4);
    let mut r = Rng::new(8);
    values.extend((0..10_000).map(|_| r.unit() * 10.0));
    let d = Distribution::new(values);
    let fit = d.fit(Range::new(10.0, 1e4).expect("range")).expect("a fit");
    assert!((fit.alpha - 1.8).abs() < 4.0 * fit.sigma, "fitted {} +- {}", fit.alpha, fit.sigma);
    let all = d.fit(Range::new(0.01, 1e4).expect("range")).expect("a fit");
    assert!((all.alpha - 1.8).abs() > 10.0 * all.sigma, "the noise moves a fit over it: {}", all.alpha);
}

#[test]
fn fit_expects_what_it_saw() {
    let values = power_law(50_000, 1.0, 2.2, 6);
    let d = Distribution::new(values.iter().copied());
    let fit = d.fit(Range::new(1.0, 100.0).expect("range")).expect("a fit");
    assert_eq!((fit.cdf(1.0), fit.cdf(100.0)), (0.0, 1.0));
    let b = Bins::new(&d, &settings(12, Scale::Log)).expect("bins");
    for (i, w) in b.edges().windows(2).enumerate().filter(|(_, w)| w[1] <= 100.0) {
        let expected = fit.expected(w[0], w[1]);
        let seen = d.count_in(Range::new(w[0], w[1].next_down()).expect("range")) as f64;
        assert!((seen - expected).abs() < 5.0 * expected.sqrt() + 1.0, "bin {i}: saw {seen}, expected {expected}");
    }
}

#[test]
fn fit_refuses_a_range_it_cannot_fit() {
    let d = Distribution::new([1.0, 2.0, 3.0, 4.0]);
    assert!(d.fit(Range::new(-1.0, 5.0).expect("range")).is_none(), "not above 0");
    assert!(d.fit(Range::new(2.0, 2.0).expect("range")).is_none(), "a point");
    assert!(d.fit(Range::new(10.0, 20.0).expect("range")).is_none(), "no values");
    assert!(
        Distribution::new([3.0, 3.0]).fit(Range::new(1.0, 5.0).expect("range")).is_none(),
        "one distinct value"
    );
    assert!(d.fit(Range::new(1.0, 4.0).expect("range")).is_some());
}
