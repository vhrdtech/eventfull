//! The files as they are written, against the golden ones.

use std::path::Path;

use eventfull_export_core::{Csv, DecimalMark, Format, LineEnd, Loss, LossKind, Options, OptionsError, Separator, TimeForm, Tsv, Units};

use crate::sample::{every_kind, text};

/// Compares `got` with the golden file `name`, or writes it under `UPDATE_SNAPSHOTS=1`.
fn golden(name: &str, got: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden").join(name);
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() {
        std::fs::write(&path, got).unwrap();
    }
    let want = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    assert_eq!(got, want, "{name}");
}

#[test]
fn csv_with_the_defaults() {
    golden("default.csv", &text(&mut every_kind(), &Csv, Options::default()));
}

#[test]
fn csv_for_a_spreadsheet_with_a_decimal_comma() {
    let options = Options {
        separator: Separator::Semicolon,
        decimal: DecimalMark::Comma,
        line_end: LineEnd::CrLf,
        units: Units::Row,
        time: TimeForm::Absolute,
        decimals: Some(3),
        provenance: false,
    };
    golden("comma.csv", &text(&mut every_kind(), &Csv, options));
}

#[test]
fn tabs_for_the_clipboard() {
    let options = Options {
        time: TimeForm::Ticks,
        units: Units::None,
        provenance: false,
        ..Options::default()
    };
    golden("clipboard.tsv", &text(&mut every_kind(), &Tsv, options));
}

#[test]
fn what_is_not_exact_is_said_before() {
    let head = every_kind().head;
    let said = |options| {
        Csv.losses(&head, &options)
            .into_iter()
            .map(|Loss { column, kind }| (column.unwrap(), kind))
            .collect::<Vec<_>>()
    };
    assert_eq!(said(Options::default()), [(3, LossKind::RatioRounded), (7, LossKind::FormulaMark)]);
    let rounded = said(Options { decimals: Some(3), ..Options::default() });
    let columns: Vec<usize> = rounded.iter().filter(|(_, kind)| *kind == LossKind::Decimals(3)).map(|(n, _)| *n).collect();
    assert_eq!(columns, [0, 2, 3, 4, 5], "times and every number that is not whole");
}

#[test]
fn a_comma_cannot_be_both_marks() {
    let options = Options { decimal: DecimalMark::Comma, ..Options::default() };
    assert_eq!(options.check(), Err(OptionsError::SameMark));
    assert_eq!(Options { separator: Separator::Tab, ..options }.check(), Ok(()));
    assert_eq!(Options { decimals: Some(18), ..Options::default() }.check(), Err(OptionsError::Decimals));
}
