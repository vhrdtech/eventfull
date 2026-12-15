//! One job's runs on two hosts' clocks, each mapped to the view's clock (CORE-28): both drawn in the view's group,
//! each step at its time on the view's clock through its host's map.

use eventfull_samples::hosts::{HOST_A, HOST_B, STEPS_A, STEPS_B};
use eventfull_samples::store::SampleStore;
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::Timeline;

use crate::widget::{harness_of, settle, state_of};

/// The window's span, s, from tick 0 of the view's clock.
const WINDOW_S: f64 = 2.0;

/// Each mark of `track`'s event lane: where it is drawn along, from and to.
fn marks(t: &Timeline, track: eventfull_core::TrackId) -> Vec<(f64, f64)> {
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("an event lane: {:?}", t.lane_error(track))
    };
    lane.marks.iter().map(|m| (m.along0, m.along1)).collect()
}

/// Both hosts' steps lie in the view's group, each where its reference times put it: host A's clock off by an
/// offset, host B's drifting, both within a hundredth of a point.
#[test]
fn two_hosts_runs_share_the_views_axis() {
    let mut h = harness_of(state_of(SampleStore::with_hosts(4).expect("sample store")));
    settle(&mut h, 8);
    let [a, b] = h.state().sample.hosts.expect("the hosts' tracks");
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(
        t.lanes().groups.iter().all(|g| g.clock != HOST_A && g.clock != HOST_B),
        "no group of their own: both clocks map to the view's"
    );
    let w = f64::from(t.lane_rect(a).expect("on screen").width());
    #[expect(clippy::cast_precision_loss, reason = "ticks of a 2 s window, to points")]
    let along = |ns: i64| ns as f64 * 1e-9 / WINDOW_S * w;
    for (track, steps) in [(a, &STEPS_A[..]), (b, &STEPS_B[..])] {
        let drawn = marks(t, track);
        assert_eq!(drawn.len(), steps.len(), "a mark per step: {drawn:?}");
        for ((from, to), (start, end)) in drawn.iter().zip(steps) {
            assert!(
                (from - along(*start)).abs() < 0.01 && (to - along(*end)).abs() < 0.01,
                "{from}..{to} for {start}..{end}"
            );
        }
    }
}
