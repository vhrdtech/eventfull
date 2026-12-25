//! Baselines against pybaselines and against the baseline a curve was made with.

use eventfull_curve::{BaselineSettings, Curve, CurveError, Region, remove_baseline};
use proptest::prelude::*;

use crate::made::{even, near, noise, two_bands};
use crate::reference::{ARPLS, ASLS, MODPOLY, POLY, ROWS};

#[track_caller]
fn agrees(settings: &BaselineSettings, reference: [f64; 9], by: f64) {
    let (x, y, _) = two_bands();
    let found = remove_baseline(&Curve::new(&x, &y).unwrap(), settings).unwrap();
    for (row, reference) in ROWS.into_iter().zip(reference) {
        near(found.removed[row], reference, by);
        near(found.y[row] + found.removed[row], y[row], 1e-9);
    }
}

#[test]
fn every_method_agrees_with_pybaselines() {
    agrees(&BaselineSettings::asls(1e5, 0.01).unwrap(), ASLS, 1e-7);
    // pybaselines takes one round more than its limit of 50. The two solvers' last digits grow over the rounds.
    agrees(&BaselineSettings::arpls(1e5).unwrap().iterations_max(51).unwrap(), ARPLS, 1e-5);
    let bands = Region::new(250.0, 470.0).unwrap();
    agrees(&BaselineSettings::polynomial(3).unwrap().without(bands).unwrap(), POLY, 1e-9);
    agrees(&BaselineSettings::polynomial_under(3).unwrap(), MODPOLY, 1e-9);
}

#[test]
fn it_says_whether_it_converged() {
    let (x, y, _) = two_bands();
    let curve = Curve::new(&x, &y).unwrap();
    let asls = BaselineSettings::asls(1e5, 0.01).unwrap();
    assert!(remove_baseline(&curve, &asls).unwrap().converged);
    let short = remove_baseline(&curve, &asls.iterations_max(2).unwrap()).unwrap();
    assert!(!short.converged && short.iterations == 2);
}

#[test]
fn a_masked_region_and_missing_cells_do_not_pull_the_baseline() {
    let (x, mut y, base) = two_bands();
    for y in &mut y[20..25] {
        *y = f64::NAN;
    }
    let settings = BaselineSettings::arpls(1e5).unwrap().without(Region::new(220.0, 480.0).unwrap()).unwrap();
    let found = remove_baseline(&Curve::new(&x, &y).unwrap(), &settings).unwrap();
    assert!(found.y[22].is_nan() && found.removed[22].is_finite());
    let worst = found.removed.iter().zip(&base).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
    assert!(worst < 16.0, "{worst}");
    // Whatever stands in the masked region changes nothing.
    for y in &mut y[70..80] {
        *y += 1e5;
    }
    assert_eq!(remove_baseline(&Curve::new(&x, &y).unwrap(), &settings).unwrap().removed, found.removed);
}

#[test]
fn settings_and_curves_that_give_no_baseline_are_refused() {
    assert!(BaselineSettings::asls(0.0, 0.01).is_err());
    assert!(BaselineSettings::asls(1e20, 0.01).is_err());
    assert!(BaselineSettings::asls(1e5, 0.5).is_err());
    assert!(BaselineSettings::polynomial(13).is_err());
    let all = BaselineSettings::arpls(1e5).unwrap().without(Region::new(0.0, 1e4).unwrap()).unwrap();
    let (x, y, _) = two_bands();
    let refused = remove_baseline(&Curve::new(&x, &y).unwrap(), &all);
    assert!(matches!(refused, Err(CurveError::TooFew { has: 0, needs: 3, .. })), "{refused:?}");
}

proptest! {
    /// A line is a baseline of no cost, on uneven points too and under the greatest stiffness.
    #[test]
    fn a_line_is_its_own_baseline(steps in prop::collection::vec(0.1..5.0, 10..200), slope in -10.0..10.0, stiffness in 0.0..18.0) {
        let x: Vec<f64> = steps.iter().scan(0.0, |x, step| { *x += step; Some(*x) }).collect();
        let y: Vec<f64> = x.iter().map(|x| 5.0 + slope * x).collect();
        let settings = BaselineSettings::asls(libm::pow(10.0, stiffness), 0.01).unwrap();
        let found = remove_baseline(&Curve::new(&x, &y).unwrap(), &settings).unwrap();
        let size = y.iter().fold(1.0_f64, |most, y| most.max(y.abs()));
        for left in found.y {
            prop_assert!(left.abs() < 1e-5 * size, "{left}");
        }
    }

    /// Lifting a curve lifts its baseline and leaves the rest.
    #[test]
    fn a_lift_goes_into_the_baseline(lift in -1e3..1e3, seed: u64) {
        let x = even(0.0, 1.0, 120);
        let y = noise(120, seed);
        let lifted: Vec<f64> = y.iter().map(|y| y + lift).collect();
        let settings = BaselineSettings::polynomial(4).unwrap();
        let a = remove_baseline(&Curve::new(&x, &y).unwrap(), &settings).unwrap();
        let b = remove_baseline(&Curve::new(&x, &lifted).unwrap(), &settings).unwrap();
        for (a, b) in a.y.iter().zip(&b.y) {
            prop_assert!((a - b).abs() < 1e-9);
        }
    }
}
