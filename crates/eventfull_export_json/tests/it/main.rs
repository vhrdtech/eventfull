//! JSON, read back by another implementation.
//!
//! `UPDATE_SNAPSHOTS=1` writes the golden files from what the export gives.

#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use std::path::Path;

use eventfull_export_host::{Cell, Order};
use eventfull_export_json::Json;
use eventfull_export_module::api::{FactOwned, Kind, LossKind, LossOwned, Place, ScalarOwned};
use eventfull_export_module::settings::{Group, OriginSettings, TimeForm, Units, ValueSettings};
use eventfull_export_module::{Module, losses};
use eventfull_export_testkit::{Table, check, column, every_kind, fact, order, text, with};
use serde_json::{Value, json};

fn module() -> Module {
    Module::new("tech.vhrd.json", "JSON", "1.0.0", "MIT").format(Json)
}

/// A file with the default settings.
fn plain() -> Order {
    order(&module(), "json", "Test")
}

/// A file with the settings `group`.
fn set(group: &impl Group) -> Order {
    with(plain(), group)
}

/// Compares `got` with the golden file `name`.
fn golden(name: &str, got: &str) {
    eventfull_export_testkit::golden(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name), got.as_bytes());
}

/// `source` written and read by `serde_json`.
fn read(order: &Order, source: Table<'_>) -> Value {
    serde_json::from_str(&text(&module(), order, source)).unwrap()
}

