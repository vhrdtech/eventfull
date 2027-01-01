//! The model in the card over an orientation's lane (TL-390): it stands as the track does at the pointer's tick, in a series
//! and in a struct, turns with the pointer, says why there is none, and stands beside the playhead only while a hand drags it.

use egui::{Event, Modifiers, PointerButton, Pos2, Rect};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_orientation::{AxisDirection, FormOwned, OrientationOwned, SourceOwned, TrackOrientationsOwned, Turn};
use eventfull_samples::attitude::{ITEMS_LABEL, QUATERNION_LABEL, turn_at};
use eventfull_time::{Rounding, Tick};
use eventfull_view::icons::LaneForm;
use eventfull_view::series::CursorReadout;

use crate::orientation::{NEAR, tumble};
use crate::widget::{State, card_up, models_asked, note_models, settle};

/// A model at least this wide is the card's: the lane's icons are smaller.
const CARD_MIN_PX: f32 = 120.0;
/// The ticks between two items of the struct.
const ITEM: i64 = 500_000_000;

fn turn([w, x, y, z]: [f64; 4]) -> Turn {
    Turn { w, x, y, z }
}

/// The convention of the series' four channels, each part read from the channel given.
fn quaternion(of: [u32; 4]) -> OrientationOwned {
    let [w, x, y, z] = of.map(SourceOwned::channel);
    OrientationOwned::of(FormOwned::Quaternion { w, x, y, z })
}

/// Draws `track` as icons, its numbers read as `of` says.
fn drawn_as(s: &mut State, track: TrackId, of: OrientationOwned) {
    note_models(s);
    s.layout.lane_mut(track).form = LaneForm::Icons;
    let edit = TrackOrientationsOwned::one(of).put(track, None).expect("an edit");
    s.sample.store.edit_paths(vec![edit]).expect("kept");
}

/// The tumble with its series drawn as `of` says.
fn series(of: OrientationOwned) -> (Harness<'static, State>, TrackId) {
    let (h, tracks) = tumble(|s, t| {
        drawn_as(s, t.quaternion, of);
        s.layout.lane_mut(t.quaternion).cursor_readout = CursorReadout::Interpolated;
    });
    (h, tracks.quaternion)
}

/// The place in the lane of `track` at `share` of its length.
fn place(h: &Harness<'_, State>, track: TrackId, share: f32) -> Pos2 {
    let r = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("a lane on screen");
    Pos2::new(r.left() + r.width() * share, r.center().y)
}

/// The tick of the time axis at `at`.
fn tick(h: &Harness<'_, State>, at: Pos2) -> i64 {
    let s = h.state();
    let body = s.timeline.as_ref().and_then(|t| t.bodies_rect()).expect("lanes on screen");
    let w = s.view.window();
    let along = w.span() * f64::from((at.x - body.left()) / body.width());
    w.tick_at(s.view.clock(), w.start() + along, Rounding::NearestEven).expect("a tick").0
}

/// The card's model of the last frame: its name, its turn and where.
fn card(h: &Harness<'_, State>) -> Option<(String, Turn, Rect)> {
    let mut large = models_asked(h.state()).last.iter().filter(|(_, _, r)| r.width() >= CARD_MIN_PX);
    let one = large.next().cloned();
    assert!(large.next().is_none(), "one larger model at most");
    one
}

/// The card's model stands as `want` within `near`, off the pointer.
fn assert_stands(h: &Harness<'_, State>, (name, want): (&str, Turn), at: Pos2, near: f64) {
    let (of, got, rect) = card(h).expect("a model in the card");
    assert_eq!(of, name);
    let off = got.angle_to(want);
    assert!(off < near, "at {at:?}: {off} rad off");
    assert!(!rect.contains(at), "the card off the pointer");
}

#[test]
fn over_a_series_the_model_turns_with_the_pointer_in_the_same_frame() {
    let (mut h, track) = series(quaternion([3, 0, 1, 2]));
    let first = place(&h, track, 0.3);
    h.hover_at(first);
    card_up(&mut h);
    for k in 0..12_u8 {
        let at = place(&h, track, 0.3 + f32::from(k) * 0.03);
        h.hover_at(at);
        h.step();
        // a pixel is 10 ms or so, in which the body turns about a hundredth of a radian
        assert_stands(&h, (QUATERNION_LABEL, turn(turn_at(tick(&h, at)))), at, 5.0 * NEAR);
    }
    let asked = models_asked(h.state());
    assert!(asked.last.len() > 5, "the lane's icons are models too: {}", asked.last.len());
}

