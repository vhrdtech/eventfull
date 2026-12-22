//! Lanes selected and moved by their heads (TL-18).

use std::collections::BTreeSet;

use egui::{Event, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_timeline::widget::{LaneId, Timeline};
use eventfull_view::Orientation;
use eventfull_view::lanes::Entry;

use crate::widget::{State, harness_of, settle, state_of};

/// Items of each extra track.
const ITEMS: u32 = 50;

/// The sample store with three `sensors` tracks and two `solver` ones, time running as `o` says.
fn grouped(o: Orientation) -> (Harness<'static, State>, [TrackId; 5]) {
    let sample = SampleStore::new(11).expect("sample store");
    let tracks = ["sensors.a", "sensors.b", "sensors.c", "solver.d", "solver.e"]
        .map(|label| sample.chunk_events(label, 1, ITEMS).expect("an events track"));
    let mut state = state_of(sample);
    state.layout.arrangement.orientation = o;
    let mut h = harness_of(state);
    settle(&mut h, 8);
    (h, tracks)
}

fn timeline<'h>(h: &'h Harness<'_, State>) -> &'h Timeline {
    h.state().timeline.as_ref().expect("shown once")
}

/// The groups and lanes from the `sensors` group on: `+name` for a group, a track's label for its lane.
fn rows(h: &Harness<'_, State>) -> Vec<String> {
    let t = timeline(h);
    let entries = t.lanes().groups.iter().flat_map(|g| &g.entries);
    let rows = entries.map(|e| match e {
        Entry::Group { label, .. } => format!("+{label}"),
        Entry::Track { track, .. } => t.tracks().get(*track).expect("known").label.clone(),
        Entry::View { view, .. } => format!("view {view}"),
    });
    rows.skip_while(|r| !r.starts_with("+s")).collect()
}

fn head(h: &Harness<'_, State>, track: TrackId) -> egui::Rect {
    timeline(h).head_rect(track).expect("on screen")
}

fn press(h: &mut Harness<'static, State>, pos: Pos2, pressed: bool, modifiers: Modifiers) {
    h.event(Event::PointerMoved(pos));
    h.event(Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers });
    h.step();
}

fn click(h: &mut Harness<'static, State>, track: TrackId, modifiers: Modifiers) {
    let at = head(h, track).center();
    h.event(Event::ModifiersChanged(modifiers));
    press(h, at, true, modifiers);
    press(h, at, false, modifiers);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

fn selected(h: &Harness<'_, State>) -> BTreeSet<TrackId> {
    let lanes = timeline(h).selected_lanes().filter_map(|l| match l {
        LaneId::Track(LaneTrack { track, .. }) => Some(*track),
        LaneId::View(_) => None,
    });
    lanes.collect()
}

/// Presses the head of `track` and moves the pointer to `to` in steps, still held.
fn hold(h: &mut Harness<'static, State>, track: TrackId, to: Pos2) {
    let from = head(h, track).center();
    press(h, from, true, Modifiers::NONE);
    for i in 1..=10 {
        h.event(Event::PointerMoved(from + (to - from) * (i as f32 / 10.0)));
        h.step();
    }
}

fn drag(h: &mut Harness<'static, State>, track: TrackId, to: Pos2) {
    hold(h, track, to);
    press(h, to, false, Modifiers::NONE);
    settle(h, 20);
}

#[test]
fn clicks_on_heads_select_lanes_and_escape_lets_go() {
    let (mut h, [a, b, c, d, _]) = grouped(Orientation::Horizontal);
    click(&mut h, a, Modifiers::NONE);
    assert_eq!(selected(&h), BTreeSet::from([a]));
    click(&mut h, c, Modifiers::SHIFT);
    assert_eq!(selected(&h), BTreeSet::from([a, b, c]));
    click(&mut h, b, Modifiers::COMMAND);
    click(&mut h, d, Modifiers::COMMAND);
    assert_eq!(selected(&h), BTreeSet::from([a, c, d]));
    h.key_press(Key::Escape);
    h.step();
    assert_eq!(selected(&h), BTreeSet::from([]));
}

#[test]
fn a_dragged_head_moves_its_lane_in_its_group_and_into_another() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, [a, _, c, d, _]) = grouped(o);
        assert_eq!(
            rows(&h),
            ["+sensors", "sensors.a", "sensors.b", "sensors.c", "+solver", "solver.d", "solver.e"],
            "{o:?}"
        );
        let past = |r: egui::Rect| match o {
            Orientation::Horizontal => r.center() + egui::vec2(0.0, r.height() * 0.05),
            Orientation::Vertical => r.center() + egui::vec2(r.width() * 0.05, 0.0),
        };
        let to = past(head(&h, c));
        drag(&mut h, a, to);
        assert_eq!(
            rows(&h),
            ["+sensors", "sensors.b", "sensors.c", "sensors.a", "+solver", "solver.d", "solver.e"],
            "{o:?}"
        );
        let to = past(head(&h, d));
        drag(&mut h, a, to);
        assert_eq!(
            rows(&h),
            ["+sensors", "sensors.b", "sensors.c", "+solver", "solver.d", "sensors.a", "solver.e"],
            "{o:?}"
        );
    }
}

#[test]
fn a_drag_eases_the_lanes_aside_and_escape_puts_them_back() {
    let (mut h, [a, _, c, ..]) = grouped(Orientation::Horizontal);
    let (before, layout) = (rows(&h), h.state().layout.clone());
    let to = head(&h, c).center();
    hold(&mut h, a, to);
    if let Ok(dir) = std::env::var("ORGANIZE_SHOTS") {
        h.render().expect("rendered").save(format!("{dir}/held.png")).expect("saved");
    }
    assert_ne!(rows(&h), before);
    h.key_press(Key::Escape);
    settle(&mut h, 20);
    assert_eq!(rows(&h), before);
    assert_eq!(h.state().layout, layout);
}

/// A group's first lane, held and moved a little, stays in its group, with time down too.
#[test]
fn a_small_drag_leaves_a_group_s_first_lane_where_it_was() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, [.., d, _]) = grouped(o);
        let (before, layout) = (rows(&h), h.state().layout.clone());
        let to = head(&h, d).center() - egui::vec2(6.0, 6.0);
        drag(&mut h, d, to);
        assert_eq!(rows(&h), before, "{o:?}");
        assert_eq!(h.state().layout, layout, "{o:?}");
    }
}
