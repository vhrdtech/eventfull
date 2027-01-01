//! The timeline over a store (TL-92): lanes from the track catalogue, laid out in the frame, bodies handed to a
//! surface provider, lanes kept while only items change.

use std::ops::Range;
use std::time::Duration;

use egui::{Rect, Shape, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_core::{ItemRef, TrackId};
use eventfull_orientation::Turn;
use eventfull_samples::SampleError;
use eventfull_samples::store::{CHUNK, LiveSeries, SampleStore, StateRun};
use eventfull_store::{LaneTrack, SeriesChain};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::models::{ModelAsk, ModelProvider};
use eventfull_timeline::ruler::RulerPick;
use eventfull_timeline::surface::{Body, Layer, Spotlight, Surface, SurfaceProvider};
use eventfull_timeline::theme::{Motion, Theme};
use eventfull_timeline::widget::{
    AroundLayout, Click, CursorMove, Frame, HeadExtras, LaneAction, LaneActionChosen, LaneId, LaneNote, LaneResize, Timeline,
    TimelineOptions,
};
use eventfull_timeline::window::Marker;
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::events::{Focus, Glyph};
use eventfull_view::filter::Shading;
use eventfull_view::lane_card::LaneValue;
use eventfull_view::lanes::Entry;
use eventfull_view::ruler::{PointerTag, Rung};
use eventfull_view::series::CursorSample;
use eventfull_view::{LayoutOwned, ViewState, Window};

use crate::cpu_harness;
use crate::run_end::no_value;

pub(crate) const SIZE: [f32; 2] = [1200.0, 700.0];
/// Where the frame's run ends, unless a test sets another.
const RUN_NS: i64 = 2_000_000_000;

/// A provider that keeps the tracks of each frame's bodies, with their rects and how each draws among a lane's layers.
#[derive(Default)]
struct Recorder {
    frame: Vec<TrackId>,
    last: Vec<TrackId>,
    bodies: Vec<(TrackId, Rect, Layer)>,
    last_bodies: Vec<(TrackId, Rect, Layer)>,
    /// Each body's focus, this frame and the last finished.
    focus: Vec<(TrackId, Option<Spotlight>)>,
    last_focus: Vec<(TrackId, Option<Spotlight>)>,
    /// What each body's filter says of it (TL-387), this frame and the last finished.
    filters: Vec<(TrackId, Shading)>,
    last_filters: Vec<(TrackId, Shading)>,
    frames: usize,
    /// The models asked for (TL-390); without one the recorder draws none and the axes stay.
    models: Option<ModelsAsked>,
}

/// The models of a frame: their names, how each is turned and where. Each is drawn as nothing.
#[derive(Default)]
pub(crate) struct ModelsAsked {
    frame: Vec<(String, Turn, Rect)>,
    pub(crate) last: Vec<(String, Turn, Rect)>,
    /// The times the frames' models were drawn.
    pub(crate) draws: usize,
}

impl ModelProvider for ModelsAsked {
    fn model(&mut self, ask: &ModelAsk<'_>) -> Option<Shape> {
        self.frame.push((ask.name.to_owned(), ask.turn, ask.rect));
        Some(Shape::Noop)
    }
    fn draw(&mut self) {
        self.draws += 1;
        self.last = std::mem::take(&mut self.frame);
    }
}

impl SurfaceProvider for Recorder {
    fn models(&mut self) -> Option<&mut dyn ModelProvider> {
        self.models.as_mut().map(|m| -> &mut dyn ModelProvider { m })
    }
    fn begin(&mut self) {
        self.frame.clear();
        self.bodies.clear();
        self.focus.clear();
        self.filters.clear();
    }
    fn surface(&mut self, _theme: &Theme, s: &Surface<'_>) {
        assert!(s.clip.min.x >= s.rect.min.x - 0.5, "the clip lies inside the body");
        self.frame.push(s.track.track);
        self.bodies.push((s.track.track, s.rect, s.layer));
        self.focus.push((s.track.track, s.focus));
        self.filters.extend(s.filter.map(|f| (s.track.track, f.clone())));
    }
    fn finish(&mut self) -> Option<Shape> {
        self.frames += 1;
        self.last.clone_from(&self.frame);
        self.last_bodies.clone_from(&self.bodies);
        self.last_focus.clone_from(&self.focus);
        self.last_filters.clone_from(&self.filters);
        None
    }
    fn moved(&mut self, _offset: egui::Vec2) -> Option<Shape> {
        None
    }
}

pub(crate) struct State {
    pub(crate) sample: SampleStore,
    pub(crate) timeline: Option<Timeline>,
    pub(crate) view: ViewState,
    pub(crate) layout: LayoutOwned,
    recorder: Recorder,
    /// Each lane size a frame set, in order.
    pub(crate) resized: Vec<LaneResize>,
    /// Each host's entry chosen in a lane's menu, in order.
    pub(crate) lane_actions: Vec<LaneActionChosen>,
    /// Each conversion of the selection a frame finished, in order, or why it failed.
    pub(crate) converted: Vec<Result<(), String>>,
    /// Each click on a lane, in order, and each move of the cursor.
    pub(crate) clicks: Vec<Click>,
    pub(crate) moves: Vec<CursorMove>,
    /// Where the last frame's ruler opens a fold or skips an idle stretch on a click (TL-50).
    pub(crate) picks: Vec<(Rect, RulerPick)>,
    /// The rung the last frame's ruler labels wall times by.
    pub(crate) wall_level: Option<Rung>,
    /// The pointer's time on the last frame's ruler (TL-350).
    pub(crate) pointer: Option<PointerTag>,
    /// Each host's entry chosen in the selection's menu, in order (TL-207).
    pub(crate) selection_actions: Vec<String>,
    /// Each time a click picked, in order (TL-365).
    pub(crate) times_picked: Vec<Tick>,
    /// Where the last frame drew the ghost pin, in points along time (TL-365).
    pub(crate) ghost: Option<f64>,
    /// The host's widgets on track heads, passed each frame (TL-215), and how many heads they went on.
    pub(crate) head_extras: Option<fn(TrackId, &mut egui::Ui)>,
    pub(crate) head_extras_drawn: usize,
    /// The readout bar's parts go in a strip [HOST_BAR_PX] high under the timeline, drawn by the host (TL-233).
    pub(crate) host_bar: bool,
    /// Where the last frame put the host's strip.
    pub(crate) host_strip: Rect,
    /// The frame's run, the overview's.
    pub(crate) run: Option<TickSpan>,
    /// How things move, when not as the theme says.
    pub(crate) motion: Option<Motion>,
    /// The torch's width where it is not the theme's.
    pub(crate) torch_px: Option<f32>,
    /// The frame's markers.
    pub(crate) markers: Vec<Marker<'static>>,
}

/// The host's strip under the timeline, while [State::host_bar].
pub(crate) const HOST_BAR_PX: f32 = 28.0;

pub(crate) fn state(seed: u64) -> State {
    state_of(SampleStore::new(seed).expect("sample store"))
}

pub(crate) fn state_of(sample: SampleStore) -> State {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0)).expect("window");
    let view = ViewState::new(clock, window).expect("view");
    State {
        sample,
        timeline: None,
        view,
        layout: LayoutOwned::new("widget"),
        recorder: Recorder::default(),
        resized: Vec::new(),
        lane_actions: Vec::new(),
        converted: Vec::new(),
        clicks: Vec::new(),
        moves: Vec::new(),
        picks: Vec::new(),
        wall_level: None,
        pointer: None,
        selection_actions: Vec::new(),
        times_picked: Vec::new(),
        ghost: None,
        head_extras: None,
        head_extras_drawn: 0,
        host_bar: false,
        host_strip: Rect::NOTHING,
        run: TickSpan::new(Tick(0), Tick(RUN_NS)),
        motion: None,
        torch_px: None,
        markers: Vec::new(),
    }
}

/// A layout's allocations alone go to the shared count.
const COUNTED: Option<AroundLayout> = Some(AroundLayout {
    before: crate::alloc::count_this_thread,
    after: crate::alloc::count_no_more,
});

pub(crate) fn harness(seed: u64) -> Harness<'static, State> {
    harness_of(state(seed))
}

/// The harness over `state`.
pub(crate) fn harness_of(state: State) -> Harness<'static, State> {
    harness_with_options(state, TimelineOptions { around_layout: COUNTED, ..TimelineOptions::default() })
}

/// The harness over `state`, its timeline run with `options`.
fn harness_with_options(state: State, options: TimelineOptions) -> Harness<'static, State> {
    harness_sized(state, options, SIZE)
}

/// The harness over `state` in a window of `size`, its timeline run with `options`.
pub(crate) fn harness_sized(state: State, options: TimelineOptions, size: [f32; 2]) -> Harness<'static, State> {
    harness_themed(state, (options, size), None)
}

/// The harness over `state` in a window of `size`, its timeline run with `options`: egui and the timeline in
/// `egui_theme`, or without one the timeline light and egui left as it starts.
pub(crate) fn harness_themed(
    state: State,
    (options, size): (TimelineOptions, [f32; 2]),
    egui_theme: Option<egui::Theme>,
) -> Harness<'static, State> {
    let theme = Theme::for_egui(egui_theme.unwrap_or(egui::Theme::Light));
    cpu_harness().with_size(vec2(size[0], size[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            if let Some(t) = egui_theme {
                ui.ctx().set_theme(t);
            }
            let mut theme = Theme { motion: s.motion.unwrap_or(theme.motion), ..theme };
            theme.sizes.torch_px = s.torch_px.unwrap_or(theme.sizes.torch_px);
            let timeline = s
                .timeline
                .get_or_insert_with(|| Timeline::with_options(std::sync::Arc::clone(&s.sample.store), ui.ctx(), &s.view, options));
            let all = Rect::from_min_size(ui.min_rect().min, vec2(size[0], size[1]));
            timeline.set_own_bar(!s.host_bar);
            let host_bar = s.host_bar.then(|| all.with_min_y(all.max.y - HOST_BAR_PX));
            let rect = host_bar.map_or(all, |b| all.with_max_y(b.min.y));
            let frame = Frame {
                title: "widget",
                clock_name: "host · 1 ns",
                markers: &s.markers,
                run: s.run,
                narrow_ruler: NarrowRuler::AsSet,
            };
            // the host's widgets borrow its frame state: here a count of the heads they went on
            let drawn = &mut s.head_extras_drawn;
            let mut extras = s.head_extras.map(|add| {
                move |track: LaneTrack, ui: &mut egui::Ui| {
                    *drawn += 1;
                    add(track.track, ui);
                }
            });
            let extras = extras.as_mut().map(|e| -> &mut dyn HeadExtras { e });
            let r = timeline
                .show_with(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, Some(&mut s.recorder), extras)
                .expect("a frame");
            s.resized.extend(r.resized);
            s.lane_actions.extend(r.lane_action);
            s.converted.extend(r.converted.map(|c| c.map_err(|e| e.to_string())));
            s.clicks.extend(r.click);
            s.moves.extend(r.cursor_moved);
            s.wall_level = r.window.ruler.wall_level;
            s.pointer.clone_from(&r.window.ruler.pointer);
            s.picks = r.window.picks;
            s.selection_actions.extend(r.selection_action);
            s.times_picked.extend(r.time_picked);
            s.ghost = r.window.ghost;
            if let (Some(strip), Some(parts)) = (host_bar, timeline.bar_parts().cloned()) {
                s.host_strip = strip;
                let half = strip.with_max_x(strip.center().x);
                let child = |ui: &mut egui::Ui, r: egui::Rect| ui.new_child(egui::UiBuilder::new().max_rect(r));
                let transport = half.with_max_x(half.min.x + parts.transport_width(ui.painter(), &theme));
                let mut ask = parts.transport_ui(&mut child(ui, transport), &theme);
                parts.readout_ui(&mut child(ui, half.with_min_x(transport.max.x)), &theme);
                ask.merge(parts.tools_ui(&mut child(ui, strip.with_min_x(half.max.x)), &theme));
                timeline.ask_bar(ui.ctx(), ask);
            }
        },
        state,
    )
}

/// Frames of 1/60 s a lane takes to grow in or shrink out, and one more.
pub(crate) fn lane_frames() -> usize {
    let motion = Theme::of(eventfull_timeline::theme::Mode::Light).motion;
    let lanes = motion.lanes.max(motion.range);
    usize::try_from(lanes.as_millis() * 60 / 1000).expect("a short motion") + 2
}

