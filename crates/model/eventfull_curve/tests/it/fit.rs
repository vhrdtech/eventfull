//! Fits against scipy, against the bands a curve was made of, and where a fit gives no answer.

use eventfull_curve::{
    BANDS_MAX, Band, Bound, Caution, Curve, CurveError, Estimate, Fit, FitSettings, Noise, NoiseUsed, Outcome, Parameter, Region, Role,
    Shape, SmoothSettings, fit_bands, smooth,
};
use proptest::prelude::*;

use crate::made::{even, gauss, lorentz, near, noise, normal};
use crate::reference::{FIT, FIT_CORRELATION, FIT_ERRORS, FIT_ERRORS_GIVEN, FULL_WIDTH, RATIOS};

/// The curve of the reference: a Voigt and a pseudo-Voigt band that overlap, on a line, with uniform noise.
fn overlapping() -> (Vec<f64>, Vec<f64>) {
    let x = even(0.0, 0.5, 400);
    let exact = Curve::new(&x, &x).unwrap();
    let held = |values: [f64; 4]| values.map(Parameter::held);
    let [a, b, c, d] = held([80.0, 70.0, 8.0, 6.0]);
    let [e, f, g, h] = held([50.0, 95.0, 14.0, 0.4]);
    let settings = FitSettings::new(vec![Band::voigt(a, b, c, d), Band::pseudo_voigt(e, f, g, h)]).unwrap();
    let bands = fit_bands(&exact, &settings, Noise::FromResiduals).unwrap().fitted;
    let y = x.iter().zip(bands).zip(noise(400, 11));
    let y = y.map(|((x, bands), noise)| bands + 20.0 + 5.0 * (x - 99.75) / 99.75 + 0.8 * noise).collect();
    (x, y)
}

fn start() -> FitSettings {
    let bands = vec![Band::voigt(70.0, 68.0, 6.0, 6.0), Band::pseudo_voigt(40.0, 97.0, 12.0, 0.5)];
    FitSettings::new(bands).unwrap().baseline(1).unwrap()
}

fn errors(fit: &Fit) -> Vec<f64> {
    fit.parameters().map(|p| p.estimate.error.expect("a converged fit has errors")).collect()
}

#[test]
fn parameters_errors_and_correlations_agree_with_scipy() {
    let (x, y) = overlapping();
    let curve = Curve::new(&x, &y).unwrap();
    let fit = fit_bands(&curve, &start(), Noise::FromResiduals).unwrap();
    assert_eq!(fit.outcome, Outcome::Converged);
    for (i, parameter) in fit.parameters().enumerate() {
        near(parameter.estimate.value, FIT[i], 1e-3 * FIT_ERRORS[i]);
        near(errors(&fit)[i], FIT_ERRORS[i], 1e-3 * FIT_ERRORS[i]);
        near(fit.correlation(0, i).unwrap(), FIT_CORRELATION[i], 1e-3);
    }
    let given = fit_bands(&curve, &start(), Noise::Same(0.5)).unwrap();
    for (error, reference) in errors(&given).iter().zip(FIT_ERRORS_GIVEN) {
        near(*error, reference, 1e-3 * reference);
    }
    assert_eq!(given.noise, NoiseUsed::Given);
    assert!(given.cautions.is_empty(), "{:?}", given.cautions);
    let per_row = fit_bands(&curve, &start(), Noise::PerRow(&[0.5; 400])).unwrap();
    assert_eq!(per_row.bands, given.bands);
}

#[test]
fn ratios_areas_and_widths_carry_their_errors() {
    let (x, y) = overlapping();
    let fit = fit_bands(&Curve::new(&x, &y).unwrap(), &start(), Noise::FromResiduals).unwrap();
    let heights = fit.height_ratio(1, 0).unwrap();
    let areas = fit.area_ratio(1, 0).unwrap();
    let figures = [heights, areas, fit.bands[0].area];
    for (figure, reference) in figures.iter().zip(RATIOS.as_chunks::<2>().0) {
        near(figure.value, reference[0], 1e-5 * reference[0]);
        near(figure.error.unwrap(), reference[1], 1e-3 * reference[1]);
    }
    near(fit.bands[0].full_width.value, FULL_WIDTH[0], 1e-5 * FULL_WIDTH[0]);
    near(fit.bands[0].full_width.error.unwrap(), FULL_WIDTH[1], 1e-3 * FULL_WIDTH[1]);
    assert_eq!(fit.height_ratio(0, 2), None);
}

