//! The timeline over a store (TL-92): lanes from the track catalogue, laid out on the worker, bodies handed to a
//! surface provider, lanes kept while only items change.

use std::time::Duration;

use egui::{Rect, Shape, vec2};
use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, Tick, TickSpan};
use eventfull_timeline::surface::{Body, Surface, SurfaceProvider};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline, TimelineOptions};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::lanes::Entry;
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::cpu_harness;

/// How long a test waits for the worker before it fails.
const SETTLE: Duration = Duration::from_secs(30);
const SIZE: [f32; 2] = [1200.0, 700.0];
/// The run the overview and a double-click fit to.
const RUN_NS: i64 = 2_000_000_000;

/// A provider that keeps the tracks of each frame's bodies.
#[derive(Default)]
struct Recorder {
    frame: Vec<TrackId>,
    last: Vec<TrackId>,
    frames: usize,
}

impl SurfaceProvider for Recorder {
    fn begin(&mut self) {
        self.frame.clear();
    }
    fn surface(&mut self, _theme: &Theme, s: &Surface<'_>) {
        assert!(s.clip.min.x >= s.rect.min.x - 0.5, "the clip lies inside the body");
        self.frame.push(s.track);
    }
    fn finish(&mut self) -> Option<Shape> {
        self.frames += 1;
        self.last.clone_from(&self.frame);
        None
    }
}

struct State {
    sample: SampleStore,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    recorder: Recorder,
}

fn state(seed: u64) -> State {
    let sample = SampleStore::new(seed).expect("sample store");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), 0.0, 2.0).expect("window");
    let view = ViewState::new(clock, window).expect("view");
    State {
        sample,
        timeline: None,
        view,
        layout: LayoutOwned::new("widget"),
        recorder: Recorder::default(),
    }
}

fn harness(seed: u64) -> Harness<'static, State> {
    harness_with(seed, crate::alloc::count_this_thread)
}

/// The harness of [harness], its worker running `start` first.
fn harness_with(seed: u64, start: fn()) -> Harness<'static, State> {
    let theme = Theme::of(eventfull_timeline::theme::Mode::Light);
    cpu_harness().with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s.timeline.get_or_insert_with(|| {
                let options = TimelineOptions { worker_start: Some(start) };
                Timeline::with_options(std::sync::Arc::clone(&s.sample.store), ui.ctx(), &s.view, options).expect("timeline")
            });
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(SIZE[0], SIZE[1]));
            let frame = Frame {
                title: "widget",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(RUN_NS)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            timeline
                .show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, Some(&mut s.recorder))
                .expect("a frame");
        },
        state(seed),
    )
}

