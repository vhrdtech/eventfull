//! Selecting with the pointer (IX-2): a drag over lanes selects a range on their tracks, Shift extends it, clicks select
//! items, and an item run becomes a range and back.

use std::ops::Range;

use egui::{Event, Modifiers, PointerButton, Pos2, Rect, pos2};
use egui_kittest::Harness;
use eventfull_core::{ItemRef, TrackId};
use eventfull_samples::store::{CHUNK_NS, SampleStore};
use eventfull_time::{FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::window::LaneDrag;
use eventfull_view::{ViewContext, ViewState, Window};

use crate::widget::{State, harness, harness_of, settle, state_of, until};

/// Presses the primary button at `from`, moves to `to`, releases there, `modifiers` held throughout; a frame each.
pub(crate) fn drag(h: &mut Harness<'_, State>, modifiers: Modifiers, from: Pos2, to: Pos2) {
    let press = |pos, pressed| Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers };
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::PointerMoved(from));
    h.event(press(from, true));
    h.step();
    h.event(Event::PointerMoved(to));
    h.step();
    h.event(press(to, false));
    h.step();
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

/// A click at `at` with `modifiers` held.
pub(crate) fn click(h: &mut Harness<'_, State>, modifiers: Modifiers, at: Pos2) {
    let press = |pressed| Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers };
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::PointerMoved(at));
    h.event(press(true));
    h.step();
    h.event(press(false));
    h.step();
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

pub(crate) fn lane_rect(h: &Harness<'_, State>, track: TrackId) -> Rect {
    h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the lane on screen")
}

/// The tracks on screen from the top, with their lanes.
fn lanes(h: &Harness<'_, State>) -> Vec<(TrackId, Rect)> {
    let mut l: Vec<_> = h.state().sample.tracks.iter().map(|t| (*t, lane_rect(h, *t))).collect();
    l.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
    l
}

/// The marks of the events lane of `track`, each with where its middle is on screen, apart from their neighbours.
pub(crate) fn marks(h: &Harness<'_, State>, track: TrackId) -> Vec<(Pos2, Range<u64>, Tick)> {
    let rect = lane_rect(h, track);
    let t = h.state().timeline.as_ref().expect("shown");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("an event lane")
    };
    lane.marks
        .windows(3)
        .filter(|w| w[1].along0 - w[0].along1 > 8.0 && w[2].along0 - w[1].along1 > 8.0)
        .map(|w| {
            let m = &w[1];
            let x = rect.min.x + f64::midpoint(m.along0, m.along1) as f32;
            (pos2(x, rect.center().y), m.ordinals.clone(), m.start)
        })
        .collect()
}

/// A point on the lane of `track` farther than 20 points from every mark.
pub(crate) fn empty_spot(h: &Harness<'_, State>, track: TrackId) -> Option<Pos2> {
    let rect = lane_rect(h, track);
    let t = h.state().timeline.as_ref().expect("shown");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("an event lane")
    };
    lane.marks.windows(2).find(|w| w[1].along0 - w[0].along1 > 40.0).map(|w| {
        let along = f64::midpoint(w[0].along1, w[1].along0);
        pos2(rect.min.x + along as f32, rect.center().y)
    })
}

/// How many items the evenly spaced track holds.
const EVENLY: u32 = 12;

/// The harness over the samples and a track of [EVENLY] items spread evenly over the window, settled.
pub(crate) fn evenly(seed: u64) -> (Harness<'static, State>, TrackId) {
    let sample = SampleStore::new(seed).expect("sample store");
    let track = sample.chunk_events("evenly", 1, EVENLY).expect("the track");
    let mut st = state_of(sample);
    let w = Window::new(st.view.window().anchor(), FloatSecs::of(0.0), FloatSecs::of(CHUNK_NS as f64 * 1e-9)).expect("a window");
    st.view.set_window(w).expect("the window");
    let mut h = harness_of(st);
    settle(&mut h, 8);
    (h, track)
}

pub(crate) fn items(h: &Harness<'_, State>) -> Vec<u64> {
    h.state().view.selection().items().iter().map(|i| i.ordinal).collect()
}