#[test]
fn noise_from_the_data_is_said_and_smoothed_data_is_noticed() {
    let (x, y) = overlapping();
    let curve = Curve::new(&x, &y).unwrap();
    let raw = fit_bands(&curve, &start(), Noise::FromResiduals).unwrap();
    assert!(matches!(raw.noise, NoiseUsed::FromResiduals(noise) if (noise - 0.8 / 3.0_f64.sqrt()).abs() < 0.05));
    assert_eq!(raw.cautions, [Caution::NoiseFromData]);
    assert!(raw.cautions[0].to_string().contains("smoothed or resampled, the errors are too small"));

    let smoothed = smooth(&curve, &SmoothSettings::new(9, 2).unwrap()).unwrap();
    let fit = fit_bands(&Curve::new(&x, &smoothed.y).unwrap(), &start(), Noise::FromResiduals).unwrap();
    assert!(fit.cautions.iter().any(|c| matches!(c, Caution::PointsNotIndependent(_))), "{:?}", fit.cautions);
    assert!(errors(&fit)[0] < 0.8 * errors(&raw)[0], "the errors are too small, as the docs say");
}

#[test]
fn a_parameter_at_its_bound_is_named() {
    let x = even(0.0, 1.0, 100);
    let y: Vec<f64> = x.iter().zip(normal(100, 8)).map(|(x, n)| lorentz(*x, 50.0, 50.0, 20.0) + 0.1 * n).collect();
    let narrow = Parameter::from(8.0).between(2.0, 12.0);
    let fit = fit_bands(
        &Curve::new(&x, &y).unwrap(),
        &FitSettings::new(vec![Band::lorentz(40.0, 48.0, narrow)]).unwrap(),
        Noise::Same(0.1),
    )
    .unwrap();
    assert_eq!(fit.outcome, Outcome::Converged);
    let width = fit.bands[0].parameters[2];
    assert_eq!((width.estimate.value, width.bound, width.estimate.error), (12.0, Some(Bound::Most), None));
    assert!(fit.bands[0].parameters[0].estimate.error.is_some());
    assert!(fit.cautions.contains(&Caution::AtBound));
    assert_eq!(fit.correlation(0, 2), None);
}

/// Six narrow bands on a background that no line follows, one of them without a band in the curve: heights reach 0, where a
/// place and a width do nothing, and steps are cut off at bounds.
#[test]
fn a_band_that_falls_to_nothing_does_not_end_the_fit() {
    let x = even(130.0, 1.6, 132);
    let real = [
        (131.0, 152.5, 6.5),
        (214.0, 163.6, 12.0),
        (107.0, 202.8, 4.0),
        (351.0, 246.1, 6.3),
        (741.0, 259.6, 10.5),
    ];
    let starts = [(153.0, 7.0), (164.0, 12.0), (203.0, 5.0), (246.0, 6.0), (260.0, 10.0), (308.0, 5.0)];
    let gave_up: Vec<u64> = (0..60)
        .filter(|seed| {
            let bent = 300.0 + 100.0 * (seed % 7) as f64;
            let y: Vec<f64> = (x.iter().zip(normal(x.len(), *seed)))
                .map(|(x, noise)| {
                    let bands: f64 = real.iter().map(|&(height, centre, width)| lorentz(*x, height, centre, width)).sum();
                    bands + bent * libm::exp(-(x - 130.0) / 40.0) + 8.0 * noise
                })
                .collect();
            let bands = starts.map(|(centre, width)| {
                let height = Parameter::from(100.0).between(0.0, f64::INFINITY);
                Band::lorentz(height, Parameter::from(centre).between(130.0, 340.0), Parameter::from(width).between(1.6, 40.0))
            });
            let settings = FitSettings::new(bands.to_vec()).unwrap().baseline(1).unwrap();
            let fit = fit_bands(&Curve::new(&x, &y).unwrap(), &settings, Noise::FromResiduals).unwrap();
            // A band at height 0 has no error of its own; the high one beside it keeps its error.
            let has_error = fit.bands[4].get(Role::Height).unwrap().error.is_some();
            fit.outcome == Outcome::Stalled || (fit.outcome == Outcome::Converged && !has_error)
        })
        .collect();
    assert_eq!(gave_up, [0_u64; 0], "the fits of these curves gave up");
}

