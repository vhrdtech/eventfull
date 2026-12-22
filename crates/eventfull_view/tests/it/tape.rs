//! Where a project starts and ends on the view's axis (TL-311).

use eventfull_samples::ns_clock;
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_view::tape::{Tape, TapeEnds};
use eventfull_view::{IdleMode, NO_SPANS, TimeAxis, Viewport, Window};

const SEC: i64 = 1_000_000_000;

fn tape(from: i64, to: i64, live: bool) -> Tape {
    Tape { from: Tick(from * SEC), to: Tick(to * SEC), live }
}

/// The ends of `tape` over 10 s from `start` s, 100 points a second, the frame's live edge at `edge` s.
fn ends(tape: Tape, start: f64, edge: Option<i64>) -> TapeEnds {
    let clock = ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start), FloatSecs::of(10.0)).expect("window");
    let axis = TimeAxis::new(&clock, window, Viewport::new(1_000.0).expect("positive"), NO_SPANS, IdleMode::TrueTime).expect("an axis");
    let aff = axis.anchor().same_clock(&clock).expect("one clock");
    tape.ends(&axis, &aff, edge.map(|e| Tick(e * SEC)))
}

#[test]
fn a_tape_spans_every_run_and_grows_while_one_is_written() {
    assert_eq!(tape(3, 5, false).and(tape(1, 2, false)), tape(1, 5, false));
    assert_eq!(tape(1, 2, false).and(tape(3, 3, true)), tape(1, 3, true));
}

#[test]
fn only_a_live_tape_reaches_the_live_edge() {
    let edge = Some(Tick(9 * SEC));
    assert_eq!(tape(0, 5, false).end(edge), Tick(5 * SEC));
    assert_eq!(tape(0, 5, true).end(edge), Tick(9 * SEC));
    assert_eq!(tape(0, 5, true).end(Some(Tick(4 * SEC))), Tick(5 * SEC), "never before what a stopped run holds");
    assert_eq!(tape(0, 5, true).end(None), Tick(5 * SEC));
}

#[test]
fn the_ends_lie_along_the_axis_where_it_shows_them() {
    let both = TapeEnds { start: Some(100.0), end: Some(500.0), live: false };
    assert_eq!(ends(tape(0, 4, false), -1.0, Some(8)), both, "a stopped project ignores the live edge");
    assert_eq!(ends(tape(0, 4, false), 1.0, None).start, None, "it starts before the axis");
    assert_eq!(ends(tape(0, 40, false), 1.0, None).end, None, "it ends past the axis");
}

#[test]
fn a_live_tape_ends_at_the_live_edge_or_nowhere_known() {
    assert_eq!(ends(tape(0, 4, true), 0.0, Some(6)), TapeEnds { start: None, end: Some(600.0), live: true });
    assert_eq!(ends(tape(0, 4, true), 0.0, None).end, None);
}
