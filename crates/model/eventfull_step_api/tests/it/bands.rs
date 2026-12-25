//! A fit of bands: `eventfull_curve` fits pseudo-Voigt bands from places a person drew, each number with its error.

use eventfull_curve::{Band, Caution, Estimate, Fit, FitSettings, FittedBand, Noise, Role, fit_bands};
use eventfull_module_api::SettingsGroupOwned;
use eventfull_step_api::{
    DrawnAs, DrawnOwned, FigureOwned, FindingsOwned, OutputColumnOwned, OutputOwned, PlanOwned, Relation, RequestOwned, Rows, StepInfoOwned,
};
use eventfull_table_api::{
    BandOwned, BlockOwned, DrawnBand, DrawnBands, DrawnBandsOwned, JobErrorOwned, Measure, NoteLevel, NoteOwned, Place,
};
use shrink_wrap::prelude::*;

use crate::baseline::{ACROSS, COUNTS, curve_input, output, refused};
use crate::host::{Curve, Made, Stopped, block, numbers, run};
use crate::module::{Module, Work, settings, value, wrong};

const GROUP: &str = "org.example.steps.bands";
/// The rows of the smooth curve.
const SMOOTH: u32 = 500;

/// Where the fit of bands starts.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Default))]
pub struct BandSettings<'i> {
    /// The bands, as they were drawn.
    pub start: DrawnBands<'i>,
}

pub struct Bands;

/// A band as the curve is made of it: place, width, height, share of the Lorentz shape.
type Shape = [f64; 4];

/// A fitted band as the contract gives it.
fn band(fitted: &FittedBand) -> BandOwned {
    let of = |role| measure(fitted.get(role).expect("each band has a centre and a height"));
    BandOwned {
        across: ACROSS,
        of: COUNTS,
        name: String::new(),
        place: of(Role::Centre),
        width: measure(fitted.full_width),
        height: of(Role::Height),
        area: measure(fitted.area),
    }
}

fn measure(estimate: Estimate) -> Measure {
    Measure { value: estimate.value, error: estimate.error }
}

/// What the fit gives of the band at `at` beside its size, `place` its place among the bands that were drawn.
fn figures(fit: &Fit, at: usize, place: u16) -> Vec<FigureOwned> {
    let named = [
        ("Lorentz share", fit.bands[at].get(Role::LorentzShare)),
        ("Height over the first", fit.height_ratio(at, 0).filter(|_| at > 0)),
        ("Area over the first", fit.area_ratio(at, 0).filter(|_| at > 0)),
    ];
    let known = named.into_iter().filter_map(|(name, estimate)| Some((name, estimate?)));
    known
        .map(|(name, estimate)| FigureOwned {
            name: name.to_owned(),
            unit: String::new(),
            place: Place::Band(place),
            number: measure(estimate),
        })
        .collect()
}

