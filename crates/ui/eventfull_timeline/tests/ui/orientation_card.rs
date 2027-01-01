//! The model in the card over an orientation's lane (TL-390): it stands as the track does at the pointer's tick, in a series
//! and in a struct, turns with the pointer, says why there is none, and stands beside the playhead only while a hand drags it.

use egui::{Event, Modifiers, PointerButton, Pos2, Rect};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_orientation::{AxisDirection, FormOwned, OrientationOwned, SourceOwned, TrackOrientationsOwned, Turn};
use eventfull_samples::HOST;
use eventfull_samples::attitude::{AttitudeTracks, ITEMS_LABEL, QUATERNION_LABEL, turn_at, write_attitude_on};
use eventfull_time::{Clock, ClockKey, ClockMap, FloatSecs, MapSegment, Rounding, Tick, TickSpan};
use eventfull_view::card::CardClock;
use eventfull_view::icons::LaneForm;
use eventfull_view::series::CursorReadout;
use exact_units::{Magnitude, Ratio64};

use crate::orientation::{NEAR, icons, tumble, tumble_by, turns};
use crate::widget::{State, card_up, menu_click, models_asked, note_models, open_menu, settle, until};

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

/// Drags the playhead from `from` to each of `to` along the lane of `track`, `check` after each, and lets go.
fn drag_playhead(h: &mut Harness<'static, State>, track: TrackId, (from, to): (f32, &[f32]), check: impl Fn(&Harness<'_, State>)) {
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::COMMAND,
    };
    // Ctrl (Cmd on a Mac) makes a drag on the lanes one of the playhead
    h.event(Event::ModifiersChanged(Modifiers::COMMAND));
    let mut at = place(h, track, from);
    h.event(Event::PointerMoved(at));
    h.event(press(at, true));
    h.step();
    for share in to {
        at = place(h, track, *share);
        h.event(Event::PointerMoved(at));
        // the cursor moves after the lanes are read: the card follows in the next frame
        for _ in 0..3 {
            h.step();
        }
        check(h);
    }
    h.event(press(at, false));
    for _ in 0..3 {
        h.step();
    }
}

fn cursor(h: &Harness<'_, State>) -> i64 {
    h.state().view.cursor().expect("a cursor").0
}

