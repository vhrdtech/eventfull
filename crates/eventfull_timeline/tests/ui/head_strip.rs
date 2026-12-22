//! The lanes' heads as a strip (TL-314): the switch steps through whole heads, icons with names and icons alone, a
//! strip's head opens whole beside it under the pointer, and the step is saved with the layout.

use egui::{PointerButton, Rect, Vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_timeline::widget::{Timeline, TimelineOptions};
use eventfull_view::arrange::HeadStep;
use eventfull_view::series::{NumberWidth, Padding};
use eventfull_view::status::LaneState;
use eventfull_view::{LayoutOwned, Orientation};
use shrink_wrap::prelude::*;

use crate::widget::{State, drag, harness_sized, menu_click, settle, state};

fn timeline<'h>(h: &'h Harness<'_, State>) -> &'h Timeline {
    h.state().timeline.as_ref().expect("shown once")
}

/// The sample store's timeline with time along `o`, in a window that shows every lane.
fn harness(o: Orientation) -> Harness<'static, State> {
    let mut s = state(3);
    s.layout.arrangement.orientation = o;
    let mut h = harness_sized(s, TimelineOptions::default(), [1200.0, 700.0]);
    settle(&mut h, 8);
    h
}

/// Clicks the switch, which says it shows `now`.
fn step(h: &mut Harness<'_, State>, now: &str) {
    h.get_by_label(&format!("Lane heads: {now}")).click();
    settle(h, 8);
}

/// The size of the heads across the header: their width with time across, their height with time down.
fn header(h: &Harness<'_, State>, track: TrackId, o: Orientation) -> f32 {
    let r: Rect = timeline(h).head_rect(track).expect("the lane's head");
    if o == Orientation::Horizontal { r.width() } else { r.height() }
}

#[test]
fn the_switch_steps_through_three_forms_and_the_layout_keeps_the_step() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let mut h = harness(o);
        let phase = h.state().sample.tracks[2];
        let full = header(&h, phase, o);
        step(&mut h, "full");
        let names = header(&h, phase, o);
        assert_eq!(h.state().layout.arrangement.heads, HeadStep::Names);
        step(&mut h, "names");
        let icons = header(&h, phase, o);
        assert_eq!(h.state().layout.arrangement.heads, HeadStep::Icons);
        assert!(icons <= names && names < full, "{o:?}: {full}, then {names}, then {icons}");

        let bytes = h.state().layout.to_ww_bytes_owned().expect("encodes");
        let mut saved = state(3);
        saved.layout = LayoutOwned::from_ww_bytes_owned(&bytes).expect("reads");
        let mut again = harness_sized(saved, TimelineOptions::default(), [1200.0, 700.0]);
        settle(&mut again, 8);
        assert_eq!(header(&again, phase, o), icons, "{o:?}: the step from the saved layout");

        step(&mut h, "icons");
        assert_eq!(header(&h, phase, o), full, "{o:?}: whole heads again");
    }
}

/// The pointer on a strip's head opens it whole beside the strip, with its buttons; a choice in its menu applies, and
/// the lanes do not move.
#[test]
fn an_opened_head_changes_its_lane() {
    let mut h = harness(Orientation::Horizontal);
    let phase = h.state().sample.tracks[2];
    step(&mut h, "full");
    step(&mut h, "names");
    let (head, body) = (timeline(&h).head_rect(phase).expect("head"), timeline(&h).lane_rect(phase).expect("lane"));
    assert!(timeline(&h).gear(phase).is_none(), "a strip has no room for buttons");
    h.hover_at(head.center());
    h.run_steps(3);
    let gear = timeline(&h).gear(phase).expect("the opened head has its gear");
    assert!(gear.left() > head.right(), "beside the strip: {gear:?} {head:?}");
    assert_eq!(timeline(&h).lane_rect(phase), Some(body), "the lanes stay");
    drag(&mut h, gear.center(), Vec2::ZERO, PointerButton::Primary);
    h.run_steps(2);
    menu_click(&mut h, "fixed, zeros");
    let width = h.state().layout.lane(phase).map(|d| d.width);
    assert_eq!(width, Some(NumberWidth::Fixed { padding: Padding::Zeros }), "the numbers as chosen");
}

/// Off the strip and the opened head, the head closes.
#[test]
fn an_opened_head_closes_when_the_pointer_leaves() {
    let mut h = harness(Orientation::Horizontal);
    let phase = h.state().sample.tracks[2];
    step(&mut h, "full");
    let head = timeline(&h).head_rect(phase).expect("head");
    h.hover_at(head.center());
    h.run_steps(3);
    assert!(timeline(&h).gear(phase).is_some(), "open");
    h.hover_at(timeline(&h).lane_rect(phase).expect("lane").right_center() - egui::vec2(20.0, 0.0));
    h.run_steps(3);
    assert!(timeline(&h).gear(phase).is_none(), "closed");
}

/// A light in the strip says its state in its tooltip, as in a whole head.
#[test]
fn a_strips_light_says_its_state() {
    let mut h = harness(Orientation::Horizontal);
    let phase = h.state().sample.tracks[2];
    let failed = LaneState::Failed { reason: "out of memory".to_owned() };
    let line = failed.line();
    h.state_mut().timeline.as_mut().expect("timeline").set_lane_status(phase, Some(failed));
    for now in ["full", "names", "icons"] {
        h.run_steps(2);
        let light = timeline(&h).lane_light(phase).expect("the light").0;
        let head = timeline(&h).head_rect(phase).expect("head");
        assert!(head.contains(light.center()), "{now}: on its head: {light:?} {head:?}");
        assert!(h.query_by_label(&line).is_some(), "{now}: named");
        step(&mut h, now);
    }
}
