//! What lies under an area of the timeline (TL-364).

use egui::{Rect, pos2, vec2};
use eventfull_core::Tick;
use eventfull_store::LaneTrack;
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::{Timeline, UNDER_ITEMS_MAX, Under};
use eventfull_view::Orientation;

use crate::widget::{State, harness, settle};

fn timeline<'a>(h: &'a egui_kittest::Harness<'_, State>) -> &'a Timeline {
    h.state().timeline.as_ref().expect("timeline")
}

fn under(h: &egui_kittest::Harness<'_, State>, area: Rect) -> Under {
    timeline(h).under_area(area, &|r| r.intersects(area))
}

/// An area over one mark of an event lane tells that mark, its ticks and the time the area spans, and no other lane.
#[test]
fn an_area_over_a_mark_tells_it_and_the_time() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    let lane = timeline(&h).lane_rect(frames).expect("on screen");
    let (mark, along) = match timeline(&h).body(frames).expect("laid out") {
        Body::Events(l) => l
            .marks
            .get(l.marks.len() / 2)
            .map(|m| (m.clone(), f64::midpoint(m.along0, m.along1)))
            .expect("a mark"),
        other => panic!("an event lane, not {other:?}"),
    };
    #[expect(clippy::cast_possible_truncation, reason = "points on screen")]
    let at = pos2(lane.left() + along as f32, lane.center().y);
    let area = Rect::from_center_size(at, vec2(1.0, 4.0));
    let u = under(&h, area);
    assert_eq!(u.tracks.iter().map(|t| t.track).collect::<Vec<_>>(), [LaneTrack::of(frames)]);
    let item = u.tracks[0].items.iter().find(|i| i.ordinals.as_ref() == Some(&mark.ordinals)).expect("the mark");
    assert_eq!((item.start, item.end, item.count), (mark.start, mark.end, mark.count));
    let (from, to) = u.time.expect("a time");
    // the window is 2 s from tick 0, in nanoseconds
    #[expect(clippy::cast_possible_truncation, reason = "ticks of a window of 2 s")]
    let tick = |x: f32| Tick((f64::from((x - lane.left()) / lane.width()) * 2e9) as i64);
    assert!(
        (from.0 - tick(area.left()).0).abs() < 1_000_000 && (to.0 - tick(area.right()).0).abs() < 1_000_000,
        "{from:?} to {to:?}"
    );
}

/// An area over a series lane tells each channel's lowest and highest value there, and the values at its edges.
#[test]
fn an_area_over_a_series_tells_its_values() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let lane = timeline(&h).lane_rect(phase).expect("on screen");
    let u = under(&h, lane.shrink2(vec2(lane.width() * 0.4, lane.height() * 0.25)));
    let whole = under(&h, lane.shrink(1.0));
    let (part, all) = (&u.tracks[0], &whole.tracks[0]);
    assert!(part.items.is_empty() && !part.values.is_empty(), "{part:?}");
    for (p, a) in part.values.iter().zip(&all.values) {
        assert!(p.low <= p.high && a.low <= p.low && a.high >= p.high, "{p:?} in {a:?}");
        assert!((p.low..=p.high).contains(&p.first) && (p.low..=p.high).contains(&p.last), "{p:?}");
    }
    let ((lo, hi), (all_lo, all_hi)) = (part.scale.expect("an axis"), all.scale.expect("an axis"));
    assert!(all_lo < lo && lo < hi && hi < all_hi, "{lo} to {hi} in {all_lo} to {all_hi}");
    // an area past the lane's edges ends at them: the axis goes no further
    let of = |area| under(&h, area).tracks.into_iter().find(|t| t.track == all.track).and_then(|t| t.scale);
    assert_eq!(of(lane.expand2(vec2(0.0, 50.0))), of(lane), "the lane's own axis");
}

/// Over the whole timeline every lane on screen is told, its items at most [UNDER_ITEMS_MAX] and the rest counted.
#[test]
fn the_whole_timeline_tells_every_lane_with_bounded_items() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let t = timeline(&h);
    let area = t.bodies_rect().expect("bodies");
    let u = under(&h, area);
    assert!(u.tracks.len() >= 3, "{:?}", u.tracks.iter().map(|t| t.track).collect::<Vec<_>>());
    for x in &u.tracks {
        assert!(x.items.len() <= UNDER_ITEMS_MAX, "bounded");
        assert!(x.left_out == 0 || x.items.len() == UNDER_ITEMS_MAX, "left out only when full");
        let Some(Body::Events(l)) = t.body(x.track) else { continue };
        assert_eq!(x.items.len() + x.left_out, l.marks.len(), "each mark told or counted");
    }
}

/// A lane's head alone names its track, with no time and nothing of its body.
#[test]
fn a_head_names_its_track_alone() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let head = timeline(&h).head_rect(phase).expect("a head");
    let u = under(&h, Rect::from_center_size(head.center(), vec2(4.0, 4.0)));
    assert_eq!(u.time, None);
    let [t] = u.tracks.as_slice() else { panic!("one track: {u:?}") };
    assert!(t.track == LaneTrack::of(phase) && !t.body && t.items.is_empty() && t.values.is_empty(), "{t:?}");
}

/// The shape narrows the area: a glyph its rectangle holds and the shape does not touch is not told.
#[test]
fn the_shape_narrows_the_area() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let area = timeline(&h).bodies_rect().expect("bodies");
    let strip = Rect::from_min_max(area.min, pos2(area.left() + area.width() * 0.1, area.max.y));
    let t = timeline(&h);
    let count = |u: &Under| u.tracks.iter().map(|t| t.items.len() + t.left_out).sum::<usize>();
    let (all, left) = (t.under_area(area, &|_| true), t.under_area(area, &|r| r.intersects(strip)));
    assert!(count(&left) > 0 && count(&left) < count(&all), "{} of {}", count(&left), count(&all));
}

/// With time running down the area maps the same way.
#[test]
fn a_vertical_timeline_tells_the_same() {
    let mut h = harness(3);
    h.state_mut().layout.arrangement.orientation = Orientation::Vertical;
    settle(&mut h, 8);
    let area = timeline(&h).bodies_rect().expect("bodies");
    let half = Rect::from_min_max(area.min, pos2(area.max.x, area.center().y));
    let (from, to) = under(&h, half).time.expect("a time");
    assert!(
        from.0.abs() < 2_000_000 && (to.0 - 1_000_000_000).abs() < 5_000_000,
        "the first half of 2 s: {from:?} to {to:?}"
    );
}