/// Steps until the timeline's list answers the frame's request, at most `max` frames past the lanes' motion.
pub(crate) fn settle(h: &mut Harness<'_, State>, max: usize) {
    for _ in 0..max + lane_frames() {
        h.step();
        let Some(t) = h.state_mut().timeline.as_mut() else { continue };
        if t.settled() {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle in {max} frames");
}

/// What `track`'s body lit in the last frame finished; None when it was drawn without a focus or not at all.
pub(crate) fn last_spotlight(s: &State, track: TrackId) -> Option<Spotlight> {
    s.recorder.last_focus.iter().find(|(t, _)| *t == track).and_then(|(_, f)| *f)
}

/// What the filter of `track`'s lane said of its body in the last frame finished.
pub(crate) fn last_filter(s: &State, track: TrackId) -> Option<&Shading> {
    s.recorder.last_filters.iter().find(|(t, _)| *t == track).map(|(_, f)| f)
}

/// The focus `track`'s body was drawn with in the last frame finished, the rest of the lane dimmed in full.
pub(crate) fn last_focus(s: &State, track: TrackId) -> Option<Focus> {
    last_spotlight(s, track).filter(|l| l.strength.to_bits() == 1.0_f32.to_bits()).map(|l| l.on)
}

/// Steps until `done` holds.
pub(crate) fn until(h: &mut Harness<'_, State>, what: &str, done: impl Fn(&State) -> bool) {
    for _ in 0..100 {
        h.step();
        if done(h.state()) {
            return;
        }
    }
    panic!("{what}: not after 100 frames");
}

/// Steps until the hover card is drawn. Its first frame only measures it: nothing is painted, no text is on screen.
pub(crate) fn card_up(h: &mut Harness<'_, State>) {
    until(h, "the card up", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_some());
    h.step();
}

/// Draws orientations as models from now on, noted in [models_asked].
pub(crate) fn note_models(s: &mut State) {
    s.recorder.models = Some(ModelsAsked::default());
}

/// The models the last frame asked for.
pub(crate) fn models_asked(s: &State) -> &ModelsAsked {
    s.recorder.models.as_ref().expect("noted")
}

fn lane_tracks(t: &Timeline) -> Vec<TrackId> {
    t.lanes()
        .groups
        .iter()
        .flat_map(|g| g.pinned.iter().chain(&g.entries))
        .filter_map(|e| match e {
            Entry::Track { track, .. } => Some(track.track),
            Entry::Group { .. } | Entry::View { .. } => None,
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

/// A series track's rerun layered over part of it draws over its ticks, a seam at each end (CORE-116).
#[test]
fn a_rerun_layer_draws_over_its_ticks() {
    let sample = SampleStore::new(9).expect("sample store");
    sample.rerun_phase(5_000, 2_000).expect("a rerun");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Series(lane)) = t.body(phase) else {
        panic!("phase laid out: {:?}", t.lane_error(phase))
    };
    assert_eq!(lane.seams.len(), 2, "a seam at each end of the rerun");
    let high = f64::from(eventfull_samples::store::RERUN_OFFSET) * 1e-3 - 2.5;
    let along1 = |k: usize| lane.seams.get(k).expect("a seam").along1;
    let (a0, a1) = (along1(0), along1(1));
    let inside = lane.columns.iter().filter(|c| c.along > a0 + 1.0 && c.along < a1 - 1.0);
    assert!(
        inside.clone().count() > 0 && inside.clone().all(|c| c.min > high),
        "the rerun's samples between the seams"
    );
}

/// A track on a clock with no map to the view's sits in a lane group of its own under a comb row, laid out on its own
/// axis: its first item at the run's start, panned with the view (TL-23).
#[test]
fn a_track_on_a_clock_of_its_own_gets_its_own_axis() {
    let mut h = harness_of(state_of(SampleStore::with_device_clock(6).expect("sample store")));
    settle(&mut h, 8);
    let dev = h.state().sample.device.expect("device track");
    let t = h.state().timeline.as_ref().expect("timeline");
    let groups = &t.lanes().groups;
    assert_eq!(groups.len(), 2, "the main group and the device's");
    assert_eq!(groups.get(1).map(|g| (g.clock, g.main)), Some((eventfull_samples::store::DEVICE_CLOCK, false)));
    let first_along = |t: &Timeline| match t.body(dev) {
        Some(Body::Events(lane)) => lane.marks.first().map(|m| m.along0),
        _ => panic!("the device lane laid out: {:?}", t.lane_error(dev)),
    };
    let at = first_along(t).expect("a mark");
    assert!(at.abs() < 1.0, "the first item at the run's start: {at}");
    // the errors track's first item, at tick 0 of the view's clock, moves as the view does
    let errors = h.state().sample.tracks[1];
    let main_along = |t: &Timeline| match t.body(errors) {
        Some(Body::Events(lane)) => lane.marks.iter().find(|m| m.ordinals.start == 0).map(|m| m.along0),
        _ => None,
    };
    let main_at = main_along(t).expect("the first error");
    let vp = eventfull_view::Viewport::new(1000.0).expect("viewport");
    h.state_mut().view.pan_px(-100.0, vp).expect("pan");
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let (moved, main_moved) = (first_along(t).expect("a mark"), main_along(t).expect("the first error"));
    assert!(moved - at > 10.0, "panned: {at} to {moved}");
    assert!(
        (moved - at - (main_moved - main_at)).abs() < 0.01,
        "with the view: {at} to {moved}, {main_at} to {main_moved}"
    );
}

/// The ruler says the pointer's time at once, wherever it is on the lanes, and over a lane on a clock of its own the
/// time on that clock with its name (TL-350).
#[test]
fn the_ruler_says_the_pointer_s_time_at_once() {
    let mut h = harness_of(state_of(SampleStore::with_device_clock(6).expect("sample store")));
    settle(&mut h, 8);
    assert_eq!(h.state().pointer, None, "no pointer yet");
    let (phase, dev) = (h.state().sample.tracks[2], h.state().sample.device.expect("device track"));
    let lane = |h: &Harness<'_, State>, track| h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("on screen");
    let over = lane(&h, phase);
    let at = |h: &mut Harness<'_, State>, p: egui::Pos2| {
        h.hover_at(p);
        h.step();
        h.state().pointer.clone()
    };
    let first = at(&mut h, over.center()).expect("the pointer's time");
    let next = at(&mut h, over.center() + vec2(5.0, 0.0)).expect("the pointer's time");
    assert_ne!(first.text, next.text, "it follows the pointer");
    assert!((next.along - first.along - 5.0).abs() < 0.01, "{first:?} then {next:?}");
    assert_eq!(first.second, None, "the lane is on the ruler's clock");
    let on_device = lane(&h, dev).center();
    let second = at(&mut h, on_device).and_then(|t| t.second).expect("the device's time");
    assert!(second.text.starts_with("dev0 ") && second.text.ends_with(" s"), "{second:?}");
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

/// A list's budget for building bins spreads a dense lane's first build over lists: the lane draws the store's
/// segments meanwhile, each frame builds on, and the lane it settles on is the one an unbounded
/// build gives (TL-94).
#[test]
fn a_small_bin_budget_builds_over_several_lists() {
    let options = |cost| TimelineOptions {
        around_layout: COUNTED,
        bin_build_cost: cost,
        ..TimelineOptions::default()
    };
    // the frames fitted: dense enough a point to read from bins, over many tiles
    let zoomed_out = || {
        let mut st = state(8);
        let clock = st.view.clock().clone();
        let run = st.sample.store.read_run(st.sample.run).expect("run");
        let reads = run.events.event_reads(st.sample.tracks[0]).expect("reads");
        let (_, last) = reads.extent().expect("frames");
        let window =
            Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(last as f64 / 1e9)).expect("window");
        drop(reads);
        drop(run);
        st.view = ViewState::new(clock, window).expect("view");
        st
    };
    let mut whole = harness_with_options(zoomed_out(), options(u64::MAX));
    settle(&mut whole, 8);
    let frames = whole.state().sample.tracks[0];
    let marks = |t: &Timeline| match t.body(frames) {
        Some(Body::Events(l)) => l.marks.clone(),
        _ => panic!("frames laid out: {:?}", t.lane_error(frames)),
    };
    let built = marks(whole.state().timeline.as_ref().expect("timeline"));
    let mut h = harness_with_options(zoomed_out(), options(500));
    let mut pending = 0;
    for _ in 0..200 {
        h.step();
        let t = h.state_mut().timeline.as_mut().expect("shown once");
        pending += usize::from(t.bins_pending());
        if t.settled() {
            break;
        }
    }
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(t.settled() && !t.bins_pending(), "built");
    assert!(pending > 1, "frames drew the store's segments while the bins were built: {pending}");
    assert_eq!(marks(t), built, "the lane of an unbounded build");
}

/// How far along `track`'s series lane draws: its last column or trace point.
fn series_reach(t: &Timeline, track: TrackId) -> Option<f64> {
    let Some(Body::Series(l)) = t.body(track) else { return None };
    l.columns.iter().map(|c| c.along).chain(l.points.iter().map(|p| p.along)).reduce(f64::max)
}

/// A series of a run being written is read from its files and followed as they grow (TL-92).
#[test]
fn a_series_being_written_grows_in_its_lane() {
    grows_in_its_lane("motor.live", SeriesChain::Own);
}

/// A series written to its run's shared chain is followed as one in its own chain is.
#[test]
fn a_series_in_the_shared_chain_grows_in_its_lane() {
    grows_in_its_lane("motor.shared", SeriesChain::Shared);
}

/// A series' open frames, pushed and not sealed, show in its lane while the run is written.
#[test]
fn a_series_s_open_frames_grow_in_its_lane() {
    grows_open("motor.open", SeriesChain::Shared, LiveSeries::push_open);
}

/// Pushes half a second of `label` into `chain` twice, sealed, and waits for its lane to reach further each time.
fn grows_in_its_lane(label: &str, chain: SeriesChain) {
    grows_open(label, chain, LiveSeries::push);
}

/// Pushes half a second of `label` into `chain` twice through `push` and waits for its lane to reach further each time.
fn grows_open(label: &str, chain: SeriesChain, push: fn(&mut LiveSeries, usize) -> Result<(), SampleError>) {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut live = h.state().sample.live_series(label, chain).expect("live run");
    let track = live.track;
    push(&mut live, 5_000).expect("push");
    until(&mut h, "the first half second", |s| {
        s.timeline.as_ref().and_then(|t| series_reach(t, track)).is_some()
    });
    let first = h.state().timeline.as_ref().and_then(|t| series_reach(t, track)).expect("drawn");
    push(&mut live, 5_000).expect("push");
    until(&mut h, "the second half second", |s| {
        s.timeline.as_ref().and_then(|t| series_reach(t, track)).is_some_and(|r| r > first + 100.0)
    });
    live.close().expect("close");
}

#[test]
fn a_warm_pan_s_layout_allocates_nothing() {
    let mut h = harness(4);
    settle(&mut h, 8);
    assert!(crate::alloc::counted() > 0, "the layout is counted: its first frame allocates");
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
    assert_eq!(crate::alloc::counted() - before, 0, "a warm layout allocates nothing");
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
    assert_eq!((track, got.clone()), (LaneTrack::of(frames), ordinals));
    let n = usize::try_from((got.end - got.start).min(16)).expect("small");
    assert_eq!(items.len(), n, "16 items at most");
    assert!(
        items.iter().all(|i| got.contains(&i.ordinal)) && items.windows(2).all(|w| w[0].ordinal + 1 == w[1].ordinal),
        "a stretch of the mark's items: {items:?}"
    );
}

/// Asserts that the card on screen shows every number that series lane `track` says of the pointer (TL-350).
#[track_caller]
pub(crate) fn assert_card_shows(h: &Harness<'_, State>, track: TrackId) {
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Series(lane)) = t.body(track) else {
        panic!("a series lane laid out")
    };
    let card = lane.card(0.0).expect("the pointer over data");
    let rows = card.rows.iter().flat_map(|r| match &r.value {
        LaneValue::One(v) => vec![v.clone()],
        LaneValue::Spread { least, mean, most } => vec![least.clone(), mean.clone(), most.clone()],
    });
    let numbers: Vec<String> = card.key.iter().map(|k| k.value.clone()).chain(rows).filter(|v| !v.is_empty()).collect();
    assert!(!numbers.is_empty(), "the card has numbers: {card:?}");
    for n in &numbers {
        assert!(h.query_all_by_label_contains(n).next().is_some(), "{n:?} of {numbers:?} on the card");
    }
}

/// Hovering a series lane reads each channel's value at the pointer's tick into a tooltip (TL-131); moving off the
/// lanes drops it.
#[test]
fn hovering_a_series_shows_each_channel_s_value() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let rect = h.state().timeline.as_ref().and_then(|t| t.lane_rect(phase)).expect("phase on screen");
    let along = rect.width() * 0.4;
    h.hover_at(egui::pos2(rect.min.x + along, rect.center().y));
    until(&mut h, "the values at the pointer", |s| {
        s.timeline
            .as_ref()
            .and_then(Timeline::pointed_values)
            .is_some_and(|(t, ..)| t == LaneTrack::of(phase))
    });
    let t = h.state().timeline.as_ref().expect("timeline");
    let (_, tick, values) = t.pointed_values().expect("pointed");
    let values: Vec<String> = values.map(str::to_owned).collect();
    let Some(Body::Series(lane)) = t.body(phase) else {
        panic!("phase laid out")
    };
    let v = lane.hover.as_ref().expect("the pointer's value");
    assert_eq!(v.tick, tick);
    assert!((v.along - f64::from(along)).abs() < 1.0, "at the pointer: {} vs {along}", v.along);
    assert_eq!(values, lane.list(v.texts).collect::<Vec<_>>(), "the lane's values at the pointer");
    assert!(!values.is_empty() && values.iter().all(|v| v.chars().any(|c| c.is_ascii_digit())), "{values:?}");
    card_up(&mut h);
    assert_card_shows(&h, phase);
    h.hover_at(egui::pos2(rect.min.x + 4.0, 4.0));
    h.step();
    assert!(h.state().timeline.as_ref().and_then(Timeline::pointed_values).is_none(), "off the lanes");
}

/// Past a series track's last sample the pointer reads that sample held up to the run's end, and a dash only past
/// the run's end (TRK-2).
#[test]
fn hovering_past_the_last_sample_holds_it_up_to_the_run_s_end() {
    let mut state = state(3);
    let clock = state.view.clock().clone();
    // the phase's last sample is at 1.9999 s, the run ends at 2 s: a window of 200 µs around both
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(1.999_85), FloatSecs::of(0.000_2)).expect("window");
    state.view = ViewState::new(clock, window).expect("view");
    let mut h = harness_of(state);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let rect = h.state().timeline.as_ref().and_then(|t| t.lane_rect(phase)).expect("phase on screen");
    let body = h.state().timeline.as_ref().and_then(Timeline::bodies_rect).expect("bodies on screen");
    let mut read = |share: f32, before: Option<Tick>| {
        h.hover_at(egui::pos2(body.min.x + body.width() * share, rect.center().y));
        until(&mut h, "the values at the pointer", |s| {
            s.timeline
                .as_ref()
                .and_then(Timeline::pointed_values)
                .is_some_and(|(t, tick, _)| t == LaneTrack::of(phase) && Some(tick) != before)
        });
        let t = h.state().timeline.as_ref().expect("timeline");
        let (_, tick, values) = t.pointed_values().expect("pointed");
        (tick, values.map(str::to_owned).collect::<Vec<_>>())
    };
    let last_ns = RUN_NS - 100_000;
    let (on, last) = read(0.26, None);
    let (past, held) = read(0.6, Some(on));
    assert!(
        on.0 > last_ns && past.0 > on.0 && past.0 < RUN_NS,
        "between the last sample and the run's end: {on:?} {past:?}"
    );
    assert_eq!(held, last, "the last sample, held");
    assert!(!no_value(&held), "{held:?}");
    let (after, none) = read(0.9, Some(past));
    assert!(after.0 > RUN_NS, "past the run's end: {after:?}");
    assert!(no_value(&none), "nothing past the run's end");
}

