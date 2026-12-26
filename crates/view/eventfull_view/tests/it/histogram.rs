//! The distribution histogram's model (AX-2): bins on both scales against a naive count, the complementary cumulative
//! distribution, percentiles, snapping a range to bins, and the power-law fit recovering a known exponent from
//! synthetic power-law values.
#![expect(clippy::indexing_slicing, reason = "the tests index the bins and values they made")]

use std::num::NonZeroU16;

use eventfull_datagen::Rng;
use eventfull_view::histogram::{
    Axis, Bins, Distribution, FIT_POINTS, Fraction, Lies, Measure, Measured, Plot, Range, Scale, Settings, TICKS_MAX,
};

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

#[test]
fn a_plot_places_its_bars_and_finds_them_again() {
    let mut r = Rng::new(12);
    let values: Vec<f64> = (0..4000).map(|_| r.unit() * 50.0).collect();
    let d = Distribution::new(values);
    let s = settings(25, Scale::Linear);
    let b = Bins::new(&d, &s).expect("bins");
    let plot = Plot::new(&d, &b, &s, None, [500.0, 200.0]).expect("a plot");
    assert_eq!(plot.bars.len(), 25);
    assert!(
        (plot.bars[0].x.0).abs() < 1e-9 && (plot.bars[24].x.1 - 500.0).abs() < 1e-9,
        "the bins fill the width"
    );
    for bar in &plot.bars {
        assert!(bar.top > 0.0 && bar.top < 200.0, "{bar:?} inside, under the head room");
        assert_eq!(plot.bin_at(&b, f64::midpoint(bar.x.0, bar.x.1)), Some(bar.bin));
    }
    assert_eq!(plot.bin_at(&b, -1.0), None);
    assert_eq!(plot.bin_at(&b, 500.0), Some(24), "the last edge is the last bin's");
    let tallest = plot.bars.iter().map(|b| b.top).fold(f64::INFINITY, f64::min);
    let max = *b.counts().iter().max().expect("counts") as f64;
    assert!((200.0 - tallest - 200.0 * max / (max * 1.08)).abs() < 1e-6);
    assert_eq!(plot.percentiles.len(), 3);
    for p in &plot.percentiles {
        assert!((plot.x.value(p.x) - p.value).abs() < 1e-9);
    }
    let ticks = numbered(&plot.x);
    assert!(ticks.len() >= 3 && ticks.len() <= TICKS_MAX, "{ticks:?}");
    assert!(ticks.iter().all(|(t, _)| plot.x.range.contains(*t)));
}

/// The numbers of an axis that lies across, without a unit.
fn numbered(axis: &Axis) -> Vec<(f64, String)> {
    axis.ticks(Lies::Across, Measured::In("".into())).main
}

#[test]
fn a_part_of_the_value_axis_is_shown_and_then_all_of_it() {
    let d = Distribution::new((0..1000).map(f64::from));
    let mut s = settings(10, Scale::Linear);
    let b = Bins::new(&d, &s).expect("bins");
    let plot = |s: &Settings| Plot::new(&d, &b, s, None, [500.0, 200.0]).expect("a plot");
    let all = plot(&s);
    let whole = all.x.range;
    // twice as close about the middle, then as far to the left as it goes
    s.shown = all.x.turned((250.0, 2.0, 0.0), whole);
    let part = plot(&s);
    assert!(
        (part.x.range.lo - 249.75).abs() < 1.0 && (part.x.range.hi - 749.25).abs() < 1.0,
        "{:?}",
        part.x.range
    );
    assert!(part.bars.len() < 10, "bars off the plot are left out");
    s.shown = part.x.turned((0.0, 1.0, -9000.0), whole);
    let left = plot(&s);
    assert!(
        (left.x.range.lo - whole.lo).abs() < 1e-6 && (left.x.range.hi - 499.5).abs() < 1.0,
        "{:?}",
        left.x.range
    );
    assert_eq!(left.x.turned((100.0, 0.1, 0.0), whole), None, "zoomed out past the ends is all of it");
    // a range the scale has no place for shows every bin
    s.shown = Range::new(-5.0, 10.0);
    let log = Settings { shown: s.shown, ..settings(10, Scale::Log) };
    let bins = Bins::new(&d, &log).expect("bins");
    assert_eq!(Plot::new(&d, &bins, &log, None, [500.0, 200.0]).expect("a plot").bars.len(), 10);
}

