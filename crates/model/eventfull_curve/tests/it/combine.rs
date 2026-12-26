//! Scans combined: the curve, its error and what is left out, against what was made.

use crate::made::{even, lorentz, near, normal};
use eventfull_curve::{
    Answer, CombineSettings, Combined, Curve, CurveError, KnownBandSettings, Noise, Shape, Turn, combine_scans, combine_scans_in_turns,
    known_band,
};

const ROWS: usize = 1000;

fn truth(x: f64) -> f64 {
    400.0 + 0.1 * x + lorentz(x, 60.0, 480.0, 30.0)
}

/// So many scans of [truth], each changed by `change` of scan and x, with noise of the deviation `noise` of scan and x.
fn scans(count: usize, seed: u64, change: impl Fn(usize, f64) -> f64, noise: impl Fn(usize, f64) -> f64) -> (Vec<f64>, Vec<Vec<f64>>) {
    let x = even(0.0, 1.0, ROWS);
    let scan = |scan: usize| {
        let rough = normal(ROWS, seed * 100 + scan as u64);
        x.iter().zip(rough).map(|(x, rough)| change(scan, *x) + noise(scan, *x) * rough).collect()
    };
    let scans = (0..count).map(scan).collect();
    (x, scans)
}

fn combined(x: &[f64], scans: &[Vec<f64>], settings: &CombineSettings) -> Combined {
    let curves: Vec<Curve<'_>> = scans.iter().map(|y| Curve::new(x, y).unwrap()).collect();
    combine_scans(&curves, settings).unwrap()
}

/// The root of the mean square of how many errors each point is off.
fn spread(x: &[f64], one: &Combined, truth: impl Fn(f64) -> f64) -> f64 {
    let squares = x.iter().zip(&one.y).zip(&one.error).map(|((x, y), error)| ((y - truth(*x)) / error).powi(2));
    (squares.sum::<f64>() / x.len() as f64).sqrt()
}

#[test]
fn the_error_is_how_far_off_the_curve_is() {
    for count in [3, 5, 10] {
        let seeds = 1..=10;
        let mean = seeds.clone().map(|seed| {
            let (x, scans) = scans(count, seed, |_, x| truth(x), |_, _| 4.0);
            let one = combined(&x, &scans, &CombineSettings::default());
            near(one.error[500], 4.0 / (count as f64).sqrt(), 1.8 / (count as f64).sqrt());
            assert!(one.dropped.len() <= 1, "{count} scans: {:?}", one.dropped);
            spread(&x, &one, truth)
        });
        near(mean.sum::<f64>() / seeds.count() as f64, 1.0, 0.06);
    }
}

#[test]
fn noise_that_changes_along_the_curve_and_between_scans_is_followed() {
    let of_scan = |scan: usize| if scan == 2 { 5.0 } else { 1.0 };
    let (x, scans) = scans(6, 4, |_, x| truth(x), |scan, x| of_scan(scan) * if x < 500.0 { 1.0 } else { 6.0 });
    let one = combined(&x, &scans, &CombineSettings::default());
    near(spread(&x, &one, truth), 1.0, 0.12);
    // the five good scans alone would give this; an even mean of all six gives 0.91
    near(one.error[250], 1.0 / 5.04_f64.sqrt(), 0.12);
    near(one.error[750], 6.0 / 5.04_f64.sqrt(), 0.7);
    assert!(one.scans[2].weight < 0.03, "{:?}", one.scans);
    near(one.scans.iter().map(|scan| scan.weight).sum(), 1.0, 1e-12);
    near(one.scans[2].noise / one.scans[0].noise, 5.0, 1.0);
}

#[test]
fn a_cosmic_ray_is_left_out_with_three_scans_too() {
    for count in [3, 10] {
        let (x, mut scans) = scans(count, 7, |_, x| truth(x), |_, _| 4.0);
        let clean = combined(&x, &scans, &CombineSettings::default());
        // one on a band, one of two rows, one dead row
        scans[0][480] += 900.0;
        scans[2][100] += 60.0;
        scans[2][101] += 80.0;
        scans[1][700] -= 300.0;
        let one = combined(&x, &scans, &CombineSettings::default());
        let found: Vec<(usize, usize)> = one.dropped.iter().map(|dropped| (dropped.row, dropped.scan)).collect();
        assert_eq!(found, [(100, 2), (101, 2), (480, 0), (700, 1)], "{count} scans");
        near(one.dropped[2].off, 900.0, 25.0);
        near(one.y[480], clean.y[480], 8.0);
        assert!(one.error[480] > one.error[479], "one scan less has a greater error");
        near(spread(&x, &one, truth), 1.0, 0.15);
        assert!(one.unsure.is_empty(), "{:?}", one.unsure);
    }
}

#[test]
fn scans_that_disagree_half_and_half_get_the_error_of_their_scatter() {
    let (x, mut scans) = scans(4, 9, |_, x| truth(x), |_, _| 4.0);
    scans[0][300] += 500.0;
    scans[1][300] += 520.0;
    let one = combined(&x, &scans, &CombineSettings::default());
    assert_eq!(one.unsure, [300]);
    assert!(one.dropped.is_empty(), "{:?}", one.dropped);
    near(one.error[300], 147.0, 25.0);
}

#[test]
fn levels_and_slopes_are_brought_together_and_their_mean_stays() {
    let fades = |scan: usize, x: f64| truth(x) + (1.0 - scan as f64) * (50.0 + 0.2 * x);
    let (x, scans) = scans(3, 2, fades, |_, _| 2.0);
    let one = combined(&x, &scans, &CombineSettings::default());
    near(spread(&x, &one, truth), 1.0, 0.15);
    for (scan, level) in one.scans.iter().zip([149.9, 0.0, -149.9]) {
        near(scan.level, level, 0.5);
        assert_eq!(scan.strength, 1.0);
    }
    near(one.levelled[2][480], one.y[480], 10.0);
    // taken as they are, the scans scatter by their levels, and none is taken for the right one
    let raw = combined(&x, &scans, &CombineSettings::default().level(None).unwrap());
    near(raw.error[500], 90.0, 25.0);
    near(raw.scans[1].weight, 1.0 / 3.0, 0.08);
}

