//! A fit of bands: Gaussian curves from places a person drew, each number with its error.

use eventfull_module_api::SettingsGroupOwned;
use eventfull_step_api::{
    BandOwned, DrawnAs, DrawnOwned, FindingsOwned, Measure, OutputColumnOwned, OutputOwned, PlanOwned, Relation, RequestOwned, Rows,
    StepInfoOwned,
};
use eventfull_table_api::{BlockOwned, ColumnAt, DrawnBand, DrawnBands, DrawnBandsOwned, JobErrorOwned, NoteLevel, NoteOwned, Place, Role};
use shrink_wrap::prelude::*;

use crate::baseline::{curve_input, output};
use crate::host::{Curve, Made, Stopped, block, numbers, run};
use crate::module::{Module, Work, settings, value, wrong};
use crate::numerics::{Matrix, add_equation, inverse, times};

const GROUP: &str = "org.example.steps.bands";
const ACROSS: ColumnAt = ColumnAt { table: 0, column: 0 };
const COUNTS: ColumnAt = ColumnAt { table: 0, column: 1 };
/// The rows of the smooth curve.
const SMOOTH: u32 = 500;
const ROUNDS_MAX: usize = 100;
/// 4 ln 2: a Gaussian of full width 1 at half height is exp(-that x²).
const FOUR_LN_2: f64 = 4.0 * core::f64::consts::LN_2;

/// Where the fit of bands starts.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Default))]
pub struct BandSettings<'i> {
    /// The bands, as they were drawn.
    pub start: DrawnBands<'i>,
}

pub struct Bands;

/// A band as the fit moves it: place, width, height.
type Shape = [f64; 3];

/// The sum of `bands` at `x`, and how it changes with each number of each band.
fn sum(bands: &[Shape], x: f64) -> (f64, Vec<f64>) {
    let (mut sum, mut slopes) = (0.0, Vec::with_capacity(bands.len() * 3));
    for [place, width, height] in bands {
        let t = (x - place) / width;
        let e = (-FOUR_LN_2 * t * t).exp();
        sum += height * e;
        let by_place = height * e * 2.0 * FOUR_LN_2 * t / width;
        slopes.extend([by_place, by_place * t, e]);
    }
    (sum, slopes)
}

/// The squares of what `bands` leave of the curve, and the normal equations of the next move.
fn normal(bands: &[Shape], curve: &[(f64, f64)]) -> (f64, Matrix, Vec<f64>) {
    let n = bands.len() * 3;
    let (mut squares, mut matrix, mut rights) = (0.0, vec![vec![0.0; n]; n], vec![0.0; n]);
    for (x, y) in curve {
        let (sum, slopes) = sum(bands, *x);
        squares += (y - sum).powi(2);
        add_equation(&mut matrix, &mut rights, &slopes, y - sum);
    }
    (squares, matrix, rights)
}

/// Moves `bands` until they lie on `curve`, after Levenberg and Marquardt. Gives them with the variances of their numbers
/// and what these have in common.
fn fit(mut bands: Vec<Shape>, curve: &[(f64, f64)]) -> Option<(Vec<Shape>, Matrix)> {
    let mut damping = 1e-3;
    let (mut squares, mut matrix, mut rights) = normal(&bands, curve);
    for _ in 0..ROUNDS_MAX {
        let mut damped = matrix.clone();
        for (at, row) in damped.iter_mut().enumerate() {
            row[at] *= 1.0 + damping;
        }
        let step = times(&inverse(damped)?, &rights);
        let moved: Vec<Shape> = bands
            .iter()
            .zip(step.chunks(3))
            .map(|(b, s)| [b[0] + s[0], (b[1] + s[1]).abs(), b[2] + s[2]])
            .collect();
        let next = normal(&moved, curve);
        if next.0 < squares {
            let done = squares - next.0 < squares * 1e-12;
            (bands, (squares, matrix, rights)) = (moved, next);
            damping /= 10.0;
            if done {
                break;
            }
        } else {
            damping *= 10.0;
        }
    }
    let free = curve.len().checked_sub(bands.len() * 3).filter(|free| *free > 0)?;
    let mut common = inverse(matrix)?;
    common.iter_mut().flatten().for_each(|v| *v *= squares / free as f64);
    Some((bands, common))
}

