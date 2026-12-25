//! What a curve and a region are refused for.

use eventfull_curve::{Curve, CurveError, POINTS_MAX, Region, noise_of};

use crate::made::{even, near, normal};

#[test]
fn a_curve_that_is_none_is_refused_with_its_row() {
    assert_eq!(Curve::new(&[1.0], &[]), Err(CurveError::Lengths { x: 1, other: 0 }));
    assert_eq!(Curve::new(&[1.0, 3.0, 2.0], &[0.0; 3]), Err(CurveError::NotRising { row: 2 }));
    assert_eq!(Curve::new(&[1.0, f64::NAN], &[0.0; 2]), Err(CurveError::NotFinite { row: 1 }));
    assert_eq!(Curve::new(&[1.0, 2.0], &[f64::INFINITY, 0.0]), Err(CurveError::NotFinite { row: 0 }));
    let many = even(0.0, 1.0, POINTS_MAX + 1);
    assert!(matches!(Curve::new(&many, &many), Err(CurveError::TooMany { has, .. }) if has == POINTS_MAX + 1));
}

#[test]
fn a_region_holds_both_its_ends() {
    assert!(Region::new(2.0, 2.0).is_err());
    assert!(Region::new(f64::NAN, 2.0).is_err());
    let curve = Curve::new(&[0.0, 1.0, 2.5, 4.0], &[1.0, f64::NAN, 3.0, 4.0]).unwrap();
    assert_eq!(curve.rows_in(Region::new(1.0, 2.5).unwrap()), 1..3);
    assert_eq!(curve.rows_in(Region::new(9.0, 10.0).unwrap()), 4..4);
}

#[test]
fn the_noise_is_read_beside_bands_and_a_slope() {
    let x = even(0.0, 1.0, 2000);
    let noise = normal(2000, 3);
    let y: Vec<f64> = x
        .iter()
        .zip(noise)
        .map(|(x, noise)| 5.0 * x + crate::made::lorentz(*x, 500.0, 900.0, 40.0) + 3.0 * noise)
        .collect();
    near(noise_of(&Curve::new(&x, &y).unwrap()).unwrap(), 3.0, 0.2);
    assert_eq!(noise_of(&Curve::new(&[1.0, 2.0], &[1.0, 2.0]).unwrap()), None);
}
