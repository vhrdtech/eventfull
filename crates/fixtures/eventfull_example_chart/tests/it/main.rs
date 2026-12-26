//! The example chart in the app and as a program.
#![expect(clippy::unwrap_used, reason = "a helper of a test fails the test")]
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

use std::path::Path;

use eventfull_chart_host::{Failure, Picture};
use eventfull_chart_module::tables::CellsOwned;
use eventfull_chart_testkit::{Given, Twist, asked, check_charts, check_charts_program, draw, tables};
use eventfull_example_chart::module;
use ve_chart as ve;

/// The ladder of `frames`: the time, the sender and the receiver of each.
fn ladder(frames: &[(f64, Option<&str>, Option<&str>)]) -> Result<Picture, Failure> {
    let module = module();
    let info = &module.charts().charts[0];
    let mut table = tables(&info.inputs, Twist::Plain, false).remove(0);
    table.cells = vec![
        CellsOwned::numbers(frames.iter().map(|frame| frame.0).collect()),
        CellsOwned::texts(frames.iter().map(|frame| frame.1)).unwrap(),
        CellsOwned::texts(frames.iter().map(|frame| frame.2)).unwrap(),
    ];
    table.input.rows = frames.len() as u64;
    draw(&module, info, &asked(info, &[table], vec![], 640.0), 2)
}

#[test]
fn the_chart_keeps_the_contract() {
    check_charts(&module(), &Given::default());
}

#[test]
fn the_program_keeps_the_contract() {
    check_charts_program(Path::new(env!("CARGO_BIN_EXE_ladder_chart")), &Given::default());
}

#[test]
fn a_frame_goes_from_its_sender_to_its_receiver() {
    let host_and_arm = [
        (0.0, Some("host"), Some("arm")),
        (0.5, None, Some("arm")),
        (1.0, Some("arm"), Some("host")),
    ];
    let picture = ladder(&host_and_arm).unwrap();
    let pane = &picture.drawn().chart().panes[0];
    let ve::Mark::Arrows(arrows) = &pane.layers[0].mark else {
        panic!("{:?}", pane.layers[0].mark);
    };
    // the frame without a sender is left out
    assert_eq!(*arrows, [[[0.0, 0.0], [1.0, 0.0]], [[1.0, 1.0], [0.0, 1.0]]]);
}

#[test]
fn more_peers_than_fit_are_refused() {
    let names: Vec<_> = (0..25).map(|n| format!("peer {n}")).collect();
    let frames: Vec<_> = names.iter().map(|name| (0.0, Some(name.as_str()), Some("peer 0"))).collect();
    assert!(ladder(&frames[..24]).is_ok());
    let refused = ladder(&frames).unwrap_err().to_string();
    assert!(refused.contains("24 peers at most"), "{refused}");
}

#[test]
fn without_a_frame_there_is_no_ladder() {
    let refused = ladder(&[(0.0, None, Some("arm"))]).unwrap_err().to_string();
    assert!(refused.contains("No frame has a time"), "{refused}");
}
