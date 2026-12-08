//! How follow moves the view (TL-197): the gear's choice, saved in the layout. While the data scrolls, a slow series
//! lane leaves its dots out as long as a frame moves them most of their spacing; a page leaves the data still.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::LiveSeries;
use eventfull_store::SeriesChain;
use eventfull_time::Tick;
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::{PAGE_LABEL, SCROLL_LABEL, SETTINGS_LABEL};
use eventfull_view::{FOLLOW_PAGE_LEAD, Follow, FollowStyle, Window};

use crate::widget::{State, harness, settle};

/// A 60 Hz frame, in ticks of the host clock.
const FRAME_NS: i64 = 16_666_667;
/// The slow series' period: a sample every 20 ms.
const PERIOD_NS: i64 = 20_000_000;
/// The window: 20 ms samples are some 47 points apart on its 1 200 points.
const SPAN_S: f64 = 0.5;

/// A live 20 ms series followed by the view, and how far it is written.
struct Live {
    series: LiveSeries,
    written: usize,
    edge: Tick,
}

impl Live {
    /// The series written up to 2 s, the view on its last half second, following at 0.9 of the window.
    fn start(h: &mut Harness<'_, State>) -> Self {
        settle(h, 8);
        let every = u64::try_from(PERIOD_NS).expect("positive");
        let series = h.state().sample.live_series_every("live.slow", SeriesChain::Shared, every).expect("live run");
        let mut live = Self { series, written: 0, edge: Tick(0) };
        live.write(h, 2_000_000_000);
        let anchor = h.state().view.window().anchor();
        let s = h.state_mut();
        s.view
            .set_window(Window::new(anchor, 2.0 - 0.9 * SPAN_S, SPAN_S).expect("a window"))
            .expect("the window");
        s.view.transport_mut().set_follow_place(0.9).expect("a place");
        s.view.set_following(true).expect("follow");
        settle(h, 8);
        live
    }

    /// Writes the samples due `by` ticks on and says the run is written up to there.
    fn write(&mut self, h: &mut Harness<'_, State>, by: i64) {
        self.edge = Tick(self.edge.0 + by);
        let due = usize::try_from(self.edge.0 / PERIOD_NS + 1).expect("a count");
        if due > self.written {
            self.series.push(due - self.written).expect("push");
            self.written = due;
        }
        self.series.cover_to(self.edge);
        let _ = h;
    }

    /// One frame: the run written `by` further, the view following its edge.
    fn frame(&mut self, h: &mut Harness<'_, State>, by: i64) {
        self.write(h, by);
        let edge = self.edge;
        h.state_mut().view.follow_to(edge).expect("follow");
        h.step();
    }

    fn track(&self) -> TrackId {
        self.series.track
    }
}

/// Whether the lane of `track` draws a dot on each sample, and its samples' spacing in points.
fn dots(h: &Harness<'_, State>, track: TrackId) -> (bool, f64) {
    let Some(Body::Series(l)) = h.state().timeline.as_ref().and_then(|t| t.body(track)) else {
        panic!("no series lane laid out")
    };
    assert!(l.columns.is_empty(), "a line through the samples, not an envelope");
    (l.dots, 1.0 / l.samples_per_px)
}

/// The gear offers how follow moves the view: a choice saved in the layout and the transport's follow at once.
#[test]
fn the_gear_sets_how_follow_moves_the_view() {
    let mut h = harness(3);
    settle(&mut h, 8);
    assert_eq!(h.state().layout.follow, FollowStyle::Scroll, "the data scrolls by default");
    assert_eq!(h.state().view.transport().follow(), Follow::Place);
    h.get_by_label(SETTINGS_LABEL).click();
    h.run_steps(2);
    h.get_by_label(PAGE_LABEL).click();
    h.run_steps(2);
    assert_eq!(h.state().layout.follow, FollowStyle::Page);
    assert_eq!(h.state().view.transport().follow(), Follow::Page);
    h.get_by_label(SCROLL_LABEL).click();
    h.run_steps(2);
    assert_eq!(h.state().layout.follow, FollowStyle::Scroll);
    assert_eq!(h.state().view.transport().follow(), Follow::Place);
    // a layout that says another style, as one loaded, sets the transport's follow in the next frame
    h.state_mut().layout.follow = FollowStyle::Page;
    h.run_steps(1);
    assert_eq!(h.state().view.transport().follow(), Follow::Page);
}

