//! A lane's size set by a drag on its lower edge (TL-135) among lanes in folding groups: the lane keeps its place in
//! the order and in its group, whichever way time runs, beside a folded group and at the end of the list.

use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_timeline::widget::Timeline;
use eventfull_view::lanes::Entry;
use eventfull_view::{GroupKeyOwned, Orientation};

use crate::widget::{State, drag, harness_of, settle, state_of};

/// Items of each extra track.
const ITEMS: u32 = 50;

/// The sample store with four tracks in two groups, `sensors` and `solver`, and the harness over it, time running as
/// `o` says; the tracks in path order.
fn grouped(o: Orientation) -> (Harness<'static, State>, [TrackId; 4]) {
    let sample = SampleStore::new(11).expect("sample store");
    let tracks = ["sensors.ranges", "sensors.walls", "solver.phase", "solver.status"]
        .map(|label| sample.chunk_events(label, 1, ITEMS).expect("an events track"));
    let mut state = state_of(sample);
    state.layout.arrangement.orientation = o;
    let mut h = harness_of(state);
    settle(&mut h, 8);
    (h, tracks)
}

/// The lane list as lines: `+name` for an open group, `-name` for a folded one, a track's label for its lane.
fn rows(t: &Timeline) -> Vec<String> {
    t.lanes()
        .groups
        .iter()
        .flat_map(|g| g.pinned.iter().chain(&g.entries))
        .map(|e| match e {
            Entry::Group { label, collapsed, .. } => format!("{}{label}", if *collapsed { '-' } else { '+' }),
            Entry::Track { track, .. } => t.tracks().get(*track).map_or_else(|| format!("{track:?}"), |f| f.label.clone()),
            Entry::View { view, .. } => format!("view {view}"),
        })
        .collect()
}

fn timeline<'h>(h: &'h Harness<'_, State>) -> &'h Timeline {
    h.state().timeline.as_ref().expect("shown once")
}

/// The head of `track`'s lane on screen and its size across the time axis.
fn lane(h: &Harness<'_, State>, track: TrackId, o: Orientation) -> (egui::Rect, f32) {
    let t = timeline(h);
    let head = t.head_rect(track).expect("the lane's head on screen");
    let body = t.lane_rect(track).expect("the lane's body on screen");
    (
        head,
        if o == Orientation::Horizontal {
            body.height()
        } else {
            body.width()
        },
    )
}

/// Drags the lower edge of `track`'s lane by `by` points across the time axis, then checks that the lane list is
/// still `want`, the lane's head starts where it did and the lane has its new size.
fn resize(h: &mut Harness<'static, State>, (track, o): (TrackId, Orientation), by: f32, want: &[String]) {
    let (head, size) = lane(h, track, o);
    let (edge, step) = match o {
        Orientation::Horizontal => (egui::pos2(head.center().x, head.bottom()), egui::vec2(0.0, by)),
        Orientation::Vertical => (egui::pos2(head.right(), head.center().y), egui::vec2(by, 0.0)),
    };
    drag(h, edge, step, egui::PointerButton::Primary);
    let kept = h.state().layout.lane(track).and_then(|d| d.size_px(o));
    assert_eq!(kept, Some((size + by).round() as u16), "the size kept in the layout");
    settle(h, 8);
    assert_eq!(rows(timeline(h)), want, "the lanes keep their order and groups after a drag by {by}");
    let (now, resized) = lane(h, track, o);
    assert_eq!(now.min, head.min, "the lane's head stays where it was");
    assert_eq!(resized, size + by, "the lane drawn at its new size");
}

/// The last lane of a group, dragged down then up, stays the last of its group, open, and in place: with time across
/// and with time down.
#[test]
fn the_last_lane_of_a_group_keeps_its_place_while_resized() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, [_, walls, ..]) = grouped(o);
        let want = rows(timeline(&h));
        let at = want.iter().position(|r| r == "+sensors").expect("the sensors group");
        assert_eq!(want.get(at + 2..at + 4), Some(&["sensors.walls".to_owned(), "+solver".to_owned()][..]), "{want:?}");
        resize(&mut h, (walls, o), 30.0, &want);
        resize(&mut h, (walls, o), -20.0, &want);
    }
}

/// The last lane of a group above a folded group keeps its place; the folded group stays folded. Up first: the drag
/// down takes its edge past the lanes' far end.
#[test]
fn a_lane_above_a_folded_group_keeps_its_place_while_resized() {
    let (mut h, [_, walls, ..]) = grouped(Orientation::Horizontal);
    let solver = GroupKeyOwned::Path { segments: vec!["solver".to_owned()] };
    h.state_mut().layout.set_collapsed(&solver, true);
    settle(&mut h, 8);
    let want = rows(timeline(&h));
    assert!(want.contains(&"-solver".to_owned()), "{want:?}");
    resize(&mut h, (walls, Orientation::Horizontal), -20.0, &want);
    resize(&mut h, (walls, Orientation::Horizontal), 30.0, &want);
}

