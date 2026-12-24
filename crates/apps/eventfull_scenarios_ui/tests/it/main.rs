//! eventfull_scenarios_ui's tests: the Scenarios page in the gallery's frame runs a scenario to its end.
//!
//! [start_with] is set once per process: nextest runs each test in a process of its own.

use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_gallery::{Gallery, Settings};
use eventfull_scenario::{Options, Size};
use eventfull_scenarios_ui::{PAGE, Start, start_with};

/// Frames a run may take before the test gives up: each frame waits for nothing, the worker runs beside.
const FRAMES_MAX: usize = 20_000;
const PASSED: &str = "passed: every step ran, every check passed";

/// The gallery on the Scenarios page, running `scenario` at test size.
fn gallery(scenario: &str) -> Harness<'static, Gallery> {
    assert!(start_with(Start {
        scenario: scenario.to_owned(),
        options: Options { seed: 1, size: Size::Test, scratch: None },
        run_all: true
    }));
    let (builder, render_state) = eventfull_headless::gpu_harness();
    let settings = Settings { page: PAGE.to_owned(), ..Settings::default() };
    builder
        .with_size(vec2(1400.0, 900.0))
        .build_ui_state(|ui, g: &mut Gallery| g.ui(ui, None), Gallery::new(settings, Some(render_state)))
}

/// Steps `h` until the page says the run passed.
fn run_to_the_end(h: &mut Harness<'static, Gallery>) {
    for _ in 0..FRAMES_MAX {
        h.step();
        if h.query_by_label(PASSED).is_some() {
            return;
        }
        std::thread::yield_now();
    }
    panic!("no pass after {FRAMES_MAX} frames");
}

#[test]
fn project_layers_runs_in_the_window() {
    let mut h = gallery("project-layers");
    run_to_the_end(&mut h);
    assert_eq!(h.state().shown(), Some(PAGE));
    assert!(h.query_by_label_contains("layers of motor.phase: 2").is_some(), "the stage's notes are shown");
}

#[test]
fn crash_recovery_runs_in_the_window() {
    let mut h = gallery("crash-recovery");
    run_to_the_end(&mut h);
    assert!(h.query_by_label_contains("whole file reopened").is_some(), "the stage's notes are shown");
}

#[test]
fn review_comments_runs_in_the_window() {
    let mut h = gallery("review-comments");
    run_to_the_end(&mut h);
    assert!(h.query_by_label_contains("threads: 500").is_some(), "the stage's notes are shown");
}
