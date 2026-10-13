//! Panning and zooming (TL-1): state in `TimelineOptions`, the visible `range()`, and where the hook-painted
//! events land.

use egui::{Event, Modifiers, MouseWheelUnit, TouchPhase, pos2, vec2};

use crate::app::*;

const MID: egui::Pos2 = pos2(400.0, 150.0);

/// x of the first `bus` event (starts at 100 µs) as the event hook last saw it.
fn first_event_x(name: &str) -> f32 {
    event_at(name, 100_000).expect("event hook was called for the first event").pos.x
}

#[test]
fn first_frame_shows_the_requested_window() {
    let h = harness(&[Spec::bus()]);
    let range = h.state().view.range().clone().expect("range is set after the first frame");
    assert_eq!((range.start.0, range.end.0), (0, CANVAS_NS as i64));
    assert_eq!(h.state().options.sideways_pan_points, 0.0);
}

#[test]
fn a_zero_width_window_falls_back_to_a_default() {
    let mut app = App::new(&[Spec::bus()]);
    app.options.canvas_width_ns = 0.0;
    let h = harness_app(builder(), app);
    assert_eq!(h.state().options.canvas_width_ns, 1000.0);
}

#[test]
fn dragging_pans_by_the_pointer_delta() {
    let mut h = harness(&[Spec::bus()]);
    let x0 = first_event_x("bus");
    h.hover_at(MID);
    h.run();
    h.drag_at(MID);
    h.run();
    h.hover_at(MID + vec2(100.0, 0.0));
    h.run();
    h.drop_at(MID + vec2(100.0, 0.0));
    h.run();

    let pan = h.state().options.sideways_pan_points;
    assert!((pan - 100.0).abs() <= 1.0, "pan was {pan}");
    clear_log();
    h.step();
    let x1 = first_event_x("bus");
    assert!((x1 - x0 - 100.0).abs() <= 1.0, "event moved from {x0} to {x1}");
    // panning right shows earlier time: the window now starts before 0
    let range = h.state().view.range().clone().unwrap();
    assert!(range.start.0 < 0, "window start {range:?}");
    assert_eq!(range.end.0 - range.start.0, CANVAS_NS as i64);
}

#[test]
fn horizontal_scroll_pans_like_a_touchpad() {
    let mut h = harness(&[Spec::bus()]);
    h.hover_at(MID);
    h.run();
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(60.0, 0.0),
        modifiers: Modifiers::NONE,
        phase: TouchPhase::Move,
    });
    h.run();
    assert!(h.state().options.sideways_pan_points > 0.0, "pan {}", h.state().options.sideways_pan_points);
}

#[test]
fn zooming_in_halves_the_window_and_keeps_the_point_under_the_pointer() {
    let mut h = harness(&[Spec::bus()]);
    let before = h.state().options.canvas_width_ns;
    let window_before = h.state().view.window_size().0;
    let x0 = first_event_x("bus");
    h.hover_at(MID);
    h.run();
    h.event(Event::Zoom(2.0));
    h.run();
    clear_log();
    h.step();

    let o = &h.state().options;
    assert!((o.canvas_width_ns - before / 2.0).abs() < 1.0, "canvas_width_ns {}", o.canvas_width_ns);
    let window_after = h.state().view.window_size().0;
    assert!(
        (window_after as f64 - window_before as f64 / 2.0).abs() <= 2.0,
        "window {window_before} -> {window_after}"
    );
    // x' = pointer + (x - pointer) * 2 for any point on the axis; the hook is handed the rect start + 4 px of padding
    let x1 = first_event_x("bus") - 4.0;
    let expected = MID.x + (x0 - 4.0 - MID.x) * 2.0;
    assert!((x1 - expected).abs() <= 1.5, "event at {x1}, expected {expected}");
}

#[test]
fn zooming_out_doubles_the_window() {
    let mut h = harness(&[Spec::bus()]);
    h.hover_at(MID);
    h.run();
    h.event(Event::Zoom(0.5));
    h.run();
    assert!((h.state().options.canvas_width_ns - 2.0 * CANVAS_NS).abs() < 1.0);
}

#[test]
fn zoom_without_the_pointer_over_the_canvas_does_nothing() {
    let mut h = harness(&[Spec::bus()]);
    h.remove_cursor();
    h.run();
    h.event(Event::Zoom(2.0));
    h.run();
    assert_eq!(h.state().options.canvas_width_ns, CANVAS_NS);
}
