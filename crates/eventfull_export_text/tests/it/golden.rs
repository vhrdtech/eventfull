//! The files as they are written, against the golden ones.

use std::path::Path;

use eventfull_export_host::ExportError;
use eventfull_export_module::api::{ExportErrorOwned, FactOwned, LossOwned, Place, ScalarOwned};
use eventfull_export_module::losses;
use eventfull_export_module::settings::{
    CsvSettings, DecimalSign, LineEnd, OriginSettings, Separator, TextSettings, TimeForm, Units, ValueSettings,
};
use eventfull_export_testkit::{check, column, every_kind, order, text, with};

use crate::{csv, csv_with, module};

/// Compares `got` with the golden file `name`.
fn golden(name: &str, got: &str) {
    eventfull_export_testkit::golden(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name), got.as_bytes());
}

#[test]
fn csv_with_the_defaults() {
    golden("default.csv", &text(&module(), &csv(), every_kind()));
}

#[test]
fn csv_for_a_spreadsheet_with_a_decimal_comma() {
    let order = csv_with(&CsvSettings { separator: Separator::Semicolon });
    let order = with(order, &TextSettings { decimal_sign: DecimalSign::Comma, line_end: LineEnd::CrLf });
    let values = ValueSettings { units: Units::Row, time: TimeForm::Absolute, decimals: Some(3) };
    let order = with(with(order, &values), &OriginSettings { facts: false });
    golden("comma.csv", &text(&module(), &order, every_kind()));
}

#[test]
fn tabs_for_the_clipboard() {
    let values = ValueSettings { units: Units::None, time: TimeForm::Ticks, decimals: None };
    let order = with(with(order(&module(), "tsv", "Test"), &values), &OriginSettings { facts: false });
    golden("clipboard.tsv", &text(&module(), &order, every_kind()));
}

#[test]
fn the_facts_of_the_export_stand_first_with_dates() {
    let mut order = csv();
    order.facts = vec![FactOwned {
        name: "Recorded".into(),
        value: ScalarOwned::Time(1_763_200_000_250_000_000),
        unit: String::new(),
    }];
    let written = text(&module(), &order, every_kind());
    assert!(written.starts_with("# Recorded: 2025-11-15T09:46:40.25Z UTC\n# Project: Bench run\n"), "{written}");
}

fn part(part: u16) -> Place {
    Place::Part { track: 0, part }
}

#[test]
fn what_is_not_exact_is_said_before() {
    let said = |order| -> Vec<LossOwned> { check(&module(), &order, every_kind()).unwrap().losses };
    assert_eq!(said(csv()), [losses::ratio_rounded(part(3)), losses::formula_mark(part(7))]);
    let rounded = said(csv_with(&ValueSettings { decimals: Some(3), ..ValueSettings::default() }));
    let decimals = [0, 2, 3, 4, 5].map(|n| losses::decimals(part(n), 3));
    let formula = losses::formula_mark(part(7));
    assert_eq!(rounded, [&decimals[..], &[formula]].concat(), "times and every number that is not whole");
}

#[test]
fn a_comma_cannot_be_both_marks() {
    let comma = TextSettings { decimal_sign: DecimalSign::Comma, ..TextSettings::default() };
    let refused = check(&module(), &csv_with(&comma), every_kind()).unwrap_err();
    let ExportError::Module(ExportErrorOwned::Setting { group, field, .. }) = refused else {
        panic!("{refused:?}")
    };
    assert_eq!((group.as_str(), field.as_str()), ("eventfull.text", "decimal_sign"));
    let semicolon = with(csv_with(&comma), &CsvSettings { separator: Separator::Semicolon });
    check(&module(), &semicolon, every_kind()).unwrap();
    check(&module(), &with(order(&module(), "tsv", "Test"), &comma), every_kind()).unwrap();
}

#[test]
fn only_one_table_is_taken() {
    let clip = eventfull_export_testkit::clip(eventfull_export_module::api::Stored::I16);
    let refused = check(&module(), &csv(), clip).unwrap_err();
    assert!(
        matches!(refused, ExportError::Module(ExportErrorOwned::Unfit { place: Place::Track(0), .. })),
        "{refused:?}"
    );
    let bare = eventfull_export_testkit::Table::new(vec![column("N", "", eventfull_export_module::api::Kind::Bool)], vec![]);
    assert_eq!(text(&module(), &csv(), bare), "N\n", "a table without rows has its names");
}

#[test]
fn the_module_keeps_the_contract() {
    eventfull_export_testkit::check_module(&module());
}
