//! A band at a known place: heights, errors and limits against what was made.

use crate::made::{even, gauss, lorentz, near, normal};
use eventfull_curve::{
    Answer, Band, Curve, CurveError, FitSettings, KnownBand, KnownBandSettings, Noise, Parameter, Region, Role, Shape, Turn, fit_bands,
    known_band, known_band_in_turns,
};
use std::f64::consts::TAU;

/// Curves of each count of false alarms and of wrong limits.
const CURVES: u64 = 1000;

fn asked() -> KnownBandSettings {
    KnownBandSettings::new(Shape::Lorentz, 500.0, 20.0).unwrap()
}

/// A bent background with noise of 1 and a Lorentz band of this height at 500, 20 wide.
fn made(height: f64, seed: u64) -> (Vec<f64>, Vec<f64>) {
    let x = even(0.0, 1.0, 1001);
    let y = x
        .iter()
        .zip(normal(1001, seed))
        .map(|(x, noise)| 300.0 + 0.2 * x - 1e-4 * x * x + lorentz(*x, height, 500.0, 20.0) + noise)
        .collect();
    (x, y)
}

fn ask(x: &[f64], y: &[f64], settings: &KnownBandSettings) -> KnownBand {
    known_band(&Curve::new(x, y).unwrap(), settings, Noise::FromResiduals).unwrap()
}

#[test]
fn a_height_and_its_error_are_those_of_a_fit_with_the_rest_held() {
    let (x, y) = made(6.0, 5);
    let curve = Curve::new(&x, &y).unwrap();
    let found = ask(&x, &y, &asked().surroundings(0).unwrap());
    let band = Band::lorentz(5.0, Parameter::held(500.0), Parameter::held(20.0));
    let settings = FitSettings::new(vec![band]).unwrap().baseline(2).unwrap();
    let fit = fit_bands(&curve, &settings.region(Region::new(420.0, 580.0).unwrap()), Noise::FromResiduals).unwrap();
    let height = fit.bands[0].get(Role::Height).unwrap();
    near(found.height, height.value, 1e-6);
    near(found.by_noise.error, height.error.unwrap(), 1e-6);
    near(found.fitted[510], fit.fitted[510], 1e-6);
    near(found.baseline[510], fit.baseline_curve[510], 1e-6);
    assert!(found.fitted[419].is_nan() && found.fitted[420].is_finite());
    assert!(found.by_surroundings.is_none());
    near(found.area_per_height, 20.0 * std::f64::consts::FRAC_PI_2, 1e-12);
}

#[test]
fn a_band_that_stands_has_its_true_height_within_its_error() {
    let mut off = Vec::new();
    for seed in 0..200 {
        let (x, y) = made(5.0, 100 + seed);
        let found = ask(&x, &y, &asked());
        let Answer::Stands(height) = found.answer else {
            panic!("seed {seed}: {:?}", found.answer)
        };
        off.push((height.value - 5.0) / found.by_noise.error);
    }
    let mean = off.iter().sum::<f64>() / off.len() as f64;
    let spread = (off.iter().map(|off| off * off).sum::<f64>() / off.len() as f64).sqrt();
    assert!(mean.abs() < 0.25 && (0.88..1.12).contains(&spread), "off by {mean}, {spread} errors wide");
}

/// How many of the curves say that a band stands, and how many give a limit below its true `height`.
fn judged(height: f64, settings: &KnownBandSettings, curve: impl Fn(f64, u64) -> (Vec<f64>, Vec<f64>)) -> [u64; 2] {
    let mut counts = [0, 0];
    for seed in 0..CURVES {
        let (x, y) = curve(height, seed);
        let found = ask(&x, &y, settings);
        counts[0] += u64::from(matches!(found.answer, Answer::Stands(_)));
        counts[1] += u64::from(found.at_most < height);
    }
    counts
}

#[test]
fn a_limit_is_wrong_as_rarely_as_it_says_and_no_more_careful_than_needed() {
    for height in [0.0, 0.5, 1.0, 2.0] {
        let [stands, wrong] = judged(height, &asked(), made);
        // 50 of 1000 at 95 %, with the room chance needs
        assert!(wrong <= 70, "height {height}: {wrong} limits below it");
        if height == 0.0 {
            assert!(stands <= 6, "{stands} bands where there is none");
        }
    }
    let [_, wrong] = judged(1.0, &asked().surroundings(0).unwrap(), made);
    assert!((30..=70).contains(&wrong), "by the noise alone {wrong}");
    // the limit of an empty place is about two errors, not many
    let (x, y) = made(0.0, 3);
    let found = ask(&x, &y, &asked());
    assert!(found.at_most > 0.0 && found.at_most < 5.0 * found.by_noise.error, "{found:?}");
}

