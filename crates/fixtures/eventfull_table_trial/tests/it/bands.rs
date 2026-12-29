//! A figure of two bands made after the step has ended: its error needs to know how the bands go together.

use eventfull_curve::{Band, Curve, Estimate, Fit, FitSettings, Noise, Outcome, Role, fit_bands};
use eventfull_step_module::api::{BandPair, FindingsOwned, PlanOwned, RequestOwned, StepInfoOwned};
use eventfull_step_module::tables::{BandOwned, CellsOwned, ColumnAt, Measure, Place};
use eventfull_step_module::{Desk, Module, Result, Step, Work, band_pairs, need, unfit};
use eventfull_table_testkit::run_step;
use shrink_wrap::prelude::*;

const ACROSS: ColumnAt = ColumnAt { table: 0, column: 0 };
const COUNTS: ColumnAt = ColumnAt { table: 0, column: 1 };

/// Fits two bands and gives them in the turned order, with one between them that was not fitted.
struct TwoBands;

/// Where the bands of the fit stand in the findings.
const PLACES: [u16; 2] = [2, 0];

fn fitted(x: &[f64], y: &[f64]) -> Fit {
    let start = vec![Band::gauss(35.0, 58.0, 14.0), Band::lorentz(25.0, 78.0, 14.0)];
    fit_bands(&Curve::new(x, y).unwrap(), &FitSettings::new(start).unwrap(), Noise::FromResiduals).unwrap()
}

fn measure(estimate: Estimate) -> Measure {
    Measure { value: estimate.value, error: estimate.error }
}

fn band([place, width, height, area]: [Measure; 4]) -> BandOwned {
    BandOwned {
        across: ACROSS,
        of: COUNTS,
        name: String::new(),
        place,
        width,
        height,
        area,
    }
}

impl Step for TwoBands {
    fn info(&self) -> StepInfoOwned {
        StepInfoOwned {
            id: "two-bands".into(),
            label: "Two bands".into(),
            about: "Fits two bands.".into(),
            menu: "Trial".into(),
            settings: vec![],
            inputs: vec![eventfull_step_module::api::InputInfoOwned {
                label: "Curve".into(),
                tables_min: 1,
                tables_max: 1,
                needs: ["Across", "Counts"]
                    .map(|label| need(label, eventfull_step_module::api::RoleNeeded::Measured))
                    .into(),
            }],
            drawn: vec![],
        }
    }

    fn check(&self, _request: &RequestOwned) -> Result<PlanOwned> {
        Ok(PlanOwned { tables: vec![], notes: vec![] })
    }

    fn run(&self, _request: RequestOwned, mut desk: Desk) -> Work<Result<FindingsOwned>> {
        Box::pin(async move {
            let columns = desk.numbers(10_000).await?.remove(0);
            let fit = fitted(&columns[0], &columns[1]);
            if fit.outcome != Outcome::Converged {
                return Err(unfit(Place::All, "The fit did not converge."));
            }
            let found = |at: usize| {
                let found = &fit.bands[at];
                let of = |role| found.get(role).unwrap();
                band([of(Role::Centre), found.full_width, of(Role::Height), found.area].map(measure))
            };
            let not_fitted = band([Measure { value: 1.0, error: None }; 4]);
            Ok(FindingsOwned {
                bands: vec![found(1), not_fitted, found(0)],
                band_pairs: band_pairs(&fit, &PLACES),
                ..FindingsOwned::default()
            })
        })
    }
}

/// Two bands that overlap, with uniform noise of a fixed seed.
fn curve() -> [Vec<f64>; 2] {
    let x: Vec<f64> = (0..240).map(f64::from).collect();
    let mut state = 11_u64;
    let y = x.iter().map(|x| {
        state = state.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let noise = (state >> 40) as f64 / f64::from(1 << 24) * 4.0 - 2.0;
        let [u, v] = [(x - 60.0) / 16.0, (x - 76.0) / 16.0];
        40.0 * libm::exp(-4.0 * core::f64::consts::LN_2 * u * u) + 30.0 / (1.0 + 4.0 * v * v) + noise
    });
    [x.clone(), y.collect()]
}

/// What an app makes of two measures and how they correlate: the error of `top` over `bottom`.
fn error_of_ratio(top: Measure, bottom: Measure, correlation: f64) -> f64 {
    let [a, b] = [top, bottom].map(|measure| measure.error.unwrap() / measure.value);
    (top.value / bottom.value).abs() * (a * a + b * b - 2.0 * correlation * a * b).sqrt()
}

#[test]
fn a_ratio_taken_from_the_findings_has_the_error_of_the_fit() {
    let [x, y] = curve();
    let module = Module::new("org.example.bands", "Bands", "1.0.0", "MIT").step(TwoBands);
    let info = &module.steps().steps[0];
    let mut request = crate::request(info, vec![]);
    request.tables[0].rows = x.len() as u64;
    let cells = [x.clone(), y.clone()].map(CellsOwned::numbers).to_vec();
    let made = run_step(&module, info, &request, &[cells], 50).unwrap();
    // what an app keeps are the findings as they came over the wire
    let findings = FindingsOwned::from_ww_bytes_owned(&made.findings.to_ww_bytes_owned().unwrap()).unwrap();

    let [
        BandPair {
            one: 0,
            other: 2,
            area_correlation: Some(area),
            height_correlation: Some(height),
        },
    ] = findings.band_pairs[..]
    else {
        panic!("one pair, the band that was not fitted in none: {:?}", findings.band_pairs);
    };
    let [bottom, _, top] = &findings.bands[..] else {
        panic!("three bands")
    };
    let fit = fitted(&x, &y);
    let near = |error: f64, exact: Option<Estimate>| {
        let exact = exact.unwrap().error.unwrap();
        (error - exact).abs() < 1e-9 * exact
    };
    assert!(near(error_of_ratio(top.area, bottom.area, area), fit.area_ratio(0, 1)));
    assert!(near(error_of_ratio(top.height, bottom.height, height), fit.height_ratio(0, 1)));

    // without the correlation the error is another one, and too small: overlapping bands share their area
    let alone = error_of_ratio(top.area, bottom.area, 0.0);
    let told = fit.area_ratio(0, 1).unwrap().error.unwrap();
    assert!(alone < 0.9 * told, "{alone} of {told}");
}
