//! The hidden lanes' line under the last head (TL-339): its list, by mouse and by keyboard, and the notice with Undo.

use egui::{Key, Modifiers, Rect};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_core::TrackId;
use eventfull_view::Orientation;

use crate::widget::{State, harness, harness_of, menu_click, open_menu, settle, state};

/// How the line reads with one lane hidden.
const ONE: &str = "1 hidden track";
/// The harness draws this many frames a second of its time.
const FRAMES_PER_S: usize = 60;

fn head(h: &Harness<'_, State>, lane: TrackId) -> Option<Rect> {
    h.state().timeline.as_ref().and_then(|t| t.head_rect(lane))
}

/// Lets a press or a layout just set reach the lanes, then waits for them to stand: before that frame they still do.
fn stand(h: &mut Harness<'_, State>) {
    h.run_steps(3);
    settle(h, 8);
}

/// Hides `lane` from its own menu, and waits for the lanes to stand.
fn hide(h: &mut Harness<'_, State>, lane: TrackId) {
    open_menu(h, lane);
    menu_click(h, "Hide lane");
    stand(h);
    assert!(head(h, lane).is_none(), "left out of the lanes");
}

/// Clicks what is labelled `label` once it is there.
fn click(h: &mut Harness<'_, State>, label: &str) {
    settle(h, 4);
    h.get_by_label(label).click();
    stand(h);
}

/// Nothing hidden, no line; a lane hidden brings the line under the last head, folded. Opened it names the lane, and a
/// click shows the lane again where it stood, the line gone.
#[test]
fn a_hidden_lane_comes_back_from_the_line_by_mouse() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let [frames, _, phase] = h.state().sample.tracks;
    let stood = head(&h, frames).expect("on screen");
    assert!(h.query_by_label(ONE).is_none(), "no line while nothing is hidden");

    hide(&mut h, frames);
    let line = h.get_by_label(ONE).rect();
    let last = head(&h, phase).expect("on screen");
    assert!(line.top() >= last.bottom() - 1.0, "under the last head: {line:?} after {last:?}");
    assert!(h.query_by_label("Show can0.frames").is_none(), "folded");

    click(&mut h, ONE);
    click(&mut h, "Show can0.frames");
    assert_eq!(head(&h, frames), Some(stood), "where it stood");
    assert!(h.query_by_label(ONE).is_none(), "no line again");
}

/// The keyboard alone opens the line and shows the lane again.
#[test]
fn a_hidden_lane_comes_back_from_the_line_by_keyboard() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    hide(&mut h, frames);
    h.get_by_label(ONE).focus();
    h.run_steps(2);
    h.key_press(Key::Enter);
    stand(&mut h);
    h.key_press_modifiers(Modifiers::NONE, Key::Tab);
    h.run_steps(2);
    assert!(h.get_by_label("Show can0.frames").accesskit_node().is_focused(), "the list is the next stop");
    h.key_press(Key::Enter);
    stand(&mut h);
    assert!(head(&h, frames).is_some(), "among the lanes again");
}

/// "Show all" brings every hidden lane back, also with every lane hidden, where no lane's menu is left to do it.
#[test]
fn show_all_brings_back_every_lane_with_none_left() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let tracks = h.state().sample.tracks;
    for t in tracks {
        h.state_mut().layout.lane_mut(t).hidden = true;
    }
    stand(&mut h);
    assert!(tracks.iter().all(|t| head(&h, *t).is_none()), "no lane left");
    click(&mut h, "3 hidden tracks");
    click(&mut h, "Show all");
    assert!(tracks.iter().all(|t| head(&h, *t).is_some()), "every lane again");
}

/// With time down the list opens as a menu over the lanes.
#[test]
fn with_time_down_the_line_opens_a_menu() {
    let mut st = state(3);
    st.layout.arrangement.orientation = Orientation::Vertical;
    let mut h = harness_of(st);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    h.state_mut().layout.lane_mut(frames).hidden = true;
    settle(&mut h, 8);
    click(&mut h, ONE);
    click(&mut h, "Show can0.frames");
    assert!(head(&h, frames).is_some(), "among the lanes again");
}

/// A lane just hidden is named in a notice whose Undo shows it again; the notice goes by itself. A lane hidden before the
/// window opened brings none.
#[test]
fn the_notice_of_a_hidden_lane_undoes_it_and_goes() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    hide(&mut h, frames);
    assert!(h.query_by_label("can0.frames is hidden.").is_some(), "the notice names it");
    click(&mut h, "Undo");
    assert!(head(&h, frames).is_some(), "among the lanes again");
    assert!(h.query_by_label("can0.frames is hidden.").is_none(), "gone with its Undo");

    hide(&mut h, frames);
    // 7 s of frames, a second past its time
    h.run_steps(7 * FRAMES_PER_S);
    assert!(h.query_by_label("can0.frames is hidden.").is_none(), "its time is over");
    assert!(h.query_by_label(ONE).is_some(), "the line stays");

    let mut st = state(3);
    let frames = st.sample.tracks[0];
    st.layout.lane_mut(frames).hidden = true;
    let mut h = harness_of(st);
    settle(&mut h, 8);
    assert!(h.query_by_label(ONE).is_some(), "the line is there");
    assert!(h.query_by_label("can0.frames is hidden.").is_none(), "nothing was just hidden");
}

/// A lane shown alone, hidden or not, stands by itself, in the colour it has among the others: no line counts the others as
/// hidden, and they come back.
#[test]
fn a_lane_alone_leaves_no_line_for_the_others() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let [frames, _, phase] = h.state().sample.tracks;
    h.state_mut().layout.lane_mut(frames).hidden = true;
    settle(&mut h, 8);
    let alone = |h: &mut Harness<'_, State>, lane: Option<TrackId>| {
        h.state_mut().timeline.as_mut().expect("drawn").set_alone(lane.map(Into::into));
        settle(h, 8);
    };
    alone(&mut h, Some(frames));
    assert!(head(&h, frames).is_some(), "the hidden lane shows");
    assert!(head(&h, phase).is_none(), "and no other");
    assert!(h.query_by_label_contains("hidden track").is_none(), "no line");
    alone(&mut h, None);
    assert!(head(&h, phase).is_some(), "the others again");
    assert!(h.query_by_label(ONE).is_some(), "and the line of the one hidden");
}