/// Steps until the timeline's list answers the frame's request, at most `max` frames.
fn settle(h: &mut Harness<'_, State>, max: usize) {
    for _ in 0..max {
        h.step();
        let Some(t) = h.state_mut().timeline.as_mut() else { continue };
        if t.settle(SETTLE) {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle in {max} frames");
}

/// Steps until `done` holds, waiting for the worker's next list between frames.
fn until(h: &mut Harness<'_, State>, what: &str, done: impl Fn(&State) -> bool) {
    for _ in 0..100 {
        h.step();
        if done(h.state()) {
            return;
        }
        assert!(
            h.state().timeline.as_ref().expect("shown once").wait(SETTLE),
            "no list came while waiting for {what}"
        );
    }
    panic!("{what}: not after 100 frames");
}

fn lane_tracks(t: &Timeline) -> Vec<TrackId> {
    t.lanes()
        .groups
        .iter()
        .flat_map(|g| g.pinned.iter().chain(&g.entries))
        .filter_map(|e| match e {
            Entry::Track { track, .. } => Some(*track),
            Entry::Group { .. } => None,
        })
        .collect()
}

#[test]
fn lanes_come_from_the_store_and_bodies_go_to_the_provider() {
    let mut h = harness(1);
    settle(&mut h, 8);
    let [frames, errors, _] = h.state().sample.tracks;
    let t = h.state().timeline.as_ref().expect("timeline");
    let lanes = lane_tracks(t);
    assert_eq!(lanes.get(..2), Some(&[errors, frames][..]), "path order: can0.errors, can0.frames");
    let Some(Body::Events(lane)) = t.body(frames) else {
        panic!("frames laid out: {:?}", t.lane_error(frames))
    };
    assert!(!lane.marks.is_empty(), "frames drawn");
    let r = &h.state().recorder;
    assert_eq!(r.last, lanes, "every visible body handed over, in paint order");
}

#[test]
fn a_series_track_gets_a_series_lane() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let [frames, errors, phase] = h.state().sample.tracks;
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!(lane_tracks(t), [errors, frames, phase], "path order: can0.errors, can0.frames, motor.phase");
    let Some(Body::Series(lane)) = t.body(phase) else {
        panic!("phase laid out: {:?}", t.lane_error(phase))
    };
    assert!(!lane.envelopes.is_empty() || !lane.traces.is_empty(), "phase drawn");
}

/// The items `track`'s lane counts.
fn count(t: &Timeline, track: TrackId) -> u64 {
    match t.body(track) {
        Some(Body::Events(l)) => l.marks.iter().map(|m| m.count).sum(),
        _ => 0,
    }
}

#[test]
fn items_change_bodies_never_lanes() {
    let mut h = harness(2);
    settle(&mut h, 8);
    let mut live = h.state().sample.live("bus.live").expect("live run");
    live.push(10).expect("push");
    let track = live.track;
    until(&mut h, "the live track", |s| s.timeline.as_ref().is_some_and(|t| count(t, track) == 10));
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(lane_tracks(t).contains(&live.track), "a run being written shows its track");
    let version = t.tracks().version();
    let lanes = t.lanes().clone();

    live.push(5).expect("push");
    until(&mut h, "five more items", |s| s.timeline.as_ref().is_some_and(|t| count(t, track) == 15));
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!(t.tracks().version(), version, "items move no version");
    assert_eq!(t.lanes(), &lanes, "the lanes stay");
    live.close().expect("close");
}

#[test]
fn a_warm_pan_allocates_nothing_on_the_worker() {
    let mut h = harness(4);
    settle(&mut h, 8);
    assert!(crate::alloc::counted() > 0, "the worker's thread is counted: its first frame allocates");
    // the first pan sizes what a pan needs, the next ones reuse it
    for _ in 0..2 {
        h.state_mut()
            .view
            .pan_px(40.0, eventfull_view::Viewport::new(1000.0).expect("viewport"))
            .expect("pan");
        settle(&mut h, 8);
    }
    let before = crate::alloc::counted();
    for _ in 0..3 {
        h.state_mut()
            .view
            .pan_px(40.0, eventfull_view::Viewport::new(1000.0).expect("viewport"))
            .expect("pan");
        settle(&mut h, 8);
    }
    assert_eq!(crate::alloc::counted() - before, 0, "the worker's warm frames allocate nothing");
}

#[test]
fn hovering_a_mark_reads_its_items() {
    let mut h = harness(5);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    let t = h.state().timeline.as_ref().expect("timeline");
    let rect = t.lane_rect(frames).expect("frames on screen");
    let Some(Body::Events(lane)) = t.body(frames) else {
        panic!("frames laid out")
    };
    let m = lane.marks.iter().find(|m| m.along1 - m.along0 >= 2.0).expect("a mark two points long");
    let (along, ordinals) = (f64::midpoint(m.along0, m.along1), m.ordinals.clone());
    h.hover_at(egui::pos2(rect.min.x + along as f32, rect.center().y));
    until(&mut h, "the hovered items", |s| {
        s.timeline.as_ref().is_some_and(|t| t.hovered().is_some_and(|(_, _, items)| !items.is_empty()))
    });
    let (track, got, items) = h.state().timeline.as_ref().and_then(Timeline::hovered).expect("hovered");
    assert_eq!((track, got.clone()), (frames, ordinals));
    let n = usize::try_from((got.end - got.start).min(16)).expect("small");
    assert_eq!(items.len(), n, "the first 16 items at most");
    assert_eq!(items.first().map(|i| i.ordinal), Some(got.start));
}

/// Presses `button` at `at`, moves by `by`, releases it, a frame for each.
fn drag(h: &mut Harness<'_, State>, at: egui::Pos2, by: egui::Vec2, button: egui::PointerButton) {
    let press = |pos, pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE };
    h.event(egui::Event::PointerMoved(at));
    h.event(press(at, true));
    h.step();
    h.event(egui::Event::PointerMoved(at + by));
    h.step();
    h.event(press(at + by, false));
    h.step();
}

#[test]
fn a_right_drag_zooms_and_a_double_click_fits_the_run() {
    let mut h = harness(6);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    let rect = h.state().timeline.as_ref().and_then(|t| t.lane_rect(frames)).expect("frames on screen");
    let span = |h: &Harness<'_, State>| h.state().view.window().span_s();
    let before = span(&h);
    drag(&mut h, rect.center(), egui::vec2(100.0, 0.0), egui::PointerButton::Secondary);
    assert!(span(&h) < before * 0.9, "a right-drag towards later time zooms in: {} after {before}", span(&h));
    // two clicks within 0.6 s of the clock's start count as a triple click
    for _ in 0..60 {
        h.step();
    }
    for _ in 0..2 {
        drag(&mut h, rect.center(), egui::Vec2::ZERO, egui::PointerButton::Primary);
    }
    assert!(h.state().view.cursor().is_some(), "a click puts the cursor");
    let mut fitted = h.state().view.clone();
    fitted.fit(TickSpan::new(Tick(0), Tick(RUN_NS)).expect("run")).expect("fits");
    assert_eq!(h.state().view.window(), fitted.window(), "a double-click fits the run");
}

