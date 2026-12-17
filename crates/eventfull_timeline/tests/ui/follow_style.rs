//! How follow moves the view (TL-197): the gear's choice, saved in the layout. While the data scrolls, a slow series
//! lane leaves its dots out as long as a frame moves them most of their spacing; a page leaves the data still, and so
//! does a sweep, whose write point runs along and wraps over the page before.

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::LiveSeries;
use eventfull_store::{LaneTrack, SeriesChain};
use eventfull_time::{FloatSecs, Tick, Ticks};
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::{PAGE_LABEL, SCROLL_LABEL, SETTINGS_LABEL, SWEEP_LABEL, Timeline};
use eventfull_view::{FOLLOW_PAGE_LEAD, Follow, FollowStyle, Sweep, Viewport, Window};

use crate::widget::{State, harness, settle, until};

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
        let every = Ticks(PERIOD_NS);
        let series = h.state().sample.live_series_every("live.slow", SeriesChain::Shared, every).expect("live run");
        let mut live = Self { series, written: 0, edge: Tick(0) };
        live.write(h, 2_000_000_000);
        let anchor = h.state().view.window().anchor();
        let s = h.state_mut();
        s.view
            .set_window(Window::new(anchor, FloatSecs::of(2.0 - 0.9 * SPAN_S), FloatSecs::of(SPAN_S)).expect("a window"))
            .expect("the window");
        s.view.transport_mut().set_follow_place(0.9).expect("a place");
        s.view.set_following(true).expect("follow");
        settle(h, 8);
        // the jump to this window moved the samples too: it counts for 8 frames
        h.run_steps(8);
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
    h.get_by_label(SWEEP_LABEL).click();
    h.run_steps(2);
    assert_eq!(h.state().layout.follow, FollowStyle::Sweep);
    assert_eq!(h.state().view.transport().follow(), Follow::Sweep);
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

/// A zoom under follow moves the samples too, the farther from the follow handle the more: while a frame moves some of
/// them most of their spacing, the lane leaves its dots out, as under a pan. A gentle zoom keeps them, and they come
/// back once the zoom stops.
#[test]
fn a_followed_zoom_leaves_a_slow_lane_s_dots_out_while_it_moves_them_most_of_their_spacing() {
    let mut h = harness(7);
    let mut live = Live::start(&mut h);
    let track = live.track();
    // a quarter of the spacing a frame: the pan alone keeps the dots
    let slow = PERIOD_NS / 4;
    for _ in 0..10 {
        live.frame(&mut h, slow);
    }
    assert!(dots(&h, track).0, "a slow pan keeps the dots");
    // 5 % a frame about the handle at 0.9 moves the start edge by 0.045 of the window, some 50 points
    for factor in [1.05, 1.0 / 1.05] {
        for k in 0..6 {
            h.state_mut().view.zoom(factor).expect("zoom");
            live.frame(&mut h, slow);
            assert!(h.state().view.transport().is_following(), "a zoom keeps follow");
            assert!(!dots(&h, track).0, "frame {k}: a zoom by {factor} a frame leaves the dots out");
        }
    }
    let back = (0..16).any(|_| {
        live.frame(&mut h, 0);
        dots(&h, track).0
    });
    assert!(back, "the dots come back after the zoom stops");
    // 0.5 % a frame moves no sample farther than some 5 points
    for k in 0..6 {
        h.state_mut().view.zoom(1.005).expect("zoom");
        live.frame(&mut h, 0);
        assert!(dots(&h, track).0, "frame {k}: a gentle zoom keeps the dots");
    }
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
    let start = h.state().view.window().start().get();
    let mut turned = None;
    for k in 0..40 {
        live.frame(&mut h, FRAME_NS);
        let w = h.state().view.window();
        assert!(dots(&h, track).0, "frame {k}: a still page dots its samples");
        if w.start().get() == start {
            continue;
        }
        let at = live.edge.0 as f64 * 1e-9;
        assert!(
            (at - w.start().get() - FOLLOW_PAGE_LEAD * SPAN_S).abs() < 1e-9,
            "frame {k}: the page turned to {} for {at} s",
            w.start().get()
        );
        turned = Some(k);
        break;
    }
    let turned = turned.expect("a page turns within 40 frames");
    // the edge started at 0.9 of the window: it reaches the far edge after 0.1 of it, some 3 frames
    assert!((2..=4).contains(&turned), "the page turned in frame {turned}");
    live.series.close().expect("close");
}

/// The lanes' rect on screen.
fn body(h: &Harness<'_, State>) -> egui::Rect {
    h.state().timeline.as_ref().and_then(Timeline::bodies_rect).expect("bodies on screen")
}

/// The sweep the view draws over the lanes; none while it draws the window as it is.
fn sweep(h: &Harness<'_, State>) -> Option<Sweep> {
    let vp = Viewport::new(f64::from(body(h).width())).expect("a viewport");
    h.state().view.sweep(vp)
}

/// The pixels of the ruler's tick row over the lanes from `x0` to `x1` points from their start, the offsets' row under
/// it aside: they count from the window's start.
fn ruler_strip(h: &mut Harness<'_, State>, (x0, x1): (f32, f32)) -> Vec<[u8; 4]> {
    let b = body(h);
    let image = h.render().expect("a render");
    let ppp = h.ctx.pixels_per_point();
    let px = |v: f32| (v * ppp).round() as u32;
    // over the first track's body: its group's head, the offsets' row, then the ticks
    let (y0, y1) = (px(b.top() - 56.0), px(b.top() - 40.0));
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in px(b.left() + x0)..px(b.left() + x1) {
            out.push(image.get_pixel(x, y).0);
        }
    }
    out
}

