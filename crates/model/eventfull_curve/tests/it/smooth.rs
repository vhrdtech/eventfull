//! Smoothing against scipy, and on uneven points.

use eventfull_curve::{Curve, SmoothSettings, smooth};
use proptest::prelude::*;

use crate::made::{near, two_bands};
use crate::reference::{ROWS, SAVGOL, SAVGOL_SLOPE};

#[test]
fn value_and_slope_agree_with_scipy_up_to_the_ends() {
    let (x, y, _) = two_bands();
    let curve = Curve::new(&x, &y).unwrap();
    let settings = SmoothSettings::new(11, 3).unwrap();
    let value = smooth(&curve, &settings).unwrap();
    let slope = smooth(&curve, &settings.derivative(1).unwrap()).unwrap();
    for (i, row) in ROWS.into_iter().enumerate() {
        near(value.y[row], SAVGOL[i], 1e-10);
        near(slope.y[row], SAVGOL_SLOPE[i], 1e-10);
        near(value.y[row] + value.removed[row], y[row], 1e-10);
    }
    assert_eq!(slope.removed, value.removed);
}

#[test]
fn a_missing_cell_stays_missing_and_its_neighbours_are_smoothed() {
    let (x, mut y, _) = two_bands();
    y[50] = f64::NAN;
    for y in &mut y[200..215] {
        *y = f64::NAN;
    }
    let smoothed = smooth(&Curve::new(&x, &y).unwrap(), &SmoothSettings::new(7, 2).unwrap()).unwrap();
    let missing: Vec<usize> = (0..300).filter(|row| smoothed.y[*row].is_nan()).collect();
    let expected: Vec<usize> = std::iter::once(50).chain(200..215).collect();
    assert_eq!(missing, expected);
}

#[test]
fn settings_out_of_range_are_refused() {
    for (window, degree) in [(4, 2), (1003, 2), (5, 5), (11, 9), (0, 0)] {
        assert!(SmoothSettings::new(window, degree).is_err(), "{window}, {degree}");
    }
    assert!(SmoothSettings::new(5, 2).unwrap().derivative(3).is_err());
    assert!(smooth(&Curve::new(&[1.0], &[1.0]).unwrap(), &SmoothSettings::new(3, 1).unwrap()).is_err());
}

proptest! {
    /// A polynomial of the degree is kept as it is on any points, and so are its derivatives.
    #[test]
    fn a_polynomial_is_kept_on_uneven_points(steps in prop::collection::vec(0.2..3.0, 15..60), a in -2.0..2.0_f64, b in -2.0..2.0_f64) {
        let x: Vec<f64> = steps.iter().scan(-20.0, |x, step| { *x += step; Some(*x) }).collect();
        let y: Vec<f64> = x.iter().map(|x| 1.0 + a * x + b * x * x).collect();
        let curve = Curve::new(&x, &y).unwrap();
        let settings = SmoothSettings::new(9, 3).unwrap();
        let value = smooth(&curve, &settings).unwrap();
        let bend = smooth(&curve, &settings.derivative(2).unwrap()).unwrap();
        let size = y.iter().fold(1.0_f64, |most, y| most.max(y.abs()));
        for row in 0..x.len() {
            prop_assert!((value.y[row] - y[row]).abs() < 1e-10 * size);
            prop_assert!((bend.y[row] - 2.0 * b).abs() < 1e-8 * size);
        }
    }
}