#[test]
fn a_log_log_plot_drops_empty_bins_and_ticks_every_decade_alike() {
    let d = Distribution::new(power_law(20_000, 1.0, 2.0, 21));
    let s = Settings { bins: NonZeroU16::new(30).expect("bins"), ..Settings::log_log() };
    let b = Bins::new(&d, &s).expect("bins");
    let plot = Plot::new(&d, &b, &s, None, [600.0, 300.0]).expect("a plot");
    let empty = b.counts().iter().filter(|&&c| c == 0).count();
    assert_eq!(plot.bars.len(), 30 - empty, "a bin of no count has no bar on a log axis");
    let ticks: Vec<f64> = numbered(&plot.x).into_iter().map(|(t, _)| t).collect();
    assert!(
        ticks.starts_with(&[3.0, 10.0, 30.0, 100.0]),
        "every decade alike, the values start just above 1: {ticks:?}"
    );
}

#[test]
fn the_fit_curve_follows_the_ccdf_on_log_log_axes() {
    let d = Distribution::new(power_law(50_000, 1.0, 2.5, 22));
    let s = Settings {
        bins: NonZeroU16::new(30).expect("bins"),
        measure: Measure::Ccdf,
        ..Settings::log_log()
    };
    let b = Bins::new(&d, &s).expect("bins");
    let fit = d.fit(Range::new(1.0, 100.0).expect("range")).expect("a fit");
    let plot = Plot::new(&d, &b, &s, Some(&fit), [600.0, 300.0]).expect("a plot");
    assert_eq!(plot.fit.len(), FIT_POINTS);
    let one = 300.0 - plot.y.px(1.0).expect("on the axis");
    assert!((plot.fit[0][1] - one).abs() < 0.5, "the curve starts at a share of 1: {:?} vs {one}", plot.fit[0]);
    // a straight line: equal steps along log x fall by equal steps along log y
    let slopes: Vec<f64> = plot.fit.windows(2).map(|w| (w[1][1] - w[0][1]) / (w[1][0] - w[0][0])).collect();
    let mid = slopes[FIT_POINTS / 2];
    assert!(
        slopes[..FIT_POINTS / 2].iter().all(|k| (k - mid).abs() < 0.05 * mid.abs()),
        "straight where far from hi"
    );
    // the bars at the fit range's low end sit on the curve
    let first = plot.bars[0];
    assert!((first.top - plot.fit[0][1]).abs() < 2.0, "{first:?} vs {:?}", plot.fit[0]);
}

/// The number a tick's text says.
fn tick_value(text: &str) -> f64 {
    text.replace('\u{2009}', "").parse().expect("a number")
}

/// The ticks of a linear axis have one count of decimals, and thousands stand apart (TL-350).
#[test]
fn a_linear_axis_writes_its_ticks_alike() {
    for (hi, decimals) in [(1.0, 1), (0.05, 2), (50.0, 0), (50_000.0, 0)] {
        let axis = Axis::new(Scale::Linear, Range::new(0.0, hi).expect("range"), 500.0).expect("an axis");
        let ticks = numbered(&axis);
        assert!(ticks.len() >= 3, "{ticks:?}");
        for (v, text) in &ticks {
            assert_eq!(text.split_once('.').map_or(0, |(_, d)| d.len()), decimals, "{text:?} of {ticks:?}");
            assert!((tick_value(text) - v).abs() < 1e-9 * hi, "{text:?} is {v}");
        }
        if hi > 10_000.0 {
            assert!(ticks.iter().any(|(_, t)| t.contains('\u{2009}')), "thousands apart: {ticks:?}");
        }
    }
}

/// The ticks of a log axis are each as short as they are (TL-350).
#[test]
fn a_log_axis_writes_each_tick_short() {
    let axis = Axis::new(Scale::Log, Range::new(0.01, 1000.0).expect("range"), 500.0).expect("an axis");
    let ticks = numbered(&axis);
    assert!(ticks.len() >= 3, "{ticks:?}");
    for (v, text) in &ticks {
        assert!((tick_value(text) / v - 1.0).abs() < 1e-9, "{text:?} is {v}");
        assert!(*v < 1.0 || !text.contains('.'), "{text:?} of a whole number");
    }
}