/// A sweep follows a live run with its data still: the window ends at the followed time, drawn at the write point,
/// which runs along and wraps to the start edge after a span. The ruler's ticks stay on their pixels from frame to
/// frame, where a scroll moves them; the slow lane keeps its dots.
#[test]
fn a_sweep_holds_the_data_still_and_wraps_the_write_point_to_the_start() {
    let mut h = harness(7);
    h.state_mut().layout.follow = FollowStyle::Sweep;
    let mut live = Live::start(&mut h);
    let track = live.track();
    live.frame(&mut h, FRAME_NS);
    let first = sweep(&h).expect("a sweep while follow holds the view");
    assert!(first.write_px < 0.1 * first.len_px, "a sweep starts its page at the followed time: {first:?}");
    let mut last = first.write_px;
    let mut wrapped = None;
    for k in 0..40 {
        live.frame(&mut h, FRAME_NS);
        let w = h.state().view.window();
        let at = live.edge.0 as f64 * 1e-9;
        assert!((w.end().get() - at).abs() < 1e-6, "frame {k}: the window ends at the followed time");
        assert!(dots(&h, track).0, "frame {k}: the data stands still, so the dots stay");
        let s = sweep(&h).expect("a sweep");
        if s.write_px < last {
            wrapped = Some(k);
            assert!(s.write_px < 0.05 * s.len_px, "frame {k}: the write point wraps to the start edge: {s:?}");
            break;
        }
        let step = FRAME_NS as f64 * 1e-9 / SPAN_S * s.len_px;
        assert!((s.write_px - last - step).abs() < 0.5, "frame {k}: the write point runs a frame's time along");
        last = s.write_px;
    }
    // a span of 0.5 s is 30 frames of 16.7 ms
    let wrapped = wrapped.expect("the write point wraps within 40 frames");
    assert!((28..=31).contains(&wrapped), "wrapped in frame {wrapped}");
    // the ruler's ticks behind the write point stay on their pixels, the cursor's flag at the write point aside
    for _ in 0..4 {
        live.frame(&mut h, FRAME_NS);
    }
    let s = sweep(&h).expect("a sweep");
    let strip = (0.0, (s.write_px - 16.0) as f32);
    let before = ruler_strip(&mut h, strip);
    assert!(before.iter().any(|p| *p != before[0]), "the strip holds ticks");
    live.frame(&mut h, FRAME_NS);
    live.frame(&mut h, FRAME_NS);
    assert_eq!(before, ruler_strip(&mut h, strip), "the ticks behind the write point stand still");
    // a scroll moves them
    h.state_mut().layout.follow = FollowStyle::Scroll;
    live.frame(&mut h, FRAME_NS);
    let scrolled = ruler_strip(&mut h, strip);
    live.frame(&mut h, FRAME_NS);
    assert_ne!(scrolled, ruler_strip(&mut h, strip), "a scroll moves the ticks");
    live.series.close().expect("close");
}

/// The pointer reads the time drawn under it on either side of the write point: the newest data before it, the page
/// before after the gap. The gap points at nothing; a pan unrolls the sweep into the plain window.
#[test]
fn a_sweep_points_at_the_time_drawn_under_the_pointer_on_both_sides_of_the_write_point() {
    let mut h = harness(7);
    h.state_mut().layout.follow = FollowStyle::Sweep;
    let mut live = Live::start(&mut h);
    let track = live.track();
    for _ in 0..12 {
        live.frame(&mut h, FRAME_NS);
    }
    let s = sweep(&h).expect("a sweep");
    let b = body(&h);
    let rect = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the lane on screen");
    let mut read = |screen: f64| {
        h.hover_at(egui::pos2(b.left() + screen as f32, rect.center().y));
        h.step();
        let w = h.state().view.window();
        let along = s.along_of(screen);
        let expected = w.start().get() + along / s.len_px * w.span().get();
        until(&mut h, "the values at the pointer", |st| {
            st.timeline
                .as_ref()
                .and_then(Timeline::pointed_values)
                .is_some_and(|(t, _, _)| t == LaneTrack::of(track))
        });
        let (_, tick, _) = h.state().timeline.as_ref().and_then(Timeline::pointed_values).expect("pointed");
        (tick.0 as f64 * 1e-9, expected)
    };
    for screen in [0.5 * s.write_px, s.write_px + s.gap_px + 0.5 * (s.len_px - s.write_px - s.gap_px)] {
        let (at, expected) = read(screen);
        // the sample pointed at lies within one period before the time under the pointer
        assert!(
            at <= expected + 1e-6 && expected - at < PERIOD_NS as f64 * 1e-9 + 1e-6,
            "at {screen} points: the sample at {at} s for {expected} s"
        );
    }
    let gap = egui::pos2(b.left() + (s.write_px + 0.5 * s.gap_px) as f32, rect.center().y);
    h.hover_at(gap);
    h.run_steps(3);
    assert!(
        h.state().timeline.as_ref().and_then(Timeline::pointed_values).is_none(),
        "the gap points at nothing"
    );
    let vp = Viewport::new(f64::from(b.width())).expect("a viewport");
    h.state_mut().view.pan_px(-40.0, vp).expect("pan");
    live.frame(&mut h, FRAME_NS);
    assert!(h.state().view.transport().is_detached(), "a pan lets the view go");
    assert_eq!(sweep(&h), None, "a view let go draws its window as it is");
    live.series.close().expect("close");
}
