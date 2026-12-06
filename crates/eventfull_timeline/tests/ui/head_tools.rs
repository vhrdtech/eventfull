//! The gear on a lane's head (TL-187) and the hover line (TL-188).

use egui::{Event, PointerButton, pos2};
use egui_kittest::kittest::Queryable;

use crate::widget::{drag, harness, settle};

/// A click on a lane's gear opens the lane's menu, as the secondary click on its head does.
#[test]
fn a_click_on_the_gear_opens_the_lane_menu() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let gear = h.state().timeline.as_ref().and_then(|t| t.gear(phase)).expect("the gear on the lane's head");
    assert!(h.query_by_label("range span").is_none(), "the menu is closed");
    drag(&mut h, gear.center(), egui::Vec2::ZERO, PointerButton::Primary);
    h.run_steps(2);
    assert!(h.query_by_label("range span").is_some(), "the menu is open");
}

/// The right click on the head opens the same menu.
#[test]
fn the_right_click_still_opens_the_lane_menu() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    crate::widget::open_menu(&mut h, phase);
    assert!(h.query_by_label("range span").is_some(), "the menu is open");
}

/// The hover line follows the pointer over the lanes and goes with it; the cursor stays where it was.
#[test]
fn the_hover_line_follows_the_pointer_and_moves_no_cursor() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let body = h.state().timeline.as_ref().and_then(|t| t.lane_rect(phase)).expect("lane on screen");
    let cursor = h.state().view.cursor();
    let selection = h.state().view.selection().range();
    assert_eq!(h.state().timeline.as_ref().and_then(|t| t.hover_line()), None, "no pointer, no line");
    for share in [0.25, 0.6] {
        let at = pos2(body.min.x + body.width() * share, body.center().y);
        h.event(Event::PointerMoved(at));
        h.step();
        let line = h.state().timeline.as_ref().and_then(|t| t.hover_line()).expect("the line under the pointer");
        assert!((line - (at.x - body.min.x)).abs() <= 1.0, "at the pointer: {line} for {at:?}");
    }
    assert_eq!(h.state().view.cursor(), cursor, "the cursor stayed");
    assert_eq!(h.state().view.selection().range(), selection, "the selection stayed");
    h.event(Event::PointerGone);
    h.step();
    assert_eq!(h.state().timeline.as_ref().and_then(|t| t.hover_line()), None, "gone with the pointer");
}
