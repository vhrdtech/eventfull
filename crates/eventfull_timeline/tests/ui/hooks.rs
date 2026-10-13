//! The pluggable per-protocol hooks (TL-2, TL-3, TL-4): tooltip, event paint and colorizers registered by
//! `BinaryFormat` or `user_type_id`.

use egui::Color32;
use egui_kittest::kittest::Queryable;

use crate::app::*;

/// A point inside the first `bus` event's rect, right of its label.
fn on_bus_event(h: &egui_kittest::Harness<'static, App>) -> egui::Pos2 {
    let _ = h;
    rect_point(event_at("bus", 100_000).unwrap().pos, 40.0)
}

#[test]
fn event_hook_gets_each_visible_event_with_the_track_user_data() {
    let _h = harness(&[Spec::bus()]);
    let mut starts: Vec<i64> = event_calls().into_iter().filter(|c| c.track == "bus").map(|c| c.start_ns).collect();
    starts.sort_unstable();
    starts.dedup();
    assert_eq!(starts, [100_000, 600_000]);
}

#[test]
fn event_hook_is_not_called_for_events_too_narrow_for_text() {
    // 1 µs instants are ~1 px wide at 1 ms per window
    let _h = harness(&[Spec { duration_ns: None, ..Spec::bus() }]);
    assert!(event_calls().is_empty());
}

#[test]
fn hovering_an_event_shows_the_tooltip_hook_output() {
    let mut h = harness(&[Spec::bus()]);
    assert!(h.query_by_label_contains("synthetic").is_none(), "no tooltip without hover");
    h.hover_at(on_bus_event(&h));
    h.run();
    h.get_by_label_contains("synthetic bus at 100000ns flags 1");
}

#[test]
fn hover_tooltip_follows_the_pointer_to_another_event() {
    let mut h = harness(&[Spec::bus()]);
    h.hover_at(on_bus_event(&h));
    h.run();
    h.hover_at(rect_point(event_at("bus", 600_000).unwrap().pos, 40.0));
    h.run();
    assert!(h.query_by_label_contains("at 100000ns").is_none());
    h.get_by_label_contains("at 600000ns");
}

#[test]
fn no_tooltip_between_events() {
    let mut h = harness(&[Spec::bus()]);
    // events at 100-300 µs and 600-800 µs: 450 µs is the gap
    let p = rect_point(event_at("bus", 100_000).unwrap().pos, 0.0);
    let px_per_ns = (event_at("bus", 600_000).unwrap().pos.x - event_at("bus", 100_000).unwrap().pos.x) / 500_000.0;
    h.hover_at(egui::pos2(p.x + 350_000.0 * px_per_ns, p.y));
    h.run();
    assert!(h.query_by_label_contains("synthetic").is_none());
}

#[test]
fn colorizer_is_keyed_by_binary_format_and_sees_flags_and_data() {
    let _h = harness(&[Spec::bus(), Spec::errors()]);
    let calls = color_calls();
    assert!(calls.iter().any(|c| c.track == "bus" && c.flags == 1 && c.has_data));
    assert!(calls.iter().any(|c| c.track == "errors" && c.flags == 2 && c.has_data));
}

#[test]
fn colorizer_color_reaches_the_screen() {
    let mut h = harness(&[Spec::bus(), Spec::errors()]);
    let img = render(&mut h);
    let bus = rect_point(event_at("bus", 100_000).unwrap().pos, 40.0);
    let errors = rect_point(event_at("errors", 50_000).unwrap().pos, 40.0);
    assert!(near(img.at(bus), COLOR_FLAG1, 3), "bus pixel {:?}", img.at(bus));
    assert!(near(img.at(errors), COLOR_OTHER, 3), "errors pixel {:?}", img.at(errors));
}

#[test]
fn user_type_id_colorizer_is_used_for_non_buffer_tracks() {
    let mut h = harness(&[Spec::unit()]);
    assert!(color_calls().iter().all(|c| c.track == "unit"));
    assert!(!color_calls().is_empty());
    let img = render(&mut h);
    assert!(img.count(|c| near(c, COLOR_UNIT, 3)) > 100, "no unit-colored pixels");
}

#[test]
fn without_hooks_flags_pick_the_standard_colors() {
    // bit 0 is error (red), bit 1 warn (yellow)
    let mut h = harness_app(builder(), App::bare(&[Spec::bus(), Spec::errors()]));
    let img = render(&mut h);
    assert!(img.count(|c| near(c, Color32::RED, 3)) > 100, "bus (error flag) should be red");
    assert!(img.count(|c| near(c, Color32::YELLOW, 3)) > 100, "errors (warn flag) should be yellow");
    assert!(img.count(|c| near(c, COLOR_FLAG1, 3)) == 0);
}

#[test]
fn hovered_events_are_dimmed() {
    let mut h = harness(&[Spec::bus()]);
    let p = on_bus_event(&h);
    h.hover_at(p);
    h.run();
    let img = render(&mut h);
    // the mouse cursor triangle is drawn at the pointer, sample next to it. `gamma_multiply` also scales alpha, so
    // the dimmed color is blended into the dark canvas: still magenta (r == b, no green) but clearly darker.
    let q = egui::pos2(p.x - 20.0, p.y);
    let c = img.at(q);
    assert!(
        c.r() < COLOR_FLAG1.r() - 30 && c.r() > 60 && c.r().abs_diff(c.b()) <= 2 && c.g() < 10,
        "pixel {c:?}"
    );
}