#[test]
fn a_held_parameter_stays_and_has_no_error() {
    let x = even(0.0, 1.0, 100);
    let y: Vec<f64> = x.iter().map(|x| gauss(*x, 50.0, 50.0, 20.0)).collect();
    let settings = FitSettings::new(vec![Band::gauss(40.0, Parameter::held(51.0), 15.0)]).unwrap();
    let fit = fit_bands(&Curve::new(&x, &y).unwrap(), &settings, Noise::Same(1.0)).unwrap();
    let centre = fit.bands[0].parameters[1];
    assert_eq!((centre.estimate.value, centre.estimate.error, centre.held, centre.bound), (51.0, None, true, None));
    assert_eq!(fit.freedom, 98);
}

#[test]
fn a_fit_cut_short_or_undetermined_gives_no_errors() {
    let (x, y) = overlapping();
    let curve = Curve::new(&x, &y).unwrap();
    let short = fit_bands(&curve, &start().iterations_max(2).unwrap(), Noise::Same(0.5)).unwrap();
    assert_eq!(short.outcome, Outcome::RoundsRanOut);
    assert!(short.cautions.contains(&Caution::NotConverged));
    assert!(short.parameters().all(|p| p.estimate.error.is_none()));

    // Two equal bands in one place: the curve does not say which of them has which height.
    let twins = FitSettings::new(vec![Band::lorentz(20.0, 70.0, 10.0), Band::lorentz(20.0, 70.0, 10.0)]).unwrap();
    let y: Vec<f64> = x.iter().map(|x| lorentz(*x, 50.0, 70.0, 12.0)).collect();
    let fit = fit_bands(&Curve::new(&x, &y).unwrap(), &twins, Noise::Same(0.5)).unwrap();
    assert_eq!(fit.outcome, Outcome::Converged);
    assert!(fit.cautions.contains(&Caution::Undetermined), "{:?}", fit.cautions);
    near(fit.bands[0].parameters[0].estimate.value + fit.bands[1].parameters[0].estimate.value, 50.0, 1e-6);
}

#[test]
fn a_region_and_missing_cells_are_left_out() {
    let x = even(0.0, 1.0, 200);
    let mut y: Vec<f64> = x.iter().map(|x| lorentz(*x, 50.0, 60.0, 20.0) + if *x > 120.0 { 1e4 } else { 0.0 }).collect();
    y[55] = f64::NAN;
    let settings = FitSettings::new(vec![Band::lorentz(30.0, 55.0, 10.0)])
        .unwrap()
        .region(Region::new(0.0, 120.0).unwrap());
    let fit = fit_bands(&Curve::new(&x, &y).unwrap(), &settings, Noise::FromResiduals).unwrap();
    near(fit.bands[0].parameters[2].estimate.value, 20.0, 1e-7);
    assert!(fit.residuals[55].is_nan() && fit.fitted[55].is_finite() && fit.fitted[150].is_nan());
}

