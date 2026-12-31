//! The example step in the app and as a program.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use std::path::Path;

use eventfull_example_step::{MeanSettings, module};
use eventfull_step_module::api::{CONTRACT, InputColumnOwned, InputOwned, RequestOwned};
use eventfull_step_module::module_api::RunsOwned;
use eventfull_step_module::tables::{CellsOwned, ColumnOwned, KindOwned, Role, Stored};
use eventfull_step_module::value;
use eventfull_table_testkit::{Made, check_steps, check_steps_program, run_step};
use exact_units::units::Item;
use exact_units::{Count, Range};

fn window(rows: u16) -> MeanSettings {
    MeanSettings {
        window: Count::<Item, u16, Range<3, 1001>>::try_new(rows).unwrap(),
    }
}

/// Runs the step on one column of numbers.
fn smooth(values: &[f64], settings: MeanSettings) -> Option<Made> {
    let module = module();
    let info = &module.steps().steps[0];
    let column = ColumnOwned {
        name: "force".to_owned(),
        unit: "N".to_owned(),
        role: Role::Measured,
        kind: KindOwned::Number { stored: Stored::F64 },
    };
    let table = InputOwned {
        input: 0,
        name: "Curve".to_owned(),
        columns: vec![InputColumnOwned { need: 0, column }],
        conditions: vec![],
        rows: values.len() as u64,
    };
    let request = RequestOwned {
        step: info.id.clone(),
        tables: vec![table],
        settings: vec![value(&settings).unwrap()],
    };
    run_step(&module, info, &request, &[vec![CellsOwned::numbers(values.to_vec())]], 2).ok()
}

#[test]
fn the_step_keeps_the_contract() {
    check_steps(&module(), &[]);
}

#[test]
fn the_program_keeps_the_contract() {
    check_steps_program(Path::new(env!("CARGO_BIN_EXE_smoothing_step")), &[]);
}

#[test]
fn the_menu_entry_starts_a_step_of_the_module() {
    let shape = module().shape().unwrap();
    let RunsOwned::Work { contract, name } = &shape.entries[0].runs else {
        panic!("{:?} starts no work", shape.entries[0]);
    };
    assert_eq!(contract, CONTRACT.id);
    assert!(module().steps().steps.iter().any(|step| step.id == *name), "no step {name}");
}

#[test]
fn each_row_is_the_mean_of_those_around_it() {
    let made = smooth(&[1.0, 2.0, 9.0, 2.0, 1.0], window(3)).unwrap();
    assert_eq!(made.numbers(0, 0), [1.5, 4.0, 13.0 / 3.0, 4.0, 1.5]);
    assert_eq!(made.numbers(0, 1), [-0.5, -2.0, 9.0 - 13.0 / 3.0, -2.0, -0.5]);
    assert_eq!(made.plan.tables[0].columns[1].column.name, "removed from force");
    assert_eq!(made.plan.notes, []);
}

#[test]
fn a_missing_number_stays_missing_and_is_not_averaged() {
    let means = smooth(&[1.0, f64::NAN, 5.0], window(3)).unwrap().numbers(0, 0);
    assert_eq!((means[0], means[2]), (1.0, 5.0));
    assert!(means[1].is_nan());
}

#[test]
fn a_table_shorter_than_the_window_is_noted() {
    let made = smooth(&[1.0, 3.0], window(5)).unwrap();
    assert_eq!(made.numbers(0, 0), [2.0, 2.0]);
    assert_eq!(made.plan.notes[0].text, "The table has 2 rows, fewer than the window of 5.");
}

#[test]
fn an_even_window_is_refused() {
    assert!(smooth(&[1.0, 2.0, 3.0], window(4)).is_none());
}
