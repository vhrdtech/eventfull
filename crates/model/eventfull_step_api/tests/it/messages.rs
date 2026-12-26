//! Requests, plans and findings that are wrong, each in one way.

use eventfull_module_api::GroupValueOwned;
use eventfull_step_api::{
    BANDS_MAX, FIGURES_MAX, FigureOwned, FindingsOwned, LIMITS_MAX, LimitOwned, MARKS_MAX, OutputColumnOwned, OutputOwned, PlanOwned,
    Relation, RequestOwned, Rows,
};
use eventfull_table_api::{
    BandOwned, Breach, ColumnAt, ConditionOwned, ConditionValueOwned, KindOwned, MarkAt, MarkOwned, Measure, NoteLevel, NoteOwned, Place,
    ROWS_MAX, Region, Role, Stored, What,
};
use exact_units::Ppm;

use crate::baseline::{Baseline, output};
use crate::host::{Curve, numbers};
use crate::module::Work;

const COUNTS: ColumnAt = ColumnAt { table: 0, column: 1 };

fn request() -> RequestOwned {
    let settings = Baseline.info().settings.into_iter().map(|group| GroupValueOwned { group, value: vec![] }).collect();
    let mut request = Curve::new(vec![0.0; 10], vec![0.0; 10]).request("baseline", settings);
    let laser = ConditionValueOwned::Number { value: 532.0, unit: "nm".to_owned() };
    request.tables[0].conditions.push(ConditionOwned { name: "Laser".to_owned(), value: laser });
    request
}

fn asked(change: impl FnOnce(&mut RequestOwned)) -> Result<(), Breach> {
    let mut request = request();
    change(&mut request);
    request.check(&Baseline.info())
}

#[test]
fn a_request_has_what_the_step_needs() {
    assert_eq!(asked(|_| {}), Ok(()));
    assert_eq!(asked(|r| r.tables.clear()), Err(Breach::TooFew(What::Table)));
    assert_eq!(
        asked(|r| r.tables.push(r.tables[0].clone())),
        Err(Breach::TooMany { what: What::Table, has: 2, max: 1 })
    );
    assert_eq!(asked(|r| r.tables[0].input = 1), Err(Breach::NoPlace(What::Table)));
    assert_eq!(asked(|r| drop(r.tables[0].columns.pop())), Err(Breach::TooFew(What::Column)));
    assert_eq!(asked(|r| r.tables[0].columns.reverse()), Err(Breach::Unfit(What::Column)));
    assert_eq!(asked(|r| r.tables[0].columns[1].need = 2), Err(Breach::NoPlace(What::Column)));
    let count = KindOwned::Number { stored: Stored::U16 };
    assert_eq!(
        asked(|r| r.tables[0].columns[1].column.kind = count),
        Err(Breach::Unfit(What::Column)),
        "numbers come as F64"
    );
    assert_eq!(asked(|r| r.tables[0].columns[1].column.name = "shift".to_owned()), Err(Breach::Twice(What::Column)));
    let rows = Breach::TooMany { what: What::Row, has: ROWS_MAX + 1, max: ROWS_MAX };
    assert_eq!(asked(|r| r.tables[0].rows = ROWS_MAX + 1), Err(rows));
    assert_eq!(asked(|r| r.settings.clear()), Err(Breach::Unfit(What::Setting)));
    assert_eq!(asked(|r| r.settings[0].group = "org.example.other".to_owned()), Err(Breach::NoPlace(What::Setting)));
}

fn planned(rows: Rows, columns: Vec<OutputColumnOwned>) -> PlanOwned {
    let table = OutputOwned { name: "Result".to_owned(), rows, columns, conditions: Vec::new() };
    PlanOwned { tables: vec![table], notes: Vec::new() }
}

fn relation(rows: Rows, relation: Relation) -> Result<(), Breach> {
    planned(rows, vec![output("result", relation)]).check(&request())
}

#[test]
fn a_relation_needs_rows_it_can_be_drawn_over() {
    let (same, own) = (Rows::Of { table: 0 }, Rows::Own { rows: None });
    let unfit = Err(Breach::Unfit(What::Column));
    assert_eq!(relation(same, Relation::TakenFrom(COUNTS)), Ok(()));
    assert_eq!(relation(own, Relation::TakenFrom(COUNTS)), unfit, "row by row only");
    assert_eq!(relation(same, Relation::Over(COUNTS)), Ok(()));
    assert_eq!(relation(own, Relation::Over(COUNTS)), unfit, "along nothing");
    assert_eq!(relation(own, Relation::Replaces(COUNTS)), Ok(()), "a curve that was cut");
    assert_eq!(relation(same, Relation::Over(ColumnAt { table: 0, column: 0 })), unfit, "counts are not a shift");
    assert_eq!(
        relation(same, Relation::Replaces(ColumnAt { table: 0, column: 2 })),
        Err(Breach::NoPlace(What::Column))
    );
    assert_eq!(relation(Rows::Of { table: 1 }, Relation::New), Err(Breach::NoPlace(What::Row)));
    assert_eq!(relation(Rows::Unknown(9), Relation::New), Err(Breach::Newer(What::Row)));
    assert_eq!(relation(same, Relation::Unknown(9)), Err(Breach::Newer(What::Column)));

    let along = OutputColumnOwned {
        column: numbers("shift", "1/cm", Role::Independent),
        relation: Relation::New,
    };
    assert_eq!(planned(own, vec![along, output("fit", Relation::Over(COUNTS))]).check(&request()), Ok(()));
    let twice = vec![output("a", Relation::Replaces(COUNTS)), output("b", Relation::Replaces(COUNTS))];
    assert_eq!(planned(same, twice).check(&request()), Err(Breach::Twice(What::Column)));
}