#[test]
fn a_drag_over_two_lanes_selects_a_range_on_their_tracks_that_linked_views_share() {
    let mut h = harness(21);
    settle(&mut h, 8);
    let ctx = ViewContext::new(h.state().view.clock().key());
    h.state_mut().view.link(&ctx).expect("same clock");
    let mut other = ViewState::new(h.state().view.clock().clone(), h.state().view.window()).expect("a view");
    other.link(&ctx).expect("same clock");
    let l = lanes(&h);
    let x = |f: f32| l[0].1.left() + l[0].1.width() * f;
    h.state_mut().view.set_cursor(None);
    drag(&mut h, Modifiers::NONE, pos2(x(0.3), l[0].1.center().y), pos2(x(0.6), l[1].1.center().y));
    let s = h.state().view.selection().clone();
    let range = s.range().expect("a range");
    assert!(range.start() < range.end(), "from the press to the release: {range:?}");
    let mut two = vec![l[0].0, l[1].0];
    two.sort_unstable();
    assert_eq!(s.tracks(), Some(two.as_slice()), "on the two lanes' tracks only");
    assert!(!s.covers(l[2].0), "not the third");
    assert_eq!(h.state().view.cursor(), None, "a drag that selects leaves the cursor");
    assert!(other.sync(), "the linked view hears");
    assert_eq!(other.selection(), &s, "and shows the same range on the same tracks");

    drag(&mut h, Modifiers::SHIFT, pos2(x(0.9), l[2].1.center().y), pos2(x(0.8), l[2].1.center().y));
    let wider = h.state().view.selection().clone();
    let r = wider.range().expect("a range");
    assert_eq!(r.start(), range.start(), "Shift keeps the far end");
    assert!(r.end() > range.end(), "and moves the near one: {r:?} after {range:?}");
    assert!(l.iter().all(|(t, _)| wider.covers(*t)), "the third lane joins");

    drag(&mut h, Modifiers::COMMAND, pos2(x(0.5), l[0].1.center().y), pos2(x(0.4), l[0].1.center().y));
    assert!(h.state().view.cursor().is_some(), "Ctrl-drag scrubs");
    assert_eq!(h.state().view.selection(), &wider, "and leaves the selection");

    h.state_mut().timeline.as_mut().expect("shown").set_lane_drag(LaneDrag::Scrub);
    let before = h.state().view.cursor();
    drag(&mut h, Modifiers::NONE, pos2(x(0.2), l[1].1.center().y), pos2(x(0.25), l[1].1.center().y));
    assert_ne!(h.state().view.cursor(), before, "with LaneDrag::Scrub a plain drag scrubs");
    assert_eq!(h.state().view.selection(), &wider, "and selects nothing");
}

#[test]
fn clicks_select_items_shift_extends_the_run_and_ctrl_toggles() {
    let (mut h, track) = evenly(22);
    let m = marks(&h, track);
    assert!(m.len() >= 6, "marks apart enough to click: {}", m.len());
    let (a, b, c) = (&m[1], &m[3], &m[5]);
    click(&mut h, Modifiers::NONE, a.0);
    assert_eq!(items(&h), a.1.clone().collect::<Vec<_>>(), "a click selects the mark's items");
    let run = h.state().view.selection().items()[0].run;
    assert!(h.state().view.selection().items().iter().all(|i| i.track == track && i.run == run));
    click(&mut h, Modifiers::SHIFT, c.0);
    let span: Vec<u64> = (a.1.start..c.1.end).collect();
    assert_eq!(items(&h), span, "Shift selects the run from the first item clicked");
    click(&mut h, Modifiers::COMMAND, b.0);
    let without: Vec<u64> = span.iter().copied().filter(|o| !b.1.contains(o)).collect();
    assert_eq!(items(&h), without, "Ctrl takes the mark's items out");
    click(&mut h, Modifiers::COMMAND, b.0);
    assert_eq!(items(&h), span, "and puts them back");
    let p = empty_spot(&h, track).expect("room between two marks");
    click(&mut h, Modifiers::NONE, p);
    assert!(h.state().view.selection().is_empty(), "a click between marks lets go");
}

#[test]
fn an_item_run_becomes_a_range_on_its_track_and_back() {
    let (mut h, track) = evenly(23);
    let m = marks(&h, track);
    let (a, c) = (&m[1], &m[4]);
    click(&mut h, Modifiers::NONE, a.0);
    click(&mut h, Modifiers::SHIFT, c.0);
    let run: Vec<ItemRef> = h.state().view.selection().items().to_vec();
    let st = h.state_mut();
    st.timeline.as_mut().expect("shown").selection_to_range(&st.view);
    until(&mut h, "the range", |s| !s.converted.is_empty());
    assert_eq!(h.state().converted, [Ok(())]);
    let s = h.state().view.selection().clone();
    let range = s.range().expect("a range");
    assert_eq!(range.start(), a.2, "from the first item's start");
    assert!(range.end() >= c.2, "past the last item's start: {range:?}");
    assert_eq!(s.tracks(), Some(&[track][..]), "on the items' track");
    assert_eq!(s.items(), &[], "the items let go");

    h.state_mut().converted.clear();
    let st = h.state_mut();
    st.timeline.as_mut().expect("shown").selection_to_items(&st.view);
    until(&mut h, "the items", |s| !s.converted.is_empty());
    assert_eq!(h.state().converted, [Ok(())]);
    let back = h.state().view.selection();
    assert_eq!(back.range(), None, "the range let go");
    assert!(run.iter().all(|i| back.items().contains(i)), "every item of the run is back");
    assert!(back.items().iter().all(|i| i.track == track), "and only items of its track");
}