/// A run followed in real time moves 20 ms samples by 16.7 ms each 60 Hz frame, most of their spacing: the dots would
/// seem to crawl back, so the lane leaves them out and keeps its line. They come back once the view stops, and when
/// it is let go.
#[test]
fn a_scroll_leaves_a_slow_lane_s_dots_out_while_it_moves_them_most_of_their_spacing() {
    let mut h = harness(7);
    let mut live = Live::start(&mut h);
    let track = live.track();
    let (at_rest, spacing) = dots(&h, track);
    assert!(at_rest, "a lane at rest dots its samples {spacing} points apart");
    for k in 0..6 {
        live.frame(&mut h, FRAME_NS);
        assert!(!dots(&h, track).0, "frame {k}: a pan of 0.83 of the spacing a frame leaves the dots out");
    }
    // paused: the dots come back a few frames after the last pan
    let mut back = None;
    for k in 0..16 {
        live.frame(&mut h, 0);
        if dots(&h, track).0 {
            back = Some(k);
            break;
        }
    }
    let back = back.expect("the dots come back after the view stops");
    assert!(back >= 4, "the dots stay out over a frame or two without a pan: back after {back}");
    // a slow pan, a quarter of the spacing a frame, keeps them
    for k in 0..6 {
        live.frame(&mut h, PERIOD_NS / 4);
        assert!(dots(&h, track).0, "frame {k}: a pan of a quarter of the spacing keeps the dots");
    }
    for _ in 0..4 {
        live.frame(&mut h, FRAME_NS);
    }
    assert!(!dots(&h, track).0, "fast again: the dots are out");
    // let go: a pan of the person's own detaches the view from follow
    let vp = eventfull_view::Viewport::new(1000.0).expect("a viewport");
    h.state_mut().view.pan_px(-40.0, vp).expect("pan");
    live.frame(&mut h, FRAME_NS);
    assert!(h.state().view.transport().is_detached(), "a pan lets the view go");
    assert!(dots(&h, track).0, "a view let go dots its samples");
    live.series.close().expect("close");
}

/// The page style leaves the data still while the followed time crosses the window, keeping every dot, and turns a
/// page when the time reaches the window's far edge: the newest time then stands [FOLLOW_PAGE_LEAD] in.
#[test]
fn a_page_leaves_the_data_still_and_turns_at_the_far_edge() {
    let mut h = harness(7);
    h.state_mut().layout.follow = FollowStyle::Page;
    let mut live = Live::start(&mut h);
    let track = live.track();
    let start = h.state().view.window().start_s();
    let mut turned = None;
    for k in 0..40 {
        live.frame(&mut h, FRAME_NS);
        let w = h.state().view.window();
        assert!(dots(&h, track).0, "frame {k}: a still page dots its samples");
        if w.start_s() == start {
            continue;
        }
        let at = live.edge.0 as f64 * 1e-9;
        assert!(
            (at - w.start_s() - FOLLOW_PAGE_LEAD * SPAN_S).abs() < 1e-9,
            "frame {k}: the page turned to {} for {at} s",
            w.start_s()
        );
        turned = Some(k);
        break;
    }
    let turned = turned.expect("a page turns within 40 frames");
    // the edge started at 0.9 of the window: it reaches the far edge after 0.1 of it, some 3 frames
    assert!((2..=4).contains(&turned), "the page turned in frame {turned}");
    live.series.close().expect("close");
}
