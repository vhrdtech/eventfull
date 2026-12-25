//! A ripple is found with its period and amplitude, and bands are left alone.

use eventfull_curve::{Curve, CurveError, Region, RippleSettings, Unrippled, remove_ripple};
use proptest::prelude::*;

use crate::made::{even, gauss, lorentz, near, normal};

const SHORTEST: f64 = 40.0;
const LONGEST: f64 = 120.0;

fn search(x: &[f64], y: &[f64]) -> Unrippled {
    let settings = RippleSettings::new(Region::new(0.0, 1000.0).unwrap(), SHORTEST, LONGEST).unwrap();
    remove_ripple(&Curve::new(x, y).unwrap(), &settings).unwrap()
}

/// A bent background with noise of 1.
fn background(x: &[f64], seed: u64) -> Vec<f64> {
    x.iter().zip(normal(x.len(), seed)).map(|(x, n)| 300.0 + 0.4 * x - 2e-4 * x * x + n).collect()
}

fn wave(x: f64, period: f64) -> f64 {
    libm::sin(std::f64::consts::TAU * x / period + 0.7)
}

#[test]
fn period_and_amplitude_come_out_with_bands_on_top() {
    let x = even(0.0, 1.0, 1001);
    let mut y = background(&x, 1);
    let bands = |x: f64| lorentz(x, 200.0, 400.0, 30.0) + gauss(x, 90.0, 700.0, 50.0);
    for (x, y) in x.iter().zip(&mut y) {
        *y += bands(*x) + (8.0 - 0.004 * x) * wave(*x, 73.0);
    }
    let clean = search(&x, &y);
    let ripple = clean.found.unwrap();
    near(ripple.period, 73.0, 0.5);
    near(ripple.amplitude, 6.0, 0.4);
    near(ripple.amplitude_at_ends[0], 8.0, 0.8);
    near(ripple.amplitude_at_ends[1], 4.0, 0.8);
    assert!(ripple.seen > 0.9, "{ripple:?}");
    for (x, removed) in x.iter().zip(&clean.removed) {
        near(*removed, (8.0 - 0.004 * x) * wave(*x, 73.0), 1.2);
    }
}

#[test]
fn a_drifting_ripple_is_found_only_where_drift_is_allowed() {
    let x = even(0.0, 1.0, 1001);
    // The frequency goes from 1/60 to 1/100 on a line.
    let turns = |x: f64| x / 60.0 + (1.0 / 100.0 - 1.0 / 60.0) * x * x / 2000.0;
    let drifting = |x: f64| 8.0 * libm::sin(std::f64::consts::TAU * turns(x));
    let y: Vec<f64> = x
        .iter()
        .zip(background(&x, 12))
        .map(|(x, y)| y + drifting(*x) + lorentz(*x, 200.0, 620.0, 20.0))
        .collect();
    let settings = RippleSettings::new(Region::new(0.0, 1000.0).unwrap(), SHORTEST, LONGEST).unwrap();
    let curve = Curve::new(&x, &y).unwrap();
    assert_eq!(remove_ripple(&curve, &settings).unwrap().found, None);
    let clean = remove_ripple(&curve, &settings.drift(0.5).unwrap()).unwrap();
    let ripple = clean.found.unwrap();
    near(ripple.period_at_ends[0], 60.0, 2.0);
    near(ripple.period_at_ends[1], 100.0, 3.0);
    near(ripple.period, 75.0, 1.0);
    for (x, removed) in x.iter().zip(&clean.removed) {
        near(*removed, drifting(*x), 1.5);
    }
}

#[test]
fn a_slower_wave_and_one_below_the_least_amplitude_are_left() {
    let x = even(0.0, 1.0, 1001);
    let slow: Vec<f64> = x.iter().zip(background(&x, 13)).map(|(x, y)| y + 8.0 * wave(*x, 135.0)).collect();
    assert_eq!(search(&x, &slow).found, None);
    let faint: Vec<f64> = x.iter().zip(background(&x, 14)).map(|(x, y)| y + 0.7 * wave(*x, 70.0)).collect();
    assert_eq!(search(&x, &faint).found, None);
    let settings = RippleSettings::new(Region::new(0.0, 1000.0).unwrap(), SHORTEST, LONGEST).unwrap();
    let found = remove_ripple(&Curve::new(&x, &faint).unwrap(), &settings.least(0.3).unwrap()).unwrap().found;
    near(found.unwrap().period, 70.0, 1.0);
}

