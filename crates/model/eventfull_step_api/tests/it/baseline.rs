//! A baseline by `eventfull_curve`: a polynomial through what lies outside a drawn mask.

use eventfull_curve::{BaselineSettings as Method, CurveError, remove_baseline};
use eventfull_module_api::SettingsGroupOwned;
use eventfull_step_api::{
    DrawnAs, DrawnOwned, FindingsOwned, InputInfoOwned, KindNeeded, NeedOwned, OutputColumnOwned, OutputOwned, PlanOwned, Relation,
    RequestOwned, RoleNeeded, Rows, StepInfoOwned,
};
use eventfull_table_api::{
    BlockOwned, ColumnAt, DrawnRegions, DrawnRegionsOwned, JobErrorOwned, NoteLevel, NoteOwned, Place, Region, Role,
};
use shrink_wrap::prelude::*;

use crate::host::{Curve, Made, Stopped, block, numbers, run};
use crate::module::{Module, Work, settings, value, wrong};

const GROUP: &str = "org.example.steps.baseline";
/// The column across, and the one a step works on.
pub const ACROSS: ColumnAt = ColumnAt { table: 0, column: 0 };
pub const COUNTS: ColumnAt = ColumnAt { table: 0, column: 1 };

/// How a baseline is laid.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Default))]
pub struct BaselineSettings<'i> {
    /// The degree of the polynomial.
    pub degree: u8,
    /// Where bands are: the baseline does not follow the curve there.
    pub mask: DrawnRegions<'i>,
}

pub struct Baseline;

/// What a table with an axis across needs to be a curve.
pub fn curve_input() -> InputInfoOwned {
    let need = |label: &str, role| NeedOwned {
        label: label.to_owned(),
        kind: KindNeeded::Number,
        role,
        columns_min: 1,
        columns_max: 1,
    };
    InputInfoOwned {
        label: "Curve".to_owned(),
        tables_min: 1,
        tables_max: 1,
        needs: vec![need("Across", RoleNeeded::Independent), need("Counts", RoleNeeded::Measured)],
    }
}

/// A column that comes out, in the unit of the counts.
pub fn output(name: &str, relation: Relation) -> OutputColumnOwned {
    OutputColumnOwned { column: numbers(name, "", Role::Measured), relation }
}

/// Why a curve or the setting `field` is refused, as the contract says it.
pub fn refused(e: CurveError, group: &str, field: &str) -> JobErrorOwned {
    let reason = format!("The step cannot work on this: {e}.");
    match e {
        CurveError::NotFinite { .. } | CurveError::NotRising { .. } => JobErrorOwned::Unfit { place: Place::Column(ACROSS), reason },
        CurveError::TooMany { what: "points", .. } => JobErrorOwned::TooLarge { reason },
        _ => wrong(group, field, &reason),
    }
}

/// The method with its settings, the mask among them.
fn method(settings: &BaselineSettingsOwned) -> Result<Method, JobErrorOwned> {
    let method = Method::polynomial(usize::from(settings.degree)).map_err(|e| refused(e, GROUP, "degree"))?;
    let masks = settings.mask.regions.iter();
    masks
        .map(|region| eventfull_curve::Region::new(region.from, region.to))
        .try_fold(method, |method, region| method.without(region?))
        .map_err(|e| refused(e, GROUP, "mask"))
}

impl Work for Baseline {
    fn info(&self) -> StepInfoOwned {
        StepInfoOwned {
            id: "baseline".to_owned(),
            label: "Baseline under a mask".to_owned(),
            about: "Takes away a polynomial through what lies outside the mask. A band without a mask pulls it up.".to_owned(),
            menu: "Baseline".to_owned(),
            settings: vec![GROUP.to_owned()],
            inputs: vec![curve_input()],
            drawn: vec![DrawnOwned {
                group: GROUP.to_owned(),
                field: "mask".to_owned(),
                shape: DrawnAs::Regions,
                items_max: eventfull_curve::MASKS_MAX as u16,
                input: 0,
                across: 0,
            }],
        }
    }

    fn group(&self) -> SettingsGroupOwned {
        let initial = BaselineSettingsOwned { degree: 1, mask: DrawnRegionsOwned::default() };
        SettingsGroupOwned {
            id: GROUP.to_owned(),
            label: "Baseline".to_owned(),
            model: vec![0],
            initial: initial.to_ww_bytes_owned().expect("encodes"),
        }
    }

    fn plan(&self, request: &RequestOwned) -> Result<PlanOwned, JobErrorOwned> {
        let settings: BaselineSettingsOwned = settings(request, GROUP)?;
        let unit = &request.tables[0].columns[0].column.unit;
        settings
            .mask
            .check(unit)
            .map_err(|e| wrong(GROUP, "mask", &format!("The mask does not fit the curve: {e}.")))?;
        method(&settings)?;
        Ok(PlanOwned {
            tables: vec![OutputOwned {
                name: "Baseline".to_owned(),
                rows: Rows::Of { table: 0 },
                columns: vec![
                    output("baseline", Relation::TakenFrom(COUNTS)),
                    output("corrected", Relation::Replaces(COUNTS)),
                ],
                conditions: Vec::new(),
            }],
            notes: Vec::new(),
        })
    }