/// The fitted band at `at` as the contract gives it.
fn band(at: usize, [place, width, height]: Shape, common: &Matrix) -> BandOwned {
    let i = at * 3;
    let measure = |value, variance: f64| Measure { value, error: Some(variance.max(0.0).sqrt()) };
    // the area of a Gaussian of width and height 1
    let one = (core::f64::consts::PI / FOUR_LN_2).sqrt();
    let (of_width, of_height, both) = (common[i + 1][i + 1], common[i + 2][i + 2], common[i + 1][i + 2]);
    let of_area = height * height * of_width + width * width * of_height + 2.0 * height * width * both;
    BandOwned {
        across: ACROSS,
        of: COUNTS,
        name: String::new(),
        place: measure(place, common[i][i]),
        width: measure(width, of_width),
        height: measure(height, of_height),
        area: measure(one * width * height, one * one * of_area),
    }
}

/// A band that was not fitted, as it was drawn: without errors.
fn as_drawn(drawn: &DrawnBand) -> BandOwned {
    let height = drawn.height.unwrap_or(0.0);
    let measure = |value| Measure { value, error: None };
    BandOwned {
        across: ACROSS,
        of: COUNTS,
        name: String::new(),
        place: measure(drawn.place),
        width: measure(drawn.width),
        height: measure(height),
        area: measure(0.0),
    }
}

impl Work for Bands {
    fn info(&self) -> StepInfoOwned {
        StepInfoOwned {
            id: "bands".to_owned(),
            label: "Fit of bands".to_owned(),
            about: "Fits a sum of Gaussian bands. The baseline must be taken away before.".to_owned(),
            menu: "Bands".to_owned(),
            settings: vec![GROUP.to_owned()],
            inputs: vec![curve_input()],
            drawn: vec![DrawnOwned {
                group: GROUP.to_owned(),
                field: "start".to_owned(),
                shape: DrawnAs::Bands,
                items_max: 16,
                input: 0,
                across: 0,
            }],
        }
    }

    fn group(&self) -> SettingsGroupOwned {
        SettingsGroupOwned {
            id: GROUP.to_owned(),
            label: "Bands".to_owned(),
            model: vec![0],
            initial: BandSettingsOwned::default().to_ww_bytes_owned().expect("encodes"),
        }
    }

    fn plan(&self, request: &RequestOwned) -> Result<PlanOwned, JobErrorOwned> {
        let settings: BandSettingsOwned = settings(request, GROUP)?;
        let across = &request.tables[0].columns[0].column;
        settings
            .start
            .check(&across.unit)
            .map_err(|e| wrong(GROUP, "start", &format!("The bands do not fit the curve: {e}.")))?;
        if settings.start.bands.is_empty() {
            return Err(wrong(GROUP, "start", "Draw at least one band."));
        }
        let along = OutputColumnOwned {
            column: numbers("shift", &across.unit, Role::Independent),
            relation: Relation::New,
        };
        Ok(PlanOwned {
            tables: vec![
                OutputOwned {
                    name: "Left over".to_owned(),
                    rows: Rows::Of { table: 0 },
                    columns: vec![output("left over", Relation::New)],
                    conditions: Vec::new(),
                },
                OutputOwned {
                    name: "Fitted curve".to_owned(),
                    rows: Rows::Own { rows: Some(u64::from(SMOOTH)) },
                    columns: vec![along, output("fitted", Relation::Over(COUNTS))],
                    conditions: Vec::new(),
                },
            ],
            notes: Vec::new(),
        })
    }

    fn run(&self, request: &RequestOwned, columns: &[Vec<f64>]) -> Result<(Vec<BlockOwned>, FindingsOwned), JobErrorOwned> {
        let settings: BandSettingsOwned = settings(request, GROUP)?;
        let [across, counts] = columns else {
            unreachable!("the request was checked")
        };
        let points = across.iter().copied().zip(counts.iter().copied());
        let curve: Vec<(f64, f64)> = points.filter(|(x, y)| !x.is_nan() && !y.is_nan()).collect();
        let (low, high) = curve.iter().fold((f64::MAX, f64::MIN), |(low, high), (x, _)| (low.min(*x), high.max(*x)));
        let is_in = |drawn: &&DrawnBand| (low..=high).contains(&drawn.place);
        let start = settings.start.bands.iter().filter(is_in).map(|drawn| {
            let nearest = curve.iter().min_by(|a, b| (a.0 - drawn.place).abs().total_cmp(&(b.0 - drawn.place).abs()));
            [drawn.place, drawn.width, drawn.height.or(nearest.map(|(_, y)| *y)).unwrap_or(0.0)]
        });
        let failed = || JobErrorOwned::Failed {
            reason: "The bands do not settle. Draw them closer to the curve.".to_owned(),
        };
        let (bands, common) = fit(start.collect(), &curve).ok_or_else(failed)?;

        let mut findings = FindingsOwned::default();
        let mut fitted = bands.iter().enumerate().map(|(at, shape)| band(at, *shape, &common));
        for (drawn, at) in settings.start.bands.iter().zip(0_u16..) {
            let band = if is_in(&drawn) { fitted.next() } else { None };
            if band.is_none() {
                findings.notes.push(NoteOwned {
                    level: NoteLevel::Failed,
                    place: Place::Band(at),
                    text: "The band lies outside the curve and was not fitted.".to_owned(),
                });
            }
            findings.bands.push(band.unwrap_or_else(|| as_drawn(drawn)));
        }
        let left: Vec<f64> = across.iter().zip(counts).map(|(x, y)| y - sum(&bands, *x).0).collect();
        let smooth: Vec<f64> = (0..SMOOTH).map(|n| low + (high - low) * f64::from(n) / f64::from(SMOOTH - 1)).collect();
        let fitted: Vec<f64> = smooth.iter().map(|x| sum(&bands, *x).0).collect();
        Ok((vec![block(0, [left.as_slice()]), block(1, [smooth.as_slice(), fitted.as_slice()])], findings))
    }
}

