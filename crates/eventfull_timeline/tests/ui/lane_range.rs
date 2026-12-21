//! A series lane's own range rule: the layout's lane definition says whether its value range widens as its samples grow.

use eventfull_core::TrackId;
use eventfull_store::SeriesChain;
use eventfull_timeline::surface::Body;
use eventfull_view::series::{RangeRule, ValueAxis};

use crate::widget::{State, harness, settle, until};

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