/// A series of a run being written holds its newest sample up to the live edge its writer said, not to the frame's
/// run end, and has no data past it (TRK-2).
#[test]
fn a_live_series_holds_its_newest_sample_up_to_the_written_edge() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut live = h.state().sample.live_series("motor.edge", SeriesChain::Own).expect("live run");
    let track = live.track;
    // samples to 0.4999 s, written up to 0.6 s; the frame says the run ends at 2 s
    live.push(5_000).expect("push");
    live.cover_to(Tick(600_000_000));
    until(&mut h, "the live series", |s| s.timeline.as_ref().and_then(|t| series_reach(t, track)).is_some());
    let rect = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the live lane on screen");
    let body = h.state().timeline.as_ref().and_then(Timeline::bodies_rect).expect("bodies on screen");
    let mut read = |share: f32, before: Option<Tick>| {
        h.hover_at(egui::pos2(body.min.x + body.width() * share, rect.center().y));
        until(&mut h, "the values at the pointer", |s| {
            s.timeline
                .as_ref()
                .and_then(Timeline::pointed_values)
                .is_some_and(|(t, tick, _)| t == LaneTrack::of(track) && Some(tick) != before)
        });
        let t = h.state().timeline.as_ref().expect("timeline");
        let (_, tick, values) = t.pointed_values().expect("pointed");
        (tick, values.map(str::to_owned).collect::<Vec<_>>())
    };
    let (held_at, held) = read(0.275, None);
    assert!(
        held_at.0 > 500_000_000 && held_at.0 < 600_000_000,
        "between the newest sample and the edge: {held_at:?}"
    );
    assert!(!no_value(&held), "held: {held:?}");
    let (past, none) = read(0.325, Some(held_at));
    assert!(past.0 > 600_000_000 && past.0 < RUN_NS, "past the edge, before the frame's end: {past:?}");
    assert!(no_value(&none), "nothing past the written edge");
    live.close().expect("close");
}

/// A coarse series of a run being written, its live edge moving on by less than its period each frame as a
/// simulation's does: every frame its line ends at its last sample, nothing drawn past it, the cursor holding the last
/// value, and the value at the cursor gives no age while the next sample is not yet due (TRK-2).
#[test]
fn a_covered_series_ends_at_the_live_line_every_frame() {
    const PERIOD_NS: i64 = 20_000_000;
    const FRAME_NS: i64 = 17_000_000;
    const FRAMES: i64 = 30;
    let mut h = harness(7);
    settle(&mut h, 8);
    let period = eventfull_time::Ticks(PERIOD_NS);
    let mut live = h.state().sample.live_series_every("motor.coarse", SeriesChain::Own, period).expect("live run");
    let track = live.track;
    let mut written = 0;
    let mut held_frames = 0;
    for frame in 1..=FRAMES {
        let edge = Tick(frame * FRAME_NS);
        // every sample up to the edge, then the edge: as a writer that flushes and covers each step
        let due = usize::try_from(edge.0 / PERIOD_NS + 1).expect("a count");
        live.push(due - written).expect("push");
        written = due;
        live.cover_to(edge);
        h.state_mut().view.set_cursor(Some(edge));
        until(&mut h, "the lane at this frame's edge", |st| {
            let Some(Body::Series(l)) = st.timeline.as_ref().and_then(|t| t.body(track)) else {
                return false;
            };
            l.cursor.as_ref().is_some_and(|c| c.tick == edge)
                && l.points.iter().map(|p| p.tick).max() == Some((edge.0 / PERIOD_NS) * PERIOD_NS)
        });
        let t = h.state().timeline.as_ref().expect("timeline");
        let Some(Body::Series(l)) = t.body(track) else {
            panic!("the live lane laid out")
        };
        let c = l.cursor.as_ref().expect("the cursor on the axis");
        let line_end = l.points.iter().map(|p| p.along).reduce(f64::max).expect("a line");
        assert!(line_end <= c.along, "frame {frame}: no sample past the live line");
        held_frames += usize::from(matches!(c.at, CursorSample::Past(_)));
        let age = c.held.and_then(|h| h.age).map(|a| l.text(a).to_owned());
        assert_eq!(age, None, "frame {frame}: within the track's period, no age");
    }
    assert!(held_frames > 0, "the edge lay past the last sample");
    live.close().expect("close");
}

/// Where the value at the cursor of `track`'s series lane falls among its samples.
fn cursor_at(t: &Timeline, track: TrackId) -> Option<CursorSample> {
    let Some(Body::Series(l)) = t.body(track) else { return None };
    l.cursor.as_ref().map(|c| c.at)
}

/// A list answers its frame's request as of that frame: what the store gained since, past the live edge the frame
/// read, draws nowhere, and the value at the cursor reads as it did, whenever the request is laid out
/// (TRK-2). The frames go on asking as before, so only the store moves.
#[test]
fn a_list_shows_nothing_past_the_edge_its_frame_read() {
    let mut h = harness(7);
    settle(&mut h, 8);
    // each run written up to just before its next sample or item, the series' edge the cursor
    let (edge, items_edge) = (Tick(499_950_000), Tick(299_500_000));
    let mut series = h.state().sample.live_series("motor.pinned", SeriesChain::Own).expect("live run");
    let mut events = h.state().sample.live("bus.pinned").expect("live run");
    // a run that says no edge shows up to the frame's run end: its growth tells a list was laid out after the pushes
    let mut witness = h.state().sample.live_series("motor.witness", SeriesChain::Own).expect("live run");
    // samples to 0.4999 s and items to 0.299 s
    series.push(5_000).expect("push");
    series.cover_to(edge);
    events.push(300).expect("push");
    events.cover_to(items_edge);
    witness.push(5_000).expect("push");
    h.state_mut().view.set_cursor(Some(edge));
    let (s, e, w) = (series.track, events.track, witness.track);
    until(&mut h, "the live lanes", |st| {
        st.timeline
            .as_ref()
            .is_some_and(|t| cursor_at(t, s).is_some() && series_reach(t, w).is_some() && count(t, e) == 300)
    });
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let reach = series_reach(t, s).expect("drawn");
    let grown_from = series_reach(t, w).expect("drawn");
    assert_eq!(cursor_at(t, s), Some(CursorSample::Past(4_999)), "the newest sample held at the cursor");
    // half a second more of samples and 0.3 s of items past the edges, which say what they said
    series.push(5_000).expect("push");
    events.push(300).expect("push");
    witness.push(5_000).expect("push");
    until(&mut h, "a list laid out after the pushes", |st| {
        st.timeline.as_ref().and_then(|t| series_reach(t, w)).is_some_and(|r| r > grown_from + 100.0)
    });
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!(series_reach(t, s), Some(reach), "no sample past the edge");
    assert_eq!(cursor_at(t, s), Some(CursorSample::Past(4_999)), "the readout as of the frame");
    assert_eq!(count(t, e), 300, "no item past the edge");
    series.close().expect("close");
    events.close().expect("close");
    witness.close().expect("close");
}

/// The hovered mark is the focus of its lane's body, so the provider dims the rest of that lane; no other lane has one,
/// and moving off the lanes drops it.
#[test]
fn the_hovered_mark_is_its_lane_s_focus() {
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
    until(&mut h, "the lane dimmed", |s| last_focus(s, frames).is_some());
    let focus = &h.state().recorder.last_focus;
    assert!(
        focus.iter().any(|(t, f)| *t == frames && f.is_some_and(|f| f.on.ordinals() == ordinals)),
        "{focus:?}"
    );
    assert!(focus.iter().all(|(t, f)| *t == frames || f.is_none()), "only the hovered lane: {focus:?}");
    h.hover_at(egui::pos2(rect.min.x + 4.0, 4.0));
    until(&mut h, "the dimming gone", |s| last_spotlight(s, frames).is_none());
    let focus = &h.state().recorder.last_focus;
    assert!(focus.iter().all(|(_, f)| f.is_none()), "off the lanes: {focus:?}");
}

/// Presses `button` at `at`, moves by `by`, releases it, a frame for each.
pub(crate) fn drag(h: &mut Harness<'_, State>, at: egui::Pos2, by: egui::Vec2, button: egui::PointerButton) {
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
fn a_right_drag_zooms_and_a_double_click_fits_all_the_data() {
    let mut h = harness(6);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    let rect = h.state().timeline.as_ref().and_then(|t| t.lane_rect(frames)).expect("frames on screen");
    let span = |h: &Harness<'_, State>| h.state().view.window().span().get();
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
    crate::glided(&mut h, |s| &s.view);
    let data = crate::folds::sampled(&h.state().sample);
    let fitted = crate::folds::fitted(&h, data.start(), data.end());
    assert_eq!(h.state().view.window(), fitted, "a double-click fits all the data");
}

/// Resting the pointer on a lane's name shows the host's note on its track (TL-134); a track the host says nothing of
/// shows none, and moving off drops it.
#[test]
fn a_lane_s_name_shows_the_host_s_note() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let [frames, errors, _] = h.state().sample.tracks;
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_lane_notes(Some(Box::new(move |f| {
        (f.id != errors).then(|| LaneNote {
            text: format!("{} carries CAN frames", f.label),
            ..LaneNote::default()
        })
    })));
    let label = t.tracks().get(frames).expect("frames known").label.clone();
    let (head, errors_head) = (t.name_rect(frames).expect("frames' name"), t.name_rect(errors).expect("errors' name"));
    let note = format!("{label} carries CAN frames");
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    h.hover_at(head.center());
    h.run_steps(2);
    h.get_by_label(&note);
    h.hover_at(errors_head.center());
    h.run_steps(2);
    assert!(
        h.query_by_label_contains("carries CAN frames").is_none(),
        "no note on a track the host says nothing of"
    );
    h.hover_at(egui::pos2(head.center().x, 4.0));
    h.run_steps(2);
    assert!(h.query_by_label(&note).is_none(), "off the heads");
}