#[test]
fn over_items_the_model_holds_the_last_ones_turn() {
    let (mut h, tracks) = tumble(|s, t| {
        note_models(s);
        s.layout.lane_mut(t.items).form = LaneForm::Icons;
    });
    let first = place(&h, tracks.items, 0.4);
    h.hover_at(first);
    card_up(&mut h);
    for share in [0.42, 0.44, 0.47, 0.53] {
        let at = place(&h, tracks.items, share);
        h.hover_at(at);
        h.step();
        let held = tick(&h, at).div_euclid(ITEM) * ITEM;
        assert_stands(&h, (ITEMS_LABEL, turn(turn_at(held))), at, NEAR);
    }
}

#[test]
fn a_world_with_z_down_shows_the_thing_the_other_way_up() {
    let down = OrientationOwned { up: AxisDirection::MinusZ, ..quaternion([3, 0, 1, 2]) };
    let (mut h, track) = series(down);
    // level at the start: its own top points to the world's Z, which is down here
    let at = place(&h, track, 0.001);
    h.hover_at(at);
    card_up(&mut h);
    let (_, got, _) = card(&h).expect("a model");
    let own = turn(turn_at(tick(&h, at))).turned([0.0, 0.0, 1.0]);
    let shown = got.turned([0.0, 0.0, 1.0]);
    assert!((shown[2] + own[2]).abs() < 0.01, "its top shown at {shown:?}, told at {own:?}");
}

#[test]
fn numbers_that_are_no_turn_are_told_in_words() {
    // each part is the same number: four of them are not of length 1
    let (mut h, track) = series(quaternion([3, 3, 3, 3]));
    let at = place(&h, track, 0.5);
    h.hover_at(at);
    card_up(&mut h);
    assert!(card(&h).is_some(), "drawn as near as it can be");
    assert!(h.query_all_by_label_contains("not a rotation").count() > 0, "with what is wrong");
}

#[test]
fn no_value_shows_no_model() {
    // the first sample alone in sight; its x, y and z are 0
    let (mut h, tracks) = tumble(|s, t| {
        let state = &mut *s;
        drawn_as(state, t.quaternion, quaternion([0, 0, 0, 0]));
        let clock = eventfull_samples::ns_clock().expect("a clock");
        let anchor = eventfull_time::AxisAnchor::new(clock.key(), Tick(0));
        let secs = eventfull_time::FloatSecs::of;
        let window = eventfull_view::Window::new(anchor, secs(0.0), secs(0.009)).expect("a window");
        state.view = eventfull_view::ViewState::new(clock, window).expect("a view");
    });
    let at = place(&h, tracks.quaternion, 0.5);
    h.hover_at(at);
    card_up(&mut h);
    assert_eq!(card(&h), None, "not the zero position");
    assert!(h.query_all_by_label_contains("no value").count() > 0, "why");
}

#[test]
fn without_models_the_card_shows_the_axes() {
    let (mut h, tracks) = tumble(|s, t| s.layout.lane_mut(t.items).form = LaneForm::Icons);
    let at = place(&h, tracks.items, 0.4);
    h.hover_at(at);
    card_up(&mut h);
    h.snapshot("orientation_card_axes");
}

#[test]
fn the_card_stands_by_the_playhead_only_while_a_hand_drags_it() {
    let (mut h, track) = series(quaternion([3, 0, 1, 2]));
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::COMMAND,
    };
    // Ctrl (Cmd on a Mac) makes a drag on the lanes one of the playhead
    h.event(Event::ModifiersChanged(Modifiers::COMMAND));
    let from = place(&h, track, 0.4);
    h.event(Event::PointerMoved(from));
    h.event(press(from, true));
    h.step();
    for share in [0.45, 0.5, 0.55] {
        let at = place(&h, track, share);
        h.event(Event::PointerMoved(at));
        h.step();
        // the cursor moves after the lanes are read: the card follows in the next frame
        h.step();
        h.step();
        let cursor = h.state().view.cursor().expect("a cursor");
        let (_, got, _) = card(&h).expect("a model by the playhead");
        assert!(got.angle_to(turn(turn_at(cursor.0))) < NEAR, "at {cursor:?}");
    }
    h.event(press(place(&h, track, 0.55), false));
    for _ in 0..3 {
        h.step();
    }
    assert_eq!(card(&h), None, "let go");
    h.state_mut().view.transport_mut().play(eventfull_view::Speed::FORWARD);
    for _ in 0..5 {
        h.step();
        assert_eq!(card(&h), None, "none while it plays");
    }
}

#[test]
fn a_resting_pointer_asks_for_no_frame() {
    let (mut h, track) = series(quaternion([3, 0, 1, 2]));
    let at = place(&h, track, 0.4);
    h.hover_at(at);
    card_up(&mut h);
    settle(&mut h, 8);
    for _ in 0..120 {
        h.step();
        if !h.ctx.has_requested_repaint() {
            assert!(card(&h).is_some(), "the model stays");
            return;
        }
    }
    panic!("a frame is asked for all the time");
}