/// Two bands that overlap, with a made ripple of ±1 in place of noise.
fn two_bands() -> (Curve, [Shape; 2]) {
    let truth = [[1350.0, 60.0, 100.0], [1420.0, 40.0, 160.0]];
    let across: Vec<f64> = (0..600).map(|n| 1200.0 + 0.7 * f64::from(n)).collect();
    // steps of the golden ratio: spread evenly, and nothing a band could follow
    let ripple = (0..600).map(|n| 2.0 * (f64::from(n) * 0.618_033_988_749_894_9).fract() - 1.0);
    let counts = across.iter().zip(ripple).map(|(x, ripple)| sum(&truth, *x).0 + ripple).collect();
    (Curve::new(across, counts), truth)
}

fn drawn(bands: &[(f64, f64)]) -> BandSettingsOwned {
    let bands = bands
        .iter()
        .map(|(place, width)| DrawnBand { place: *place, width: *width, height: None })
        .collect();
    BandSettingsOwned { start: DrawnBandsOwned { unit: "1/cm".to_owned(), bands } }
}

fn fitted(curve: &Curve, settings: &BandSettingsOwned) -> Result<Made, Stopped> {
    let module = Module::new();
    let made = run(&module, &Bands.info(), &curve.request("bands", vec![value(GROUP, settings)]), curve);
    assert_eq!(module.running(), 0, "no job is left behind");
    made
}

#[test]
fn bands_come_with_errors_that_hold() {
    let (curve, truth) = two_bands();
    let made = fitted(&curve, &drawn(&[(1340.0, 50.0), (1425.0, 50.0)])).expect("runs");
    assert_eq!(made.findings.bands.len(), 2);
    for (band, [place, width, height]) in made.findings.bands.iter().zip(truth) {
        let area = width * height * (core::f64::consts::PI / FOUR_LN_2).sqrt();
        for (found, truth) in [(band.place, place), (band.width, width), (band.height, height), (band.area, area)] {
            let error = found.error.expect("an error");
            assert!(error > 0.0 && error < 0.02 * truth, "{found:?} of {truth}");
            assert!((found.value - truth).abs() < 4.0 * error, "{found:?} is not {truth}");
        }
    }
    let [left, smooth] = made.tables.as_slice() else {
        panic!("two tables")
    };
    assert!(left[0].iter().all(|left| left.abs() < 1.5), "only the ripple is left over");
    assert_eq!(smooth[1].len(), SMOOTH as usize, "the fitted curve has rows of its own");
}

#[test]
fn a_band_outside_the_curve_is_told_and_has_no_errors() {
    let (curve, _) = two_bands();
    let made = fitted(&curve, &drawn(&[(1340.0, 50.0), (3000.0, 50.0), (1425.0, 50.0)])).expect("runs");
    let errors: Vec<bool> = made.findings.bands.iter().map(|band| band.place.error.is_some()).collect();
    assert_eq!(errors, [true, false, true]);
    let [note] = made.findings.notes.as_slice() else {
        panic!("one note")
    };
    assert_eq!((note.level, note.place), (NoteLevel::Failed, Place::Band(1)));
}

#[test]
fn a_fit_is_the_same_each_time() {
    let (mut curve, _) = two_bands();
    let settings = drawn(&[(1340.0, 50.0), (1425.0, 50.0)]);
    let first = fitted(&curve, &settings).expect("runs");
    curve.rows = 13;
    assert_eq!(fitted(&curve, &settings).expect("runs"), first);
}