/// A lane's menu shows the host's entries for its track first (TL-176): one that can run reports its choice and closes
/// the menu; one that cannot shows disabled, saying why, and reports nothing.
#[test]
fn a_lane_s_menu_carries_the_host_s_entries_for_its_track() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let [frames, errors, _] = h.state().sample.tracks;
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_lane_actions(Some(Box::new(move |track| {
        vec![LaneAction {
            id: "pause".to_owned(),
            label: format!("Pause track {}", track.track.0),
            hover: "Stops what writes the track".to_owned(),
            off: (track == LaneTrack::of(errors)).then(|| "Nothing writes it now".to_owned()),
            ..LaneAction::default()
        }]
    })));
    let label = |t: TrackId| format!("Pause track {}", t.0);
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    open_menu(&mut h, errors);
    let off = label(errors);
    assert!(h.get_by_label(&off).accesskit_node().is_disabled(), "it cannot run now");
    h.get_by_label(&off).hover();
    tooltip(&mut h, "Nothing writes it now");
    h.get_by_label(&off).click();
    h.run_steps(2);
    assert!(h.state().lane_actions.is_empty(), "a disabled entry reports nothing");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    open_menu(&mut h, frames);
    let on = label(frames);
    h.get_by_label(&on).click();
    h.run_steps(2);
    assert_eq!(h.state().lane_actions, [LaneActionChosen { track: LaneTrack::of(frames), id: "pause".to_owned() }]);
    assert!(h.query_by_label(&on).is_none(), "a choice closes the menu");
}

/// Steps while the pointer rests until a tooltip containing `text` shows, at most a second of frames.
pub(crate) fn tooltip(h: &mut Harness<'_, State>, text: &str) {
    for _ in 0..60 {
        if h.query_by_label_contains(text).is_some() {
            return;
        }
        h.step();
    }
    panic!("no tooltip says {text:?}");
}

/// A drag on a lane's lower edge sets its size in the layout and on screen, reported done on release; a double-click
/// there gives it back its default (TL-135).
#[test]
fn a_drag_on_a_lane_s_lower_edge_sets_its_size() {
    let mut h = harness(8);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    let t = h.state().timeline.as_ref().expect("timeline");
    let (head, before) = (t.head_rect(frames).expect("frames' head"), t.lane_rect(frames).expect("frames' body").height());
    let edge = egui::pos2(head.center().x, head.bottom());
    drag(&mut h, edge, egui::vec2(0.0, 40.0), egui::PointerButton::Primary);
    let want = (before + 40.0).round() as u16;
    assert_eq!(h.state().layout.lane(frames).and_then(|d| d.across_px), Some(want), "kept in the layout");
    let last = h.state().resized.last().copied();
    assert_eq!(
        last,
        Some(LaneResize {
            track: LaneTrack::of(frames),
            orientation: eventfull_view::Orientation::Horizontal,
            across_px: Some(want),
            done: true
        }),
        "{:?}",
        h.state().resized
    );
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!(t.lane_rect(frames).expect("frames' body").height(), f32::from(want), "drawn at its new size");
    let edge = egui::pos2(edge.x, t.head_rect(frames).expect("frames' head").bottom());
    for _ in 0..60 {
        h.step();
    }
    for _ in 0..2 {
        drag(&mut h, edge, egui::Vec2::ZERO, egui::PointerButton::Primary);
    }
    assert_eq!(h.state().layout.lane(frames).and_then(|d| d.across_px), None, "a double-click resets it");
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!(t.lane_rect(frames).expect("frames' body").height(), before, "back to its default");
}

/// While a lane's edge is dragged, the lane follows the pointer: the frame of a move asks for the next one, which
/// draws the lane at the size the move gave before the button is released (TL-135).
#[test]
fn a_lane_follows_its_edge_while_dragged() {
    let mut h = harness(8);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    let t = h.state().timeline.as_ref().expect("timeline");
    let (head, before) = (t.head_rect(frames).expect("frames' head"), t.lane_rect(frames).expect("frames' body").height());
    let edge = egui::pos2(head.center().x, head.bottom());
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(edge));
    h.event(press(edge, true));
    h.step();
    for by in [12.0, 30.0] {
        h.event(egui::Event::PointerMoved(edge + egui::vec2(0.0, by)));
        h.step();
        assert!(h.ctx.has_requested_repaint(), "the frame of a move by {by} asks for the next");
        h.step();
        let t = h.state().timeline.as_ref().expect("timeline");
        assert_eq!(
            t.lane_rect(frames).expect("frames' body").height(),
            before + by,
            "drawn at the size of a move by {by}"
        );
        assert!(h.state().resized.iter().all(|r| !r.done), "not kept before the release: {:?}", h.state().resized);
    }
    h.event(press(edge + egui::vec2(0.0, 30.0), false));
    h.step();
    let last = h.state().resized.last().copied();
    assert_eq!(
        last,
        Some(LaneResize {
            track: LaneTrack::of(frames),
            orientation: eventfull_view::Orientation::Horizontal,
            across_px: Some((before + 30.0).round() as u16),
            done: true
        })
    );
}

/// Frames as an egui app runs them after an input: one, then more while the last asked for the next, at most `max`.
/// What the last one drew is what the screen shows until the next input.
fn frames_after_input(h: &mut Harness<'_, State>, max: usize) {
    h.step();
    for _ in 1..max {
        if !h.ctx.has_requested_repaint() {
            return;
        }
        h.step();
    }
}

/// While a lane's edge is dragged, what the screen shows once the frames of each move have run is the lane drawn at
/// the move's size, its body handed to the surface at that size too, before the release keeps it; a move back
/// shrinks it as live (TL-135).
#[test]
fn a_dragged_lane_s_body_is_drawn_at_each_move_s_size_before_the_release() {
    let mut h = harness(8);
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let (track, body0) = h.state().recorder.last_bodies.first().map(|(t, r, _)| (*t, r.height())).expect("a surface body");
    let (head, lane0) = (t.head_rect(track).expect("the lane's head"), t.lane_rect(track).expect("the lane").height());
    let edge = egui::pos2(head.center().x, head.bottom());
    let press = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(edge));
    frames_after_input(&mut h, 10);
    h.event(press(edge, true));
    frames_after_input(&mut h, 10);
    for by in [12.0, 30.0, 18.0, 60.0] {
        h.event(egui::Event::PointerMoved(edge + egui::vec2(0.0, by)));
        frames_after_input(&mut h, 10);
        let t = h.state().timeline.as_ref().expect("timeline");
        assert_eq!(t.lane_rect(track).expect("the lane").height(), lane0 + by, "the lane after a move by {by}");
        let body = h.state().recorder.last_bodies.iter().find(|(t, ..)| *t == track).map(|(_, r, _)| r.height());
        assert_eq!(body, Some(body0 + by), "its body handed to the surface after a move by {by}");
        assert!(h.state().resized.iter().all(|r| !r.done), "not kept before the release: {:?}", h.state().resized);
    }
    h.event(press(edge + egui::vec2(0.0, 60.0), false));
    frames_after_input(&mut h, 10);
    let kept = h.state().resized.iter().rev().find(|r| r.done).and_then(|r| r.across_px);
    assert_eq!(kept, Some((lane0 + 60.0).round() as u16), "kept on release: {:?}", h.state().resized);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!(t.lane_rect(track).expect("the lane").height(), lane0 + 60.0, "drawn at the size kept");
}

/// A lane keeps a size for each way time runs: a drag with time across leaves its column with time down, and the
/// other way round (TL-147).
#[test]
fn a_lane_keeps_its_size_for_each_way_time_runs() {
    use eventfull_view::Orientation::{Horizontal, Vertical};
    let mut h = harness(8);
    let frames = h.state().sample.tracks[0];
    let turn = |h: &mut Harness<'_, State>, o| {
        h.state_mut().layout.arrangement.orientation = o;
        settle(h, 8);
    };
    let size = |h: &Harness<'_, State>, o| {
        let r = h.state().timeline.as_ref().and_then(|t| t.lane_rect(frames)).expect("frames' body");
        if o == Horizontal { r.height() } else { r.width() }
    };
    turn(&mut h, Vertical);
    let column = size(&h, Vertical);
    turn(&mut h, Horizontal);
    let head = h.state().timeline.as_ref().and_then(|t| t.head_rect(frames)).expect("frames' head");
    drag(
        &mut h,
        egui::pos2(head.center().x, head.bottom()),
        egui::vec2(0.0, 40.0),
        egui::PointerButton::Primary,
    );
    let row = h.state().layout.lane(frames).and_then(|d| d.across_px).expect("a row height kept");
    assert_eq!(h.state().layout.lane(frames).and_then(|d| d.down_px), None, "no column width set");
    turn(&mut h, Vertical);
    assert_eq!(size(&h, Vertical), column, "the column keeps its own size");
    let head = h.state().timeline.as_ref().and_then(|t| t.head_rect(frames)).expect("frames' head");
    drag(
        &mut h,
        egui::pos2(head.right(), head.center().y),
        egui::vec2(30.0, 0.0),
        egui::PointerButton::Primary,
    );
    let want = (column + 30.0).round() as u16;
    assert_eq!(h.state().layout.lane(frames).and_then(|d| d.down_px), Some(want), "the column's width kept apart");
    assert_eq!(h.state().layout.lane(frames).and_then(|d| d.across_px), Some(row), "the row's height stays");
    let last = h.state().resized.last().copied();
    assert_eq!(last.map(|r| (r.orientation, r.across_px)), Some((Vertical, Some(want))), "the host hears which");
    turn(&mut h, Horizontal);
    assert_eq!(size(&h, Horizontal), f32::from(row), "the row keeps its size");
}

/// A decoder of the sample's CAN errors: a label, a category and a tooltip line from the payload.
struct CanError;

impl eventfull_view::decode::Decoder for CanError {
    fn labels(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut eventfull_view::Texts) {
        out.list_fmt(format_args!("error {}", String::from_utf8_lossy(payload)));
    }
    fn category(&self, _payload: &[u8], _flags: u32) -> Option<u8> {
        Some(3)
    }
    fn tooltip(&self, payload: &[u8], _flags: u32, _digits: u8, out: &mut eventfull_view::decode::Tooltip) {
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
    card_up(&mut h);
    h.get_by_label("crc");
    assert!(h.query_by_label("kind").is_none(), "its first value titles the card, and no row says it again");
}

#[test]
fn settled_waits_for_the_lanes_of_new_tracks() {
    let mut h = harness(8);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(lane_tracks(t).contains(&frames), "the catalogue read");
    assert!(t.body(frames).is_some(), "settled means the lanes of the tracks shown are laid out");
}

/// The list drawn says how long each lane it laid out took: each lane once, with a body, within the list's time.
#[test]
fn the_list_drawn_times_each_lane() {
    let mut h = harness(8);
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let times = t.lane_times();
    assert!(!times.is_empty(), "lanes laid out");
    let mut tracks: Vec<LaneTrack> = times.iter().map(|(id, _)| *id).collect();
    tracks.sort_unstable();
    tracks.dedup();
    assert_eq!(tracks.len(), times.len(), "each lane once");
    assert!(tracks.iter().all(|id| t.body(*id).is_some()), "a timed lane has a body");
    assert!(times.iter().map(|(_, took)| *took).sum::<Duration>() <= t.list_time(), "within the list's time");
}

/// A harness over the sample store with its extra series, drawing `layers` over `host`'s lane.
pub(crate) fn overlay_harness(seed: u64, layers: impl Fn(&SampleStore) -> (TrackId, Vec<TrackId>)) -> Harness<'static, State> {
    let mut st = state_of(SampleStore::with_more_series(seed).expect("sample store"));
    let (host, over) = layers(&st.sample);
    st.layout.overlays.push(eventfull_view::OverlayDefOwned {
        host,
        host_project: None,
        layers: over.into_iter().map(eventfull_view::LayerRef::current).collect(),
    });
    let mut h = harness_of(st);
    settle(&mut h, 8);
    h
}

/// The bodies handed over last frame of `tracks`, in paint order.
pub(crate) fn bodies_of(h: &Harness<'_, State>, tracks: &[TrackId]) -> Vec<(TrackId, Rect, Layer)> {
    h.state().recorder.last_bodies.iter().filter(|(t, ..)| tracks.contains(t)).copied().collect()
}