/// Noise that was smoothed over five rows, so neighbours move together.
fn smoothed(height: f64, seed: u64) -> (Vec<f64>, Vec<f64>) {
    let x = even(0.0, 1.0, 1001);
    let noise = normal(1005, seed);
    let y = x
        .iter()
        .zip(noise.windows(5))
        .map(|(x, five)| 300.0 + lorentz(*x, height, 500.0, 20.0) + five.iter().sum::<f64>())
        .collect();
    (x, y)
}

/// A ripple whose phase differs from curve to curve.
fn rippled(height: f64, seed: u64) -> (Vec<f64>, Vec<f64>) {
    let (x, mut y) = made(height, seed);
    let phase = seed as f64 * 0.618_034 % 1.0;
    x.iter().zip(&mut y).for_each(|(x, y)| *y += 10.0 * (TAU * (x / 67.0 + phase)).sin());
    (x, y)
}

#[test]
fn a_ripple_and_smoothed_noise_pass_for_no_band() {
    for (name, curve) in [("smoothed", smoothed as fn(f64, u64) -> _), ("rippled", rippled)] {
        let [by_noise, _] = judged(0.0, &asked().surroundings(0).unwrap(), curve);
        let [stands, _] = judged(0.0, &asked(), curve);
        // about 1 of 1000 where the points are independent
        assert!(by_noise > 50, "{name}: the noise alone sees {by_noise} bands");
        let [_, wrong] = judged(5.0, &asked(), curve);
        assert!(stands <= 6, "{name}: {stands} bands where there is none");
        assert!(wrong <= 70, "{name}: {wrong} limits below the height");
    }
}

#[test]
fn another_band_counts_until_it_is_left_out() {
    let (x, mut y) = made(4.0, 8);
    x.iter().zip(&mut y).for_each(|(x, y)| *y += lorentz(*x, 200.0, 640.0, 30.0));
    let with = ask(&x, &y, &asked());
    assert!(matches!(with.answer, Answer::AtMost(_)), "{:?}", with.answer);
    let without = ask(&x, &y, &asked().without(Region::new(560.0, 1000.0).unwrap()).unwrap());
    let Answer::Stands(height) = without.answer else {
        panic!("{:?}", without.answer)
    };
    near(height.value, 4.0, 2.5);
    assert!(without.beside.iter().all(|[place, _]| *place < 540.0), "{:?}", without.beside);
}

#[test]
fn a_dip_leaves_a_limit_above_nothing() {
    let (x, y) = made(-6.0, 4);
    let found = ask(&x, &y, &asked());
    assert!(found.height < -4.0);
    let Answer::AtMost(most) = found.answer else {
        panic!("{:?}", found.answer)
    };
    // few places beside it leave room for more than the noise does, yet far less than the dip is deep
    assert!(most > 0.0 && most < -found.height / 2.0, "{most}");
}

#[test]
fn a_dip_in_a_ripple_has_the_error_of_the_ripple() {
    let dips = (0..40)
        .map(|seed| rippled(0.0, seed))
        .map(|(x, y)| ask(&x, &y, &asked()))
        .filter(|found| found.height < 0.0);
    let mut seen = 0;
    for found in dips {
        let beside = found.by_surroundings.unwrap();
        assert_eq!(found.judged().error, beside.error.max(found.by_noise.error), "{found:?}");
        seen += 1;
    }
    assert!(seen > 10, "{seen} dips");
}