fn found(change: impl FnOnce(&mut FindingsOwned)) -> Result<(), Breach> {
    let across = ColumnAt { table: 0, column: 0 };
    let one = Measure { value: 1.0, error: Some(0.1) };
    let band = BandOwned {
        across,
        of: COUNTS,
        name: "G".to_owned(),
        place: one,
        width: one,
        height: one,
        area: one,
    };
    let mark = MarkOwned { across, name: "Spike".to_owned(), at: MarkAt::Point(3.0) };
    let note = NoteOwned {
        level: NoteLevel::Doubtful,
        place: Place::Band(0),
        text: "It is broad.".to_owned(),
    };
    let figure = FigureOwned {
        name: "Period".to_owned(),
        unit: "1/cm".to_owned(),
        place: Place::Band(0),
        number: one,
    };
    let mut findings = FindingsOwned {
        bands: vec![band],
        marks: vec![mark],
        figures: vec![figure],
        limits: vec![LimitOwned {
            name: "Height at 1590 1/cm".to_owned(),
            unit: "counts".to_owned(),
            place: Place::Table(0),
            at_most: 12.5,
            confidence: Ppm::new(950_000),
        }],
        notes: vec![note],
    };
    change(&mut findings);
    findings.check(&request(), &planned(Rows::Of { table: 0 }, vec![output("result", Relation::New)]))
}

#[test]
fn findings_are_of_what_went_in() {
    assert_eq!(found(|_| {}), Ok(()));
    let number = Err(Breach::Number(What::Band));
    assert_eq!(found(|f| f.bands[0].place.value = f64::NAN), number);
    assert_eq!(found(|f| f.bands[0].area.error = Some(-1.0)), number);
    assert_eq!(found(|f| f.bands[0].width.value = -1.0), number);
    assert_eq!(found(|f| f.bands[0].of.table = 1), Err(Breach::NoPlace(What::Band)));
    assert_eq!(found(|f| f.bands[0].name = "\n".to_owned()), Err(Breach::Text(What::Band)));
    assert_eq!(found(|f| f.bands[0].name.clear()), Ok(()), "a band needs no name");
    assert_eq!(found(|f| f.marks[0].name.clear()), Err(Breach::Text(What::Mark)));
    let turned = MarkAt::Region(Region { from: 2.0, to: 1.0 });
    assert_eq!(found(|f| f.marks[0].at = turned), Err(Breach::Number(What::Mark)));
    assert_eq!(found(|f| f.notes[0].place = Place::Band(1)), Err(Breach::NoPlace(What::Note)));
    assert_eq!(
        found(|f| f.notes[0].place = Place::Column(ColumnAt { table: 0, column: 1 })),
        Err(Breach::NoPlace(What::Note))
    );
}

#[test]
fn a_figure_has_a_name_and_is_about_what_is_there() {
    assert_eq!(found(|f| f.figures[0].unit.clear()), Ok(()), "a ratio has no unit");
    assert_eq!(found(|f| f.figures[0].name.clear()), Err(Breach::Text(What::Figure)));
    assert_eq!(found(|f| f.figures[0].unit = "\n".to_owned()), Err(Breach::Text(What::Unit)));
    assert_eq!(found(|f| f.figures[0].place = Place::Band(1)), Err(Breach::NoPlace(What::Figure)));
    assert_eq!(found(|f| f.figures[0].place = Place::Unknown(9)), Err(Breach::Newer(What::Figure)));
    assert_eq!(found(|f| f.figures[0].number.value = f64::INFINITY), Err(Breach::Number(What::Figure)));
}

#[test]
fn a_limit_is_a_number_with_a_confidence_that_is_not_all() {
    assert_eq!(found(|f| f.limits[0].name.clear()), Err(Breach::Text(What::Limit)));
    assert_eq!(found(|f| f.limits[0].unit.clear()), Ok(()));
    assert_eq!(found(|f| f.limits[0].place = Place::Band(1)), Err(Breach::NoPlace(What::Limit)));
    let number = Err(Breach::Number(What::Limit));
    assert_eq!(found(|f| f.limits[0].at_most = f64::NAN), number);
    for confidence in [0, 1_000_000, u32::MAX] {
        assert_eq!(found(|f| f.limits[0].confidence = Ppm::new(confidence)), number, "{confidence}");
    }
}

#[test]
fn the_number_of_findings_is_bounded() {
    let bands = Breach::TooMany {
        what: What::Band,
        has: BANDS_MAX as u64 + 1,
        max: BANDS_MAX as u64,
    };
    assert_eq!(found(|f| f.bands = vec![f.bands[0].clone(); BANDS_MAX + 1]), Err(bands));
    let marks = Breach::TooMany {
        what: What::Mark,
        has: MARKS_MAX as u64 + 1,
        max: MARKS_MAX as u64,
    };
    assert_eq!(found(|f| f.marks = vec![f.marks[0].clone(); MARKS_MAX + 1]), Err(marks));
    let figures = Breach::TooMany {
        what: What::Figure,
        has: FIGURES_MAX as u64 + 1,
        max: FIGURES_MAX as u64,
    };
    assert_eq!(found(|f| f.figures = vec![f.figures[0].clone(); FIGURES_MAX + 1]), Err(figures));
    let limits = Breach::TooMany {
        what: What::Limit,
        has: LIMITS_MAX as u64 + 1,
        max: LIMITS_MAX as u64,
    };
    assert_eq!(found(|f| f.limits = vec![f.limits[0].clone(); LIMITS_MAX + 1]), Err(limits));
}
