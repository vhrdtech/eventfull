//! A series lane's own range rule: the layout's lane definition says whether its value range widens as its samples grow.

use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::SeriesChain;
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::surface::Body;
use eventfull_view::series::{AutoRange, RangeRule, ValueAxis, ValueBounds, ValueScale};

use crate::widget::{State, harness, harness_of, menu_click, open_menu, overlay_harness, settle, state_of, until};

/// The value axis `track`'s lane drew last.
fn axis(s: &State, track: TrackId) -> Option<ValueAxis> {
    let Some(Body::Series(lane)) = s.timeline.as_ref().and_then(|t| t.body(track)) else {
        return None;
    };
    lane.axis
}

/// Two live series, the first 20 samples of a triangle, then ten of its periods: a lane defined `Fixed` keeps the
/// range of its first samples, a lane of the default rule widens to the triangle's.
#[test]
fn a_lane_defined_fixed_keeps_its_range_as_its_samples_grow() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut fixed = h.state().sample.live_series("motor.fixed", SeriesChain::Own).expect("live run");
    let mut widen = h.state().sample.live_series("motor.widen", SeriesChain::Own).expect("live run");
    h.state_mut().layout.lane_mut(fixed.track).range = RangeRule::Fixed;
    for live in [&mut fixed, &mut widen] {
        live.push(20).expect("push");
    }
    until(&mut h, "both lanes' first samples", |s| {
        axis(s, fixed.track).is_some() && axis(s, widen.track).is_some()
    });
    let first = axis(h.state(), fixed.track).expect("drawn");
    assert_eq!(axis(h.state(), widen.track), Some(first), "both fit the same first samples");
    for live in [&mut fixed, &mut widen] {
        live.push(2_000).expect("push");
    }
    until(&mut h, "the default lane widened", |s| axis(s, widen.track).is_some_and(|a| a != first));
    settle(&mut h, 8);
    assert_eq!(axis(h.state(), fixed.track), Some(first), "the fixed lane's range as first found");
    fixed.close().expect("close");
    widen.close().expect("close");
}

/// A live series whose lane is defined at bounds of ±0.5: the lane shows them before its first sample, and keeps them as
/// quiet samples far inside arrive, then samples past them.
#[test]
fn a_lane_defined_at_bounds_shows_them_from_before_its_first_sample() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut live = h.state().sample.live_series("motor.bounds", SeriesChain::Own).expect("live run");
    let bounds = ValueBounds::new(-0.5, 0.5).expect("bounds in order");
    h.state_mut().layout.lane_mut(live.track).range = RangeRule::Bounds(bounds);
    let given = Some(bounds.axis(ValueScale::Linear));
    until(&mut h, "the lane without a sample", |s| axis(s, live.track).is_some());
    assert_eq!(axis(h.state(), live.track), given, "before any sample");
    for (n, what) in [(20, "samples inside"), (2_000, "samples past them")] {
        live.push(n).expect("push");
        for _ in 0..8 {
            h.step();
            assert_eq!(axis(h.state(), live.track), given, "{what}");
        }
    }
    let drawn = |s: &State| match s.timeline.as_ref().and_then(|t| t.body(live.track)) {
        Some(Body::Series(lane)) => lane.seen.whole(),
        _ => None,
    };
    until(&mut h, "samples past the bounds drawn", |s| drawn(s).is_some_and(|(lo, hi)| lo < -0.5 && hi > 0.5));
    assert_eq!(axis(h.state(), live.track), given, "drawn past them");
    live.close().expect("a close");
}

/// The bounds of `track`'s value axis as its lane drew last.
fn bounds(s: &State, track: TrackId) -> (f64, f64) {
    let a = axis(s, track).expect("the lane drawn");
    (a.range.lo.value(), a.range.hi.value())
}

/// Moves the window to `span_s` seconds from `start_s`.
fn show(h: &mut egui_kittest::Harness<'_, State>, start_s: f64, span_s: f64) {
    let w = h.state().view.window();
    let (start, span) = (eventfull_time::FloatSecs::of(start_s), eventfull_time::FloatSecs::of(span_s));
    let to = eventfull_view::Window::new(AxisAnchor::new(w.clock(), Tick(0)), start, span).expect("a window");
    h.state_mut().view.set_window(to).expect("shown");
    settle(h, 8);
}

