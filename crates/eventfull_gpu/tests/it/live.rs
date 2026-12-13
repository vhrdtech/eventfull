//! A live series lane through the timeline widget, its bodies drawn by [GpuLanes]: a solver step's new segment draws
//! at full opacity in the frame it arrives in, as strong as the segment before it. A sweep (TL-197) draws the lane's
//! one batch twice, moved, and its pixels stand still from frame to frame.

use egui::{Rect, vec2};
use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_gpu::GpuLanes;
use eventfull_samples::store::{LiveSeries, SampleStore};
use eventfull_store::SeriesChain;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{FollowStyle, LayoutOwned, ViewState, Viewport, Window};

use crate::gpu_harness;

const SIZE: [f32; 2] = [1200.0, 700.0];
/// A solver step: the live series' period.
const STEP_NS: i64 = 20_000_000;
/// The window drawn, from the run's start: 10 steps.
const WINDOW_S: f64 = 0.2;
/// The pixels at each end of a segment left out: the rings on its samples.
const RING_PX: u32 = 8;

struct State {
    sample: SampleStore,
    timeline: Option<Timeline>,
    lanes: Option<GpuLanes>,
    view: ViewState,
    layout: LayoutOwned,
}

fn harness() -> Harness<'static, State> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(WINDOW_S)).expect("window");
    let state = State {
        sample: SampleStore::new(7).expect("sample store"),
        timeline: None,
        lanes: None,
        view: ViewState::new(clock, window).expect("view"),
        layout: LayoutOwned::new("live"),
    };
    let (builder, render_state) = gpu_harness();
    let theme = Theme::LIGHT;
    builder.with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !theme::install_fonts(ui.ctx()) {
                return;
            }
            let lanes = s
                .lanes
                .get_or_insert_with(|| GpuLanes::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
            let timeline = s
                .timeline
                .get_or_insert_with(|| Timeline::new(std::sync::Arc::clone(&s.sample.store), ui.ctx(), &s.view));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(SIZE[0], SIZE[1]));
            let frame = Frame {
                title: "live",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(10 * STEP_NS)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, Some(lanes)).expect("a frame");
        },
        state,
    )
}

