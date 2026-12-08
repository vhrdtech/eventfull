//! The card under the pointer (TL-182): one card that stays up while the pointer moves from one lane to the next, its
//! content changed in place, gone after the theme's grace time over nothing or at once off the timeline.

use egui::{Pos2, Rect, Vec2, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Motion;
use eventfull_timeline::widget::Timeline;

use crate::widget::{State, harness_of, settle, state_of, until};

/// The harness's step, in seconds: its frames run on this clock, not the wall's.
const STEP_S: f64 = 1.0 / 60.0;

/// The harness over the sample store with its extra series: the phase's lane and the series lane right under it.
fn neighbours() -> (Harness<'static, State>, TrackId, TrackId) {
    let mut h = harness_of(state_of(SampleStore::with_more_series(5).expect("sample store")));
    settle(&mut h, 8);
    let s = &h.state().sample;
    let phase = s.tracks[2];
    let t = h.state().timeline.as_ref().expect("timeline");
    let below = t.lane_rect(phase).expect("phase on screen").max.y;
    let next = s
        .more
        .iter()
        .copied()
        .filter_map(|k| Some((k, t.lane_rect(k)?)))
        .filter(|(_, r)| r.min.y >= below - 0.5)
        .min_by(|(_, a), (_, b)| a.min.y.total_cmp(&b.min.y))
        .map(|(k, _)| k)
        .expect("a series lane under the phase's");
    (h, phase, next)
}

/// The middle of `track`'s body, at `share` of the bodies' width.
fn in_lane(h: &Harness<'_, State>, track: TrackId, share: f32) -> Pos2 {
    let t = h.state().timeline.as_ref().expect("timeline");
    let lane = t.lane_rect(track).expect("on screen");
    let body = t.bodies_rect().expect("bodies on screen");
    pos2(body.min.x + body.width() * share, lane.center().y)
}

fn popup(h: &Harness<'_, State>) -> Option<Rect> {
    h.state().timeline.as_ref().and_then(Timeline::hover_popup)
}

/// The values the pointer reads on `track`, once the layout read them there.
fn values_on(h: &mut Harness<'_, State>, track: TrackId) -> Vec<String> {
    until(h, "the values at the pointer", |s| {
        s.timeline.as_ref().and_then(Timeline::pointed_values).is_some_and(|(t, ..)| t == track)
    });
    let t = h.state().timeline.as_ref().expect("timeline");
    t.pointed_values().expect("pointed").2.map(str::to_owned).collect()
}

/// Rests the pointer at `at` until the card is up.
fn open_at(h: &mut Harness<'_, State>, at: Pos2) {
    h.hover_at(at);
    until(h, "the card up", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
}

/// The middle of the widest stretch of the sparse errors lane with no item, at least a few points from either.
fn empty_spot(h: &Harness<'_, State>) -> Pos2 {
    let errors = h.state().sample.tracks[1];
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(errors) else {
        panic!("errors laid out")
    };
    let body = t.bodies_rect().expect("bodies on screen");
    let mut ends: Vec<(f64, f64)> = lane.marks.iter().map(|m| m.reach).collect();
    ends.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut gap = (0.0, 0.0);
    let mut from = 0.0_f64;
    for (a, b) in ends.iter().copied().chain([(f64::from(body.width()), f64::from(body.width()))]) {
        if a - from > gap.1 - gap.0 {
            gap = (from, a);
        }
        from = from.max(b);
    }
    assert!(gap.1 - gap.0 > 40.0, "an empty stretch: {gap:?}");
    #[expect(clippy::cast_possible_truncation, reason = "a point on screen")]
    let along = f64::midpoint(gap.0, gap.1) as f32;
    pos2(body.min.x + along, t.lane_rect(errors).expect("on screen").center().y)
}

/// A swipe from one lane to the one under it keeps the one card up every frame, beside the pointer, and its content
/// becomes the new lane's in place.
#[test]
fn the_card_stays_up_from_one_lane_to_the_next() {
    let (mut h, phase, next) = neighbours();
    let from = in_lane(&h, phase, 0.4);
    open_at(&mut h, from);
    let first = values_on(&mut h, phase);
    assert!(first.iter().all(|v| h.query_by_label(v).is_some()), "the card shows the phase's values: {first:?}");
    let to = in_lane(&h, next, 0.45);
    let steps = 24_u8;
    for k in 1..=steps {
        let p = from + (to - from) * (f32::from(k) / f32::from(steps));
        h.hover_at(p);
        h.step();
        let r = popup(&h).unwrap_or_else(|| panic!("step {k} at {p:?}: the card went down"));
        assert!(r.min.x > p.x && r.min.y > p.y, "step {k}: the card beside the pointer: {r:?} {p:?}");
    }
    let last = values_on(&mut h, next);
    assert_ne!(first, last, "another lane's values");
    assert!(popup(&h).is_some(), "still up over the next lane");
    assert!(
        last.iter().all(|v| h.query_by_label(v).is_some()),
        "the card shows the next lane's values: {last:?}"
    );
}

/// Over nothing the card stays up for the theme's grace time, the last values in it, then goes.
#[test]
fn the_card_goes_after_the_grace_time_over_nothing() {
    let (mut h, phase, _) = neighbours();
    let at = in_lane(&h, phase, 0.4);
    open_at(&mut h, at);
    let empty = empty_spot(&h);
    h.hover_at(empty);
    h.step();
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(t.pointed_values().is_none() && t.hovered().is_none(), "nothing under the pointer");
    let grace_s = Motion::DEFAULT.hover_grace_s;
    // the move's own frame counts as the first over nothing
    let mut shown_s = 0.0;
    while popup(&h).is_some() {
        assert!(shown_s < grace_s + 2.0 * STEP_S, "still up {shown_s} s over nothing");
        h.step();
        shown_s += STEP_S;
    }
    assert!(shown_s >= grace_s - 2.0 * STEP_S, "up for the grace time over nothing, gone after {shown_s} s");
    for _ in 0..30 {
        h.step();
        assert!(popup(&h).is_none(), "stays down");
    }
}

/// Off the timeline the card goes at once.
#[test]
fn the_card_goes_at_once_off_the_timeline() {
    let (mut h, phase, _) = neighbours();
    let at = in_lane(&h, phase, 0.4);
    open_at(&mut h, at);
    h.event(egui::Event::PointerGone);
    h.step();
    assert!(popup(&h).is_none(), "down in the frame the pointer left");
}

/// A point on the longest mark of `track`'s event lane.
fn on_item(h: &Harness<'_, State>, track: TrackId) -> Pos2 {
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("events laid out")
    };
    let (a, b) = lane
        .marks
        .iter()
        .map(|m| m.reach)
        .max_by(|a, b| (a.1 - a.0).total_cmp(&(b.1 - b.0)))
        .expect("a mark");
    #[expect(clippy::cast_possible_truncation, reason = "a point on screen")]
    let along = f64::midpoint(a, b) as f32;
    let body = t.bodies_rect().expect("bodies on screen");
    pos2(body.min.x + along, t.lane_rect(track).expect("on screen").center().y)
}

/// The card's size once the pointer rests at `at` and what is there has been read and drawn.
fn size_at(h: &mut Harness<'_, State>, at: Pos2) -> Vec2 {
    h.hover_at(at);
    until(h, "the card up", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
    for _ in 0..10 {
        h.step();
    }
    popup(h).expect("the card up").size()
}

/// The card moved straight from `big` to `small` is the size it opens at over `small`.
fn assert_shrinks(h: &mut Harness<'_, State>, big: Pos2, small: Pos2) {
    let fresh = size_at(h, small);
    h.event(egui::Event::PointerGone);
    h.step();
    let large = size_at(h, big);
    assert!(large.y > fresh.y + 4.0, "a larger card to start from: {large:?} against {fresh:?}");
    let moved = size_at(h, small);
    assert!(
        (moved - fresh).length() < 0.5,
        "the card at its new content's size: {moved:?}, opened there {fresh:?}, was {large:?}"
    );
}

/// From a series card of several channels straight to one of a single channel, the card shrinks.
#[test]
fn the_card_shrinks_on_another_series_lane() {
    let mut h = harness_of(state_of(SampleStore::with_channel_series(5).expect("sample store")));
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let currents = h.state().sample.more[0];
    let (big, small) = (in_lane(&h, currents, 0.4), in_lane(&h, phase, 0.4));
    assert_shrinks(&mut h, big, small);
}

/// From the card of a group of items straight to a series lane's values, the card shrinks.
#[test]
fn the_card_shrinks_from_items_to_values() {
    let (mut h, phase, _) = neighbours();
    let frames = h.state().sample.tracks[0];
    let (big, small) = (on_item(&h, frames), in_lane(&h, phase, 0.4));
    assert_shrinks(&mut h, big, small);
}

/// From the card of one group of items to a lone item's on another lane, the card shrinks.
#[test]
fn the_card_shrinks_on_other_items() {
    let (mut h, ..) = neighbours();
    let [frames, errors, _] = h.state().sample.tracks;
    let (big, small) = (on_item(&h, frames), on_item(&h, errors));
    assert_shrinks(&mut h, big, small);
}

/// While one series lane stays under the pointer, its values change and the card never shrinks.
#[test]
fn the_card_only_grows_while_one_lane_is_under_the_pointer() {
    let (mut h, phase, _) = neighbours();
    let first = in_lane(&h, phase, 0.05);
    let mut size = size_at(&mut h, first);
    let mut widths = Vec::new();
    for k in 2..=19_u8 {
        let at = in_lane(&h, phase, f32::from(k) * 0.05);
        h.hover_at(at);
        for _ in 0..3 {
            h.step();
            let now = popup(&h).expect("the card up").size();
            assert!(now.x >= size.x - 0.5 && now.y >= size.y - 0.5, "share {k}: shrank from {size:?} to {now:?}");
            size = now;
        }
        widths.push(values_on(&mut h, phase).iter().map(String::len).sum::<usize>());
    }
    assert!(widths.windows(2).any(|w| w[1] < w[0]), "a shorter value came after a longer one: {widths:?}");
}