/// The values of a column of `kind` that holds `cells`, read back.
fn column_of(kind: Kind, cells: &[Cell<'_>]) -> Vec<Value> {
    let rows = cells.iter().map(|cell| vec![*cell]).collect();
    let read = read(&plain(), Table::new(vec![column("Value", "", kind)], rows));
    read["rows"].as_array().unwrap().iter().map(|row| row[0].clone()).collect()
}

fn part(part: u16) -> Place {
    Place::Part { track: 0, part }
}

#[test]
fn every_kind_with_the_defaults() {
    golden("default.json", &text(&module(), &plain(), every_kind()));
}

#[test]
fn dates_and_rounded_numbers_without_facts() {
    let values = ValueSettings { units: Units::None, time: TimeForm::Absolute, decimals: Some(3) };
    let order = with(set(&values), &OriginSettings { facts: false });
    golden("dates.json", &text(&module(), &order, every_kind()));
}

#[test]
fn every_value_reads_back() {
    let read = read(&plain(), every_kind());
    let third = 1.0 / 3.0;
    let rows = json!([
        [0, 1, 3.3, 11.71875, -60.1, 0.1, true, "plain", "0aff"],
        [
            0.250_001,
            u64::MAX,
            -12_345_678_901_234.568,
            third,
            "-inf",
            5e-324,
            false,
            "=SUM(A1;\"B, C\")\nnext",
            ""
        ],
        [1, "n/a", "n/a", "n/a", "n/a", "n/a", "n/a", "n/a", "n/a"],
        [null, null, null, null, "NaN", -0.0, null, "n/a", null],
        [null, null, null, null, null, null, null, "", null],
    ]);
    assert_eq!(read["rows"], rows);
    assert!(read["rows"][3][5].as_f64().unwrap().is_sign_negative(), "a negative zero keeps its sign");
    assert_eq!(read["title"], "Test");
    let facts = json!([
        {"name": "Project", "value": "Bench\nrun", "unit": ""},
        {"name": "Rate", "value": 48_000, "unit": "Hz"},
        {"name": "Averaged", "value": true, "unit": ""},
        {"name": "Date", "value": "n/a", "unit": ""},
        {"name": "Span from", "value": 0.5, "unit": "s"},
    ]);
    assert_eq!(read["facts"], facts);
}

#[test]
fn the_columns_say_what_they_hold() {
    let read = read(&plain(), every_kind());
    let columns = read["columns"].as_array().unwrap();
    let kinds: Vec<&str> = columns.iter().map(|column| column["kind"].as_str().unwrap()).collect();
    let all = [
        "time",
        "integer",
        "decimal",
        "ratio",
        "float32",
        "float64",
        "boolean",
        "text",
        "hexadecimal",
    ];
    assert_eq!(kinds, all);
    let voltage = json!({
        "name": "Voltage",
        "unit": "V",
        "description": "The Voltage.",
        "kind": "decimal",
        "not_recorded": "n/a",
    });
    assert_eq!(columns[2], voltage);
    assert_eq!(columns[0]["unit"], "s", "a time's unit follows from how it is written");
}

#[test]
fn integers_keep_every_digit() {
    let cells = [u64::MAX, (1 << 53) + 1].map(|n| Cell::Int(n.into()));
    let kind = Kind::Int { min: i128::MIN, max: i128::MAX };
    assert_eq!(column_of(kind, &cells), [json!(u64::MAX), json!(9_007_199_254_740_993_u64)]);
    assert_eq!(column_of(kind, &[Cell::Int(i64::MIN.into())]), [json!(i64::MIN)]);
    // a number wider than the reader's own is compared as it stands in the file
    let table = Table::new(vec![column("N", "", kind)], vec![vec![Cell::Int(i128::MIN)]]);
    let written = text(&module(), &plain(), table);
    assert!(written.ends_with("\"rows\": [\n[-170141183460469231731687303715884105728]\n]\n}\n"), "{written}");
}

#[test]
fn floats_read_back_bit_for_bit() {
    let doubles = [f64::MIN, f64::MAX, f64::MIN_POSITIVE, 5e-324, 0.1, -1e-5, 1e16, 1.0 / 3.0];
    let read = column_of(Kind::F64, &doubles.map(Cell::F64));
    for (want, got) in doubles.iter().zip(&read) {
        assert_eq!(got.as_f64().unwrap().to_bits(), want.to_bits(), "{want} became {got}");
    }
    let singles = [f32::MIN, f32::MAX, f32::from_bits(1), 0.1, -60.1];
    let read = column_of(Kind::F32, &singles.map(Cell::F32));
    for (want, got) in singles.iter().zip(&read) {
        let got: f32 = got.to_string().parse().unwrap();
        assert_eq!(got.to_bits(), want.to_bits(), "{want} became {got}");
    }
}

#[test]
fn texts_read_back_with_every_character() {
    let texts = ["\"\\/\u{0}\u{1f}\u{7f}\r\n\t", "\u{2028}🦀e\u{301}", "null", ""];
    assert_eq!(column_of(Kind::Text { chars_max: None }, &texts.map(Cell::Text)), texts.map(Value::from));
}

#[test]
fn a_table_without_rows_is_whole() {
    let mut empty = Table::new(vec![column("N", "", Kind::Bool)], vec![]);
    empty.track.facts.clear();
    let read = read(&plain(), empty);
    assert_eq!((&read["facts"], &read["rows"]), (&json!([]), &json!([])));
}

#[test]
fn the_facts_of_the_export_stand_first_with_dates() {
    let mut order = plain();
    order.facts = vec![fact("Recorded", ScalarOwned::Time(1_763_200_000_250_000_000), "")];
    let read = read(&order, every_kind());
    let recorded = json!({"name": "Recorded", "value": "2025-11-15T09:46:40.25Z", "unit": "UTC"});
    assert_eq!((&read["facts"][0], &read["facts"][1]["name"]), (&recorded, &json!("Project")));
}

#[test]
fn what_is_not_exact_is_said_before() {
    let said = |order: &Order| -> Vec<LossOwned> { check(&module(), order, every_kind()).unwrap().losses };
    let by_default = said(&plain());
    let places: Vec<(Place, LossKind)> = by_default.iter().map(|loss| (loss.place, loss.kind)).collect();
    let want = [
        (part(1), LossKind::ReadRounded),
        (part(2), LossKind::ReadRounded),
        (part(3), LossKind::Rounded),
        (part(4), LossKind::AsText),
        (part(5), LossKind::AsText),
    ];
    assert_eq!(places, want);
    assert_eq!(by_default[0], losses::read_rounded(part(1)));
    let ticks = said(&set(&ValueSettings { time: TimeForm::Ticks, ..ValueSettings::default() }));
    assert_eq!(ticks[0], losses::read_rounded(part(0)), "ticks have 64 bits");
}

#[test]
fn whole_numbers_are_exact_up_to_two_to_the_53() {
    let said = |max| {
        let columns = vec![column("N", "", Kind::Int { min: 0, max })];
        check(&module(), &plain(), Table::new(columns, vec![])).unwrap().losses
    };
    assert_eq!(said((1 << 53) - 1), []);
    assert_eq!(said(1 << 53), [losses::read_rounded(part(0))]);
}

#[test]
fn facts_that_are_no_number_or_too_long_are_said() {
    let odd = |order: &Order, facts: Vec<FactOwned>| {
        let mut table = Table::new(vec![column("N", "", Kind::Bool)], vec![]);
        table.track.facts = facts;
        check(&module(), order, table).unwrap().losses
    };
    let facts = vec![
        fact("Mean", ScalarOwned::F64(f64::NAN), ""),
        fact("Count", ScalarOwned::Int(i128::MAX), ""),
    ];
    let place = Place::Track(0);
    assert_eq!(odd(&plain(), facts.clone()), [losses::read_rounded(place), losses::not_finite_as_text(place)]);
    assert!(odd(&set(&OriginSettings { facts: false }), facts).is_empty(), "a fact left out loses nothing");
}

#[test]
fn a_rounded_number_can_still_be_too_long_to_read() {
    let rounded = set(&ValueSettings { decimals: Some(3), ..ValueSettings::default() });
    let said = |digits_max| {
        let columns = vec![column("N", "", Kind::Decimal { digits_max })];
        let losses = check(&module(), &rounded, Table::new(columns, vec![])).unwrap().losses;
        losses.iter().map(|loss| (loss.place, loss.kind)).collect::<Vec<_>>()
    };
    assert_eq!(said(15), [(part(0), LossKind::Rounded)]);
    assert_eq!(said(16), [(part(0), LossKind::Rounded), (part(0), LossKind::ReadRounded)]);
}

#[test]
fn a_fact_that_is_not_exact_is_said() {
    let said = |order: &Order, value: ScalarOwned| {
        let mut table = Table::new(vec![column("N", "", Kind::Bool)], vec![]);
        table.track.facts = vec![fact("Fact", value, "")];
        let losses = check(&module(), order, table).unwrap().losses;
        losses.iter().map(|loss| (loss.place, loss.kind)).collect::<Vec<_>>()
    };
    let of_track = |kind| vec![(Place::Track(0), kind)];
    let ratio = |num, den| said(&plain(), ScalarOwned::Ratio { num, den });
    assert_eq!(ratio(1, 3), of_track(LossKind::Rounded));
    assert_eq!(ratio(96_000, 48), vec![], "2000");
    assert_eq!(ratio(1, 0), vec![], "no number is written, so none is rounded");
    let decimal = |mantissa| said(&plain(), ScalarOwned::Decimal { mantissa, exponent: -9 });
    assert_eq!(decimal(1_234_567_890_123_456), of_track(LossKind::ReadRounded));
    assert_eq!(decimal(123_456_789_012_345_000), vec![], "zeros at the end are not written");
    let tick = ScalarOwned::Time((1 << 53) + 1);
    assert_eq!(said(&plain(), tick.clone()), vec![], "seconds from the start");
    let ticks = set(&ValueSettings { time: TimeForm::Ticks, ..ValueSettings::default() });
    assert_eq!(said(&ticks, tick), of_track(LossKind::ReadRounded));
}

#[test]
fn the_module_keeps_the_contract() {
    eventfull_export_testkit::check_module(&module());
}