#[test]
fn event_layers_over_events_draw_in_rows_of_one_lane() {
    let mut h = overlay_harness(11, |s| (s.tracks[0], vec![s.tracks[1]]));
    let [frames, errors, _] = h.state().sample.tracks;
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(!lane_tracks(t).contains(&errors), "a layer's track shows no lane of its own");
    let lane = t.lane_rect(frames).expect("frames on screen");
    let got = bodies_of(&h, &[frames, errors]);
    let [(a, top, host), (b, bottom, layer)] = got[..] else {
        panic!("host and layer handed over: {got:?}")
    };
    assert_eq!((a, b), (frames, errors), "the host first");
    assert_eq!((host.index, layer.index, layer.count), (0, 1, 2));
    assert!(!host.bands && !layer.bands, "events alone draw glyphs");
    assert_eq!(top.top(), lane.top());
    assert_eq!(bottom.bottom(), lane.bottom());
    assert!((top.height() - lane.height() / 2.0).abs() < 0.01, "two rows of half height: {top:?} in {lane:?}");
    assert_eq!(top.bottom(), bottom.top(), "rows side by side, never interleaved");
    assert!(matches!(t.body(errors), Some(Body::Events(_))), "the layer laid out");
    h.step();
    let chips = [frames, errors].map(|k| h.state().timeline.as_ref().and_then(|t| t.chip_rect(frames, k)));
    assert!(chips.iter().all(Option::is_some), "a chip per track in the head: {chips:?}");
}

#[test]
fn event_layers_over_a_series_draw_as_bands() {
    let h = overlay_harness(12, |s| (s.tracks[2], vec![s.tracks[1]]));
    let [_, errors, phase] = h.state().sample.tracks;
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(phase)).expect("phase on screen");
    let got = bodies_of(&h, &[phase, errors]);
    let [(_, r0, host), (_, r1, layer)] = got[..] else {
        panic!("host and layer handed over: {got:?}")
    };
    assert_eq!((r0, r1), (lane, lane), "both over the whole lane");
    assert!(!host.bands && layer.bands, "the event layer draws bands: {layer:?}");
    assert_eq!(layer.colour_from, 1, "after the phase's one channel");
}

/// The value axis `track` was laid out on.
fn axis_of(t: &Timeline, track: TrackId) -> eventfull_view::series::ValueAxis {
    match t.body(track) {
        Some(Body::Series(l)) => l.axis.expect("an axis"),
        _ => panic!("{track:?} laid out: {:?}", t.lane_error(track)),
    }
}

/// A layer's lane defined at bounds holds the range it shares: the host's lane and the layer's both draw at them, a
/// series on another range does not.
#[test]
fn a_shared_range_holds_the_bounds_a_lane_on_it_defines() {
    use eventfull_view::series::{RangeRule, ValueBounds, ValueScale};
    let mut h = overlay_harness(13, |s| (s.tracks[2], s.more.clone()));
    let phase = h.state().sample.tracks[2];
    let [torque, speed] = h.state().sample.more[..] else {
        panic!("two more series")
    };
    let bounds = ValueBounds::new(-0.125, 70.0).expect("bounds in order");
    let axes = |s: &State| s.timeline.as_ref().map(|t| [phase, torque, speed].map(|k| axis_of(t, k)));
    let [_, _, own] = axes(h.state()).expect("a timeline");
    h.state_mut().layout.lane_mut(torque).range = RangeRule::Bounds(bounds);
    let given = bounds.axis(ValueScale::Linear);
    until(&mut h, "the shared range at the bounds", |s| axes(s) == Some([given, given, own]));
    h.state_mut().layout.lane_mut(torque).range = RangeRule::Widen;
    until(&mut h, "the range around the data again", |s| axes(s).is_some_and(|[p, q, _]| p == q && p != given));
}

#[test]
fn series_of_one_type_share_a_range_and_another_type_gets_its_own() {
    let mut h = overlay_harness(13, |s| (s.tracks[2], s.more.clone()));
    let phase = h.state().sample.tracks[2];
    let [torque, speed] = h.state().sample.more[..] else {
        panic!("two more series")
    };
    let t = h.state().timeline.as_ref().expect("timeline");
    let (p, q, v) = (axis_of(t, phase), axis_of(t, torque), axis_of(t, speed));
    assert_eq!(p, q, "torque on the phase's range: the union of both");
    assert_ne!(p, v, "speed on a range of its own");
    let got = bodies_of(&h, &[phase, torque, speed]);
    let colours: Vec<u8> = got.iter().map(|(.., l)| l.colour_from).collect();
    assert_eq!(colours, [0, 1, 2], "a colour each, bottom first");
    let lines: Vec<u8> = got.iter().map(|(.., l)| l.lines_from).collect();
    assert_eq!(lines, [0, 1, 2], "their values at the cursor one under the other");
    let Some(Body::Series(lane)) = t.body(torque) else {
        panic!("torque")
    };
    assert_eq!(lane.lanes.len(), 1, "a layer's channels in one lane");
    assert_warm_pan_allocates_nothing(&mut h, 40.0);
    // the shared range following the window (TL-308), back over the same windows: no lane meets more items than before
    h.state_mut().layout.lane_mut(torque).auto_range = eventfull_view::series::AutoRange::MinMax;
    settle(&mut h, 8);
    assert_warm_pan_allocates_nothing(&mut h, -40.0);
}

/// Pans the view a few times by `step_px` and asserts that its layouts, once warm, allocate nothing.
fn assert_warm_pan_allocates_nothing(h: &mut Harness<'_, State>, step_px: f64) {
    let pan = |h: &mut Harness<'_, State>| {
        let v = eventfull_view::Viewport::new(1000.0).expect("viewport");
        h.state_mut().view.pan_px(step_px, v).expect("pan");
        settle(h, 8);
    };
    (0..2).for_each(|_| pan(h));
    let before = crate::alloc::counted();
    (0..3).for_each(|_| pan(h));
    assert_eq!(crate::alloc::counted() - before, 0, "a warm layout allocates nothing");
}

#[test]
fn a_click_on_a_chip_makes_its_layer_the_one_the_pointer_reads() {
    let mut h = overlay_harness(14, |s| (s.tracks[2], vec![s.tracks[1]]));
    let [_, errors, phase] = h.state().sample.tracks;
    h.step();
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!(t.active_layer(phase), LaneTrack::of(phase), "the host by default");
    let chip = t.chip_rect(phase, errors).expect("the errors' chip");
    drag(&mut h, chip.center(), egui::Vec2::ZERO, egui::PointerButton::Primary);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!(t.active_layer(phase), LaneTrack::of(errors), "the click made errors active");
    let lane = t.lane_rect(phase).expect("phase on screen");
    let Some(Body::Events(l)) = t.body(errors) else {
        panic!("errors laid out")
    };
    let m = l.marks.first().expect("a mark");
    h.hover_at(egui::pos2(lane.min.x + f64::midpoint(m.along0, m.along1) as f32, lane.center().y));
    until(&mut h, "the hovered errors", |s| {
        s.timeline.as_ref().is_some_and(|t| t.hovered().is_some_and(|(_, _, items)| !items.is_empty()))
    });
    let (track, ..) = h.state().timeline.as_ref().and_then(Timeline::hovered).expect("hovered");
    assert_eq!(track, LaneTrack::of(errors), "hovering the lane reads the active layer");
}

/// The harness with time down over the first `span_s` seconds, the samples' decoders given.
fn packet_harness(seed: u64, span_s: f64) -> Harness<'static, State> {
    let mut s = state_of(SampleStore::with_packets(seed).expect("sample store"));
    let clock = s.view.clock().clone();
    s.view = ViewState::new(
        clock.clone(),
        Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(span_s)).expect("window"),
    )
    .expect("view");
    s.layout.arrangement.orientation = eventfull_view::Orientation::Vertical;
    let mut h = harness_of(s);
    h.step();
    let decoders = std::sync::Arc::new(eventfull_sample_decoders::decoders());
    h.state_mut().timeline.as_mut().expect("timeline").set_decoders(decoders);
    settle(&mut h, 12);
    h
}

/// With time down, a track whose decoder gives packets draws packet rows in a column of its own width (E14), grown with
/// the other default columns to fill the window; the
/// layout's look keeps it glyphs.
#[test]
fn with_time_down_decoded_frames_draw_packet_rows() {
    let mut h = packet_harness(21, 0.01);
    let frames = *h.state().sample.more.last().expect("can1.frames");
    let errors = h.state().sample.tracks[1];
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Packets(lane)) = t.body(frames) else {
        panic!("frames as packets: {:?}", t.lane_error(frames))
    };
    assert!(!lane.rows.is_empty() || !lane.groups.is_empty(), "rows drawn");
    let rect = t.lane_rect(frames).expect("frames on screen");
    let errors_px = t.lane_rect(errors).expect("errors on screen").width();
    // default columns grow alike into the room the window leaves (TL-147)
    assert!(rect.width() >= eventfull_timeline::widget::PACKET_COLUMN_PX, "a packet column's width: {rect:?}");
    assert!(rect.width() > 3.0 * errors_px, "wider than a glyph column: {} against {errors_px}", rect.width());
    assert!(matches!(t.body(errors), Some(Body::Events(_))), "a track without packets keeps its glyphs");
    h.state_mut().layout.lane_mut(frames).look = eventfull_view::packets::LaneLook::Glyphs;
    settle(&mut h, 12);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(matches!(t.body(frames), Some(Body::Events(_))), "glyphs as the layout says");
}

/// A click on a packet row selects its item and grows its card under it; a second click lets go of it.
#[test]
fn a_click_on_a_packet_row_selects_it() {
    let mut h = packet_harness(22, 0.01);
    let frames = *h.state().sample.more.last().expect("can1.frames");
    let t = h.state().timeline.as_ref().expect("timeline");
    let rect = t.lane_rect(frames).expect("frames on screen");
    let Some(Body::Packets(lane)) = t.body(frames) else {
        panic!("frames as packets")
    };
    let row = lane.rows.iter().find(|r| r.shown && !r.error).expect("a row");
    let (at, ordinal) = (egui::pos2(rect.center().x, rect.min.y + row.line as f32), row.ordinal);
    drag(&mut h, at, egui::Vec2::ZERO, egui::PointerButton::Primary);
    assert_eq!(
        h.state().timeline.as_ref().expect("timeline").selected(),
        Some((LaneTrack::of(frames), ItemRef { run: h.state().sample.run, track: frames, ordinal }))
    );
    until(&mut h, "the card", |s| {
        s.timeline
            .as_ref()
            .is_some_and(|t| matches!(t.body(frames), Some(Body::Packets(l)) if l.card().is_some_and(|c| c.ordinal == ordinal)))
    });
    drag(&mut h, at, egui::Vec2::ZERO, egui::PointerButton::Primary);
    assert_eq!(h.state().timeline.as_ref().expect("timeline").selected(), None, "a second click lets go");
}

/// Panning a packet column with a row selected allocates nothing in its layout once warm.
#[test]
fn a_warm_pan_over_packet_rows_allocates_nothing() {
    let mut h = packet_harness(23, 0.01);
    let frames = *h.state().sample.more.last().expect("can1.frames");
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Packets(lane)) = t.body(frames) else {
        panic!("frames as packets")
    };
    let ordinal = lane.rows.first().map(|r| r.ordinal).expect("a row");
    let item = ItemRef { run: h.state().sample.run, track: frames, ordinal };
    h.state_mut().timeline.as_mut().expect("timeline").set_selected(Some((LaneTrack::of(frames), item)));
    let pan = |h: &mut Harness<'_, State>, px: f64| {
        h.state_mut().view.pan_px(px, eventfull_view::Viewport::new(600.0).expect("viewport")).expect("pan");
        settle(h, 8);
    };
    for _ in 0..2 {
        pan(&mut h, 3.0);
    }
    let before = crate::alloc::counted();
    for _ in 0..3 {
        pan(&mut h, 3.0);
    }
    assert_eq!(crate::alloc::counted() - before, 0, "a warm layout allocates nothing");
}

/// The view of `state` over the first `s` seconds.
pub(crate) fn over_seconds(mut state: State, s: f64) -> State {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(s)).expect("window");
    state.view = ViewState::new(clock, window).expect("view");
    state
}

/// An events track written a run per chunk, each run put over its chunk, draws and counts the items of every run.
#[test]
fn a_track_of_chunk_runs_draws_every_runs_items() {
    const CHUNKS: u32 = 4;
    const PER_CHUNK: u32 = 500;
    let sample = SampleStore::new(9).expect("sample store");
    let track = sample.chunk_events("pass.items", CHUNKS, PER_CHUNK).expect("chunk runs");
    let mut h = harness_of(over_seconds(state_of(sample), f64::from(CHUNKS)));
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(matches!(t.body(track), Some(Body::Events(_))), "laid out: {:?}", t.lane_error(track));
    assert_eq!(count(t, track), u64::from(CHUNKS * PER_CHUNK), "every run's items");
}

/// A series track written a run per chunk draws one line over the chunks: no seam, no break at a chunk's edge.
#[test]
fn a_series_of_chunk_runs_draws_no_seam() {
    const CHUNKS: u32 = 4;
    let sample = SampleStore::new(9).expect("sample store");
    let track = sample.chunk_series("pass.level", CHUNKS).expect("chunk runs");
    let mut h = harness_of(over_seconds(state_of(sample), f64::from(CHUNKS)));
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Series(lane)) = t.body(track) else {
        panic!("laid out: {:?}", t.lane_error(track))
    };
    assert!(lane.seams.is_empty() && lane.cuts.is_empty(), "no seam or cut: {:?} {:?}", lane.seams, lane.cuts);
    assert_eq!(lane.envelopes.len(), 1, "one envelope over the chunks");
}

