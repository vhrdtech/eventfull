//! Normalising, cutting and resampling.

use eventfull_curve::{Between, Curve, CurveError, NormaliseTo, Region, ResampleSettings, area, cut, normalise, resample};
use proptest::prelude::*;

use crate::made::{even, gauss, near, noise};
use crate::reference::PCHIP;

fn region(from: f64, to: f64) -> Region {
    Region::new(from, to).unwrap()
}

#[test]
fn a_height_or_an_area_becomes_one() {
    let x = even(0.0, 0.5, 400);
    let y: Vec<f64> = x.iter().map(|x| gauss(*x, 8.0, 50.0, 10.0) + gauss(*x, 20.0, 150.0, 10.0)).collect();
    let curve = Curve::new(&x, &y).unwrap();
    near(normalise(&curve, NormaliseTo::Largest).unwrap().divisor, 20.0, 1e-12);
    let to_height = normalise(&curve, NormaliseTo::Height(region(30.0, 70.0))).unwrap();
    near(to_height.y[100], 1.0, 1e-12);
    let to_area = normalise(&curve, NormaliseTo::Area(region(20.0, 80.0))).unwrap();
    near(to_area.divisor, 80.0 * 1.064_467_019_431_226, 1e-9);
    near(area(&Curve::new(&x, &to_area.y).unwrap(), region(20.0, 80.0)).unwrap(), 1.0, 1e-12);
}

#[test]
fn a_curve_without_a_height_is_refused() {
    let below = Curve::new(&[0.0, 1.0], &[-1.0, 0.0]).unwrap();
    assert_eq!(normalise(&below, NormaliseTo::Largest), Err(CurveError::Divisor(0.0)));
    assert!(matches!(
        normalise(&below, NormaliseTo::Height(region(5.0, 6.0))),
        Err(CurveError::TooFew { has: 0, .. })
    ));
}

#[test]
fn a_cut_keeps_its_rows() {
    let kept = cut(&Curve::new(&[0.0, 1.0, 2.0, 3.0], &[5.0, 6.0, f64::NAN, 8.0]).unwrap(), region(0.5, 2.5)).unwrap();
    assert_eq!((kept.x, kept.rows), (vec![1.0, 2.0], 1..3));
    assert!(kept.y[1].is_nan());
}

#[test]
fn the_cubic_agrees_with_scipy() {
    let curve = Curve::new(&[0.0, 1.0, 3.0, 4.0, 7.0, 8.0], &[1.0, 2.0, 2.0, 5.0, 3.0, -1.0]).unwrap();
    let settings = ResampleSettings::at(&[0.5, 2.0, 3.25, 5.0, 6.5, 7.75]).unwrap().between(Between::Cubic);
    for (y, reference) in resample(&curve, &settings).unwrap().y.into_iter().zip(PCHIP) {
        near(y, reference, 1e-14);
    }
}

#[test]
fn nothing_is_read_beyond_the_ends_or_beside_a_missing_cell() {
    let curve = Curve::new(&[0.0, 1.0, 2.0, 3.0], &[0.0, 1.0, f64::NAN, 3.0]).unwrap();
    for between in [Between::Straight, Between::Cubic] {
        let settings = ResampleSettings::at(&[-1.0, 0.5, 1.0, 1.5, 2.5, 3.0, 4.0]).unwrap().between(between);
        let read: Vec<Option<f64>> = resample(&curve, &settings).unwrap().y.iter().map(|y| (!y.is_nan()).then_some(*y)).collect();
        assert_eq!(read, [None, Some(0.5), Some(1.0), None, None, Some(3.0), None]);
    }
}

#[test]
fn a_step_far_too_small_is_refused() {
    let x = even(0.0, 1.0, 11);
    for step in [1e-19, 1e-300, f64::MIN_POSITIVE] {
        let read = resample(&Curve::new(&x, &x).unwrap(), &ResampleSettings::every(step).unwrap());
        assert!(matches!(read, Err(CurveError::TooMany { what: "points", .. })), "step {step}: {read:?}");
    }
}

#[test]
fn a_step_reaches_the_last_point_it_divides() {
    let x = even(0.0, 0.1, 11);
    let read = resample(&Curve::new(&x, &x).unwrap(), &ResampleSettings::every(0.05).unwrap()).unwrap();
    assert_eq!(read.x.len(), 21);
    assert!(read.removed.iter().all(|lost| lost.abs() < 1e-12), "a line loses nothing");
    assert!(ResampleSettings::every(0.0).is_err());
    assert!(matches!(
        resample(&Curve::new(&x, &x).unwrap(), &ResampleSettings::every(1e-9).unwrap()),
        Err(CurveError::TooMany { .. })
    ));
}

proptest! {
    #[test]
    fn a_read_between_two_points_lies_between_them(seed: u64, step in 0.05..2.0) {
        let x = even(0.0, 1.0, 40);
        let y = noise(40, seed);
        for between in [Between::Straight, Between::Cubic] {
            let read = resample(&Curve::new(&x, &y).unwrap(), &ResampleSettings::every(step).unwrap().between(between)).unwrap();
            for (at, value) in read.x.iter().zip(&read.y) {
                let row = (*at as usize).min(38);
                let (low, high) = (y[row].min(y[row + 1]), y[row].max(y[row + 1]));
                prop_assert!(*value >= low - 1e-12 && *value <= high + 1e-12);
            }
        }
    }
}
