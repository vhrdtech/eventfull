//! One job's runs on two hosts' clocks, each mapped to the view's clock (CORE-28): both drawn in the view's group,
//! each step at its time on the view's clock through its host's map.

use egui_kittest::kittest::Queryable;
use eventfull_samples::hosts::{HOST_A, HOST_B, STEPS_A, STEPS_B, write_beats};
use eventfull_samples::store::SampleStore;
use eventfull_time::Tick;
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::Timeline;
use eventfull_view::time_text::clock_time;

use crate::hover::{at_along, marks as groups, popup};
use crate::widget::{harness_of, settle, state_of, until};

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

/// How many beats [beats] writes, and how far apart, ns.
const BEATS: (usize, i64) = (1_274, 1_000_000);

/// The hover's items on a lane whose clock maps to the view's, and the card's times, are those at the pointer, not at
/// the group's first item: a drifting clock 1.5 s off (TL-55).
#[test]
fn a_mapped_group_names_the_item_at_the_pointer() {
    let sample = SampleStore::with_hosts(4).expect("sample store");
    let from = 300_000_000;
    let track = write_beats(&sample.store, (from, BEATS.1), BEATS.0).expect("the beats");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let ((a, b), group) = groups(&h, track).into_iter().max_by_key(|(_, o)| o.end - o.start).expect("a mark");
    assert!(group.end - group.start > 1_000 && b - a > 200.0, "one wide group: {group:?} over {a} to {b}");
    let width = f64::from(h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("on screen").width());
    for share in [0.2, 0.5, 0.9] {
        let at = at_along(&h, track, a + (b - a) * share);
        h.hover_at(at);
        until(&mut h, "the card up", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
        h.run_steps(20);
        assert!(popup(&h).is_some());
        let t = h.state().timeline.as_ref().expect("timeline");
        let along = f64::from(at.x - t.lane_rect(track).expect("on screen").min.x);
        let (_, _, items) = t.hovered().expect("hovered");
        let ns = along / width * WINDOW_S * 1e9;
        #[expect(clippy::cast_precision_loss, reason = "ticks of a 2 s window")]
        let nearest = items.iter().map(|i| (i.start as f64 - ns).abs()).fold(f64::INFINITY, f64::min);
        #[expect(clippy::cast_precision_loss, reason = "a small step")]
        let every = BEATS.1 as f64;
        assert!(nearest <= every, "at {share}: the pointer at {ns} ns, the nearest item listed {nearest} ns away");
        let first = items.iter().min_by(|a, b| {
            #[expect(clippy::cast_precision_loss, reason = "ticks of a 2 s window")]
            let far = |i: &eventfull_store::ItemTimes| (i.start as f64 - ns).abs();
            far(a).total_cmp(&far(b))
        });
        let said = clock_time(h.state().view.clock(), Tick(first.expect("an item").start), None).to_string();
        assert!(h.query_by_label(&said).is_some(), "at {share}: the card names the item at {said}");
    }
}