#[test]
fn a_fading_curve_has_its_strengths() {
    let strengths = [1.3, 1.1, 0.9, 0.7];
    let high = |x: f64| 20.0 + lorentz(x, 900.0, 480.0, 60.0);
    let (x, scans) = scans(4, 3, |scan, x| strengths[scan] * high(x), |_, _| 3.0);
    let one = combined(&x, &scans, &CombineSettings::default().strength(true));
    for (scan, strength) in one.scans.iter().zip(strengths) {
        near(scan.strength, strength, 0.01);
    }
    near(one.y[480], high(480.0), 6.0);
    assert!(one.dropped.is_empty(), "{:?}", one.dropped);
    // scans of nothing but noise do not say how strong they are, and none is taken for strong
    let (x, flat) = self::scans(4, 3, |_, _| 5.0, |_, _| 0.0);
    let curves: Vec<Curve<'_>> = flat.iter().map(|y| Curve::new(&x, y).unwrap()).collect();
    let answer = combine_scans(&curves, &CombineSettings::default().strength(true));
    assert_eq!(answer, Err(CurveError::Undetermined("the strength of a scan")));
}

#[test]
fn a_band_that_hides_in_each_scan_stands_in_all_together() {
    let weak = |x: f64| 300.0 + lorentz(x, 5.0, 480.0, 20.0);
    let settings = KnownBandSettings::new(Shape::Lorentz, 480.0, 20.0).unwrap();
    let (mut alone, mut together) = (0, 0);
    for seed in 0..20 {
        let (x, scans) = scans(10, 40 + seed, |_, x| weak(x), |_, _| 4.0);
        let stands = |y: &[f64], noise: Noise<'_>| {
            let found = known_band(&Curve::new(&x, y).unwrap(), &settings, noise).unwrap();
            matches!(found.answer, Answer::Stands(_))
        };
        let one = combined(&x, &scans, &CombineSettings::default());
        alone += usize::from(stands(&scans[0], Noise::FromResiduals));
        together += usize::from(stands(&one.y, Noise::PerRow(&one.error)));
    }
    assert!(alone <= 8 && together >= 18, "of 20 stand {alone} alone and {together} together");
}

#[test]
fn missing_cells_and_equal_scans_do_no_harm() {
    let (x, mut scans) = scans(3, 5, |_, x| truth(x), |_, _| 2.0);
    scans[0][10] = f64::NAN;
    scans[0][20] = f64::NAN;
    scans[1][20] = f64::NAN;
    let one = combined(&x, &scans, &CombineSettings::default());
    assert!(one.y[10].is_finite() && one.error[10] > one.error[11]);
    assert!(one.y[20].is_nan() && one.error[20].is_nan(), "one value has no scatter");
    let same = vec![scans[2].clone(); 4];
    let one = combined(&x, &same, &CombineSettings::default());
    assert!(one.y.iter().zip(&scans[2]).all(|(a, b)| (a - b).abs() < 1e-9));
    assert!(one.dropped.is_empty() && one.error.iter().all(|error| *error < 1e-6));
}

#[test]
fn turns_give_the_same_bits() {
    let (x, scans) = scans(5, 6, |scan, x| truth(x) * (1.0 + 0.1 * scan as f64), |_, _| 2.0);
    let curves: Vec<Curve<'_>> = scans.iter().map(|y| Curve::new(&x, y).unwrap()).collect();
    let settings = CombineSettings::default().strength(true);
    let mut run = combine_scans_in_turns(&curves, &settings);
    let one = loop {
        match run.turn().unwrap() {
            Turn::More(rest) => run = rest,
            Turn::Done(one) => break one,
        }
    };
    assert_eq!(one, combine_scans(&curves, &settings).unwrap());
}

#[test]
fn what_cannot_be_combined_is_refused() {
    let (x, scans) = scans(3, 5, |_, x| truth(x), |_, _| 2.0);
    let usual = CombineSettings::default();
    let curves: Vec<Curve<'_>> = scans.iter().map(|y| Curve::new(&x, y).unwrap()).collect();
    assert_eq!(combine_scans(&curves[..2], &usual), Err(CurveError::TooFew { what: "scans", has: 2, needs: 3 }));
    let many = vec![curves[0]; 65];
    assert!(matches!(combine_scans(&many, &usual), Err(CurveError::TooMany { what: "scans", .. })));
    let mut moved = x.clone();
    moved[40] += 0.4;
    let other = [curves[0], curves[1], Curve::new(&moved, &scans[2]).unwrap()];
    assert_eq!(combine_scans(&other, &usual), Err(CurveError::OtherPlaces { scan: 2, row: 40 }));
    let short = [curves[0], Curve::new(&x[..900], &scans[1][..900]).unwrap(), curves[2]];
    assert_eq!(combine_scans(&short, &usual), Err(CurveError::OtherPlaces { scan: 1, row: 900 }));
    let few: Vec<Curve<'_>> = scans.iter().map(|y| Curve::new(&x[..20], &y[..20]).unwrap()).collect();
    assert!(matches!(combine_scans(&few, &usual), Err(CurveError::TooFew { .. })));
    assert!(usual.clone().threshold(1.0).is_err() && usual.clone().window(30).is_err() && usual.level(Some(9)).is_err());
}