#[test]
fn bands_alone_are_no_ripple() {
    let x = even(0.0, 1.0, 1001);
    let bands: [&dyn Fn(f64) -> f64; 4] = [
        &|_| 0.0,
        &|x| lorentz(x, 300.0, 500.0, 40.0),
        &|x| gauss(x, 300.0, 300.0, 40.0) + gauss(x, 300.0, 380.0, 40.0),
        &|x| lorentz(x, 80.0, 200.0, 25.0) + lorentz(x, 50.0, 500.0, 60.0) + gauss(x, 90.0, 810.0, 30.0),
    ];
    for (case, bands) in bands.into_iter().enumerate() {
        let y: Vec<f64> = x.iter().zip(background(&x, case as u64)).map(|(x, y)| y + bands(*x)).collect();
        let clean = search(&x, &y);
        assert_eq!(clean.found, None, "case {case}");
        assert_eq!(clean.y, y);
        assert!(clean.removed.iter().all(|removed| *removed == 0.0));
    }
}

#[test]
fn it_stays_in_its_region_without_a_step_at_the_edge() {
    let x = even(0.0, 1.0, 2001);
    let y: Vec<f64> = x.iter().zip(background(&x, 9)).map(|(x, y)| y + 10.0 * wave(*x, 80.0)).collect();
    let settings = RippleSettings::new(Region::new(500.0, 1500.0).unwrap(), SHORTEST, LONGEST).unwrap();
    let clean = remove_ripple(&Curve::new(&x, &y).unwrap(), &settings).unwrap();
    near(clean.found.unwrap().period, 80.0, 0.5);
    assert!(clean.removed[..500].iter().chain(&clean.removed[1501..]).all(|removed| *removed == 0.0));
    let step = clean.removed.windows(2).map(|pair| (pair[1] - pair[0]).abs()).fold(0.0, f64::max);
    assert!(step < 1.0, "the steepest the sine itself is: {step}");
}

#[test]
fn a_region_too_short_or_too_coarse_is_refused() {
    let region = Region::new(0.0, 1000.0).unwrap();
    assert!(RippleSettings::new(region, 40.0, 251.0).is_err());
    assert!(RippleSettings::new(region, 40.0, 30.0).is_err());
    let x = even(0.0, 1.0, 300);
    let short = remove_ripple(&Curve::new(&x, &x).unwrap(), &RippleSettings::new(region, 40.0, 100.0).unwrap());
    assert!(matches!(short, Err(CurveError::TooFew { .. })), "{short:?}");
    let coarse = even(0.0, 20.0, 51);
    let refused = remove_ripple(&Curve::new(&coarse, &coarse).unwrap(), &RippleSettings::new(region, 40.0, 100.0).unwrap());
    assert!(matches!(refused, Err(CurveError::Setting { .. })), "{refused:?}");
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    /// Whatever ripple is taken away, a band keeps its height above its surroundings to within the ripple.
    #[test]
    fn a_band_keeps_its_height(at in 150.0..850.0, width in 10.0..60.0, height in 50.0..500.0, period in 45.0..115.0, seed: u64) {
        let x = even(0.0, 1.0, 1001);
        let y: Vec<f64> = x.iter().zip(background(&x, seed)).map(|(x, y)| y + lorentz(*x, height, at, width) + 5.0 * wave(*x, period)).collect();
        let clean = search(&x, &y);
        let ripple = clean.found.expect("a ripple five times the noise is seen");
        prop_assert!((ripple.period - period).abs() < 0.03 * period, "{ripple:?}");
        for (x, removed) in x.iter().zip(&clean.removed) {
            prop_assert!((removed - 5.0 * wave(*x, period)).abs() < 2.5, "{removed} at {x}");
        }
    }
}