/// A person picks a lane's value range in its menu (TL-308): fixed by default, the whole track's in any window; to the
/// visible min and max or round values it follows the window as it moves; symmetric it has zero in its middle. Kept in
/// the layout.
#[test]
fn the_lane_menu_sets_what_its_value_range_follows() {
    let mut h = harness_of(state_of(SampleStore::with_swell(5).expect("sample store")));
    settle(&mut h, 8);
    let load = h.state().sample.more[0];
    let whole = bounds(h.state(), load);
    show(&mut h, 0.0, 0.1);
    assert_eq!(bounds(h.state(), load), whole, "fixed by default");
    open_menu(&mut h, load);
    menu_click(&mut h, "Min max");
    settle(&mut h, 8);
    assert_eq!(h.state().layout.lane(load).map(|d| d.auto_range), Some(AutoRange::MinMax), "kept in the layout");
    let start = bounds(h.state(), load);
    assert!(start.0 > 0.08 && start.1 < 0.32, "the start's small wave: {start:?}");
    show(&mut h, 1.9, 0.1);
    let end = bounds(h.state(), load);
    assert!(end.0 < -0.7 && end.1 > 1.1, "its end's large one: {end:?}");
    menu_click(&mut h, "Symmetric about zero");
    settle(&mut h, 8);
    let both = bounds(h.state(), load);
    assert_eq!((-both.0, both.1), (both.1, end.1), "zero in the middle, the larger side kept");
    menu_click(&mut h, "Symmetric about zero");
    menu_click(&mut h, "Round");
    settle(&mut h, 8);
    assert_eq!(bounds(h.state(), load), (-0.8, 1.2), "round values");
    menu_click(&mut h, "Fixed");
    settle(&mut h, 8);
    assert_eq!(bounds(h.state(), load), whole, "fixed takes it back");
}

/// A growing series whose range follows the window widens with its new samples, though its rule keeps the first range.
#[test]
fn a_range_that_follows_the_window_follows_new_samples() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut live = h.state().sample.live_series("motor.live", SeriesChain::Own).expect("live run");
    let lane = h.state_mut().layout.lane_mut(live.track);
    (lane.range, lane.auto_range) = (RangeRule::Fixed, AutoRange::MinMax);
    live.push(20).expect("push");
    until(&mut h, "the first samples", |s| axis(s, live.track).is_some_and(|a| a.range.hi.value() < 0.0));
    live.push(2_000).expect("push");
    until(&mut h, "the range of all of them", |s| {
        axis(s, live.track).is_some_and(|_| bounds(s, live.track) == (-1.0, 1.0))
    });
    live.close().expect("a close");
}

/// Lanes on one range follow the window together: the phase and the torque, half as high, both on the phase's, set on
/// either; a series on another range stays.
#[test]
fn a_shared_range_follows_the_window_of_all_its_lanes() {
    let mut h = overlay_harness(13, |s| (s.tracks[2], s.more.clone()));
    let phase = h.state().sample.tracks[2];
    let [torque, speed] = h.state().sample.more[..] else {
        panic!("two more series")
    };
    // 1 ms of the 50 Hz triangle from its zero crossing: 0 to 0.2, half of it for the torque
    show(&mut h, 0.005, 0.001);
    let own = bounds(h.state(), speed);
    h.state_mut().layout.lane_mut(torque).auto_range = AutoRange::MinMax;
    settle(&mut h, 8);
    let (p, q) = (bounds(h.state(), phase), bounds(h.state(), torque));
    assert_eq!(p, q, "one range");
    assert!(p.0.abs() < 0.01 && (p.1 - 0.2).abs() < 0.01, "around both in the window: {p:?}");
    assert_eq!(bounds(h.state(), speed), own, "another range as it was");
}

