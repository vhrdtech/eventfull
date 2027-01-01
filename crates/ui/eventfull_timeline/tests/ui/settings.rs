//! The view settings (TL-156): the gear opens a popover that sets where the pointer puts the cursor, and a click
//! snaps the cursor to a period's multiples or to a track's nearest item.

use egui::PointerButton;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_time::Tick;
use eventfull_timeline::widget::{PICK_FROM_LABEL, SETTINGS_LABEL};
use eventfull_view::CursorBy;
use eventfull_view::snap::CursorSnap;

use crate::widget::{State, harness, settle, until};

/// Clicks at `share` of the first lane's length, in its middle across.
fn click_lane(h: &mut Harness<'_, State>, share: f32) {
    let track = h.state().sample.tracks[0];
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("a lane on screen");
    let body = h.state().timeline.as_ref().and_then(|t| t.bodies_rect()).expect("bodies on screen");
    let at = egui::pos2(body.min.x + body.width() * share, lane.center().y);
    h.hover_at(at);
    h.event(egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
    h.event(egui::Event::PointerButton {
        pos: at,
        button: PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::NONE,
    });
    h.step();
}

#[test]
fn the_gear_opens_the_view_settings() {
    let mut h = harness(3);
    settle(&mut h, 8);
    assert_eq!(h.state().layout.cursor_snap, CursorSnap::Free, "free by default");
    h.get_by_label(SETTINGS_LABEL).click();
    h.run_steps(2);
    h.get_by_label("Free");
    h.get_by_label("Samples of");
    h.get_by_label("Every").click();
    h.run_steps(2);
    assert_eq!(h.state().layout.cursor_snap, CursorSnap::Period { period_ns: 1_000_000 }, "1 ms to start with");
    h.snapshot_options("view_settings", &egui_kittest::SnapshotOptions::new().threshold(1.0).max_failed_pixels(400));
}

#[test]
fn a_click_snaps_the_cursor_to_a_period() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let period_ns = 100_000_000;
    h.state_mut().layout.cursor_snap = CursorSnap::Period { period_ns };
    click_lane(&mut h, 0.37);
    let click = h.state().clicks.last().copied().expect("a click on the lane");
    let cursor = h.state().view.cursor().expect("a cursor");
    assert_eq!(cursor.0 % i64::try_from(period_ns).expect("small"), 0, "on a multiple: {cursor:?}");
    assert!(cursor.0.abs_diff(click.tick.0) <= period_ns / 2, "the nearest: {cursor:?} from {click:?}");
    assert_ne!(cursor, click.tick, "the click was not on a multiple");
    let moved = h.state().moves.last().copied().expect("the cursor moved");
    assert_eq!((moved.to, moved.by), (Some(cursor), CursorBy::Pointer), "the host hears the snapped tick");
}

#[test]
fn a_click_snaps_the_cursor_to_a_track_s_nearest_item() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let track = h.state().sample.tracks[0];
    let starts: Vec<i64> = {
        let s = &h.state().sample;
        let run = s.store.read_run(s.run).expect("the run reads");
        let reads = eventfull_store::JoinedReads::alone(&run, track).expect("event reads");
        reads.own().iter_times(0..reads.end()).map(|t| t.expect("an item reads").start).collect()
    };
    h.state_mut().layout.cursor_snap = CursorSnap::Samples { track };
    let before = h.state().view.cursor();
    click_lane(&mut h, 0.41);
    let click = h.state().clicks.last().copied().expect("a click on the lane");
    let nearest = starts.iter().copied().min_by_key(|t| (t.abs_diff(click.tick.0), *t)).map(Tick);
    assert_ne!(nearest, Some(click.tick), "the click was not on an item's start");
    until(&mut h, "the snapped cursor", |s| s.view.cursor() != before);
    assert_eq!(h.state().view.cursor(), nearest, "the nearest item's start from {click:?}");
    let moved = h.state().moves.last().copied().expect("the cursor moved");
    assert_eq!((moved.to, moved.by), (nearest, CursorBy::Pointer), "the host hears the snapped tick");
}

/// The dropdown of tracks inside the popover opens over it and its choice applies, the popover staying open: a
/// popup inside a popup.
#[test]
fn the_track_dropdown_opens_inside_the_popover() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let second = h.state().sample.tracks[1];
    let name = h.state().timeline.as_ref().and_then(|t| t.tracks().get(second)).expect("a track").display.clone();
    h.get_by_label(SETTINGS_LABEL).click();
    h.run_steps(2);
    let before: Vec<egui::Rect> = h.query_all_by_label(&name).map(|n| n.rect()).collect();
    h.get_by_value("a track").click();
    h.run_steps(2);
    h.get_by_label("Free");
    h.query_all_by_label(&name).find(|n| !before.contains(&n.rect())).expect("its item").click();
    h.run_steps(2);
    assert_eq!(h.state().layout.cursor_snap, CursorSnap::Samples { track: second }, "the choice applies");
    h.get_by_label("Free");
    assert!(h.query_all_by_value(&name).count() >= 1, "the dropdown shows {name}");
}

/// A click outside the popover closes it.
#[test]
fn a_click_outside_closes_the_popover() {
    let mut h = harness(3);
    settle(&mut h, 8);
    h.get_by_label(SETTINGS_LABEL).click();
    h.run_steps(2);
    h.get_by_label("Free");
    click_lane(&mut h, 0.5);
    h.run_steps(2);
    assert!(h.query_by_label("Free").is_none(), "closed");
}

/// The gear is a segment of the orientation switch's control, right after "time down", a hairline between segments.
#[test]
fn the_gear_sits_beside_the_orientation_switch() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let gear = h.get_by_label(SETTINGS_LABEL).rect();
    let (across, down) = (h.get_by_label("time across").rect(), h.get_by_label("time down").rect());
    let touch = |a: egui::Rect, b: egui::Rect| (0.0..=1.5).contains(&(b.left() - a.right()));
    assert!(touch(across, down), "the switch's segments touch: {across:?} {down:?}");
    assert!(touch(down, gear), "the gear right after them: {down:?} {gear:?}");
    assert!((gear.height() - down.height()).abs() <= 0.5, "of a segment's height: {gear:?}");
    assert!((gear.center().y - down.center().y).abs() <= 0.5, "on their row: {gear:?}");
}

/// The popover sets how long an item must be drawn to be picked alone, kept in the layout (TL-206).
#[test]
fn the_popover_sets_the_pick_length() {
    let mut h = harness(3);
    settle(&mut h, 8);
    assert_eq!(h.state().layout.pick_min_px, None, "the default until set");
    h.get_by_label(SETTINGS_LABEL).click();
    h.run_steps(2);
    h.get_by_label(PICK_FROM_LABEL).click();
    h.run_steps(2);
    // a click edits the value, its text selected: typing replaces it
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.get_by_label(PICK_FROM_LABEL).type_text("12");
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert_eq!(h.state().layout.pick_min_px, Some(12), "the layout keeps the setting");
}