/// Steps until the timeline's list answers the frame's request.
fn settle(h: &mut Harness<'_, State>) {
    for _ in 0..16 {
        h.step();
        if h.state().timeline.as_ref().is_some_and(Timeline::settled) {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle");
}

/// The strongest colour drawn in `track`'s lane between the ticks `from` and `to`, their rings left out: the largest
/// spread between a pixel's channels.
fn strongest(h: &mut Harness<'_, State>, track: TrackId, (from, to): (i64, i64)) -> u8 {
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the lane on screen");
    let ppp = h.ctx.pixels_per_point();
    let x = |tick: i64| ((f64::from(lane.min.x) + tick as f64 * 1e-9 / WINDOW_S * f64::from(lane.width())) * f64::from(ppp)) as u32;
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let ys = (lane.min.y * ppp) as u32..(lane.max.y * ppp) as u32;
    (x(from) + RING_PX..x(to) - RING_PX)
        .flat_map(|x| ys.clone().map(move |y| (x, y)))
        .map(|(x, y)| {
            let [r, g, b, _] = img.get_pixel(x, y).0;
            r.max(g).max(b) - r.min(g).min(b)
        })
        .max()
        .unwrap_or(0)
}

/// A solver step's segment draws whole in the frame it arrives in: its line is as strong as the line of the step
/// before, not faded in from transparent over the frames after.
#[test]
fn a_step_draws_its_new_segment_at_full_opacity_in_its_first_frame() {
    let mut h = harness();
    settle(&mut h);
    let every = u64::try_from(STEP_NS).expect("positive");
    let mut live: LiveSeries = h.state().sample.live_series_every("live.steps", SeriesChain::Own, every).expect("live run");
    live.push(6).expect("push");
    live.cover_to(Tick(5 * STEP_NS));
    settle(&mut h);
    let track = live.track;
    // one solver step arrives, and one frame draws it
    live.push(1).expect("push");
    live.cover_to(Tick(6 * STEP_NS));
    h.step();
    let before = strongest(&mut h, track, (4 * STEP_NS, 5 * STEP_NS));
    let new = strongest(&mut h, track, (5 * STEP_NS, 6 * STEP_NS));
    assert!(before > 40, "the segment before draws its line: spread {before}");
    assert!(new + 8 >= before, "the new segment at full opacity: spread {new} against {before} before it");
    live.close().expect("close");
}

/// The pixels of `lane` from `x0` to `x1` points from its start, row by row, and how many of them have colour.
fn strip(h: &mut Harness<'_, State>, lane: Rect, (x0, x1): (f64, f64)) -> (Vec<[u8; 4]>, usize) {
    let ppp = h.ctx.pixels_per_point();
    let px = |v: f64| (v * f64::from(ppp)).round() as u32;
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let mut out = Vec::new();
    for y in px(f64::from(lane.min.y))..px(f64::from(lane.max.y)) {
        for x in px(f64::from(lane.min.x) + x0)..px(f64::from(lane.min.x) + x1) {
            out.push(img.get_pixel(x, y).0);
        }
    }
    let ink = out.iter().filter(|[r, g, b, _]| r.max(g).max(b) - r.min(g).min(b) > 40).count();
    (out, ink)
}

/// A sweep draws a followed live lane in two parts, the newest before the write point and the page before after the
/// gap, each the lane's one batch moved by whole pixels: both stand still while the write point runs on.
#[test]
fn a_sweep_draws_the_lane_s_batch_in_two_parts_that_stand_still() {
    let mut h = harness();
    settle(&mut h);
    let every = u64::try_from(STEP_NS).expect("positive");
    let mut live: LiveSeries = h.state().sample.live_series_every("live.sweep", SeriesChain::Own, every).expect("live run");
    let span = 0.5;
    let mut edge = 2_000_000_000_i64;
    let mut written = 0;
    let mut write = |live: &mut LiveSeries, edge: i64| {
        let due = usize::try_from(edge / STEP_NS + 1).expect("a count");
        live.push(due - written).expect("push");
        written = due;
        live.cover_to(Tick(edge));
    };
    write(&mut live, edge);
    {
        let s = h.state_mut();
        s.layout.follow = FollowStyle::Sweep;
        let anchor = s.view.window().anchor();
        s.view
            .set_window(Window::new(anchor, FloatSecs::of(2.0 - span), FloatSecs::of(span)).expect("a window"))
            .expect("the window");
        s.view.set_following(true).expect("follow");
    }
    let mut frame = |h: &mut Harness<'_, State>, live: &mut LiveSeries, edge: &mut i64| {
        *edge += 16_666_667;
        write(live, *edge);
        h.state_mut().view.follow_to(Tick(*edge)).expect("follow");
        h.step();
    };
    // some 0.3 of a page in, the lane read whole
    for _ in 0..9 {
        frame(&mut h, &mut live, &mut edge);
    }
    settle(&mut h);
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(live.track)).expect("the lane on screen");
    let vp = Viewport::new(f64::from(lane.width())).expect("a viewport");
    let s = h.state().view.sweep(vp).expect("a sweep");
    // the newest part short of its last samples, which the next ones join, and the page before after where the gap
    // goes two frames on
    let px_s = s.len_px / span;
    let (ahead, spacing) = (2.0 * 16_666_667e-9 * px_s, STEP_NS as f64 * 1e-9 * px_s);
    let parts = [
        (8.0, s.write_px - 2.0 * spacing),
        (s.write_px + ahead + s.gap_px + 8.0, s.len_px - 8.0),
    ];
    let before = parts.map(|p| strip(&mut h, lane, p));
    frame(&mut h, &mut live, &mut edge);
    frame(&mut h, &mut live, &mut edge);
    for (k, (part, was)) in parts.into_iter().zip(before).enumerate() {
        let now = strip(&mut h, lane, part);
        assert!(was.1 > 100 && now.1 > 100, "part {k} draws the lane's line: {} and {} pixels", was.1, now.1);
        // a step of 2 in a channel is the rasteriser's rounding at another place on screen
        let far = |a: &[u8; 4], b: &[u8; 4]| a.iter().zip(b).any(|(a, b)| a.abs_diff(*b) > 2);
        let differ = was.0.iter().zip(&now.0).filter(|(a, b)| far(a, b)).count();
        assert_eq!(differ, 0, "part {k} stands still: {differ} pixels of {} moved", now.0.len());
    }
    live.close().expect("close");
}
