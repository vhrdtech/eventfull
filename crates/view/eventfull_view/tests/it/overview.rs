//! The overview strip's scale (TL-21): where the run and the window lie on it, for a window inside the run, wider than
//! it, across one of its ends and far off it.

use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_view::arrange::OverviewScale;
use eventfull_view::{ViewState, Window};

/// The strip's length in these tests, in points.
const LEN_PX: f32 = 1000.0;
const NS_PER_S: i64 = 1_000_000_000;

/// The scale of a strip over a run of `run` seconds and a window of `window` seconds, each its start and end.
fn scale(run: (i64, i64), window: (f64, f64)) -> OverviewScale {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let anchor = AxisAnchor::new(clock.key(), Tick(0));
    let shown = Window::new(anchor, FloatSecs::of(window.0), FloatSecs::of(window.1 - window.0)).expect("a window");
    let view = ViewState::new(clock, shown).expect("a view");
    let run = TickSpan::new(Tick(run.0 * NS_PER_S), Tick(run.1 * NS_PER_S)).expect("a run");
    OverviewScale::new(&view, run, LEN_PX).expect("a scale")
}

#[track_caller]
fn lies(what: &str, part: (f32, f32), want: (f32, f32)) {
    let near = |a: f32, b: f32| (a - b).abs() < 0.01;
    assert!(near(part.0, want.0) && near(part.1, want.1), "{what} at {part:?}, not {want:?}");
}

#[test]
fn a_window_inside_the_run_lies_on_a_strip_of_the_run_alone() {
    let s = scale((0, 10), (2.0, 6.0));
    assert!(s.run_fills());
    lies("the run", s.run(), (0.0, 1000.0));
    lies("the window", s.window(), (200.0, 600.0));
}

#[test]
fn a_window_wider_than_the_run_on_both_sides_fills_the_strip_with_the_run_inside() {
    let s = scale((0, 10), (-5.0, 15.0));
    assert!(!s.run_fills());
    lies("the window", s.window(), (0.0, 1000.0));
    lies("the run", s.run(), (250.0, 750.0));
}

#[test]
fn a_window_past_one_end_of_the_run_leaves_the_rest_of_the_run_beside_it() {
    let before = scale((0, 10), (-10.0, 5.0));
    lies("the window", before.window(), (0.0, 750.0));
    lies("the run", before.run(), (500.0, 1000.0));
    let after = scale((0, 10), (5.0, 20.0));
    lies("the window", after.window(), (250.0, 1000.0));
    lies("the run", after.run(), (0.0, 500.0));
}

#[test]
fn a_window_far_off_the_run_lies_at_the_other_end_of_the_strip() {
    // 10 s of run and 10 s of window, a day apart: each its shortest, whole inside the strip
    let after = scale((0, 10), (86_400.0, 86_410.0));
    lies("the run", after.run(), (0.0, 3.0));
    lies("the window", after.window(), (997.0, 1000.0));
    let before = scale((0, 10), (-86_400.0, -86_390.0));
    lies("the window", before.window(), (0.0, 3.0));
    lies("the run", before.run(), (997.0, 1000.0));
}

#[test]
fn a_run_of_two_minutes_in_a_window_of_27_hours_is_a_thin_part_where_it_lies() {
    let hours = |h: f64| h * 3600.0;
    let s = scale((0, 120), (hours(-6.75), hours(20.25)));
    lies("the window", s.window(), (0.0, 1000.0));
    lies("the run", s.run(), (250.0, 253.0));
    // nearly the same window: the parts hardly move
    let near = scale((0, 120), (hours(-6.8), hours(20.2)));
    assert!((near.run().0 - s.run().0).abs() < 3.0, "{:?} against {:?}", near.run(), s.run());
    lies("the window", near.window(), (0.0, 1000.0));
}

#[test]
fn a_point_of_the_strip_reads_the_time_drawn_there() {
    let s = scale((0, 10), (-5.0, 15.0));
    let at = |px: f32| s.offset_at(px).get();
    assert!((at(0.0) + 5.0).abs() < 1e-9 && (at(250.0)).abs() < 1e-9 && (at(1000.0) - 15.0).abs() < 1e-9);
}

#[test]
fn a_strip_without_a_length_has_no_scale() {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(4.0)).expect("a window");
    let view = ViewState::new(clock, window).expect("a view");
    let run = TickSpan::new(Tick(0), Tick(NS_PER_S)).expect("a run");
    assert!(OverviewScale::new(&view, run, 0.0).is_none());
}