#[test]
fn starts_that_no_fit_can_have_are_refused() {
    let x = even(0.0, 1.0, 20);
    let curve = Curve::new(&x, &x).unwrap();
    let refused = |band: Band| fit_bands(&curve, &FitSettings::new(vec![band]).unwrap(), Noise::FromResiduals).unwrap_err();
    assert!(matches!(refused(Band::lorentz(1.0, 50.0, 3.0)), CurveError::Setting { .. }), "a centre outside");
    assert!(matches!(refused(Band::lorentz(1.0, 5.0, -3.0)), CurveError::Setting { .. }), "a negative width");
    assert!(
        matches!(refused(Band::pseudo_voigt(1.0, 5.0, 3.0, 1.5)), CurveError::Setting { .. }),
        "a share past 1"
    );
    assert!(matches!(refused(Band::gauss(f64::NAN, 5.0, 3.0)), CurveError::Setting { .. }), "no height");
    let bands = |n: usize| vec![Band::lorentz(1.0, 5.0, 3.0); n];
    assert!(FitSettings::new(bands(0)).is_err() && FitSettings::new(bands(BANDS_MAX + 1)).is_err());
    let many = fit_bands(&curve, &FitSettings::new(bands(7)).unwrap(), Noise::FromResiduals);
    assert!(matches!(many, Err(CurveError::TooFew { has: 20, needs: 22, .. })), "{many:?}");
    let settings = FitSettings::new(bands(1)).unwrap();
    assert!(fit_bands(&curve, &settings, Noise::Same(0.0)).is_err());
    assert!(fit_bands(&curve, &settings, Noise::PerRow(&[1.0])).is_err());
}

/// The errors are those that repeated measurements scatter by.
#[test]
fn errors_are_the_scatter_of_repeated_fits() {
    let x = even(0.0, 1.0, 120);
    let (mut widths, mut told) = (Vec::new(), 0.0);
    for seed in 0..300 {
        let y: Vec<f64> = x.iter().zip(normal(120, 1000 + seed)).map(|(x, n)| gauss(*x, 30.0, 60.0, 18.0) + n).collect();
        let settings = FitSettings::new(vec![Band::gauss(20.0, 58.0, 14.0)]).unwrap();
        let fit = fit_bands(&Curve::new(&x, &y).unwrap(), &settings, Noise::FromResiduals).unwrap();
        let width = fit.bands[0].parameters[2].estimate;
        widths.push(width.value);
        told += width.error.unwrap() / 300.0;
    }
    let mean = widths.iter().sum::<f64>() / 300.0;
    let scatter = (widths.iter().map(|w| (w - mean).powi(2)).sum::<f64>() / 299.0).sqrt();
    near(scatter / told, 1.0, 0.13);
}

/// Two Gauss bands of width 16, `apart` from each other, with noise from `seed`, fitted.
fn pair(apart: f64, seed: u64) -> Fit {
    let x = even(0.0, 1.0, 240);
    let y: Vec<f64> = (x.iter().zip(normal(240, seed)))
        .map(|(x, noise)| gauss(*x, 40.0, 60.0, 16.0) + gauss(*x, 30.0, 60.0 + apart, 16.0) + noise)
        .collect();
    let settings = FitSettings::new(vec![Band::gauss(35.0, 58.0, 14.0), Band::gauss(35.0, 62.0 + apart, 14.0)]).unwrap();
    let fit = fit_bands(&Curve::new(&x, &y).unwrap(), &settings, Noise::Same(1.0)).unwrap();
    assert_eq!(fit.outcome, Outcome::Converged);
    fit
}

/// The correlation of pairs of numbers.
fn scattered(pairs: &[[f64; 2]]) -> f64 {
    let n = pairs.len() as f64;
    let mean = [0, 1].map(|i| pairs.iter().map(|pair| pair[i]).sum::<f64>() / n);
    let sum = |i: usize, j: usize| pairs.iter().map(|pair| (pair[i] - mean[i]) * (pair[j] - mean[j])).sum::<f64>();
    sum(0, 1) / (sum(0, 0) * sum(1, 1)).sqrt()
}

/// Areas and heights of two bands move together from one measurement to the next as the fit says.
#[test]
fn correlations_of_bands_are_the_scatter_of_repeated_fits() {
    let (mut areas, mut heights, mut told) = (Vec::new(), Vec::new(), [0.0; 2]);
    for seed in 0..400 {
        let fit = pair(14.0, 5000 + seed);
        areas.push([0, 1].map(|band| fit.bands[band].area.value));
        heights.push([0, 1].map(|band| fit.bands[band].get(Role::Height).unwrap().value));
        told[0] += fit.area_correlation(0, 1).unwrap() / 400.0;
        told[1] += fit.height_correlation(0, 1).unwrap() / 400.0;
    }
    assert!(told[0] < -0.5, "bands that overlap share their area: {told:?}");
    // the scatter of a correlation over 400 fits is (1 - r²) / 20
    near(scattered(&areas), told[0], 4.0 * (1.0 - told[0] * told[0]) / 20.0);
    near(scattered(&heights), told[1], 4.0 * (1.0 - told[1] * told[1]) / 20.0);
}

