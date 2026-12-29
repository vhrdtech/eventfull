//! Step and reader modules in the app and as programs, honest and hostile.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod bands;
mod honest;
mod host;
mod own;
mod program;
mod real;
mod takes;

use eventfull_step_module::api::{InputColumnOwned, InputOwned, RequestOwned, StepInfoOwned};
use eventfull_step_module::module_api::GroupValueOwned;
use eventfull_step_module::tables::{CellsOwned, ColumnOwned, KindOwned, Role, Stored};

/// The counts of the test's curve.
const COUNTS: [f64; 5] = [12.0, 10.5, f64::NAN, 30.0, 11.0];

/// The test's curve: its cells.
fn cells(columns: usize) -> Vec<CellsOwned> {
    let across = CellsOwned::numbers((0..COUNTS.len()).map(|n| 100.0 + n as f64).collect());
    [across, CellsOwned::numbers(COUNTS.to_vec())].into_iter().skip(2 - columns).collect()
}

/// The request of the step `info` for the test's curve: an axis where it needs one, and counts.
fn request(info: &StepInfoOwned, settings: Vec<GroupValueOwned>) -> RequestOwned {
    let needs = info.inputs[0].needs.len();
    let column = |need: usize| InputColumnOwned {
        need: need as u16,
        column: ColumnOwned {
            name: format!("column {need}"),
            unit: String::new(),
            role: Role::Measured,
            kind: KindOwned::Number { stored: Stored::F64 },
        },
    };
    let table = InputOwned {
        input: 0,
        name: "Curve".to_owned(),
        columns: (0..needs).map(column).collect(),
        conditions: vec![],
        rows: COUNTS.len() as u64,
    };
    RequestOwned { step: info.id.clone(), tables: vec![table], settings }
}

/// The two curves of the test's file.
fn file() -> Vec<u8> {
    let long: Vec<u16> = (0..2500).collect();
    eventfull_table_trial::counts_file(&[("Probe Ä", &[1, 2, 515]), ("", &long)], b"tail")
}

/// A table of no rows, named for what a reader made of its file.
fn part_of(sum: u64) -> eventfull_reader_module::api::PartOwned {
    let column = ColumnOwned {
        name: "sum".to_owned(),
        unit: String::new(),
        role: Role::Measured,
        kind: KindOwned::Number { stored: Stored::U16 },
    };
    eventfull_reader_module::api::PartOwned {
        name: format!("Sum {sum}"),
        conditions: vec![],
        shape: eventfull_reader_module::api::PartShapeOwned::Table { columns: vec![column], rows: Some(0) },
    }
}