fn note(level: NoteLevel, place: Place, text: String) -> NoteOwned {
    NoteOwned { level, place, text }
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
            about: "Fits a sum of pseudo-Voigt bands. The baseline must be taken away before.".to_owned(),
            menu: "Bands".to_owned(),
            settings: vec![GROUP.to_owned()],
            inputs: vec![curve_input()],
            drawn: vec![DrawnOwned {
                group: GROUP.to_owned(),
                field: "start".to_owned(),
                shape: DrawnAs::Bands,
                items_max: eventfull_curve::BANDS_MAX as u16,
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
            column: numbers("shift", &across.unit, eventfull_table_api::Role::Independent),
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
        let curve = eventfull_curve::Curve::new(across, counts).map_err(|e| refused(e, GROUP, "start"))?;
        let (low, high) = (across[0], across[across.len() - 1]);
        let is_in = |drawn: &&DrawnBand| (low..=high).contains(&drawn.place);
        let start = settings.start.bands.iter().filter(is_in).map(|drawn| {
            let nearest = || curve.present().min_by(|a, b| (a.1 - drawn.place).abs().total_cmp(&(b.1 - drawn.place).abs()));
            let height = drawn.height.or_else(|| Some(nearest()?.2)).unwrap_or(0.0);
            Band::pseudo_voigt(height, drawn.place, drawn.width, 0.5)
        });
        let fit = FitSettings::new(start.collect()).and_then(|settings| fit_bands(&curve, &settings, Noise::FromResiduals));
        let fit = fit.map_err(|e| refused(e, GROUP, "start"))?;

        let mut findings = FindingsOwned::default();
        let mut fitted = fit.bands.iter().enumerate();
        for (drawn, place) in settings.start.bands.iter().zip(0_u16..) {
            if let Some((at, found)) = is_in(&drawn).then(|| fitted.next()).flatten() {
                findings.bands.push(band(found));
                findings.figures.extend(figures(&fit, at, place));
            } else {
                findings.bands.push(as_drawn(drawn));
                let text = "The band lies outside the curve and was not fitted.".to_owned();
                findings.notes.push(note(NoteLevel::Failed, Place::Band(place), text));
            }
        }
        for caution in &fit.cautions {
            let level = if *caution == Caution::NoiseFromData {
                NoteLevel::Told
            } else {
                NoteLevel::Doubtful
            };
            findings.notes.push(note(level, Place::All, caution.to_string()));
        }
        let smooth: Vec<f64> = (0..SMOOTH).map(|n| low + (high - low) * f64::from(n) / f64::from(SMOOTH - 1)).collect();
        let mut sum = vec![0.0; smooth.len()];
        for band in &fit.bands {
            sum.iter_mut().zip(band.at(&smooth)).for_each(|(sum, band)| *sum += band);
        }
        let left = fit.residuals.chunks(1000).map(|left| block(0, [left]));
        Ok((left.chain([block(1, [smooth.as_slice(), sum.as_slice()])]).collect(), findings))
    }
}

/// A pseudo-Voigt band at `x`, written out here so that the fit is held against numbers of its own.
fn pseudo_voigt([place, width, height, share]: Shape, x: f64) -> f64 {
    let u = (x - place) / width;
    height * (share / (1.0 + 4.0 * u * u) + (1.0 - share) * (-4.0 * core::f64::consts::LN_2 * u * u).exp())
}

/// Its area.
fn area([_, width, height, share]: Shape) -> f64 {
    let gauss = (core::f64::consts::PI / core::f64::consts::LN_2).sqrt() / 2.0;
    width * height * (share * core::f64::consts::FRAC_PI_2 + (1.0 - share) * gauss)
}

/// Two bands that overlap, with a made ripple of ±1 in place of noise.
fn two_bands() -> (Curve, [Shape; 2]) {
    let truth = [[1350.0, 60.0, 100.0, 0.4], [1420.0, 40.0, 160.0, 0.7]];
    let across: Vec<f64> = (0..600).map(|n| 1200.0 + 0.7 * f64::from(n)).collect();
    // steps of the golden ratio: spread evenly, and nothing a band could follow
    let ripple = (0..600).map(|n| 2.0 * (f64::from(n) * 0.618_033_988_749_894_9).fract() - 1.0);
    let counts = across
        .iter()
        .zip(ripple)
        .map(|(x, ripple)| truth.iter().map(|band| pseudo_voigt(*band, *x)).sum::<f64>() + ripple)
        .collect();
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
    let holds = |found: Measure, truth: f64| {
        let error = found.error.expect("an error");
        assert!(error > 0.0 && error < 0.2 * truth, "{found:?} of {truth}");
        assert!((found.value - truth).abs() < 4.0 * error, "{found:?} is not {truth}");
    };
    for (band, truth) in made.findings.bands.iter().zip(truth) {
        holds(band.place, truth[0]);
        holds(band.width, truth[1]);
        holds(band.height, truth[2]);
        holds(band.area, area(truth));
    }
    let figures = &made.findings.figures;
    assert_eq!(figures.iter().map(|figure| figure.place).collect::<Vec<_>>(), [0, 1, 1, 1].map(Place::Band));
    for (figure, truth) in figures.iter().zip([0.4, 0.7, 1.6, area(truth[1]) / area(truth[0])]) {
        holds(figure.number, truth);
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
    let notes: Vec<_> = made.findings.notes.iter().map(|note| (note.level, note.place)).collect();
    assert_eq!(notes, [(NoteLevel::Failed, Place::Band(1)), (NoteLevel::Told, Place::All)]);
    assert_eq!(made.findings.figures[1].place, Place::Band(2), "a figure names the band as it was drawn");
}

#[test]
fn a_fit_is_the_same_each_time() {
    let (mut curve, _) = two_bands();
    let settings = drawn(&[(1340.0, 50.0), (1425.0, 50.0)]);
    let first = fitted(&curve, &settings).expect("runs");
    curve.rows = 13;
    assert_eq!(fitted(&curve, &settings).expect("runs"), first);
}