/// A state track draws each state as a band to the next state's start, the last to the end of its run's put, not to
/// the main run's end (TL-46, TL-180).
#[test]
fn a_state_track_draws_its_states_as_bands() {
    let sample = SampleStore::new(9).expect("sample store");
    let ms = 1_000_000;
    let items: [(i64, &[u8]); 4] = [(100 * ms, b"idle"), (300 * ms, b"run"), (500 * ms, b"run"), (700 * ms, b"done")];
    let track = sample.state_events("robot.mode", &items).expect("a state track");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("laid out: {:?}", t.lane_error(track))
    };
    let bands: Vec<(i64, i64, Range<u64>, bool)> = lane
        .marks
        .iter()
        .map(|m| (m.start.0, m.end.0, m.ordinals.clone(), matches!(m.glyph, Glyph::State { mixed: false })))
        .collect();
    assert_eq!(
        bands,
        [
            (100 * ms, 300 * ms, 0..1, true),
            (300 * ms, 700 * ms, 1..2, true),
            (700 * ms, CHUNK.0, 2..3, true)
        ],
        "a band per state, the last to its run's end; the store keeps no put of an equal state"
    );
    let texts: Vec<&str> = lane.labels.iter().map(|l| lane.text(l)).collect();
    assert_eq!(texts, ["idle", "run", "done"], "each band named inside it");
    let colour = |k: usize| lane.marks.get(k).and_then(|m| m.category);
    assert!(colour(0).is_some() && colour(0) != colour(1), "states of other values in other colours");
}

/// A state track of two runs with a gap between them draws each state only within its run: run 1's last state ends
/// at run 1's end, the gap shows nothing (TL-180).
#[test]
fn a_state_track_of_two_runs_draws_nothing_in_the_gap() {
    const S: i64 = 1_000_000_000;
    let sample = SampleStore::new(9).expect("sample store");
    let one: [(i64, &[u8]); 2] = [(0, b"idle"), (S / 2, b"run")];
    let two: [(i64, &[u8]); 2] = [(3 * S + S / 2, b"run"), (4 * S, b"done")];
    let track = sample
        .state_runs(
            "robot.mode",
            &[
                StateRun { span: (0, 2 * S), items: &one },
                StateRun { span: (3 * S, 5 * S), items: &two },
            ],
        )
        .expect("two runs");
    let mut h = harness_of(over_seconds(state_of(sample), 6.0));
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("laid out: {:?}", t.lane_error(track))
    };
    let bands: Vec<(i64, i64, Range<u64>)> = lane.marks.iter().map(|m| (m.start.0, m.end.0, m.ordinals.clone())).collect();
    assert_eq!(
        bands,
        [
            (0, S / 2, 0..1),
            (S / 2, 2 * S, 1..2),
            (3 * S + S / 2, 4 * S, 2..3),
            (4 * S, 5 * S, 3..4)
        ],
        "no band through the gap"
    );
}

/// Stretches of ticks, start to end.
type Stretches = Vec<(i64, i64)>;

/// The bands of `track`'s state lane and its holes.
fn bands_and_holes(h: &Harness<'_, State>, track: TrackId) -> (Stretches, Stretches) {
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("laid out: {:?}", t.lane_error(track))
    };
    let bands = lane.marks.iter().map(|m| (m.start.0, m.end.0)).collect();
    (bands, lane.holes.iter().map(|m| (m.span.start().0, m.span.end().0)).collect())
}

/// A state track whose link was lost draws its state up to the loss, then a gap to the next write, never the old state
/// (TL-46). A gap no write ended goes to the run's end.
#[test]
fn a_state_track_draws_a_gap_from_a_loss_to_the_next_write() {
    let sample = SampleStore::new(9).expect("sample store");
    let ms = 1_000_000;
    let items: [(i64, &[u8]); 2] = [(100 * ms, b"idle"), (500 * ms, b"run")];
    let track = sample.state_losses("robot.mode", &items, &[300 * ms, 700 * ms]).expect("a state track");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let (bands, holes) = bands_and_holes(&h, track);
    assert_eq!(bands, [(100 * ms, 300 * ms), (500 * ms, 700 * ms)]);
    assert_eq!(holes.first(), Some(&(300 * ms, 500 * ms)));
    assert_eq!(holes.len(), 2, "{holes:?}");
    assert_eq!(holes.get(1).map(|h| h.0), Some(700 * ms));
}

/// The gap of a run being written, on no timeline yet, shows as it is said and ends as the next state is written
/// (TL-46).
#[test]
fn a_live_state_track_shows_its_gap_and_the_write_that_ends_it() {
    let sample = SampleStore::new(9).expect("sample store");
    let ms = 1_000_000;
    let (mut w, d) = sample.begin_states("robot.mode", 0).expect("a run");
    let track = eventfull_store::describe::track_def_id(&d);
    let mut e = w.add_events_track(&d).expect("the track");
    e.push(Tick(100 * ms), Tick(100 * ms), 0, b"idle").expect("push");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    assert_eq!(bands_and_holes(&h, track).1, [], "no gap yet");
    e.gap_from(Tick(300 * ms)).expect("the loss");
    settle(&mut h, 8);
    let (bands, holes) = bands_and_holes(&h, track);
    assert!(bands.iter().all(|b| b.1 <= 300 * ms), "no band past the loss: {bands:?}");
    assert_eq!(holes, [(300 * ms, i64::MAX)], "open");
    // the same value again: only the gap's end says it was written
    e.push(Tick(500 * ms), Tick(500 * ms), 0, b"idle").expect("push");
    settle(&mut h, 8);
    assert_eq!(bands_and_holes(&h, track).1, [(300 * ms, 500 * ms)], "ended by the write");
}

/// The glyph of item `ordinal` in the events lane of `track`, as last laid out.
fn mark_of(h: &Harness<'_, State>, track: TrackId, ordinal: u64) -> eventfull_view::events::Mark {
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("{track:?} laid out: {:?}", t.lane_error(track))
    };
    lane.marks
        .iter()
        .find(|m| m.ordinals.start == ordinal && m.count == 1)
        .cloned()
        .expect("the item alone")
}

/// A packet lane draws each packet at its presentation tick, so an IDR picture sits on its key in the keys lane; the
/// card's foot names its decode time; the lane's menu switches it to decode order (TL-142).
#[test]
fn a_packet_sits_on_its_key_and_the_menu_draws_decode_order() {
    use eventfull_samples::media::VIDEO_FRAME;
    let mut h = harness_of(state_of(SampleStore::with_video(3).expect("sample store")));
    settle(&mut h, 8);
    let [video, keys] = h.state().sample.more[..] else {
        panic!("the video's two tracks")
    };
    // the second group's IDR picture: packet 30, decoded at frame 30, shown a frame later, its key the keys' second
    let idr = mark_of(&h, video, 30);
    let key = mark_of(&h, keys, 1);
    assert_eq!(idr.start, Tick(31 * VIDEO_FRAME.0), "at its presentation tick");
    assert_eq!(idr.start, key.start, "on its key's tick");
    // a span from its tick, the key's diamond centred on it
    assert!((idr.reach.0 - f64::midpoint(key.reach.0, key.reach.1)).abs() < 0.5, "drawn from its key");

    let t = h.state().timeline.as_ref().expect("timeline");
    let rect = t.lane_rect(video).expect("the video on screen");
    h.hover_at(egui::pos2(rect.min.x + f64::midpoint(idr.along0, idr.along1) as f32, rect.center().y));
    until(&mut h, "the hovered packet", |s| {
        s.timeline.as_ref().is_some_and(|t| t.hovered().is_some_and(|(_, o, _)| o.start == 30))
    });
    card_up(&mut h);
    assert!(h.query_by_label_contains("decode time").is_some(), "its foot names the decode time");

    let head = h.state().timeline.as_ref().and_then(|t| t.head_rect(video)).expect("the video's head");
    drag(&mut h, head.center(), egui::Vec2::ZERO, egui::PointerButton::Secondary);
    h.run_steps(2);
    h.get_by_label("Decoded").click();
    h.run_steps(2);
    let time = h.state().layout.lane(video).map(|d| d.time);
    assert_eq!(time, Some(eventfull_view::events::ItemTime::Start), "kept in the layout");
    settle(&mut h, 8);
    assert_eq!(mark_of(&h, video, 30).start, Tick(30 * VIDEO_FRAME.0), "in decode order, at its decode tick");
}

/// Hovering a packet shows its card: titled by its frame type, its size in kB as the key value (TL-55), to the lane's
/// readout digits (TL-45), its main fields, and a foot that names the rest.
#[test]
fn a_hovered_packet_shows_its_card() {
    let mut h = harness_of(state_of(SampleStore::with_video(3).expect("sample store")));
    settle(&mut h, 8);
    let video = *h.state().sample.more.first().expect("the video");
    let idr = mark_of(&h, video, 30);
    let rect = h.state().timeline.as_ref().and_then(|t| t.lane_rect(video)).expect("the video on screen");
    h.hover_at(egui::pos2(rect.min.x + f64::midpoint(idr.along0, idr.along1) as f32, rect.center().y));
    until(&mut h, "the hovered packet", |s| {
        s.timeline.as_ref().is_some_and(|t| t.hovered().is_some_and(|(_, o, _)| o.start == 30))
    });
    card_up(&mut h);
    for label in ["IDR frame", "pts", "duration", "keyframe"] {
        assert!(h.query_by_label(label).is_some(), "{label} on the card");
    }
    assert!(
        h.query_by_label("24 kB").is_some(),
        "its size at the right, a whole number of kB, without decimals (TL-324)"
    );
    assert!(h.query_by_label_contains("also decode time").is_some(), "its foot names what it has more");
}

/// The sample video's overview: what it is, its items and rate, its bytes in its run and who wrote it.
fn video_overview(o: &eventfull_view::inspect::overview::Overview) {
    assert_eq!(o.line, "packets · Packet");
    let [items, rate, _] = &o.numbers;
    assert_eq!((items.value.as_str(), items.caption.as_str()), ("300", "items"));
    assert!(rate.value.starts_with("30") && rate.unit == "/s", "thirty pictures a second: {rate:?}");
    let storage = o.named("Storage").expect("a line");
    assert!(storage.value.ends_with("kB"), "its bytes in the file: {storage:?}");
    assert!(storage.share.is_some_and(|s| s > 0.0 && s < 1.0), "a part of its run: {storage:?}");
    assert!(storage.note.contains("chunk"), "{storage:?}");
    let made = o.named("Made from").expect("a line");
    assert!(made.note.starts_with("by samples 0.1.0"), "{made:?}");
}

/// The i button on a lane's name opens a window with its track's overview (TL-328), with the host's note and pass; the
/// name's tooltip stays a compact summary (TL-143).
#[test]
fn the_i_button_opens_the_track_s_overview() {
    let mut h = harness_of(state_of(SampleStore::with_video(5).expect("sample store")));
    settle(&mut h, 8);
    let video = h.state().sample.more[0];
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_lane_notes(Some(Box::new(|f| {
        Some(LaneNote {
            text: format!("{} carries the camera's packets\nOne per frame.", f.label),
            written_by: vec![("pass".to_owned(), "capture".to_owned())],
            ..LaneNote::default()
        })
    })));
    let (head, button) = (t.head_rect(video).expect("the video's head"), t.info_button(video).expect("its i button"));
    assert!(head.contains_rect(button), "on the lane's name");
    let name = t.name_rect(video).expect("the video's name");
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    h.hover_at(name.center());
    h.run_steps(2);
    h.get_by_label("packets · eventfull_core Packet");
    h.get_by_label("src.video carries the camera's packets");
    assert!(h.query_by_label("One per frame.").is_none(), "the tooltip keeps to the note's first line");

    h.get_by_label("info on src.video").click();
    h.run_steps(2);
    assert_eq!(
        h.state().timeline.as_ref().expect("timeline").info_open(),
        [LaneId::from(video)],
        "a click opens it"
    );
    crate::info::read(&mut h, video);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!(t.info_open(), [LaneId::from(video)]);
    video_overview(t.overview(video).expect("the overview"));
    h.run_steps(2);
    assert!(h.query_by_label_contains("One per frame.").is_some(), "the window holds the whole note");
    h.get_by_label("capture");
    h.get_by_label("info on src.video").click();
    h.run_steps(2);
    assert!(h.state().timeline.as_ref().expect("timeline").info_open().is_empty(), "a second click closes it");
}