/// The last lane of the list, at the end of the last group, keeps its place while resized; up first, as above.
#[test]
fn the_last_lane_of_the_list_keeps_its_place_while_resized() {
    let (mut h, [.., status]) = grouped(Orientation::Horizontal);
    let want = rows(timeline(&h));
    assert_eq!(want.last().map(String::as_str), Some("solver.status"), "{want:?}");
    resize(&mut h, (status, Orientation::Horizontal), -20.0, &want);
    resize(&mut h, (status, Orientation::Horizontal), 30.0, &want);
}

/// A drag on a lane's edge held past the lower end of the lanes scrolls them on, frame after frame, and the lane grows
/// with the scroll so its edge stays at the pointer; held past the upper end, the lanes scroll back (TL-135).
#[test]
fn a_drag_past_an_end_of_the_lanes_scrolls_them() {
    let o = Orientation::Horizontal;
    let (mut h, [.., status]) = grouped(o);
    let area = timeline(&h).bodies_rect().expect("lanes on screen");
    let (head, size) = lane(&h, status, o);
    let edge = egui::pos2(head.center().x, head.bottom());
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    let top = |h: &Harness<'_, State>| timeline(h).head_rect(status).expect("the lane's head on screen").top();
    h.event(egui::Event::PointerMoved(edge));
    h.event(press(edge, true));
    h.step();
    let below = egui::pos2(edge.x, area.bottom() + 20.0);
    h.event(egui::Event::PointerMoved(below));
    h.step();
    let top0 = top(&h);
    for _ in 0..20 {
        h.step();
        assert!(h.ctx.has_requested_repaint(), "a frame past the end asks for the next");
    }
    let scrolled = top0 - top(&h);
    assert!(scrolled > 10.0, "the lanes scrolled on: {scrolled}");
    let kept = h.state().layout.lane(status).and_then(|d| d.size_px(o)).map(f32::from).expect("a size");
    let want = size + (below.y - edge.y) + (head.top() - top(&h));
    assert!((kept - want).abs() <= 1.0, "the edge at the pointer: {kept} for {want}");
    let above = egui::pos2(edge.x, area.top() - 20.0);
    h.event(egui::Event::PointerMoved(above));
    h.step();
    let top1 = top(&h);
    for _ in 0..10 {
        h.step();
    }
    assert!(top(&h) > top1 + 5.0, "the lanes scrolled back: {} after {top1}", top(&h));
    h.event(press(above, false));
    h.step();
    assert!(
        h.state().resized.last().is_some_and(|r| r.done && r.track == LaneTrack::of(status)),
        "kept on release"
    );
    let still = top(&h);
    h.run_steps(5);
    assert_eq!(top(&h), still, "no scroll after the release");
}

/// A drag on a lane's edge past three times the lanes' area gives it no more than that; the lane, bigger than the
/// view, scrolls (TL-135).
#[test]
fn a_lane_dragged_past_three_times_the_view_stays_at_that_size() {
    let o = Orientation::Horizontal;
    let (mut h, [.., status]) = grouped(o);
    let view = timeline(&h).lanes_view_px();
    let max = (view * 3.0).round();
    let (head, size) = lane(&h, status, o);
    let edge = egui::pos2(head.center().x, head.bottom());
    drag(&mut h, edge, egui::vec2(0.0, max * 2.0 - size), egui::PointerButton::Primary);
    let kept = h.state().layout.lane(status).and_then(|d| d.size_px(o)).map(f32::from).expect("a size");
    assert!((kept - max).abs() <= 1.0, "held to three times the view, {view}: {kept}");
    settle(&mut h, 8);
    let (_, drawn) = lane(&h, status, o);
    assert!((drawn - max).abs() <= 1.0, "drawn at the size held: {drawn} for {max}");
    assert!(drawn > view, "bigger than the view, which scrolls: {drawn} over {view}");
    // dragged further still, it stays at the same size
    let edge = egui::pos2(edge.x, lane(&h, status, o).0.bottom());
    drag(&mut h, edge, egui::vec2(0.0, 500.0), egui::PointerButton::Primary);
    let kept = h.state().layout.lane(status).and_then(|d| d.size_px(o)).map(f32::from).expect("a size");
    assert!((kept - max).abs() <= 1.0, "a further drag keeps it there: {kept} for {max}");
}
