//! Two timelines of one store in one window and one ui, each in a place of its own (TL-316): a pan, a zoom or a scroll of
//! one leaves the other's pixels as they were, whatever its lanes draw, and a key, a menu, a drag or an info window is
//! of one of them alone.
//!
//! A test for each kind of lane: something its painter keeps between frames under a key two timelines share fails it.

use std::sync::Arc;

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_gpu::GpuLanes;
use eventfull_sample_decoders::video::SampleVideo;
use eventfull_samples::store::{MEDIA_FRAMES, SampleStore};
use eventfull_time::{AxisAnchor, FloatSecs, SampleRate, Tick, TickSpan};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::{HeadStep, NarrowRuler};
use eventfull_view::icons::{GaugeIcon, IconKey, LaneForm};
use eventfull_view::shape::SelectTool;
use eventfull_view::{LayoutOwned, Orientation, ViewContext, ViewState, Window};
use exact_units::Magnitude;

use crate::gpu_harness;

/// The space egui leaves around the ui the timelines are drawn in.
const MARGIN: f32 = 8.0;
const WIDTH: f32 = 1200.0;
/// How high the timelines are, one above the other: the lanes of one lie elsewhere than the other's.
const HEIGHTS: [f32; 2] = [560.0, 540.0];
const RUN_NS: i64 = 2_000_000_000;
/// Frames a timeline may take to read what it shows.
const FRAMES_MAX: usize = 120;
const DRAG_STEPS: u8 = 4;
/// Presses of Tab a lane's head is reached in.
const TABS_MAX: usize = 60;

struct Pane {
    timeline: Option<Timeline>,
    lanes: Option<GpuLanes>,
    view: ViewState,
    layout: LayoutOwned,
}

impl Pane {
    fn timeline(&self) -> &Timeline {
        self.timeline.as_ref().expect("shown")
    }
}

struct State {
    sample: SampleStore,
    panes: Vec<Pane>,
}

/// A lane's kind with the store that has one, its track and how it is laid out.
struct Scene {
    sample: SampleStore,
    track: TrackId,
    form: LaneForm,
    orientation: Orientation,
    /// The track's frames come from a host, as a picture lane's do.
    video: bool,
}

impl Scene {
    fn of(sample: SampleStore, track: TrackId) -> Self {
        Self {
            sample,
            track,
            form: LaneForm::default(),
            orientation: Orientation::Horizontal,
            video: false,
        }
    }
}

fn spectrogram() -> Scene {
    let sample = SampleStore::with_spectrogram(3).expect("sample store");
    let track = *sample.more.first().expect("the spectrogram's track");
    Scene::of(sample, track)
}

fn window(from_s: f64, span_s: f64) -> Window {
    let clock = eventfull_samples::ns_clock().expect("clock");
    Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(from_s), FloatSecs::of(span_s)).expect("window")
}

/// The camera's frames, as its host hands them over.
fn video() -> Arc<SampleVideo> {
    let clock = eventfull_samples::store::media_clock().expect("the media clock");
    let rate = SampleRate::new(Magnitude::ratio(25, 1));
    Arc::new(SampleVideo::new(&clock, Tick(0), rate, MEDIA_FRAMES.cast_unsigned(), [160, 90]).expect("an exact period"))
}

/// Two timelines over the scene's store, one above the other, linked but each at a window of its own.
fn harness(scene: Scene) -> Harness<'static, State> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let ctx = ViewContext::new(clock.key());
    let pane = |from_s, span_s| {
        let mut view = ViewState::new(clock.clone(), window(from_s, span_s)).expect("view");
        view.set_own_place(true);
        view.link(&ctx).expect("same clock");
        view.set_window(window(from_s, span_s)).expect("a window");
        let mut layout = LayoutOwned::new("two");
        layout.arrangement.orientation = scene.orientation;
        layout.lane_mut(scene.track).form = scene.form;
        // the lane alone above the others, whatever the store holds before it
        layout.lane_mut(scene.track).pinned = true;
        Pane { timeline: None, lanes: None, view, layout }
    };
    let panes = vec![pane(0.0, 1.0), pane(0.3, 0.5)];
    let (builder, render_state) = gpu_harness();
    let theme = Theme::LIGHT;
    let (track, frames) = (scene.track, scene.video.then(video));
    // a plain number has no icon of its own (TL-341)
    let mut decoders = eventfull_sample_decoders::decoders();
    decoders.register_icons(IconKey::Label("motor.phase".to_owned()), Arc::new(GaugeIcon));
    let decoders = Arc::new(decoders);
    let state = State { sample: scene.sample, panes };
    let size = vec2(WIDTH, HEIGHTS[0] + HEIGHTS[1]) + Vec2::splat(2.0 * MARGIN);
    builder.with_size(size).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !theme::install_fonts(ui.ctx()) {
                return;
            }
            for (k, p) in s.panes.iter_mut().enumerate() {
                let lanes = p
                    .lanes
                    .get_or_insert_with(|| GpuLanes::new(ui.ctx(), Some(&render_state)).expect("a wgpu render state"));
                let timeline = p.timeline.get_or_insert_with(|| {
                    let mut t = Timeline::new(Arc::clone(&s.sample.store), ui.ctx(), &p.view);
                    t.set_decoders(Arc::clone(&decoders));
                    if let Some(frames) = &frames {
                        t.set_frames(track, Some(Arc::clone(frames) as _));
                    }
                    t
                });
                let frame = Frame {
                    title: "two",
                    clock_name: "host · 1 ns",
                    markers: &[],
                    run: TickSpan::new(Tick(0), Tick(RUN_NS)),
                    narrow_ruler: NarrowRuler::AsSet,
                };
                timeline
                    .show(ui, pane_rect(k), &theme, &mut p.view, &mut p.layout, &frame, Some(lanes))
                    .expect("a frame");
            }
        },
        state,
    )
}