#[test]
fn bands_far_apart_do_not_correlate() {
    let fit = pair(120.0, 3);
    near(fit.area_correlation(0, 1).unwrap(), 0.0, 1e-6);
    near(fit.height_correlation(0, 1).unwrap(), 0.0, 1e-6);
}

/// The error of a ratio from two errors and a correlation, as a caller takes it after the fit is gone.
fn error_of_ratio(top: Estimate, bottom: Estimate, correlation: f64) -> f64 {
    let [a, b] = [top, bottom].map(|figure| figure.error.unwrap() / figure.value);
    (top.value / bottom.value).abs() * (a * a + b * b - 2.0 * correlation * a * b).sqrt()
}

#[test]
fn a_correlation_gives_the_error_of_a_ratio_back() {
    // a Voigt and a pseudo-Voigt band on a baseline: an area of either follows from three parameters
    let (x, y) = overlapping();
    let fit = fit_bands(&Curve::new(&x, &y).unwrap(), &start(), Noise::FromResiduals).unwrap();
    let areas = [0, 1].map(|band| fit.bands[band].area);
    let heights = [0, 1].map(|band| fit.bands[band].get(Role::Height).unwrap());
    for (a, b) in [(0, 1), (1, 0)] {
        let area = fit.area_ratio(a, b).unwrap().error.unwrap();
        near(error_of_ratio(areas[a], areas[b], fit.area_correlation(a, b).unwrap()), area, 1e-9 * area);
        let height = fit.height_ratio(a, b).unwrap().error.unwrap();
        near(error_of_ratio(heights[a], heights[b], fit.height_correlation(a, b).unwrap()), height, 1e-9 * height);
        // the height is a parameter, so the two ways to its correlation agree
        near(fit.height_correlation(a, b).unwrap(), fit.correlation(4 * a, 4 * b).unwrap(), 1e-9);
    }
    near(fit.area_correlation(1, 1).unwrap(), 1.0, 1e-12);
}

#[test]
fn a_figure_without_an_error_has_no_correlation() {
    let (x, y) = overlapping();
    let curve = Curve::new(&x, &y).unwrap();
    let fit = fit_bands(&curve, &start(), Noise::FromResiduals).unwrap();
    assert_eq!((fit.area_correlation(0, 2), fit.height_correlation(2, 0)), (None, None), "no such band");
    let short = fit_bands(&curve, &start().iterations_max(2).unwrap(), Noise::Same(0.5)).unwrap();
    assert_eq!((short.area_correlation(0, 1), short.height_correlation(0, 1)), (None, None));

    let bands = vec![Band::gauss(Parameter::held(78.0), 70.0, 9.0), Band::gauss(48.0, 95.0, 14.0)];
    let held = fit_bands(&curve, &FitSettings::new(bands).unwrap().baseline(1).unwrap(), Noise::Same(0.5)).unwrap();
    assert_eq!(held.outcome, Outcome::Converged);
    assert_eq!(held.height_correlation(0, 1), None, "a held height has no error");
    assert!(held.area_correlation(0, 1).is_some(), "its area has one, from the width");
}

/// Pinned, so that a platform or a compiler that computes otherwise is noticed.
#[test]
fn a_fit_has_the_same_bits_everywhere() {
    let (x, y) = overlapping();
    let fit = fit_bands(&Curve::new(&x, &y).unwrap(), &start(), Noise::FromResiduals).unwrap();
    let bits: Vec<u64> = fit.parameters().map(|p| p.estimate.value.to_bits()).collect();
    assert_eq!(bits, PINNED, "{bits:?}");
    let correlations = [fit.area_correlation(0, 1), fit.height_correlation(0, 1)].map(|r| r.unwrap().to_bits());
    assert_eq!(correlations, PINNED_CORRELATIONS, "{correlations:?}");
}