/// A decoder of the sample's CAN errors: a label, a category and a tooltip line from the payload.
struct CanError;

impl eventfull_view::decode::Decoder for CanError {
    fn labels(&self, payload: &[u8], _flags: u32, out: &mut eventfull_view::Texts) {
        out.list_fmt(format_args!("error {}", String::from_utf8_lossy(payload)));
    }
    fn category(&self, _payload: &[u8], _flags: u32) -> Option<u8> {
        Some(3)
    }
    fn tooltip(&self, payload: &[u8], _flags: u32, out: &mut eventfull_view::decode::Tooltip) {
        out.line("kind", format_args!("{}", String::from_utf8_lossy(payload)));
    }
}

#[test]
fn decoders_give_categories_and_tooltip_lines() {
    use eventfull_view::decode::{Decoders, ItemType};
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut decoders = Decoders::default();
    decoders.register(ItemType::from(&eventfull_samples::store::error_type()), std::sync::Arc::new(CanError));
    h.state_mut().timeline.as_mut().expect("timeline").set_decoders(std::sync::Arc::new(decoders));
    settle(&mut h, 8);
    let errors = h.state().sample.tracks[1];
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(errors) else {
        panic!("errors laid out: {:?}", t.lane_error(errors))
    };
    let lone: Vec<_> = lane.marks.iter().filter(|m| m.count == 1).collect();
    assert!(!lone.is_empty(), "some errors stand alone");
    assert!(lone.iter().all(|m| m.category == Some(3)), "a lone item's category comes from its decoder");
    let rect = t.lane_rect(errors).expect("errors on screen");
    let m = lane.marks.first().expect("a mark");
    h.hover_at(egui::pos2(rect.min.x + f64::midpoint(m.along0, m.along1) as f32, rect.center().y));
    until(&mut h, "the decoded lines", |s| {
        s.timeline.as_ref().is_some_and(|t| t.hovered_lines().items().next().is_some())
    });
    let t = h.state().timeline.as_ref().expect("timeline");
    let first = t.hovered_lines().items().next().expect("an item");
    assert_eq!(first.lines().collect::<Vec<_>>(), [("kind", "crc")]);
}

/// A worker that starts late: the first frames ask before it has read the catalogue.
fn late_start() {
    crate::alloc::count_this_thread();
    std::thread::sleep(Duration::from_millis(300));
}

#[test]
fn settled_waits_for_the_lanes_of_new_tracks() {
    let mut h = harness_with(8, late_start);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(lane_tracks(t).contains(&frames), "the catalogue read");
    assert!(t.body(frames).is_some(), "settled means the lanes of the tracks shown are laid out");
}

#[test]
fn a_store_change_while_a_list_waits_is_served() {
    let mut h = harness(9);
    settle(&mut h, 8);
    let mut live = h.state().sample.live("bus.wait").expect("live run");
    live.push(4).expect("push");
    let track = live.track;
    until(&mut h, "the live track", |s| s.timeline.as_ref().is_some_and(|t| count(t, track) == 4));
    // a new request finished but not taken: the worker holds no list to fill; earlier time keeps the items in view
    h.state_mut()
        .view
        .pan_px(-40.0, eventfull_view::Viewport::new(1000.0).expect("viewport"))
        .expect("pan");
    h.step();
    assert!(h.state().timeline.as_ref().expect("timeline").wait(SETTLE), "the pan answered");
    // the change comes while the worker has no list; the next frame hands one back and asks nothing new
    live.push(3).expect("push");
    std::thread::sleep(Duration::from_millis(200));
    until(&mut h, "three more items", |s| s.timeline.as_ref().is_some_and(|t| count(t, track) == 7));
    live.close().expect("close");
}

#[test]
fn a_warm_frame_never_waits_for_the_context() {
    let mut h = harness(10);
    settle(&mut h, 8);
    let mut live = h.state().sample.live("bus.held").expect("live run");
    live.push(4).expect("push");
    let track = live.track;
    until(&mut h, "the live track", |s| s.timeline.as_ref().is_some_and(|t| count(t, track) == 4));
    settle(&mut h, 8);
    // another thread holds the context's lock while new items make the worker lay the lanes out again
    let ctx = h.ctx.clone();
    let (held, release) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
    let holder = std::thread::spawn(move || {
        ctx.fonts_mut(|_| {
            held.0.send(()).expect("test waits");
            release.1.recv().ok();
        });
    });
    held.1.recv().expect("lock held");
    live.push(2).expect("push");
    let answered = h.state().timeline.as_ref().expect("timeline").wait(Duration::from_secs(5));
    release.0.send(()).expect("holder waits");
    holder.join().expect("holder");
    assert!(answered, "the worker measures warm labels without the context");
    live.close().expect("close");
}