/// A host's line names the track in its own words on the name's card and in the info window, in place of its kind and
/// item type; the host's rows show in the window under their own headings (TL-250).
#[test]
fn a_host_line_and_rows_name_the_track_in_its_own_words() {
    let mut h = harness_of(state_of(SampleStore::with_video(5).expect("sample store")));
    settle(&mut h, 8);
    let video = h.state().sample.more[0];
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_lane_notes(Some(Box::new(|_| {
        Some(LaneNote {
            line: Some("video · H.264 · 30 fps".to_owned()),
            groups: vec![("Stream".to_owned(), vec![("profile".to_owned(), "high 4.1".to_owned())])],
            ..LaneNote::default()
        })
    })));
    let name = t.name_rect(video).expect("the video's name");
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    h.hover_at(name.center());
    h.run_steps(2);
    h.get_by_label("video · H.264 · 30 fps");
    assert!(
        h.query_by_label("packets · eventfull_core Packet").is_none(),
        "the host's line in place of the kind"
    );

    h.hover_at(egui::pos2(SIZE[0] + 50.0, SIZE[1] + 50.0));
    // the card stays for its grace once the pointer has left
    h.run_steps(12);
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    assert_eq!(t.thing_popup(), None, "the name's card is gone");
    t.toggle_info(video);
    crate::info::read(&mut h, video);
    h.run_steps(2);
    h.get_by_label("video · H.264 · 30 fps");
    assert!(h.query_by_label("packets · eventfull_core Packet").is_none(), "the window's line is the host's");
    h.get_by_label("Stream");
    h.get_by_label("high 4.1");
    assert!(h.query_by_label_contains("Storage: ").is_some(), "the overview's own lines stay");
}

/// The pointer over the lanes gives the view the time under it (IX-1), and leaving the window clears it; a skim another
/// view of the context gives draws a dashed line across the lanes at its time, and nowhere else.
#[test]
fn the_pointer_gives_its_time_and_another_view_skim_draws_a_line() {
    let mut h = harness(14);
    let ctx = eventfull_view::ViewContext::new(h.state().view.clock().key());
    h.state_mut().view.link(&ctx).expect("same clock");
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let body = h.state().timeline.as_ref().and_then(|t| t.lane_rect(phase)).expect("phase on screen");
    let at = egui::pos2(body.left() + body.width() * 0.3, body.center().y);
    h.hover_at(at);
    h.run_steps(2);
    let vp = eventfull_view::Viewport::new(f64::from(body.width())).expect("positive");
    let along = f64::from(at.x - body.left());
    let want = h.state().view.tick_at_px(along, vp, eventfull_time::Rounding::NearestEven).expect("tick");
    let skim = h.state().view.skim().expect("a skim under the pointer");
    assert!((skim.0 - want.0).abs() <= 1, "{skim:?} under the pointer, {want:?} wanted");
    assert_eq!(ctx.get().1.skim.map(|s| s.at), Some(skim), "shared through the context");
    assert_eq!(h.state().view.skim_elsewhere(), None, "its own pointer draws no line");

    h.hover_at(egui::pos2(SIZE[0] + 50.0, SIZE[1] + 50.0));
    h.run_steps(2);
    assert_eq!(ctx.get().1.skim, None, "leaving the window clears it");
    let before = h.render().expect("render");

    let x = body.left() + body.width() * 0.6;
    let t = h
        .state()
        .view
        .tick_at_px(f64::from(x - body.left()), vp, eventfull_time::Rounding::NearestEven)
        .expect("tick");
    ctx.update(|s| s.skim = Some(eventfull_view::Skim { at: t, by: None })).expect("updates");
    h.run_steps(2);
    let after = h.render().expect("render");
    let ppp = h.ctx.pixels_per_point();
    let (y0, y1) = ((body.top() * ppp) as u32 + 2, (body.bottom() * ppp) as u32 - 2);
    let changed: Vec<u32> = (0..after.width())
        .filter(|&px| (y0..y1).any(|py| after.get_pixel(px, py) != before.get_pixel(px, py)))
        .collect();
    let line = x * ppp;
    assert!(!changed.is_empty(), "the host's skim draws a line");
    assert!(
        changed.iter().all(|&px| (px as f32 - line).abs() <= 2.0 * ppp),
        "only at its time: {changed:?} for {line}"
    );
}

/// A lane's menu sets the digits it writes its values with (TL-45): one more writes the value at the cursor to one
/// more decimal, kept in the layout; "default" takes it back.
#[test]
fn the_lane_menu_sets_the_digits_of_its_values() {
    use eventfull_view::series::{CursorReadout, Digits, DigitsFrom};
    let (mut h, phase) = amperes();
    let decimals = |h: &Harness<'_, State>| {
        let t = h.state().timeline.as_ref().expect("timeline");
        let Some(Body::Series(lane)) = t.body(phase) else {
            panic!("phase laid out: {:?}", t.lane_error(phase))
        };
        let c = lane.cursor.as_ref().expect("the cursor on the lane");
        // a channel's value, or the first of the two samples the cursor lies between
        let text = lane.list(c.texts).next().expect("a channel's value");
        let first = text.split(" \u{2026} ").next().unwrap_or(text);
        assert!(first.ends_with(" A"), "in amperes: {text}");
        first.trim_end_matches(" A").split_once('.').map_or(0, |(_, d)| d.len())
    };
    let before = decimals(&h);
    open_menu(&mut h, phase);
    menu_click(&mut h, "Value digits +");
    assert_eq!(h.state().layout.lane(phase).map(|d| d.digits()), Digits::DEFAULT.more(), "kept in the layout");
    settle(&mut h, 8);
    assert_eq!(decimals(&h), before + 1, "one more decimal at the cursor");
    menu_click(&mut h, "Value digits \u{2212}");
    assert_eq!(h.state().layout.lane(phase).and_then(|d| d.digits), None, "back to the default");
    settle(&mut h, 8);
    assert_eq!(decimals(&h), before);
    // where the digits are counted: over the span by default, the larger bound when chosen; ±12 A reads the same
    let from = |h: &Harness<'_, State>| h.state().layout.lane(phase).map(|d| d.digits_from);
    assert_eq!(from(&h), Some(DigitsFrom::Span), "the span by default");
    menu_click(&mut h, "bound 1000");
    assert_eq!(from(&h), Some(DigitsFrom::Bound), "kept in the layout");
    settle(&mut h, 8);
    assert_eq!(decimals(&h), before, "a range through zero counts the same at its bound");
    menu_click(&mut h, COUNT_OVER);
    assert_eq!(from(&h), Some(DigitsFrom::Span));
    // what the cursor writes between two samples (TRK-2): held by default, each choice kept in the layout
    let readout = |h: &Harness<'_, State>| h.state().layout.lane(phase).map(|d| d.cursor_readout);
    assert_eq!(readout(&h), Some(CursorReadout::Held), "held by default");
    for (label, want) in [
        ("Interpolated:", CursorReadout::Interpolated),
        ("Neighbours:", CursorReadout::Neighbours),
        ("Held:", CursorReadout::Held),
    ] {
        h.get_by_label_contains(label).click();
        h.run_steps(2);
        assert_eq!(readout(&h), Some(want), "{label}");
    }
}

/// The harness over the sample store, its series in amperes and the cursor on them; the phase's track.
fn amperes() -> (Harness<'static, State>, TrackId) {
    use eventfull_view::decode::Decoders;
    use eventfull_view::series::SeriesLook;
    let mut h = harness(3);
    h.step();
    let mut decoders = Decoders::default();
    let look = std::sync::Arc::new(SeriesLook { unit: "A".into(), ..SeriesLook::default() });
    decoders.set_series_looks(std::sync::Arc::new(move |_: &str| Some(std::sync::Arc::clone(&look))));
    h.state_mut().timeline.as_mut().expect("timeline").set_decoders(std::sync::Arc::new(decoders));
    h.state_mut().view.set_cursor(Some(Tick(RUN_NS / 3)));
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    (h, phase)
}

/// A host's look says whether a series lane draws its mean line: it does by default, and not for a sound (TL-221).
#[test]
fn a_look_hides_the_mean_line() {
    use eventfull_view::decode::Decoders;
    use eventfull_view::series::{MeanLine, SeriesLook};
    let (mut h, phase) = amperes();
    let mean = |h: &Harness<'_, State>| match h.state().timeline.as_ref().and_then(|t| t.body(phase)) {
        Some(Body::Series(lane)) => lane.mean,
        _ => panic!("phase laid out"),
    };
    assert_eq!(mean(&h), MeanLine::Drawn, "by default");
    let mut decoders = Decoders::default();
    let look = std::sync::Arc::new(SeriesLook { mean: MeanLine::Hidden, ..SeriesLook::default() });
    decoders.set_series_looks(std::sync::Arc::new(move |_: &str| Some(std::sync::Arc::clone(&look))));
    h.state_mut().timeline.as_mut().expect("timeline").set_decoders(std::sync::Arc::new(decoders));
    settle(&mut h, 8);
    assert_eq!(mean(&h), MeanLine::Hidden, "as the look says");
}

/// Opens the menu of `track`'s lane with a secondary click on its head.
pub(crate) fn open_menu(h: &mut Harness<'_, State>, track: TrackId) {
    let head = h.state().timeline.as_ref().and_then(|t| t.head_rect(track)).expect("the lane's head");
    drag(h, head.center(), egui::Vec2::ZERO, egui::PointerButton::Secondary);
    h.run_steps(2);
}

/// The label of the choice only a series lane's menu has: its digits counted over its range's span.
pub(crate) const COUNT_OVER: &str = "span 1000.100";

/// Clicks the entry `label` of an open lane's menu, scrolled into view first: a menu taller than the window scrolls.
pub(crate) fn menu_click(h: &mut Harness<'_, State>, label: &str) {
    h.get_by_label(label).scroll_to_me();
    h.run_steps(4);
    h.get_by_label(label).click();
    h.run_steps(2);
}

/// A lane's menu sets what fills the digits its numbers do not use (TL-157): spaces by default, or zeros, kept in the
/// layout; each channel's value at the cursor is as wide either way.
#[test]
fn the_lane_menu_sets_the_fill_of_its_numbers() {
    use eventfull_view::series::{NumberWidth, Padding};
    let (mut h, phase) = amperes();
    open_menu(&mut h, phase);
    let width = |h: &Harness<'_, State>| h.state().layout.lane(phase).map_or(NumberWidth::Natural, |d| d.width);
    assert_eq!(width(&h), NumberWidth::Natural, "spaces by default");
    for (label, want) in [
        ("007.5", NumberWidth::Fixed { padding: Padding::Zeros }),
        ("\u{b7}\u{b7}7.5", NumberWidth::Natural),
    ] {
        menu_click(&mut h, label);
        assert_eq!(width(&h), want, "{label}");
        settle(&mut h, 8);
        let t = h.state().timeline.as_ref().expect("timeline");
        let Some(Body::Series(lane)) = t.body(phase) else {
            panic!("phase laid out")
        };
        let c = lane.cursor.as_ref().expect("the cursor on the lane");
        let counts: Vec<usize> = lane.list(c.texts).map(|v| v.chars().count()).collect();
        assert!(
            counts.windows(2).all(|w| w.first() == w.last()),
            "one width: {:?}",
            lane.list(c.texts).collect::<Vec<_>>()
        );
    }
}

/// The layer `track`'s body was last handed over with.
fn layer_of(h: &Harness<'_, State>, track: TrackId) -> Layer {
    let got = bodies_of(h, &[track]);
    let [(_, _, layer)] = got[..] else {
        panic!("{track:?} handed over once: {got:?}")
    };
    layer
}

