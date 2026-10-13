//! Segmented rendering on a large track (TL-3, CORE-4): zoomed out, the widget paints a bounded number of groups
//! instead of one shape per event.

use egui_kittest::kittest::Queryable;

use crate::app::*;

pub const EVENTS: u32 = 100_000;
pub const STEP_NS: u64 = 1_000;

pub fn large() -> Spec {
    Spec {
        name: "large",
        count: EVENTS,
        start_ns: 0,
        step_ns: STEP_NS,
        duration_ns: Some(400),
        flags: 1,
        segmentation: true,
        ..Spec::bus()
    }
}

fn zoomed_out() -> egui_kittest::Harness<'static, App> {
    let mut app = App::new(&[large()]);
    app.options.canvas_width_ns = EVENTS as f64 * STEP_NS as f64; // all 100 ms in one screen
    harness_app(builder(), app)
}

#[test]
fn whole_track_in_view_paints_a_bounded_number_of_segments() {
    let mut h = zoomed_out();
    clear_log();
    h.step();
    let painted = color_calls().len();
    assert!(painted > 0, "nothing painted");
    // ~780 px wide canvas: groups are at least a pixel wide, never one per event
    assert!(painted < 2_000, "{painted} segments painted for {EVENTS} events");
}

#[test]
fn zoomed_in_far_enough_every_event_is_a_single_segment() {
    let mut app = App::new(&[large()]);
    app.options.canvas_width_ns = 20_000.0; // 20 events across the screen
    let mut h = harness_app(builder(), app);
    clear_log();
    h.step();
    let calls = color_calls();
    assert!((20..=24).contains(&calls.len()), "{} segments for ~20 events", calls.len());
    assert!(calls.iter().all(|c| c.has_data), "single events carry their data");
}

#[test]
fn groups_have_no_data_and_carry_the_flags_of_their_events() {
    let h = zoomed_out();
    let calls = color_calls();
    assert!(calls.iter().all(|c| !c.has_data), "groups carry no single event's data");
    assert!(calls.iter().all(|c| c.flags == 1));
    let _ = h;
}

/// Hover somewhere on the row of the `large` track until a group tooltip shows; returns how many were shown.
fn hover_group_tooltips(h: &mut egui_kittest::Harness<'static, App>) -> usize {
    // the row's rects sit right below the time labels; scan down to find them
    for y in (20..80).step_by(2) {
        h.hover_at(egui::pos2(300.0, y as f32));
        h.run();
        let n = h.query_all_by_label_contains("Event group").count();
        if n > 0 {
            return n;
        }
    }
    0
}

#[test]
fn hovering_a_group_shows_an_aggregate_tooltip() {
    let mut h = zoomed_out();
    assert!(hover_group_tooltips(&mut h) >= 1, "no group tooltip while hovering the row");
    assert!(h.query_all_by_label_contains("Event group 250").count() >= 1);
}

/// TL-14: groups are ~3 px wide here and the hover area is widened to 8 px, so neighbours are hovered together.
#[test]
#[ignore = "TL-14: neighbouring narrow groups are all hovered, each opens a tooltip: they stack"]
fn one_tooltip_while_hovering_narrow_groups() {
    let mut h = zoomed_out();
    assert_eq!(hover_group_tooltips(&mut h), 1);
}