/// Steps until both timelines drew what they asked for, and the lanes' motion and a glide are over.
fn settle(h: &mut Harness<'_, State>) {
    let mut still = 0;
    for _ in 0..FRAMES_MAX {
        h.step();
        let settled = |p: &Pane| p.timeline.as_ref().is_some_and(Timeline::settled) && !p.view.gliding();
        still = if h.state().panes.iter().all(settled) { still + 1 } else { 0 };
        if still > 30 {
            return;
        }
    }
    panic!("the timelines did not settle");
}

/// Where pane `k` is on screen.
fn pane_rect(k: usize) -> Rect {
    let y = if k == 0 { 0.0 } else { HEIGHTS[0] };
    Rect::from_min_size(Pos2::new(MARGIN, MARGIN + y), vec2(WIDTH, HEIGHTS[k]))
}

/// Pane `k`'s part of the frame.
fn shot(h: &mut Harness<'_, State>, k: usize) -> image::RgbaImage {
    let ppp = h.ctx.pixels_per_point();
    let img = h.render().expect("render with wgpu (software renderer is fine)");
    let r = pane_rect(k);
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss, reason = "a rect on screen")]
    let px = |p: f32| (p * ppp).round() as u32;
    image::imageops::crop_imm(&img, px(r.min.x), px(r.min.y), px(r.width()), px(r.height())).to_image()
}

/// The corners of the smallest box holding every pixel `b` has other than `a`.
fn changed(a: &image::RgbaImage, b: &image::RgbaImage) -> Option<[(u32, u32); 2]> {
    let other = a.enumerate_pixels().zip(b.pixels()).filter(|((.., a), b)| a != b).map(|((x, y, _), _)| (x, y));
    other.fold(None, |r: Option<[(u32, u32); 2]>, (x, y)| {
        let [lo, hi] = r.unwrap_or([(x, y); 2]);
        Some([(lo.0.min(x), lo.1.min(y)), (hi.0.max(x), hi.1.max(y))])
    })
}