#[test]
fn the_card_stands_by_the_playhead_only_while_a_hand_drags_it() {
    let (mut h, track) = series(quaternion([3, 0, 1, 2]));
    drag_playhead(&mut h, track, (0.4, &[0.45, 0.5, 0.55]), |h| {
        let (_, got, _) = card(h).expect("a model by the playhead");
        assert!(got.angle_to(turn(turn_at(cursor(h)))) < NEAR, "at {}", cursor(h));
    });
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

/// The sensor's own clock, ticking a million times a second.
fn sensor() -> Clock {
    eventfull_samples::clock(ClockKey(0x1E0), Magnitude::pow10(6), "imu").expect("a clock")
}

/// Where the sensor's tick 0 lies on the view's clock in [placed], ns, and the seconds of it that have no place there.
const SENSOR_AT: i64 = 1_000_000_000;
const HOLE_S: (i64, i64) = (4, 6);

/// The sensor's clock on the view's: a microsecond a tick from [SENSOR_AT], with a hole over [HOLE_S].
fn placed() -> ClockMap {
    let us = Ratio64::new(1000, 1).expect("a slope");
    let from = |s: i64, end: Option<i64>| {
        let at = Tick(SENSOR_AT + s * 1_000_000_000);
        MapSegment::new(Tick(s * 1_000_000), end.map(|e| Tick(e * 1_000_000)), at, us, 0).expect("a segment")
    };
    ClockMap::new(sensor().key(), HOST, vec![from(0, Some(HOLE_S.0)), from(HOLE_S.1, None)]).expect("a map")
}

/// The tumble on the sensor's clock, with `map` to the view's: its series as `form`, its struct as icons.
fn on_sensor(map: Option<&ClockMap>, form: LaneForm) -> (Harness<'static, State>, AttitudeTracks) {
    tumble_by(
        |store| write_attitude_on(store, &sensor(), map),
        |s, t| {
            drawn_as(s, t.quaternion, quaternion([3, 0, 1, 2]));
            let lane = s.layout.lane_mut(t.quaternion);
            (lane.form, lane.cursor_readout) = (form, CursorReadout::Interpolated);
            s.layout.lane_mut(t.items).form = LaneForm::Icons;
        },
    )
}

/// The card says the time `at` of `clock`, as finely as the screen tells two apart.
fn assert_says(h: &Harness<'_, State>, clock: &Clock, at: Tick) {
    let t = h.state().timeline.as_ref().and_then(|t| t.bodies_rect()).expect("lanes on screen");
    let point = FloatSecs::of(h.state().view.window().span().get() / f64::from(t.width()));
    let said = CardClock { clock, point: Some(point) }.stretch(TickSpan::instant(at)).when;
    assert!(h.query_all_by_label(&said).count() > 0, "the card says {said}");
}

#[test]
fn through_a_clock_map_the_model_stands_as_the_track_does_there() {
    for form in [LaneForm::Icons, LaneForm::Auto] {
        let (mut h, tracks) = on_sensor(Some(&placed()), form);
        let host = h.state().view.clock().clone();
        for (track, label) in [(tracks.quaternion, QUATERNION_LABEL), (tracks.items, ITEMS_LABEL)] {
            for share in [0.23, 0.38, 0.81] {
                let at = place(&h, track, share);
                h.hover_at(at);
                card_up(&mut h);
                let (now, is_series) = (tick(&h, at), track == tracks.quaternion);
                let own = now - SENSOR_AT;
                let held = if is_series { own } else { own.div_euclid(ITEM) * ITEM };
                assert_stands(&h, (label, turn(turn_at(held))), at, 5.0 * NEAR);
                assert_says(&h, &host, Tick(now));
            }
        }
    }
}

/// Through a clock map a lane and an icon row draw their icons where the view's clock has the track's ticks, each with the value
/// there, and none in a hole of the map (TL-391).
#[test]
fn through_a_clock_map_a_lane_draws_its_icons() {
    for form in [LaneForm::Icons, LaneForm::IconsAndData] {
        let (h, tracks) = on_sensor(Some(&placed()), form);
        for (track, is_series) in [(tracks.quaternion, true), (tracks.items, false)] {
            let t = h.state().timeline.as_ref().expect("timeline");
            let lane = if is_series && form == LaneForm::IconsAndData {
                t.icon_row(track).expect("a row of icons")
            } else {
                icons(&h, track).expect("an icon lane")
            };
            assert!(lane.icons.len() > 5, "{track:?} as {form:?}: {}", lane.icons.len());
            let width = f64::from(t.lane_rect(track).expect("on screen").width());
            let (mut before, mut after) = (0, 0);
            for icon in &lane.icons {
                // the window is the view's first 10 s; the sensor's tick is a microsecond
                let view_s = icon.along / width * 10.0;
                let own_s = icon.tick.0 as f64 / 1e6;
                assert!((view_s - own_s - 1.0).abs() < 1e-3, "{track:?}: {own_s} s drawn at {view_s} s");
                assert!(!(4.0..6.0).contains(&own_s), "{track:?}: none in the hole: {own_s} s");
                if own_s < 4.0 {
                    before += 1;
                } else {
                    after += 1;
                }
                let value = lane.value(icon);
                let value = value.as_ref().filter(|v| !is_series || v.held <= icon.tick);
                assert!(value.is_some() || own_s < 0.0 || own_s > 9.0, "{track:?}: a value at {own_s} s");
            }
            assert!(before > 1 && after > 1, "{track:?}: on both sides of the hole");
        }
        assert_eq!(h.query_all_by_label_contains("clock map").count(), 0, "{form:?}: no word of a fault");
    }
}

/// A lane's icons read the tracks beside it at their own ticks, the one at the cursor at the cursor's (TL-391).
#[test]
fn through_a_clock_map_icons_read_the_tracks_beside_theirs() {
    let (mut h, tracks) = on_sensor(Some(&placed()), LaneForm::Auto);
    let [roll, ..] = tracks.angles;
    open_menu(&mut h, roll);
    menu_click(&mut h, "Orientation");
    // 2.13 s of the sensor's, on a sample between two icons
    h.state_mut().view.set_cursor(Some(Tick(SENSOR_AT + 2_130_000_000)));
    settle(&mut h, 8);
    let all = turns(&h, roll);
    assert!(all.len() > 5, "{} turns", all.len());
    let lane = icons(&h, roll).expect("an icon lane");
    let at_cursor = lane.at_cursor().expect("one at the cursor");
    assert_eq!(lane.value(at_cursor).map(|v| v.tick), Some(Tick(2_130_000)));
    for (t, got) in all {
        let read = if t == at_cursor.tick.0 { 2_130_000 } else { t };
        let off = got.angle_to(turn(turn_at(read * 1000)));
        assert!(off < NEAR, "at {t}: {off} rad off");
    }
}

#[test]
fn in_a_hole_of_the_clock_map_there_is_no_card_of_the_model() {
    for form in [LaneForm::Icons, LaneForm::Auto] {
        let (mut h, tracks) = on_sensor(Some(&placed()), form);
        for track in [tracks.quaternion, tracks.items] {
            // before the sensor's first tick, and in the hole from 5 s to 7 s
            for (share, stands) in [(0.3, true), (0.05, false), (0.3, true), (0.6, false)] {
                let at = place(&h, track, share);
                h.hover_at(at);
                if stands {
                    card_up(&mut h);
                }
                // a card over nothing stays for its grace time, as over a gap crossed
                let what = format!("a model {stands} at {share} as {form:?}");
                until(&mut h, &what, |s| {
                    let large = models_asked(s).last.iter().any(|(_, _, r)| r.width() >= CARD_MIN_PX);
                    large == stands
                });
            }
        }
    }
}

#[test]
fn on_a_clock_of_its_own_the_model_and_the_time_are_its_group_s() {
    for form in [LaneForm::Icons, LaneForm::Auto] {
        let (mut h, tracks) = on_sensor(None, form);
        let lanes = h.state().timeline.as_ref().expect("timeline").lanes();
        assert!(lanes.groups.iter().any(|g| !g.main && g.clock == sensor().key()), "a group of its own");
        for (track, label) in [(tracks.quaternion, QUATERNION_LABEL), (tracks.items, ITEMS_LABEL)] {
            for share in [0.13, 0.48, 0.81] {
                let at = place(&h, track, share);
                h.hover_at(at);
                card_up(&mut h);
                // the group starts at its first item, tick 0, where the run starts on the view's clock
                let (now, is_series) = (tick(&h, at), track == tracks.quaternion);
                let held = if is_series { now } else { now.div_euclid(ITEM) * ITEM };
                assert_stands(&h, (label, turn(turn_at(held))), at, 5.0 * NEAR);
                assert_says(&h, &sensor(), Tick(now / 1000));
            }
        }
    }
}

#[test]
fn by_the_dragged_playhead_a_track_on_another_clock_stands_as_it_does_there() {
    for (map, from) in [(Some(placed()), SENSOR_AT), (None, 0)] {
        let (mut h, tracks) = on_sensor(map.as_ref(), LaneForm::Icons);
        drag_playhead(&mut h, tracks.quaternion, (0.2, &[0.25, 0.3]), |h| {
            let (name, got, _) = card(h).expect("a model by the playhead");
            let own = cursor(h) - from;
            let held = if name == QUATERNION_LABEL {
                own
            } else {
                own.div_euclid(ITEM) * ITEM
            };
            assert!(got.angle_to(turn(turn_at(held))) < 5.0 * NEAR, "{name} at {own}");
        });
        assert_eq!(card(&h), None, "let go");
    }
}
