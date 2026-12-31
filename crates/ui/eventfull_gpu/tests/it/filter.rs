//! Lanes of every kind behind a filter (TL-387), as the timeline draws them through [GpuLanes]: what matches as it is, the
//! rest dimmed, mixed groups bright, what is not judged with a dashed foot; and that the pixels say so.

use std::sync::Arc;

use egui::{Rect, pos2, vec2};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::TrackId;
use eventfull_gpu::GpuLanes;
use eventfull_samples::matched::JUDGED;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::filter::LaneFilter;
use eventfull_view::packets::LaneLook;
use eventfull_view::{LayoutOwned, Orientation, ViewState, Window};

use crate::gpu_harness;

const SIZE: egui::Vec2 = vec2(1000.0, 860.0);
/// Frames the timeline may take to settle.
const SETTLE_MAX: usize = 96;
/// The window zoomed in on where the search stands: matches, items without one and items not judged.
const ZOOMED: (f64, f64) = (JUDGED.0 as f64 / 1e9 - 0.06, 0.1);
/// The seed of the sample store.
const SEED: u64 = 17;

struct State {
    timeline: Option<Timeline>,
    lanes: Option<GpuLanes>,
    view: ViewState,
    layout: LayoutOwned,
    filters: Vec<(TrackId, LaneFilter)>,
    is_filtered: bool,
}

/// The timeline over `sample` with time along `o`, showing `span_s` from `start_s`, each lane behind its filter.
fn timeline(sample: &SampleStore, theme: &'static Theme, o: Orientation, (start_s, span_s): (f64, f64)) -> Harness<'static, State> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("window");
    let mut layout = LayoutOwned::new("filters");
    layout.arrangement.orientation = o;
    layout.lane_mut(sample.more[0]).look = LaneLook::Packets;
    let found = sample.matched().expect("the store reads");
    let state = State {
        timeline: None,
        lanes: None,
        view: ViewState::new(clock, window).expect("view"),
        layout,
        filters: found.into_iter().map(|(t, m)| (t, LaneFilter::of(sample.run, m))).collect(),
        is_filtered: true,
    };
    let (builder, render_state) = gpu_harness();
    let store = Arc::clone(&sample.store);
    let mut h = builder.with_size(SIZE).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !theme::install_fonts(ui.ctx()) {
                return;
            }
            let lanes = s
                .lanes
                .get_or_insert_with(|| GpuLanes::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
            let timeline = s.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&store), ui.ctx(), &s.view));
            for (track, filter) in &s.filters {
                timeline.set_filter(*track, s.is_filtered.then(|| filter.clone()));
            }
            let frame = Frame {
                title: "filters",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(2_000_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let rect = Rect::from_min_size(pos2(0.0, 0.0), SIZE);
            timeline.show(ui, rect, theme, &mut s.view, &mut s.layout, &frame, Some(lanes)).expect("a frame");
        },
        state,
    );
    settle(&mut h);
    h
}

fn settle(h: &mut Harness<'_, State>) {
    let settled = (0..SETTLE_MAX).any(|_| {
        h.step();
        h.state().timeline.as_ref().is_some_and(Timeline::settled)
    });
    assert!(settled, "the timeline settles");
    h.run_steps(30);
}

fn board(name: &str, theme: &'static Theme, o: Orientation, window: (f64, f64)) {
    let sample = SampleStore::with_every_kind_and_packets(SEED).expect("sample store");
    let mut h = timeline(&sample, theme, o, window);
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// The whole run: groups with a match among many, and the last quarter not judged.
#[test]
fn groups_behind_a_filter_light() {
    board("filter_groups_light", &Theme::LIGHT, Orientation::Horizontal, (0.0, 2.0));
}

#[test]
fn groups_behind_a_filter_dark() {
    board("filter_groups_dark", &Theme::DARK, Orientation::Horizontal, (0.0, 2.0));
}

/// Where the search stands, zoomed in: single marks, with their labels.
#[test]
fn single_items_behind_a_filter() {
    board("filter_items_light", &Theme::LIGHT, Orientation::Horizontal, ZOOMED);
}

/// Time down: packet rows, some dimmed.
#[test]
fn packet_rows_behind_a_filter() {
    board("filter_packets_dark", &Theme::DARK, Orientation::Vertical, ZOOMED);
}

/// The most a pixel of `rect` differs from the background, summed over its rows, for each column.
fn ink(h: &mut Harness<'_, State>, rect: Rect, bg: egui::Color32) -> Vec<u32> {
    let ppp = h.ctx.pixels_per_point();
    let img = h.render().expect("render with wgpu (llvmpipe)");
    let px = |v: f32| (v * ppp).round() as u32;
    (px(rect.left())..px(rect.right()))
        .map(|x| {
            let far = |y: u32| {
                let p = img.get_pixel(x, y).0;
                [bg.r(), bg.g(), bg.b()].iter().zip(p).map(|(a, b)| u32::from(a.abs_diff(b))).sum::<u32>()
            };
            (px(rect.top())..px(rect.bottom())).map(far).sum()
        })
        .collect()
}

/// A series and a heat map: the matching stretch keeps every pixel, the rest fades, and nothing is gone.
#[test]
fn a_match_keeps_its_pixels_and_the_rest_fades() {
    let sample = SampleStore::with_every_kind_and_packets(SEED).expect("sample store");
    let mut h = timeline(&sample, &Theme::LIGHT, Orientation::Horizontal, (0.0, 1.0));
    let bg = Theme::LIGHT.colors.bg;
    let [.., mic, _, _, level] = sample.more[..] else {
        panic!("the tracks of every kind")
    };
    for track in [mic, level] {
        let body = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the lane on screen");
        let filtered = ink(&mut h, body, bg);
        h.state_mut().is_filtered = false;
        settle(&mut h);
        let plain = ink(&mut h, body, bg);
        h.state_mut().is_filtered = true;
        settle(&mut h);
        let of = |ink: &[u32], from: f64, to: f64| {
            let at = |s: f64| (s * ink.len() as f64) as usize;
            ink[at(from)..at(to)].iter().sum::<u32>()
        };
        assert_eq!(of(&filtered, 0.21, 0.34), of(&plain, 0.21, 0.34), "a match is drawn as it is");
        let (dim, full) = (of(&filtered, 0.4, 0.58), of(&plain, 0.4, 0.58));
        assert!(0 < dim && dim * 2 < full, "dimmed and still there: {dim} of {full}");
    }
}
