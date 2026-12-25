//! A step in short turns gives what the step in one go gives, tells how far it is, and can be dropped.

use eventfull_curve::{
    Band, BaselineSettings, Curve, CurveError, FindSettings, FitSettings, Noise, Region, RippleSettings, Run, SmoothSettings,
    SpikeSettings, Turn, find_bands, find_bands_in_turns, fit_bands, fit_bands_in_turns, remove_baseline, remove_baseline_in_turns,
    remove_ripple, remove_ripple_in_turns, remove_spikes, remove_spikes_in_turns, smooth, smooth_in_turns,
};

use crate::made::{even, lorentz, normal};

/// Takes all turns. The share done never falls and never passes 1.
fn to_the_end<T>(mut run: Run<T>) -> (T, usize) {
    let (mut turns, mut done) = (1, 0.0);
    loop {
        match run.turn().unwrap() {
            Turn::Done(answer) => return (answer, turns),
            Turn::More(rest) => run = rest,
        }
        assert!((done..=1.0).contains(&run.done()), "{} after {done}", run.done());
        done = run.done();
        turns += 1;
    }
}

/// A band and a ripple on a line, with noise of 1.
fn made(rows: usize) -> (Vec<f64>, Vec<f64>) {
    let x = even(0.0, 1000.0 / (rows - 1) as f64, rows);
    let wave = |x: f64| 8.0 * libm::sin(std::f64::consts::TAU * x / 73.0);
    let y = x
        .iter()
        .zip(normal(rows, 5))
        .map(|(x, n)| 300.0 + 0.1 * x + wave(*x) + lorentz(*x, 200.0, 400.0, 30.0) + n)
        .collect();
    (x, y)
}

fn fit_settings() -> FitSettings {
    let bands = vec![Band::pseudo_voigt(150.0, 390.0, 40.0, 0.5), Band::voigt(5.0, 700.0, 30.0, 10.0)];
    FitSettings::new(bands).unwrap().baseline(1).unwrap()
}

#[test]
fn a_fit_in_turns_is_the_same_to_the_bit() {
    let (x, y) = made(100_000);
    let curve = Curve::new(&x, &y).unwrap();
    let noises = vec![1.5; x.len()];
    for noise in [Noise::FromResiduals, Noise::Same(2.0), Noise::PerRow(&noises)] {
        let (fit, turns) = to_the_end(fit_bands_in_turns(&curve, &fit_settings(), noise));
        assert!(turns > 1, "{turns} turns");
        // The text of a number tells every bit of it, and NaN from NaN.
        assert_eq!(format!("{fit:?}"), format!("{:?}", fit_bands(&curve, &fit_settings(), noise).unwrap()));
    }
}

#[test]
fn a_ripple_in_turns_is_the_same_to_the_bit() {
    let (x, y) = made(1001);
    let curve = Curve::new(&x, &y).unwrap();
    let settings = RippleSettings::new(Region::new(0.0, 1000.0).unwrap(), 40.0, 120.0).unwrap().drift(0.3).unwrap();
    let (clean, turns) = to_the_end(remove_ripple_in_turns(&curve, &settings));
    assert!(clean.found.is_some());
    assert!(turns > 5, "{turns} turns");
    assert_eq!(format!("{clean:?}"), format!("{:?}", remove_ripple(&curve, &settings).unwrap()));
}

#[test]
fn a_baseline_and_smoothing_in_turns_are_the_same_to_the_bit() {
    let (x, mut y) = made(100_000);
    y[77] = f64::NAN;
    let curve = Curve::new(&x, &y).unwrap();
    for settings in [
        BaselineSettings::asls(1e9, 0.01),
        BaselineSettings::arpls(1e9),
        BaselineSettings::polynomial_under(5),
    ] {
        let settings = settings.unwrap().tolerance(1e-9).unwrap();
        let (clean, turns) = to_the_end(remove_baseline_in_turns(&curve, &settings));
        assert!(turns > 1, "{turns} turns of {settings:?}");
        assert_eq!(format!("{clean:?}"), format!("{:?}", remove_baseline(&curve, &settings).unwrap()));
    }
    let settings = SmoothSettings::new(101, 3).unwrap();
    let (clean, turns) = to_the_end(smooth_in_turns(&curve, &settings));
    assert!(turns > 5, "{turns} turns");
    assert_eq!(format!("{clean:?}"), format!("{:?}", smooth(&curve, &settings).unwrap()));
}

#[test]
fn spikes_and_bands_in_turns_are_the_same_to_the_bit() {
    let (x, mut y) = made(100_000);
    y[5000] += 500.0;
    let curve = Curve::new(&x, &y).unwrap();
    let settings = SpikeSettings::default().width(8).unwrap();
    let (clean, turns) = to_the_end(remove_spikes_in_turns(&curve, &settings));
    assert!(turns > 1 && !clean.spikes.is_empty(), "{turns} turns");
    assert_eq!(format!("{clean:?}"), format!("{:?}", remove_spikes(&curve, &settings).unwrap()));
    let settings = FindSettings::new(501).unwrap().shoulders(true);
    let (found, turns) = to_the_end(find_bands_in_turns(&curve, &settings));
    assert!(turns > 5 && !found.bands.is_empty(), "{turns} turns");
    assert_eq!(format!("{found:?}"), format!("{:?}", find_bands(&curve, &settings).unwrap()));
}

#[test]
fn a_short_step_takes_one_turn_and_refuses_in_it() {
    let (x, y) = made(200);
    let curve = Curve::new(&x, &y).unwrap();
    let (_, turns) = to_the_end(smooth_in_turns(&curve, &SmoothSettings::new(5, 2).unwrap()));
    assert_eq!(turns, 1);
    let refused = smooth_in_turns(&curve, &SmoothSettings::new(301, 2).unwrap()).turn();
    assert!(matches!(refused, Err(CurveError::TooFew { .. })), "{refused:?}");
}

#[test]
fn a_run_outlives_its_curve_and_goes_to_another_thread() {
    let run = {
        let (x, y) = made(100_000);
        fit_bands_in_turns(&Curve::new(&x, &y).unwrap(), &fit_settings(), Noise::FromResiduals)
    };
    let Turn::More(run) = run.turn().unwrap() else {
        panic!("a long fit takes more than a turn")
    };
    let (_, turns) = std::thread::spawn(|| to_the_end(run)).join().unwrap();
    assert!(turns > 1);
}