/// Moves each timeline in turn in each way: it changes, and the other's pixels stay. A still frame uploads nothing.
fn each_keeps_its_own(scene: Scene, is: fn(&Body<'_>) -> bool) {
    let track = scene.track;
    let mut h = harness(scene);
    settle(&mut h);
    for p in &h.state().panes {
        assert!(p.timeline().body(track).is_some_and(|b| is(&b)), "the lane's kind, on screen");
    }
    let uploads = |h: &Harness<'_, State>| h.state().panes.iter().map(|p| p.timeline().kept().uploads()).collect::<Vec<_>>();
    type Move = fn(&mut Pane);
    let moves: [(&str, Move); 3] = [
        ("a pan", |p| p.view.set_window(window(0.6, p.view.window().span().get())).expect("a window")),
        ("a zoom", |p| p.view.set_window(window(0.6, 0.2)).expect("a window")),
        ("a scroll", |p| p.timeline.as_mut().expect("shown").scroll_lanes(40.0)),
    ];
    for k in [1, 0] {
        for (what, moved) in moves {
            let still = uploads(&h);
            h.run_steps(3);
            assert_eq!(uploads(&h), still, "a still frame uploads nothing");
            let before = [shot(&mut h, 0), shot(&mut h, 1)];
            moved(&mut h.state_mut().panes[k]);
            settle(&mut h);
            let other = 1 - k;
            assert_eq!(uploads(&h)[other], still[other], "{what} of timeline {k} uploads nothing for the other");
            assert_eq!(
                changed(&before[other], &shot(&mut h, other)),
                None,
                "{what} of timeline {k} changed the other's pixels"
            );
            if what != "a scroll" {
                assert_ne!(changed(&before[k], &shot(&mut h, k)), None, "{what} of timeline {k} shows in it");
            }
        }
    }
}

#[test]
fn heat_map_lanes_of_two_timelines_stay_apart() {
    each_keeps_its_own(spectrogram(), |b| matches!(b, Body::Heatmap(_)));
}

#[test]
fn event_lanes_of_two_timelines_stay_apart() {
    let sample = SampleStore::new(3).expect("sample store");
    let track = sample.tracks[0];
    each_keeps_its_own(Scene::of(sample, track), |b| matches!(b, Body::Events(_)));
}

#[test]
fn series_lanes_of_two_timelines_stay_apart() {
    let sample = SampleStore::new(3).expect("sample store");
    let track = sample.tracks[2];
    each_keeps_its_own(Scene::of(sample, track), |b| matches!(b, Body::Series(_)));
}

#[test]
fn icon_lanes_of_two_timelines_stay_apart() {
    let sample = SampleStore::new(3).expect("sample store");
    let track = sample.tracks[2];
    let scene = Scene { form: LaneForm::Icons, ..Scene::of(sample, track) };
    each_keeps_its_own(scene, |b| matches!(b, Body::Icons(_)));
}

#[test]
fn packet_lanes_of_two_timelines_stay_apart() {
    let sample = SampleStore::with_packets(3).expect("sample store");
    let track = *sample.more.first().expect("the packets' track");
    let scene = Scene { orientation: Orientation::Vertical, ..Scene::of(sample, track) };
    each_keeps_its_own(scene, |b| matches!(b, Body::Packets(_)));
}

#[test]
fn picture_lanes_of_two_timelines_stay_apart() {
    let sample = SampleStore::with_media_clock(3).expect("sample store");
    let [track, _] = sample.media.expect("the camera's tracks");
    let scene = Scene { video: true, ..Scene::of(sample, track) };
    each_keeps_its_own(scene, |b| matches!(b, Body::Pictures(_)));
}

/// Presses `button` at `at`, moves by `by` in [DRAG_STEPS] frames, releases it: egui moves a window by its title from
/// the frame after a drag began.
fn drag(h: &mut Harness<'_, State>, at: Pos2, by: Vec2, button: PointerButton) {
    let press = |pos, pressed| Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE };
    h.event(Event::PointerMoved(at));
    h.event(press(at, true));
    h.step();
    for i in 1..=DRAG_STEPS {
        h.event(Event::PointerMoved(at + by * f32::from(i) / f32::from(DRAG_STEPS)));
        h.step();
    }
    h.event(press(at + by, false));
    h.step();
}

fn plays(h: &Harness<'_, State>) -> Vec<bool> {
    h.state().panes.iter().map(|p| p.view.transport().playing().is_some()).collect()
}

/// A click in the second and then Space plays the second alone, though the first is drawn before it; the first plays
/// after a click in it.
#[test]
fn space_plays_only_the_timeline_clicked_last() {
    let scene = spectrogram();
    let track = scene.track;
    let mut h = harness(scene);
    settle(&mut h);
    for k in [1, 0] {
        let at = h.state().panes[k].timeline().lane_rect(track).expect("on screen").center();
        drag(&mut h, at, Vec2::ZERO, PointerButton::Primary);
        h.key_press(Key::Space);
        h.run_steps(2);
        let mut want = [false; 2];
        want[k] = true;
        assert_eq!(plays(&h), want, "after a click in timeline {k}");
        h.key_press(Key::Space);
        h.run_steps(2);
        assert_eq!(plays(&h), [false; 2], "Space stops it");
    }
}

/// A tool key picks the tool of the timeline clicked last alone.
#[test]
fn a_tool_key_picks_the_tool_of_the_timeline_clicked_last_alone() {
    let scene = spectrogram();
    let track = scene.track;
    let mut h = harness(scene);
    settle(&mut h);
    let tools = |h: &Harness<'_, State>| [0, 1].map(|k| h.state().panes[k].timeline().select_tool());
    for (k, want) in [(1, [SelectTool::Range, SelectTool::Rect]), (0, [SelectTool::Rect; 2])] {
        let at = h.state().panes[k].timeline().lane_rect(track).expect("on screen").center();
        drag(&mut h, at, Vec2::ZERO, PointerButton::Primary);
        h.key_press_modifiers(Modifiers::ALT, Key::Num2);
        h.run_steps(2);
        assert_eq!(tools(&h), want, "after a click in timeline {k}");
    }
}

