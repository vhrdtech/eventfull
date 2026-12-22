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
    menu_click(&mut h, AutoRange::MinMax.name());
    settle(&mut h, 8);
    assert_eq!(h.state().layout.lane(load).map(|d| d.auto_range), Some(AutoRange::MinMax), "kept in the layout");
    let start = bounds(h.state(), load);
    assert!(start.0 > 0.08 && start.1 < 0.32, "the start's small wave: {start:?}");
    show(&mut h, 1.9, 0.1);
    let end = bounds(h.state(), load);
    assert!(end.0 < -0.7 && end.1 > 1.1, "its end's large one: {end:?}");
    menu_click(&mut h, "symmetric about zero");
    settle(&mut h, 8);
    let both = bounds(h.state(), load);
    assert_eq!((-both.0, both.1), (both.1, end.1), "zero in the middle, the larger side kept");
    menu_click(&mut h, "symmetric about zero");
    menu_click(&mut h, AutoRange::Round.name());
    settle(&mut h, 8);
    assert_eq!(bounds(h.state(), load), (-0.8, 1.2), "round values");
    menu_click(&mut h, AutoRange::Off.name());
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
