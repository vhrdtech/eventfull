//! Spikes go, bands stay, and the limit between them is where the docs say.

use eventfull_curve::{Curve, Direction, SpikeSettings, remove_spikes};
use proptest::prelude::*;

use crate::made::{even, gauss, lorentz, near, normal, two_bands};

#[test]
fn spikes_on_noise_a_slope_and_a_band_are_listed_and_replaced() {
    let (x, clean, _) = two_bands();
    let mut y = clean.clone();
    y[40] += 60.0;
    y[101] += 300.0;
    y[200] += 45.0;
    y[201] += 70.0;
    let found = remove_spikes(&Curve::new(&x, &y).unwrap(), &SpikeSettings::default()).unwrap();
    let rows: Vec<_> = found.spikes.iter().map(|spike| spike.rows.clone()).collect();
    assert_eq!(rows, [40..41, 101..102, 200..202]);
    assert_eq!(found.spikes[2].x, x[201]);
    // The spike beside the top of a band: the straight line in its place cuts the tip.
    near(found.spikes[1].height, 300.0, 8.0);
    for (row, clean) in clean.iter().enumerate() {
        near(found.y[row], *clean, 8.0);
        near(found.y[row] + found.removed[row], y[row], 1e-9);
    }
}

#[test]
fn spikes_at_the_ends_and_beside_missing_cells_are_found() {
    let x = even(0.0, 1.0, 100);
    let mut y = normal(100, 5);
    y[0] += 50.0;
    y[99] += 50.0;
    y[30] = f64::NAN;
    y[31] += 50.0;
    let found = remove_spikes(&Curve::new(&x, &y).unwrap(), &SpikeSettings::default()).unwrap();
    let rows: Vec<_> = found.spikes.iter().map(|spike| spike.rows.clone()).collect();
    assert_eq!(rows, [0..1, 31..32, 99..100]);
    assert!(found.y[30].is_nan() && found.removed[30].is_nan());
}

#[test]
fn the_direction_says_which_spikes_go() {
    let x = even(0.0, 1.0, 100);
    let mut y = normal(100, 6);
    y[20] += 50.0;
    y[60] -= 50.0;
    let curve = Curve::new(&x, &y).unwrap();
    let rows = |direction| -> Vec<usize> {
        let settings = SpikeSettings::default().direction(direction);
        remove_spikes(&curve, &settings).unwrap().spikes.iter().map(|spike| spike.rows.start).collect()
    };
    assert_eq!(rows(Direction::Up), [20]);
    assert_eq!(rows(Direction::Down), [60]);
    assert_eq!(rows(Direction::Both), [20, 60]);
}

#[test]
fn a_band_narrower_than_the_limit_is_taken_for_a_spike() {
    let x = even(0.0, 1.0, 100);
    let y: Vec<f64> = x.iter().map(|x| gauss(*x, 100.0, 50.0, 1.5)).collect();
    let curve = Curve::new(&x, &y).unwrap();
    assert_eq!(remove_spikes(&curve, &SpikeSettings::default()).unwrap().spikes.len(), 1);
}

#[test]
fn settings_out_of_range_are_refused() {
    assert!(SpikeSettings::default().width(0).is_err());
    assert!(SpikeSettings::default().width(33).is_err());
    assert!(SpikeSettings::default().share(0.5).is_err());
    assert!(SpikeSettings::default().threshold(f64::NAN).is_err());
    assert!(remove_spikes(&Curve::new(&[1.0, 2.0], &[1.0, 2.0]).unwrap(), &SpikeSettings::default()).is_err());
}

proptest! {
    /// The limit the docs give: full width at half height of at least `width + 1` rows, wherever the top lies.
    #[test]
    fn a_band_at_the_limit_survives(
        width in 1_usize..8, wider in 0.0..10.0, at in 40.0..60.0, lorentzian: bool, slope in -3.0..3.0, seed: u64,
    ) {
        let x = even(0.0, 1.0, 100);
        let full = (width + 1) as f64 + wider;
        let shape = if lorentzian { lorentz } else { gauss };
        for loud in [0.0, 1.0] {
            let y: Vec<f64> = x.iter().zip(normal(100, seed)).map(|(x, n)| slope * x + shape(*x, 1000.0, at, full) + loud * n).collect();
            let found = remove_spikes(&Curve::new(&x, &y).unwrap(), &SpikeSettings::default().width(width).unwrap()).unwrap();
            prop_assert!(found.spikes.is_empty(), "{:?}", found.spikes);
        }
    }

    #[test]
    fn a_single_high_point_never_survives(row in 0_usize..200, height in 20.0..1e6, seed: u64) {
        let x = even(0.0, 1.0, 200);
        let mut y = normal(200, seed);
        y[row] += height;
        let found = remove_spikes(&Curve::new(&x, &y).unwrap(), &SpikeSettings::default()).unwrap();
        prop_assert!(found.spikes.iter().any(|spike| spike.rows.contains(&row)));
        prop_assert!(found.y[row].abs() < 8.0);
    }
}