/// A track its producer hints draws in the hue of its key (TL-161), a track without a hint in the hue of its name,
/// each a hue of its own. The lane menu picks a palette entry or a colour of its own over it, kept in the layout, and
/// a click on the one its hint names takes the pick again; a layout with a colour of its own draws in it, its channels' axes off.
#[test]
fn a_hinted_lane_draws_in_its_hue_and_the_menu_overrides_it() {
    use eventfull_samples::store::{FRAMES_COLOUR, PHASE_COLOUR};
    use eventfull_view::colour::{LaneColour, LaneHue};
    let sample = SampleStore::with_colour_hints(23).expect("sample store");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let [frames, errors, phase] = h.state().sample.tracks;
    let colour = |h: &Harness<'_, State>, t| layer_of(h, t).colour.map(|c: LaneHue| c.colour);
    assert_eq!(colour(&h, phase), Some(LaneColour::of_hint(PHASE_COLOUR)), "the phase in its key's hue");
    assert_eq!(colour(&h, frames), Some(LaneColour::of_hint(FRAMES_COLOUR)), "the frames in their key's hue");
    let named = colour(&h, errors).expect("no hint: the hue of its name");
    assert!(![colour(&h, phase), colour(&h, frames)].contains(&Some(named)), "a hue of its own");
    let theme = Theme::LIGHT;
    let hinted = LaneColour::of_hint(PHASE_COLOUR);
    assert_eq!(
        eventfull_timeline::series::layer_colour(&theme, layer_of(&h, phase), 1, &[]),
        theme.colors.lane(hinted.channel(1)),
        "a second channel takes the next hue"
    );
    assert_ne!(hinted.channel(1).index(), hinted.index());

    open_menu(&mut h, phase);
    menu_click(&mut h, "purple");
    let purple = LaneColour::palette(3);
    assert_eq!(h.state().layout.lane(phase).and_then(|d| d.colour), Some(purple), "kept in the layout");
    settle(&mut h, 8);
    assert_eq!(layer_of(&h, phase).colour, Some(LaneHue { colour: purple, axes: false }), "drawn in the hue picked");
    open_menu(&mut h, phase);
    h.get_by_label(&hinted.name()).click();
    h.run_steps(2);
    assert_eq!(h.state().layout.lane(phase).and_then(|d| d.colour), None, "back to the pick");
    settle(&mut h, 8);
    assert_eq!(colour(&h, phase), Some(hinted));

    // a colour of its own on a lane without a hint, as a layout read back gives it
    let own = LaneColour::rgb(0x3a, 0x7b, 0xd5);
    h.state_mut().layout.lane_mut(errors).colour = Some(own);
    settle(&mut h, 8);
    assert_eq!(colour(&h, errors), Some(own));
}

/// Registers the gauge as the icon of each series of `labels`: a plain number has none of its own (TL-341).
pub(crate) fn with_gauges(h: &mut Harness<'_, State>, labels: &[&str]) {
    use eventfull_view::icons::{GaugeIcon, IconKey};
    let mut decoders = eventfull_view::decode::Decoders::default();
    for label in labels {
        decoders.register_icons(IconKey::Label((*label).to_owned()), std::sync::Arc::new(GaugeIcon));
    }
    h.state_mut().timeline.as_mut().expect("timeline").set_decoders(std::sync::Arc::new(decoders));
    settle(h, 8);
}

/// A lane's menu draws a series track as icons and back (TL-162), kept in the layout: the lane then holds icons at
/// regular times, the one nearest the cursor marked.
#[test]
fn the_lane_menu_draws_a_series_as_icons_and_back() {
    use egui_kittest::kittest::NodeT as _;
    use eventfull_view::icons::LaneForm;
    let mut h = harness(3);
    settle(&mut h, 8);
    with_gauges(&mut h, &["motor.phase"]);
    let [_, errors, phase] = h.state().sample.tracks;
    let form = |h: &Harness<'_, State>| h.state().layout.lane(phase).map_or(LaneForm::Auto, |d| d.form);
    open_menu(&mut h, phase);
    assert_eq!(form(&h), LaneForm::Auto, "as its kind by default");
    h.get_by_label("Icons").click();
    h.run_steps(2);
    assert_eq!(form(&h), LaneForm::Icons, "kept in the layout");
    h.state_mut().view.set_cursor(Some(Tick(1_000_000_000)));
    settle(&mut h, 8);
    {
        let t = h.state().timeline.as_ref().expect("timeline");
        let Some(Body::Icons(lane)) = t.body(phase) else {
            panic!("phase laid out as icons: {:?}", t.lane_error(phase))
        };
        assert!(lane.icons.len() > 1, "icons along the lane: {}", lane.icons.len());
        assert!(lane.icons.windows(2).all(|w| w[1].tick.0 - w[0].tick.0 == lane.step), "at regular times");
        assert!(lane.renderer.is_some(), "a renderer from the decoders");
        let at = lane.at_cursor().expect("an icon at the cursor");
        assert_eq!(lane.value(at).map(|v| v.tick), Some(Tick(1_000_000_000)), "the value at the cursor");
    }
    open_menu(&mut h, phase);
    h.get_by_label("Line").click();
    h.run_steps(2);
    assert_eq!(form(&h), LaneForm::Auto);
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(matches!(t.body(phase), Some(Body::Series(_))), "a series lane again");
    open_menu(&mut h, errors);
    assert!(
        !h.get_by_label("Icons").accesskit_node().is_disabled(),
        "events of no state draw icons too (TL-203)"
    );
}

/// Checks the icons of an events lane: several, never two closer than an icon's side and gap, each room ending before
/// the next icon, each icon showing its item read at its start.
fn event_icons_apart(lane: &eventfull_view::icons::IconLane) {
    use eventfull_view::icons::ICON_GAP_PX;
    assert!(lane.icons.len() > 1, "icons along the lane: {}", lane.icons.len());
    assert!(lane.renderer.is_some(), "a renderer from the decoders");
    for w in lane.icons.windows(2) {
        let [a, b] = w else { unreachable!("windows of two") };
        assert!(b.along - a.along >= lane.side_px + ICON_GAP_PX - 1e-6, "{} then {}", a.along, b.along);
        assert!(a.room_px <= b.along - a.along, "the room ends before the next icon");
    }
    for icon in &lane.icons {
        let v = lane.value(icon).expect("each icon shows its item");
        assert_eq!((v.tick, v.held), (icon.tick, icon.tick), "read at its item's start");
    }
}

/// A lane's menu draws an events track of no states as icons, as icons and data, and back (TL-203): an icon at the
/// start of each item it shows, never two closer than an icon's side and gap, the items between folded into them.
#[test]
fn the_lane_menu_draws_events_as_icons_and_back() {
    use eventfull_view::icons::LaneForm;
    let mut h = harness(3);
    settle(&mut h, 8);
    let errors = h.state().sample.tracks[1];
    let form = |h: &Harness<'_, State>| h.state().layout.lane(errors).map_or(LaneForm::Auto, |d| d.form);
    open_menu(&mut h, errors);
    h.get_by_label("Icons").click();
    h.run_steps(2);
    assert_eq!(form(&h), LaneForm::Icons, "kept in the layout");
    settle(&mut h, 8);
    {
        let t = h.state().timeline.as_ref().expect("timeline");
        let Some(Body::Icons(lane)) = t.body(errors) else {
            panic!("errors laid out as icons: {:?}", t.lane_error(errors))
        };
        event_icons_apart(lane);
    }
    open_menu(&mut h, errors);
    h.get_by_label("Both").click();
    h.run_steps(2);
    settle(&mut h, 8);
    {
        let t = h.state().timeline.as_ref().expect("timeline");
        assert!(t.icon_row(errors).is_some_and(|r| !r.icons.is_empty()), "a row of icons");
        assert!(matches!(t.body(errors), Some(Body::Events(_))), "over the events as their kind draws them");
    }
    open_menu(&mut h, errors);
    h.get_by_label("Marks").click();
    h.run_steps(2);
    assert_eq!(form(&h), LaneForm::Auto);
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(matches!(t.body(errors), Some(Body::Events(_))), "an events lane again");
    assert!(t.icon_row(errors).is_none(), "no icon row");
}

/// A renderer that reads other tracks: the level by label, the mode by label, and a track the store lacks.
struct Inputs([eventfull_view::icons::IconKey; 3]);

impl eventfull_view::icons::IconRenderer for Inputs {
    fn name(&self) -> &'static str {
        "inputs"
    }

    fn inputs(&self) -> &[eventfull_view::icons::IconKey] {
        &self.0
    }

    fn paint(
        &self,
        _: &eventfull_view::icons::IconTrack,
        _: &eventfull_view::icons::IconValue<'_>,
        _: (eventfull_view::icons::IconRect, &eventfull_view::icons::IconStyle),
        _: &mut dyn eventfull_view::icons::IconPainter,
    ) {
    }
}

/// An icon lane binds its renderer's inputs to the store's tracks by label (TL-162): a series and a state track,
/// each icon reading both at its tick; an input the store lacks stays empty.
#[test]
fn an_icon_lane_binds_its_renderers_inputs() {
    use eventfull_view::decode::Decoders;
    use eventfull_view::icons::{IconKey, LaneForm};
    let sample = SampleStore::new(9).expect("sample store");
    sample.chunk_series("pass.level", 2).expect("chunk runs");
    let ms = 1_000_000;
    let items: [(i64, &[u8]); 2] = [(100 * ms, b"idle"), (700 * ms, b"run")];
    sample.state_events("robot.mode", &items).expect("a state track");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    let keys = ["pass.level", "robot.mode", "no.such.track"].map(|l| IconKey::Label(l.to_owned()));
    let mut decoders = Decoders::default();
    decoders.register_icons(IconKey::Label("motor.phase".to_owned()), std::sync::Arc::new(Inputs(keys)));
    h.state_mut().timeline.as_mut().expect("timeline").set_decoders(std::sync::Arc::new(decoders));
    h.state_mut().layout.lane_mut(phase).form = LaneForm::Icons;
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Icons(lane)) = t.body(phase) else {
        panic!("phase as icons: {:?}", t.lane_error(phase))
    };
    let labels: Vec<&str> = lane.track.inputs.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, ["pass.level", "robot.mode", ""], "bound by label; the missing one empty");
    let values: Vec<_> = lane.icons.iter().filter_map(|i| lane.value(i)).collect();
    assert!(
        values.iter().any(|v| v.inputs.get(0).is_some_and(|l| l.values.len() == 1)),
        "the level read at some icon"
    );
    let modes: Vec<Option<&str>> = values.iter().map(|v| v.inputs.get(1).and_then(|m| m.label)).collect();
    assert!(
        modes.contains(&Some("idle")) && modes.contains(&Some("run")),
        "the mode at each icon's tick: {modes:?}"
    );
    assert!(values.iter().all(|v| v.inputs.get(2).is_none()), "no track, no value");
}

/// Where a track's items come from (CORE-200): in its head's tooltip in one line, and in its info window as a group of
/// its own; a track its producer says nothing of shows neither.
#[test]
fn a_lane_shows_where_its_items_come_from() {
    use eventfull_samples::store::FRAMES_ORIGIN;
    let mut h = harness_of(state_of(SampleStore::with_origin(24).expect("sample store")));
    settle(&mut h, 8);
    let [frames, errors, _] = h.state().sample.tracks;
    let line = FRAMES_ORIGIN.map(|(n, v)| format!("{n}: {v}")).join(" · ");
    let t = h.state().timeline.as_ref().expect("timeline");
    let (head, errors_head) = (t.name_rect(frames).expect("frames' name"), t.name_rect(errors).expect("errors' name"));
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    h.hover_at(head.center());
    tooltip(&mut h, &line);
    h.hover_at(errors_head.center());
    h.run_steps(2);
    assert!(h.query_by_label_contains("serial: ").is_none(), "nothing on a track that says nothing of it");

    h.hover_at(egui::pos2(head.center().x, 4.0));
    h.state_mut().timeline.as_mut().expect("timeline").toggle_info(frames);
    crate::info::read(&mut h, frames);
    h.run_steps(2);
    h.get_by_label("Origin");
    for (name, value) in FRAMES_ORIGIN {
        h.get_by_label(name);
        h.get_by_label(value);
    }
}

/// A lane's menu sets how a series lane draws its channels (TL-292): a stereo track overlays its two by default and
/// takes a lane each when chosen; eight channels take a lane each by default and one lane overlaid when chosen; Auto
/// takes both back. Kept in the layout.
#[test]
fn the_lane_menu_sets_how_a_series_lane_draws_its_channels() {
    use eventfull_view::series::Channels;
    let mut h = harness_of(state_of(SampleStore::with_stereo(5).expect("sample store")));
    settle(&mut h, 8);
    let (currents, stereo) = (h.state().sample.more[0], h.state().sample.more[1]);
    let lanes = |h: &Harness<'_, State>, track: TrackId| match h.state().timeline.as_ref().and_then(|t| t.body(track)) {
        Some(Body::Series(lane)) => lane.lanes.len(),
        _ => panic!("{track:?} laid out as a series"),
    };
    let chosen = |h: &Harness<'_, State>, track: TrackId| h.state().layout.lane(track).map_or(Channels::Auto, |d| d.channels);
    assert_eq!((lanes(&h, stereo), lanes(&h, currents)), (1, 8), "two overlaid, eight a lane each by default");
    open_menu(&mut h, stereo);
    menu_click(&mut h, "Stacked");
    assert_eq!(chosen(&h, stereo), Channels::Lanes, "kept in the layout");
    settle(&mut h, 8);
    assert_eq!(lanes(&h, stereo), 2, "a lane each");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    open_menu(&mut h, currents);
    menu_click(&mut h, "Overlaid");
    assert_eq!(chosen(&h, currents), Channels::Overlay);
    settle(&mut h, 8);
    assert_eq!(lanes(&h, currents), 1, "overlaid in one lane");
    menu_click(&mut h, "Auto");
    settle(&mut h, 8);
    assert_eq!(lanes(&h, currents), 8, "Auto takes it back");
}
