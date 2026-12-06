//! Lanes of a camera on its media clock, mapped to the view's host clock by a map track (TL-23): drawn through the
//! store's route, in the view's own lane group.

use eventfull_samples::store::{MEDIA_AT_NS, MEDIA_CLOCK, MEDIA_SLOPE, SampleStore};
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::Timeline;
use eventfull_view::Window;

use crate::widget::{State, harness_of, settle, state_of};

/// Where the window starts on the host clock, ns.
const WINDOW_AT_NS: i64 = 300_000_000;
/// The window's span, s: a hundred of the level's samples, drawn as lines through them.
const WINDOW_S: f64 = 0.1;

/// The harness over the camera's store, its window [WINDOW_S] from [WINDOW_AT_NS] on the host clock.
fn camera() -> egui_kittest::Harness<'static, State> {
    let mut h = harness_of(state_of(SampleStore::with_media_clock(4).expect("sample store")), crate::alloc::count_this_thread);
    let host = h.state().view.clock().key();
    let w = Window::new(AxisAnchor::new(host, Tick(WINDOW_AT_NS)), 0.0, WINDOW_S).expect("a window");
    h.state_mut().view.set_window(w).expect("set");
    settle(&mut h, 8);
    h
}

/// Points along the body `t` gives `track` of media tick `t`, through the camera's map.
fn along_of(t: &Timeline, track: eventfull_core::TrackId, media: i64) -> f64 {
    let w = f64::from(t.lane_rect(track).expect("on screen").width());
    let (num, den) = MEDIA_SLOPE;
    let host = MEDIA_AT_NS as f64 + media as f64 * num as f64 / den as f64;
    (host - WINDOW_AT_NS as f64) * 1e-9 / WINDOW_S * w
}

/// The camera's sound level, on its media clock, is drawn in the view's group through the map: each sample at its
/// host time, the media clock's 0.1 % drift included, which a bare offset would miss by up to a point.
#[test]
fn a_series_on_a_mapped_clock_is_drawn_through_its_route() {
    let h = camera();
    let [_, level] = h.state().sample.media.expect("the camera's tracks");
    let t = h.state().timeline.as_ref().expect("timeline");
    let groups = &t.lanes().groups;
    assert!(
        groups.iter().all(|g| g.clock != MEDIA_CLOCK),
        "no group of its own: the media clock maps to the host's"
    );
    let Some(Body::Series(lane)) = t.body(level) else {
        panic!("the level laid out: {:?}", t.lane_error(level))
    };
    assert!(lane.points.len() > 90, "lines through the window's samples: {}", lane.points.len());
    let mut worst: f64 = 0.0;
    for p in &lane.points {
        worst = worst.max((p.along - along_of(t, level, p.tick)).abs());
    }
    assert!(worst < 0.01, "each sample at its mapped time, off by {worst} points at most");
    let last = lane.points.last().expect("points");
    let offset_only = along_of(t, level, 0) + (last.tick as f64) * 1e-9 / WINDOW_S * f64::from(t.lane_rect(level).expect("lane").width());
    assert!((last.along - offset_only).abs() > 0.5, "the drift counts: {} vs {offset_only}", last.along);
}