    fn run(&self, request: &RequestOwned, columns: &[Vec<f64>]) -> Result<(Vec<BlockOwned>, FindingsOwned), JobErrorOwned> {
        let settings: BaselineSettingsOwned = settings(request, GROUP)?;
        let [across, counts] = columns else {
            unreachable!("the request was checked")
        };
        let curve = eventfull_curve::Curve::new(across, counts).map_err(|e| refused(e, GROUP, "mask"))?;
        let missing = curve.len() - curve.present().count();
        let made = remove_baseline(&curve, &method(&settings)?).map_err(|e| refused(e, GROUP, "mask"))?;
        let blocks = made.removed.chunks(64).zip(made.y.chunks(64)).map(|(base, rest)| block(0, [base, rest])).collect();
        let mut findings = FindingsOwned::default();
        if missing > 0 {
            findings.notes.push(NoteOwned {
                level: NoteLevel::Told,
                place: Place::All,
                text: format!("{missing} rows without a number were not used."),
            });
        }
        Ok((blocks, findings))
    }
}

/// A band on a slope: the slope at each place, and the band.
fn band_on_slope() -> (Curve, Vec<f64>, Vec<f64>) {
    let across: Vec<f64> = (0..400).map(|n| 1200.0 + f64::from(n)).collect();
    let slope: Vec<f64> = across.iter().map(|x| 300.0 - 0.1 * (x - 1200.0)).collect();
    let band: Vec<f64> = across.iter().map(|x| 80.0 * (-((x - 1350.0) / 12.0).powi(2)).exp()).collect();
    let counts = slope.iter().zip(&band).map(|(a, b)| a + b).collect();
    (Curve::new(across, counts), slope, band)
}

fn masked(unit: &str, regions: Vec<Region>) -> BaselineSettingsOwned {
    BaselineSettingsOwned {
        degree: 1,
        mask: DrawnRegionsOwned { unit: unit.to_owned(), regions },
    }
}

fn laid(curve: &Curve, settings: &BaselineSettingsOwned) -> Result<Made, Stopped> {
    let module = Module::new();
    let made = run(&module, &Baseline.info(), &curve.request("baseline", vec![value(GROUP, settings)]), curve);
    assert_eq!(module.running(), 0, "no job is left behind");
    made
}

/// The largest distance between two columns.
fn apart(a: &[f64], b: &[f64]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter().zip(b).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max)
}

const BAND: Region = Region { from: 1280.0, to: 1420.0 };

#[test]
fn a_drawn_mask_keeps_the_band_out_of_the_baseline() {
    let (curve, slope, band) = band_on_slope();
    let made = laid(&curve, &masked("1/cm", vec![BAND])).expect("runs");
    let [columns] = made.tables.as_slice() else { panic!("one table") };
    assert!(apart(&columns[0], &slope) < 1e-6, "the baseline is the slope");
    assert!(apart(&columns[1], &band) < 1e-6, "the band is left");

    let without = laid(&curve, &masked("", vec![])).expect("runs without a mask too");
    assert!(apart(&without.tables[0][0], &slope) > 1.0, "the band pulls the baseline up");
}

#[test]
fn the_result_does_not_depend_on_how_the_rows_are_cut() {
    let (mut curve, ..) = band_on_slope();
    let settings = masked("1/cm", vec![BAND]);
    let whole = laid(&curve, &settings).expect("runs");
    for rows in [1, 7, 400] {
        curve.rows = rows;
        assert_eq!(laid(&curve, &settings).expect("runs"), whole, "blocks of {rows} rows");
    }
}

#[test]
fn rows_without_a_number_stay_and_are_told() {
    let (mut curve, slope, _) = band_on_slope();
    curve.counts[3] = f64::NAN;
    let made = laid(&curve, &masked("1/cm", vec![BAND])).expect("runs");
    assert!(apart(&made.tables[0][0], &slope) < 1e-6);
    assert!(made.tables[0][1][3].is_nan(), "a missing count stays missing");
    assert_eq!(made.findings.notes[0].text, "1 rows without a number were not used.");
}

#[test]
fn a_mask_of_another_axis_is_refused_by_its_setting() {
    let (curve, ..) = band_on_slope();
    let refused = |settings: &BaselineSettingsOwned| match laid(&curve, settings) {
        Err(Stopped::Refused(JobErrorOwned::Setting { group, field, .. })) => (group, field),
        other => panic!("not refused: {other:?}"),
    };
    let mask = (GROUP.to_owned(), "mask".to_owned());
    assert_eq!(refused(&masked("nm", vec![BAND])), mask, "drawn over a wavelength");
    assert_eq!(refused(&masked("1/cm", vec![Region { from: 2.0, to: 1.0 }])), mask);
    assert_eq!(refused(&masked("1/cm", vec![Region { from: 0.0, to: 1e6 }])), mask, "nothing is left");
    assert_eq!(refused(&BaselineSettingsOwned { degree: 13, ..masked("1/cm", vec![]) }).1, "degree");
}

#[test]
fn a_curve_that_does_not_rise_is_refused_by_its_column() {
    let (mut curve, ..) = band_on_slope();
    curve.across.swap(7, 8);
    let Err(Stopped::Refused(JobErrorOwned::Unfit { place, reason })) = laid(&curve, &masked("1/cm", vec![BAND])) else {
        panic!("not refused")
    };
    assert_eq!(place, Place::Column(ACROSS));
    assert!(reason.contains("row 8"), "{reason}");
}