const PINNED_CORRELATIONS: [u64; 2] = [13_826_199_839_596_303_856, 13_818_197_790_277_344_118];

const PINNED: [u64; 10] = [
    4_635_322_279_110_635_528,
    4_634_625_909_357_841_862,
    4_620_790_491_148_616_122,
    4_618_205_049_258_474_994,
    4_632_269_321_958_813_499,
    4_636_383_773_678_959_003,
    4_624_053_967_757_086_618,
    4_601_301_533_946_852_457,
    4_626_311_451_105_146_764,
    4_617_318_899_678_879_379,
];

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    /// Every shape is found again from a start some way off, without noise.
    #[test]
    fn a_band_is_found_again(shape in 0_usize..4, height in 1.0..1e5, centre in 60.0..140.0, width in 6.0..30.0, off in -0.3..0.3, share in 0.1..0.9) {
        let shape = [Shape::Lorentz, Shape::Gauss, Shape::PseudoVoigt, Shape::Voigt][shape];
        let true_band = match shape {
            Shape::PseudoVoigt => vec![height, centre, width, share],
            Shape::Voigt => vec![height, centre, width, width * share],
            Shape::Lorentz | Shape::Gauss => vec![height, centre, width],
        };
        let x = even(0.0, 0.5, 400);
        let held: Vec<Parameter> = true_band.iter().map(|value| Parameter::held(*value)).collect();
        let band = match (shape, held.as_slice()) {
            (Shape::Lorentz, [a, b, c]) => Band::lorentz(*a, *b, *c),
            (Shape::Gauss, [a, b, c]) => Band::gauss(*a, *b, *c),
            (Shape::PseudoVoigt, [a, b, c, d]) => Band::pseudo_voigt(*a, *b, *c, *d),
            (_, [a, b, c, d]) => Band::voigt(*a, *b, *c, *d),
            _ => unreachable!("every shape has three or four parameters"),
        };
        let y = fit_bands(&Curve::new(&x, &x).unwrap(), &FitSettings::new(vec![band]).unwrap(), Noise::FromResiduals).unwrap().fitted;
        let start = Band::of(shape, height * (1.0 + off), centre + off * width, width * (1.0 - off));
        let settings = FitSettings::new(vec![start]).unwrap().baseline(1).unwrap();
        let fit = fit_bands(&Curve::new(&x, &y).unwrap(), &settings, Noise::FromResiduals).unwrap();
        prop_assert_eq!(fit.outcome, Outcome::Converged);
        for (fitted, exact) in fit.bands[0].parameters.iter().zip(&true_band) {
            prop_assert!((fitted.estimate.value - exact).abs() < 1e-5 * exact.abs(), "{:?}: {} for {exact}", fitted.role, fitted.estimate.value);
        }
        prop_assert!(fit.bands[0].get(Role::Height).is_some());
    }

    /// No parameter ever leaves its bounds, whatever the points say.
    #[test]
    fn bounds_hold_over_any_points(seed: u64, least in 1.0..5.0, room in 0.1..5.0, rounds in 1_usize..40) {
        let x = even(0.0, 1.0, 60);
        let y: Vec<f64> = noise(60, seed).iter().map(|y| y * 100.0).collect();
        let width = Parameter::from(least + room / 2.0).between(least, least + room);
        let centre = Parameter::from(30.0).between(28.0, 33.0);
        let settings = FitSettings::new(vec![Band::voigt(10.0, centre, width, 1.0)]).unwrap().iterations_max(rounds).unwrap();
        let fit = fit_bands(&Curve::new(&x, &y).unwrap(), &settings, Noise::FromResiduals).unwrap();
        let [_, centre, width, lorentz] = fit.bands[0].parameters.as_slice() else { panic!("a Voigt band has four parameters") };
        prop_assert!((28.0..=33.0).contains(&centre.estimate.value));
        prop_assert!(width.estimate.value >= least && width.estimate.value <= least + room);
        prop_assert!(lorentz.estimate.value >= 0.0);
        prop_assert!(fit.fitted.iter().all(|y| y.is_finite()));
    }
}