#[test]
fn the_noise_may_be_given_for_all_rows_or_for_each() {
    let (x, y) = made(6.0, 6);
    let curve = Curve::new(&x, &y).unwrap();
    let same = known_band(&curve, &asked(), Noise::Same(2.0)).unwrap();
    // as text: the rows out of reach are NaN
    let each = known_band(&curve, &asked(), Noise::PerRow(&vec![2.0; 1001])).unwrap();
    assert_eq!(format!("{each:?}"), format!("{same:?}"));
    assert_eq!(same.by_noise.freedom, f64::INFINITY);
    // rows of ten times the noise hardly count: the height is that of the others
    let mut rough = y.clone();
    let rows: Vec<f64> = (0..1001).map(|row| if row % 2 == 0 { 1.0 } else { 1000.0 }).collect();
    rough.iter_mut().skip(1).step_by(2).for_each(|y| *y += 400.0);
    let found = known_band(&Curve::new(&x, &rough).unwrap(), &asked(), Noise::PerRow(&rows)).unwrap();
    near(found.height, 6.0, 4.0 * found.by_noise.error);
}

#[test]
fn every_shape_gives_its_height_without_noise() {
    let x = even(0.0, 1.0, 1001);
    let half = |x: f64| f64::midpoint(lorentz(x, 9.0, 500.0, 20.0), gauss(x, 9.0, 500.0, 20.0));
    for (shape, y) in [
        (Shape::Gauss, x.iter().map(|x| 5.0 + gauss(*x, 9.0, 500.0, 20.0)).collect::<Vec<_>>()),
        (Shape::PseudoVoigt, x.iter().map(|x| 5.0 + half(*x)).collect()),
    ] {
        let found = ask(&x, &y, &KnownBandSettings::new(shape, 500.0, 20.0).unwrap());
        near(found.height, 9.0, 1e-9);
        assert!(matches!(found.answer, Answer::Stands(_)), "{:?}", found.answer);
    }
    // a Voigt band of equal parts has the width asked for
    let y = vec![0.0; 1001];
    let voigt = KnownBandSettings::new(Shape::Voigt, 500.0, 20.0).unwrap();
    let ones: Vec<f64> = {
        let (mut y, curve) = (y.clone(), Curve::new(&x, &y).unwrap());
        assert_eq!(known_band(&curve, &voigt, Noise::Same(1.0)).unwrap().height, 0.0);
        x.iter()
            .zip(&mut y)
            .for_each(|(x, y)| *y = f64::midpoint(lorentz(*x, 9.0, 500.0, 20.0), gauss(*x, 9.0, 500.0, 20.0)));
        y
    };
    near(ask(&x, &ones, &voigt).height, 9.0, 0.3);
}

#[test]
fn turns_give_the_same_bits() {
    let (x, y) = made(3.0, 9);
    let curve = Curve::new(&x, &y).unwrap();
    for noise in [Noise::FromResiduals, Noise::Same(1.5), Noise::PerRow(&vec![0.5; 1001])] {
        let mut run = known_band_in_turns(&curve, &asked(), noise);
        let found = loop {
            match run.turn().unwrap() {
                Turn::More(rest) => run = rest,
                Turn::Done(found) => break found,
            }
        };
        assert_eq!(format!("{found:?}"), format!("{:?}", known_band(&curve, &asked(), noise).unwrap()));
    }
}

#[test]
fn what_cannot_be_asked_is_refused() {
    let (x, y) = made(3.0, 9);
    let curve = Curve::new(&x, &y).unwrap();
    let at = |place, width| known_band(&curve, &KnownBandSettings::new(Shape::Lorentz, place, width).unwrap(), Noise::FromResiduals);
    let named = |error| matches!(error, Err(CurveError::Setting { name: "the place of the band", .. }));
    assert!(named(at(1200.0, 20.0)), "outside the curve");
    let masked = asked().without(Region::new(490.0, 510.0).unwrap()).unwrap();
    assert!(named(known_band(&curve, &masked, Noise::FromResiduals)), "in a region left out");
    assert!(matches!(at(500.0, 0.5), Err(CurveError::TooFew { .. })), "too few rows");
    assert!(matches!(at(500.0, 5000.0), Err(CurveError::Undetermined(_))), "as flat as the polynomial");
    assert!(known_band(&curve, &asked(), Noise::Same(0.0)).is_err());
    assert_eq!(known_band(&curve, &asked(), Noise::PerRow(&[1.0])), Err(CurveError::Lengths { x: 1001, other: 1 }));
    assert!(asked().confidence(1.0).is_err() && asked().certainty(0.5).is_err() && asked().reach(1.0).is_err());
    assert!(asked().surroundings(33).is_err() && asked().baseline(9).is_err());
}