/// Where `track`'s lane draws the value `v`, in points across its body.
fn across(s: &State, track: TrackId, v: f64) -> f64 {
    let Some(Body::Series(lane)) = s.timeline.as_ref().and_then(|t| t.body(track)) else {
        panic!("a series lane drawn")
    };
    lane.across_of((v, v)).expect("on its axis").0
}

/// The values of `track`'s lane move to a new range over some frames (TL-340): its bounds are written at once, what it
/// shows stays inside the lane, and it comes to rest. Bounds a person holds are there at once.
#[test]
fn a_range_that_follows_the_window_moves_there_over_some_frames() {
    let mut h = harness_of(state_of(SampleStore::with_swell(5).expect("sample store")));
    settle(&mut h, 8);
    let load = h.state().sample.more[0];
    h.state_mut().layout.lane_mut(load).auto_range = AutoRange::MinMax;
    // the end's large wave, then the start's small one
    show(&mut h, 1.9, 0.1);
    let (large, from) = (bounds(h.state(), load), across(h.state(), load, 0.2));
    let w = h.state().view.window();
    let to = eventfull_view::Window::new(
        AxisAnchor::new(w.clock(), Tick(0)),
        eventfull_time::FloatSecs::of(0.0),
        eventfull_time::FloatSecs::of(0.1),
    );
    h.state_mut().view.set_window(to.expect("a window")).expect("shown");
    let mut places = vec![from];
    for _ in 0..60 {
        h.step();
        places.push(across(h.state(), load, 0.31));
        if h.state().timeline.as_ref().is_some_and(eventfull_timeline::widget::Timeline::settled) {
            break;
        }
    }
    let small = bounds(h.state(), load);
    assert!(small.1 < large.1 / 2.0, "a smaller range: {small:?} after {large:?}");
    // the first frame may still draw the window before
    let steps: Vec<f64> = places.iter().skip(1).zip(places.iter().skip(2)).map(|(a, b)| b - a).collect();
    let moves = steps.iter().filter(|s| s.abs() > 0.01).count();
    assert!(moves > 5, "in several frames: {places:?}");
    assert!(steps.iter().all(|s| *s <= 1e-9), "one way, up: {places:?}");

    let given = ValueBounds::new(-2.0, 2.0).expect("bounds in order");
    let lane = h.state_mut().layout.lane_mut(load);
    (lane.auto_range, lane.range) = (AutoRange::Off, RangeRule::Bounds(given));
    until(&mut h, "the bounds given", |s| bounds(s, load) == (-2.0, 2.0));
    let at = across(h.state(), load, 0.2);
    settle(&mut h, 8);
    assert_eq!(across(h.state(), load, 0.2), at, "at once");
}

/// A series without summaries, far longer than a layout reads for its range (TL-383): the lane is drawn at once, says
/// that its range is of a part, and the timeline is not at rest before the axis holds every sample.
#[test]
fn a_timeline_rests_once_the_range_is_whole() {
    let sample = SampleStore::short(1).expect("a sample store");
    let mut values: Vec<f32> = (0..4 << 20).map(|i| if i % 2000 < 1000 { 1.0 } else { -1.0 }).collect();
    values[3_000_000] = 50.0;
    let track = sample.bare_series("bare.level", &values).expect("a series");
    let mut h = harness_of(state_of(sample));
    let (mut parts, mut frames) = (0, 0);
    loop {
        h.step();
        frames += 1;
        assert!(frames < 600, "the timeline never rests");
        let Some(t) = h.state().timeline.as_ref() else { continue };
        let Some(Body::Series(lane)) = t.body(track) else { continue };
        if lane.range_unread {
            parts += 1;
            assert!(!t.settled(), "a range of a part of the samples is not final");
        }
        if t.settled() {
            break;
        }
    }
    assert!(parts > 1, "the range came over several frames, not {parts}");
    let t = h.state().timeline.as_ref().expect("a timeline");
    let Some(Body::Series(lane)) = t.body(track) else {
        panic!("a series lane")
    };
    let axis = lane.axis.expect("an axis");
    assert!(axis.range.hi.value() >= 50.0, "{:?}", axis.range);
}
