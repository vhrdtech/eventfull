//! What a keep rule let go of, as the timeline draws it through [GpuLanes] (CORE-277): an hour with its newest minute held, its
//! envelope and its items' bars pale under the hole, in memory and in a file; and the card that says only the overview is left.

use std::sync::Arc;

use egui::{Color32, Event, Pos2, Rect, pos2, vec2};
use egui_kittest::{Harness, SnapshotOptions, SnapshotResults};
use eventfull_core::{KeepRule, TrackId};
use eventfull_gpu::GpuLanes;
use eventfull_samples::keep::KeepHour;
use eventfull_store::{MemoryBound, Store, StoreOptions};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, Orientation, ViewState, Window};

use crate::gpu_harness;

const SIZE: egui::Vec2 = vec2(1000.0, 320.0);
/// Frames the timeline may take to settle.
const SETTLE_MAX: usize = 96;
const HOUR_S: f64 = 3600.0;

struct State {
    timeline: Option<Timeline>,
    lanes: Option<GpuLanes>,
    view: ViewState,
    layout: LayoutOwned,
}

fn memory() -> Store {
    Store::memory(StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("a store")
}

/// The timeline over `hour` with time along `o`, all of it shown.
fn timeline(hour: &KeepHour, theme: &'static Theme, o: Orientation) -> Harness<'static, State> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(HOUR_S)).expect("window");
    let mut layout = LayoutOwned::new("overview");
    layout.arrangement.orientation = o;
    let state = State {
        timeline: None,
        lanes: None,
        view: ViewState::new(clock, window).expect("view"),
        layout,
    };
    let (builder, render_state) = gpu_harness();
    let store = Arc::clone(&hour.store);
    let mut h = builder.with_size(SIZE).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !theme::install_fonts(ui.ctx()) {
                return;
            }
            let lanes = s
                .lanes
                .get_or_insert_with(|| GpuLanes::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
            let timeline = s.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&store), ui.ctx(), &s.view));
            let frame = Frame {
                title: "overview",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(3_600_000_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let rect = Rect::from_min_size(pos2(0.0, 0.0), SIZE);
            timeline.show(ui, rect, theme, &mut s.view, &mut s.layout, &frame, Some(lanes)).expect("a frame");
        },
        state,
    );
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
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

/// Where the lane of `track` lies.
fn lane(h: &Harness<'_, State>, track: TrackId) -> Rect {
    let timeline = h.state().timeline.as_ref().expect("shown");
    timeline.lane_rect(track).expect("the lane is laid out")
}

/// How far each column of points of `rect` is from `bg`, as the sum over its pixels.
fn ink(h: &mut Harness<'_, State>, rect: Rect, bg: Color32) -> Vec<u32> {
    let img = h.render().expect("render with wgpu (llvmpipe)");
    let far = |x: u32, y: u32| {
        let p = img.get_pixel(x, y).0;
        [bg.r(), bg.g(), bg.b()].iter().zip(p).map(|(a, b)| u32::from(a.abs_diff(b))).sum::<u32>()
    };
    (rect.left() as u32..rect.right() as u32)
        .map(|x| (rect.top() as u32..rect.bottom() as u32).map(|y| far(x, y)).sum())
        .collect()
}

fn board(name: &str, h: &mut Harness<'_, State>) {
    h.event(Event::PointerGone);
    h.run_steps(4);
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

/// An hour in memory, a minute of it held: the swing of the samples and the bursts of items that went show across the hour, more ink
/// than the hole alone.
#[test]
fn an_hour_in_memory_shows_what_went() {
    let hour = KeepHour::record(memory(), |r| r).expect("recorded");
    let bare = KeepHour::record(memory(), |r| KeepRule { overview: false, ..r }).expect("recorded");
    let (mut h, mut without) = (
        timeline(&hour, &Theme::LIGHT, Orientation::Horizontal),
        timeline(&bare, &Theme::LIGHT, Orientation::Horizontal),
    );
    for track in [hour.current, hour.requests] {
        let (r, r_bare) = (lane(&h, track), lane(&without, track));
        let bg = Theme::LIGHT.colors.surface;
        let (with, hole) = (ink(&mut h, r, bg), ink(&mut without, r_bare, bg));
        // clear of the word in the middle and of the newest minute
        let more = with.iter().zip(&hole).take(300).filter(|(a, b)| *a > *b).count();
        assert!(more > 290, "the overview is drawn in {more} of 300 columns");
    }
    board("overview_memory_light", &mut h);
}

/// The same hour in a file, time down, dark.
#[test]
fn an_hour_in_a_file_shows_what_went() {
    let dir = tempfile::tempdir().expect("a folder");
    let store = Store::open(&dir.path().join("hour.ef"), StoreOptions::deterministic()).expect("a store");
    let hour = KeepHour::record(store, |r| r).expect("recorded");
    let mut images = SnapshotResults::new();
    for (name, theme, o) in [
        ("overview_file_dark", &Theme::DARK, Orientation::Horizontal),
        ("overview_file_v_light", &Theme::LIGHT, Orientation::Vertical),
    ] {
        let mut h = timeline(&hour, theme, o);
        board(name, &mut h);
        images.extend(h.take_snapshot_results());
    }
}

/// The texts on screen with the pointer at rest at `at`, each on a line.
fn texts(h: &mut Harness<'_, State>, at: Pos2) -> String {
    fn add(s: &egui::Shape, out: &mut String) {
        match s {
            egui::Shape::Text(t) => {
                out.push_str(t.galley.text());
                out.push('\n');
            }
            egui::Shape::Vec(all) => all.iter().for_each(|s| add(s, out)),
            _ => {}
        }
    }
    h.hover_at(at);
    h.run_steps(60);
    let mut out = String::new();
    h.output().shapes.iter().for_each(|s| add(&s.shape, &mut out));
    out
}

/// The pointer over what went: the card says that the data is gone and only its overview is left, how much there was, and what the
/// samples lay between.
#[test]
fn the_card_says_only_the_overview_is_left() {
    let hour = KeepHour::record(memory(), |r| r).expect("recorded");
    let mut h = timeline(&hour, &Theme::LIGHT, Orientation::Horizontal);
    for (track, parts) in [
        (hour.current, [" samples here, from \u{2212}", " of 3"]),
        (hour.requests, [" items here.", " of "]),
    ] {
        let r = lane(&h, track);
        let at = pos2(r.left() + r.width() * 0.05, r.center().y);
        let said = texts(&mut h, at);
        for part in ["The data is gone. Only its overview is left: ", parts[0], parts[1]] {
            assert!(said.contains(part), "{part}: {said}");
        }
    }
}