/// Escape lets go the lanes selected in the timeline clicked last alone, whichever is drawn first.
#[test]
fn escape_lets_go_the_lanes_of_the_timeline_clicked_last_alone() {
    let scene = spectrogram();
    let track = scene.track;
    for last in [1, 0] {
        let mut h = harness(spectrogram());
        settle(&mut h);
        let selected = |h: &Harness<'_, State>| [0, 1].map(|k| h.state().panes[k].timeline().selected_lanes().count());
        for k in [1 - last, last] {
            let at = h.state().panes[k].timeline().head_rect(track).expect("the lane's head").center();
            drag(&mut h, at, Vec2::ZERO, PointerButton::Primary);
        }
        h.run_steps(2);
        assert_eq!(selected(&h), [1, 1], "a lane selected in each");
        h.key_press(Key::Escape);
        h.run_steps(2);
        let mut want = [1, 1];
        want[last] = 0;
        assert_eq!(selected(&h), want, "Escape after a click in timeline {last}");
    }
}

/// A lane's menu opened in one timeline opens in that one alone, and an info window of the same lane in each is two
/// windows.
#[test]
fn a_menu_and_an_info_window_are_of_one_timeline() {
    let scene = spectrogram();
    let track = scene.track;
    let mut h = harness(scene);
    settle(&mut h);
    let head = |h: &Harness<'_, State>, k: usize| h.state().panes[k].timeline().head_rect(track).expect("the lane's head");
    for k in [1, 0] {
        let at = head(&h, k).center();
        drag(&mut h, at, Vec2::ZERO, PointerButton::Secondary);
        h.run_steps(2);
        assert_eq!(h.query_all_by_label("Hide lane").count(), 1, "one menu, timeline {k}'s");
        h.key_press(Key::Escape);
        h.run_steps(2);
        assert_eq!(h.query_all_by_label("Hide lane").count(), 0, "closed");
    }
    for k in 0..2 {
        h.state_mut().panes[k].timeline.as_mut().expect("shown").toggle_info(track);
    }
    h.run_steps(10);
    let at = |h: &Harness<'_, State>, k: usize| h.state().panes[k].timeline().info_rect(track).expect("the window shown");
    let (a, b) = (at(&h, 0), at(&h, 1));
    assert!(a.min != b.min, "a window each: {a:?} {b:?}");
    // the title bar of the second, dragged beside its title: the first's stays
    drag(&mut h, b.left_top() + vec2(80.0, 14.0), vec2(-60.0, 30.0), PointerButton::Primary);
    h.run_steps(2);
    assert_eq!(at(&h, 0), a, "a drag of one window leaves the other");
    assert!(at(&h, 1).min != b.min, "the dragged one moved from {b:?}: {:?}", at(&h, 1));
}

#[test]
fn a_fold_is_of_one_timeline() {
    let scene = spectrogram();
    let track = scene.track;
    let mut h = harness(scene);
    settle(&mut h);
    let lane = |h: &Harness<'_, State>, k: usize| h.state().panes[k].timeline().lane_rect(track).expect("the lane");
    let open = [lane(&h, 0), lane(&h, 1)];
    let other = shot(&mut h, 1);
    h.state_mut().panes[0].layout.lane_mut(track).folded = true;
    settle(&mut h);
    assert!(lane(&h, 0).height() < open[0].height(), "folded");
    assert_eq!(lane(&h, 1), open[1], "the other's stays open");
    assert_eq!(changed(&other, &shot(&mut h, 1)), None, "the fold changed the other's pixels");
}

/// The head open beside a strip for the keyboard's focus closes with a click in the other timeline, also when that opens
/// a menu there.
#[test]
fn a_strips_open_head_is_of_one_timeline() {
    let scene = spectrogram();
    let track = scene.track;
    let mut h = harness(scene);
    h.state_mut().panes[0].layout.arrangement.heads = HeadStep::Icons;
    settle(&mut h);
    let gear = |h: &Harness<'_, State>, k: usize| h.state().panes[k].timeline().gear(track);
    let head = h.state().panes[0].timeline().head_rect(track).expect("the lane's head");
    assert!(gear(&h, 0).is_none(), "a strip has no room for buttons");
    for _ in 0..TABS_MAX {
        if gear(&h, 0).is_some() {
            break;
        }
        h.key_press(Key::Tab);
        h.run_steps(2);
    }
    let focused = h.ctx.memory(egui::Memory::focused).and_then(|id| h.ctx.read_response(id)).expect("a focus");
    assert!(gear(&h, 0).is_some() && head.contains(focused.rect.center()), "the focus on the head opens it");
    let menu = gear(&h, 1).expect("the other's gear").center();
    drag(&mut h, menu, Vec2::ZERO, PointerButton::Primary);
    h.run_steps(3);
    assert!(egui::Popup::is_any_open(&h.ctx), "the other's menu is open");
    assert!(gear(&h, 0).is_none(), "the head beside the strip closed");
}
