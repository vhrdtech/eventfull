//! The honest modules in the app.

use eventfull_reader_module::tables::ValuesOwned;
use eventfull_step_module::value;
use eventfull_table_testkit::{Sample, check_readers, check_steps, check_steps_but, read_all, run_step};
use eventfull_table_trial::{CountsSettings, Order, ScaleSettings, readers, steps};

use crate::{cells, file, request};

#[test]
fn honest_steps_keep_the_contract() {
    check_steps(&steps(), &[]);
}

#[test]
#[should_panic(expected = "the fewest columns are not refused as unfit")]
fn a_step_that_takes_the_fewest_columns_needs_no_more() {
    let steps = steps();
    let id = steps.steps().steps[0].id.clone();
    check_steps_but(&steps, &[], &[id.as_str()]);
}

#[test]
fn an_honest_reader_keeps_the_contract() {
    let file = file();
    check_readers(&readers(), &[Sample { reader: "counts", name: "a.cnt", bytes: &file }], &[]);
}

#[test]
fn a_step_makes_what_it_says() {
    let module = steps();
    let infos = module.steps().steps;
    let settings = vec![value(&ScaleSettings { factor: 0.5 }).unwrap()];
    let scaled = run_step(&module, &infos[0], &request(&infos[0], settings), &[cells(2)], 2).unwrap();
    let scaled = scaled.numbers(0, 0);
    assert_eq!((scaled[0], scaled[1], scaled[3]), (6.0, 5.25, 15.0));
    assert!(scaled[2].is_nan() && scaled.len() == 5, "a missing cell stays missing");

    let floor = run_step(&module, &infos[1], &request(&infos[1], vec![]), &[cells(2)], 5).unwrap();
    assert_eq!(floor.numbers(0, 0)[3], 19.5);
    assert_eq!(floor.findings.figures[0].number.value, 10.5);
}

#[test]
fn a_reader_gives_what_the_file_holds() {
    let module = readers();
    let info = &module.readers().readers[0];
    let read = |order| {
        let settings = vec![value(&CountsSettings { order }).unwrap()];
        read_all(&module, info, "a.cnt", &file(), settings).unwrap()
    };
    let (found, blocks, _) = read(Order::LowFirst);
    let names: Vec<_> = found.parts.iter().map(|part| part.name.as_str()).collect();
    assert_eq!(names, ["Probe Ä", "Curve 1"]);
    assert_eq!(found.left_out[0].at.map(|at| at.len), Some(4));
    assert_eq!(blocks[0].columns[0].values, ValuesOwned::U16(vec![1, 2, 515]));
    let rows: usize = blocks[1..].iter().map(|block| block.columns[0].values.len()).sum();
    assert_eq!(rows, 2500);
    assert_eq!(read(Order::HighFirst).1[0].columns[0].values, ValuesOwned::U16(vec![256, 512, 770]));
}
