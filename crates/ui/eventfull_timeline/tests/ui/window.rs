//! The window's pointer input through the timeline (TL-118), as a person gives it: the wheel scrolls the lanes and the
//! wheel sideways scrolls time, Shift scrolls time and Alt scrolls faster (TL-145), a drag moves the cursor, a
//! middle-drag pans, the "+N lanes" chips and the scroll bar
//! bring the lanes past either edge in.

use std::sync::Arc;

use egui::{Event, Modifiers, MouseWheelUnit, PointerButton, Pos2, Rect, TouchPhase, Vec2, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable as _};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::input::set_input_map;
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline, TimelineResponse};
use eventfull_view::arrange::{Hit, NarrowRuler};
use eventfull_view::{CursorBy, InputMap, LayoutOwned, Orientation, ViewState, WheelKey, WheelKeys, WheelPreset, Window};

use crate::cpu_harness;

/// Short, so the five lanes overflow the window.
const SIZE: [f32; 2] = [1000.0, 280.0];
const RUN_NS: i64 = 10_000_000_000;

struct State {
    sample: SampleStore,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    responses: Vec<TimelineResponse>,
}

/// The title the windows of these tests show: a source, longer than the brand cell.
const TITLE: &str = "https://example.org/window.wwt";

fn harness(o: Orientation, size: [f32; 2]) -> Harness<'static, State> {
    titled(o, size, TITLE)
}

/// A window whose frame has `title`.
fn titled(o: Orientation, size: [f32; 2], title: &'static str) -> Harness<'static, State> {
    themed(o, size, title, &Theme::of(eventfull_timeline::theme::Mode::Light))
}

/// A window whose frame has `title`, drawn with `theme`.
fn themed(o: Orientation, size: [f32; 2], title: &'static str, theme: &Theme) -> Harness<'static, State> {
    let theme = *theme;
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(4.0)).expect("window");
    let mut layout = LayoutOwned::new("window");
    layout.arrangement.orientation = o;
    let state = State {
        sample: SampleStore::with_more_series(5).expect("sample store"),
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout,
        responses: Vec::new(),
    };
    let mut h = cpu_harness().with_size(vec2(size[0], size[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            eventfull_timeline::theme::install_tooltip_delay(ui.ctx());
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&s.sample.store), ui.ctx(), &s.view));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(size[0], size[1]));
            let frame = Frame {
                title,
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(RUN_NS)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let r = timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
            s.responses.push(r);
        },
        state,
    );
    for _ in 0..8 {
        h.step();
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settled()) {
            h.step();
            h.state_mut().responses.clear();
            return h;
        }
    }
    panic!("the timeline did not settle");
}

fn tracks(h: &Harness<'_, State>) -> Vec<TrackId> {
    let s = &h.state().sample;
    s.tracks.iter().chain(&s.more).copied().collect()
}

/// The track lanes on screen, in order across.
fn shown(h: &Harness<'_, State>) -> Vec<(TrackId, Rect)> {
    let t = h.state().timeline.as_ref().expect("a timeline");
    let mut v: Vec<_> = tracks(h).into_iter().filter_map(|id| t.lane_rect(id).map(|r| (id, r))).collect();
    v.sort_by(|a, b| (a.1.top(), a.1.left()).partial_cmp(&(b.1.top(), b.1.left())).expect("finite rects"));
    v
}

fn start_s(h: &Harness<'_, State>) -> f64 {
    h.state().view.window().start().get()
}

fn cursor_ns(h: &Harness<'_, State>) -> Option<i64> {
    h.state().view.cursor().map(|t| t.0)
}

/// Steps enough frames for egui's smoothed wheel to arrive whole.
fn settle_wheel(h: &mut Harness<'_, State>) {
    for _ in 0..40 {
        h.step();
    }
}

fn wheel(h: &mut Harness<'_, State>, at: Pos2, delta: Vec2, modifiers: Modifiers) {
    h.event(Event::PointerMoved(at));
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::MouseWheel {
        source: egui::MouseWheelSource::Unknown,
        unit: MouseWheelUnit::Point,
        delta,
        phase: TouchPhase::Move,
        modifiers,
    });
    settle_wheel(h);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

/// Presses `button` at `from`, moves to each of `to` a frame apiece, releases at the last; each frame's response.
fn drag(h: &mut Harness<'_, State>, button: PointerButton, from: Pos2, to: &[Pos2]) -> Vec<TimelineResponse> {
    drag_with(h, (button, Modifiers::NONE), from, to)
}

/// [drag] with `modifiers` held from the press to the release.
fn drag_with(
    h: &mut Harness<'_, State>,
    (button, modifiers): (PointerButton, Modifiers),
    from: Pos2,
    to: &[Pos2],
) -> Vec<TimelineResponse> {
    let press = |pos, pressed| Event::PointerButton { pos, button, pressed, modifiers };
    h.state_mut().responses.clear();
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::PointerMoved(from));
    h.event(press(from, true));
    h.step();
    let mut last = from;
    for &p in to {
        h.event(Event::PointerMoved(p));
        h.step();
        last = p;
    }
    h.event(press(last, false));
    h.step();
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    core::mem::take(&mut h.state_mut().responses)
}

/// Where the ruler is, along the middle of the lanes: the first point up from the lanes the window calls the ruler.
fn ruler_at(h: &mut Harness<'_, State>, lane: Rect) -> Pos2 {
    for dy in 1..200 {
        let p = pos2(lane.center().x, lane.top() - dy as f32);
        h.event(Event::PointerMoved(p));
        h.step();
        let hover = h.state().responses.last().and_then(|r| r.window.hover);
        if matches!(hover, Some(Hit::Ruler(_))) {
            return pos2(p.x, p.y - 4.0);
        }
    }
    panic!("no ruler above the lanes");
}

/// The cursor's tick under `x` of a lane, by a click there.
fn tick_at_x(h: &mut Harness<'_, State>, lane: Rect, x: f32) -> i64 {
    drag(h, PointerButton::Primary, pos2(x, lane.center().y), &[]);
    cursor_ns(h).expect("a click puts the cursor")
}

#[test]
fn the_wheel_scrolls_the_lanes_and_sideways_scrolls_time() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let before = shown(&h);
    let first = before.first().copied().expect("lanes on screen");
    let t0 = start_s(&h);
    wheel(&mut h, first.1.center(), vec2(0.0, -60.0), Modifiers::NONE);
    let after = shown(&h);
    assert_ne!(after.first(), before.first(), "the wheel turned down scrolls the lanes up: {before:?} → {after:?}");
    assert_eq!(start_s(&h), t0, "the wheel alone leaves time");
    let lane = after.first().map(|x| x.1).expect("lanes on screen");
    wheel(&mut h, lane.center(), vec2(-60.0, 0.0), Modifiers::NONE);
    let t1 = start_s(&h);
    assert!(t1 > t0, "the wheel sideways scrolls time: {t1} after {t0}");
    assert_eq!(shown(&h).first(), after.first(), "and leaves the lanes");
    wheel(&mut h, lane.center(), vec2(0.0, 60.0), Modifiers::NONE);
    assert_eq!(shown(&h).first(), before.first(), "the wheel turned up brings the first lane back");
    let head = pos2(lane.left() - 40.0, lane.center().y);
    wheel(&mut h, head, vec2(0.0, -60.0), Modifiers::NONE);
    assert!(matches!(h.state().responses.last().and_then(|r| r.window.hover), Some(Hit::Head(_))), "over a head");
    assert_ne!(shown(&h).first(), before.first(), "the wheel over the heads scrolls the lanes too");
}

/// `Timeline::scroll_to_start` brings the first lane back to the top, or the left with time down, where the wheel
/// scrolled it away (TL-210).
#[test]
fn scroll_to_start_brings_the_first_lane_back() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, at) = wheeled(o);
        let before = shown(&h).first().copied();
        let delta = if o == Orientation::Horizontal {
            vec2(0.0, -60.0)
        } else {
            vec2(-60.0, 0.0)
        };
        wheel(&mut h, at, delta, Modifiers::NONE);
        assert_ne!(shown(&h).first().copied(), before, "{o:?}: the wheel scrolled the lanes");
        h.state_mut().timeline.as_mut().expect("timeline").scroll_to_start();
        h.run();
        assert_eq!(shown(&h).first().copied(), before, "{o:?}: the first lane back where it started");
    }
}

/// `Timeline::scroll_lanes` scrolls the lanes across as the wheel does, and leaves time (TL-251).
#[test]
fn scroll_lanes_moves_the_lanes_and_leaves_time() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, _) = wheeled(o);
        let (t0, e0) = (start_s(&h), first_edge(&h, o));
        h.state_mut().timeline.as_mut().expect("timeline").scroll_lanes(30.0);
        h.run();
        assert!((e0 - first_edge(&h, o) - 30.0).abs() < 0.5, "{o:?}: 30 points on: {e0} → {}", first_edge(&h, o));
        assert_eq!(start_s(&h), t0, "{o:?}: time stays");
        h.state_mut().timeline.as_mut().expect("timeline").scroll_lanes(-1000.0);
        h.run();
        assert_eq!(first_edge(&h, o), e0, "{o:?}: back no further than the first lane");
    }
}

/// Points the first lane on screen sits from the window's top, or left with time down.
fn first_edge(h: &Harness<'_, State>, o: Orientation) -> f32 {
    let r = shown(h).first().map(|x| x.1).expect("lanes on screen");
    if o == Orientation::Horizontal { r.top() } else { r.left() }
}

/// A window in `o` with lanes past its far edge, and the middle of its first lane.
fn wheeled(o: Orientation) -> (Harness<'static, State>, Pos2) {
    let size = if o == Orientation::Horizontal { SIZE } else { [SIZE[1], SIZE[0]] };
    let h = harness(o, size);
    let at = shown(&h).first().map(|x| x.1.center()).expect("lanes on screen");
    (h, at)
}

/// A turn of 4 points along the lanes' stack (up and down with time across) or along time. Small enough that egui does
/// not smooth it.
fn turn(o: Orientation, along_time: bool) -> Vec2 {
    if along_time == (o == Orientation::Horizontal) {
        vec2(-4.0, 0.0)
    } else {
        vec2(0.0, -4.0)
    }
}

/// What one wheel event did: seconds of time and points of lanes scrolled.
fn scrolled(h: &mut Harness<'_, State>, o: Orientation, at: Pos2, delta: Vec2, modifiers: Modifiers) -> (f64, f32) {
    let (t, e) = (start_s(h), first_edge(h, o));
    wheel(h, at, delta, modifiers);
    (start_s(h) - t, e - first_edge(h, o))
}

#[test]
fn shift_turns_either_wheel_along_time() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, at) = wheeled(o);
        let (plain, _) = scrolled(&mut h, o, at, turn(o, true), Modifiers::NONE);
        assert!(plain > 0.0, "{o:?}: the wheel along time pans: {plain}");
        for along_time in [false, true] {
            let (t, lanes) = scrolled(&mut h, o, at, turn(o, along_time), Modifiers::SHIFT);
            assert_eq!(lanes, 0.0, "{o:?} {along_time}: Shift leaves the lanes");
            assert!((t / plain - 1.0).abs() < 0.01, "{o:?} {along_time}: Shift pans as far: {t} for {plain}");
        }
    }
}

#[test]
fn a_diagonal_trackpad_scroll_moves_time_and_the_lanes_together() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, at) = wheeled(o);
        let (plain_t, _) = scrolled(&mut h, o, at, turn(o, true), Modifiers::NONE);
        let (_, plain_lanes) = scrolled(&mut h, o, at, turn(o, false), Modifiers::NONE);
        assert!(plain_t > 0.0 && plain_lanes > 0.0, "{o:?}: each axis alone moves its own");
        // two fingers moved down and right at once: both turns of 4 points in one event, unsmoothed
        let (t, lanes) = scrolled(&mut h, o, at, turn(o, true) + turn(o, false), Modifiers::NONE);
        assert!((t / plain_t - 1.0).abs() < 0.01, "{o:?}: time pans as far as alone: {t} for {plain_t}");
        assert!(
            (lanes - plain_lanes).abs() < 0.5,
            "{o:?}: the lanes scroll as far as alone: {lanes} for {plain_lanes}"
        );
        // a steeper one: the smaller component still moves its axis
        let (t, lanes) = scrolled(&mut h, o, at, turn(o, true) * 0.5 + turn(o, false), Modifiers::NONE);
        assert!((t / plain_t - 0.5).abs() < 0.01, "{o:?}: half a turn along time: {t} for {plain_t}");
        assert!((lanes - plain_lanes).abs() < 0.5, "{o:?}: and a whole one across: {lanes} for {plain_lanes}");
        // egui folds a wheel with Alt held onto one axis; the fast key keeps both
        let (t, lanes) = scrolled(&mut h, o, at, turn(o, true) * 0.5 + turn(o, false), Modifiers::ALT);
        assert!((t / plain_t - 2.5).abs() < 0.01, "{o:?}: Alt, time five times as far: {t} for {plain_t}");
        assert!((lanes - 5.0 * plain_lanes).abs() < 0.5, "{o:?}: Alt, the lanes too: {lanes} for {plain_lanes}");
        // the along key: time the larger way only
        let (t, lanes) = scrolled(&mut h, o, at, turn(o, true) * 0.5 + turn(o, false), Modifiers::SHIFT);
        assert_eq!(lanes, 0.0, "{o:?}: Shift leaves the lanes");
        assert!((t / plain_t - 1.0).abs() < 0.01, "{o:?}: Shift pans by the larger way: {t} for {plain_t}");
    }
}

#[test]
fn under_resolve_s_preset_a_diagonal_scroll_with_shift_moves_both_five_times_as_far() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, at) = mapped(o, WheelPreset::Resolve);
        let (plain_t, _) = scrolled(&mut h, o, at, turn(o, true), Modifiers::NONE);
        let (_, plain_lanes) = scrolled(&mut h, o, at, turn(o, false), Modifiers::NONE);
        // egui folds a wheel with Shift held onto x
        let (t, lanes) = scrolled(&mut h, o, at, turn(o, true) + turn(o, false) * 0.5, Modifiers::SHIFT);
        assert!((t / plain_t - 5.0).abs() < 0.01, "{o:?}: time five times as far: {t} for {plain_t}");
        assert!((lanes - 2.5 * plain_lanes).abs() < 0.5, "{o:?}: the lanes too: {lanes} for {plain_lanes}");
    }
}

#[test]
fn alt_keeps_the_wheels_axis_and_moves_five_times_as_far() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, at) = wheeled(o);
        let (_, plain) = scrolled(&mut h, o, at, turn(o, false), Modifiers::NONE);
        let (t, fast) = scrolled(&mut h, o, at, turn(o, false), Modifiers::ALT);
        assert_eq!(t, 0.0, "{o:?}: Alt keeps the wheel across, leaving time");
        assert!(plain > 0.0 && (fast - 5.0 * plain).abs() < 0.5, "{o:?}: lanes {plain} then {fast}");
        let (plain, _) = scrolled(&mut h, o, at, turn(o, true), Modifiers::NONE);
        let (fast, lanes) = scrolled(&mut h, o, at, turn(o, true), Modifiers::ALT);
        assert_eq!(lanes, 0.0, "{o:?}: Alt keeps the wheel along time, leaving the lanes");
        assert!(plain > 0.0 && (fast / plain - 5.0).abs() < 0.01, "{o:?}: time {plain} then {fast}");
    }
}

#[test]
fn alt_shift_turns_either_wheel_along_time_five_times_as_far() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, at) = wheeled(o);
        let (plain, _) = scrolled(&mut h, o, at, turn(o, true), Modifiers::NONE);
        for along_time in [false, true] {
            let (t, lanes) = scrolled(&mut h, o, at, turn(o, along_time), Modifiers::ALT | Modifiers::SHIFT);
            assert_eq!(lanes, 0.0, "{o:?} {along_time}: the lanes stay");
            assert!(plain > 0.0 && (t / plain - 5.0).abs() < 0.01, "{o:?} {along_time}: {t} for {plain}");
        }
    }
}

#[test]
fn ctrl_wheel_zooms_and_scrolls_nothing() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, at) = wheeled(o);
        let (span, edge) = (span_s(&h), first_edge(&h, o));
        wheel(&mut h, at, vec2(0.0, 60.0), Modifiers::COMMAND);
        assert!(span_s(&h) < span, "{o:?}: the wheel up zooms in: {} from {span}", span_s(&h));
        assert_eq!(first_edge(&h, o), edge, "{o:?}: and leaves the lanes");
    }
}

/// [wheeled] with the host's wheel preset `preset` (IX-23).
fn mapped(o: Orientation, preset: WheelPreset) -> (Harness<'static, State>, Pos2) {
    let (mut h, at) = wheeled(o);
    set_input_map(&h.ctx, InputMap::preset(preset));
    h.step();
    (h, at)
}

#[test]
fn under_resolve_s_preset_ctrl_scrolls_time_alt_zooms_and_shift_goes_faster() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let (mut h, at) = mapped(o, WheelPreset::Resolve);
        let (plain_t, _) = scrolled(&mut h, o, at, turn(o, true), Modifiers::NONE);
        let (_, plain_lanes) = scrolled(&mut h, o, at, turn(o, false), Modifiers::NONE);
        assert!(plain_t > 0.0 && plain_lanes > 0.0, "{o:?}: the wheel alone keeps its axis");
        for along_time in [false, true] {
            let span = span_s(&h);
            let (t, lanes) = scrolled(&mut h, o, at, turn(o, along_time), Modifiers::COMMAND);
            assert_eq!((lanes, span_s(&h)), (0.0, span), "{o:?} {along_time}: Ctrl neither moves lanes nor zooms");
            assert!((t / plain_t - 1.0).abs() < 0.01, "{o:?} {along_time}: Ctrl scrolls time: {t} for {plain_t}");
            let (t, lanes) = scrolled(&mut h, o, at, turn(o, along_time), Modifiers::COMMAND | Modifiers::SHIFT);
            assert_eq!(lanes, 0.0, "{o:?} {along_time}");
            assert!((t / plain_t - 5.0).abs() < 0.01, "{o:?} {along_time}: Ctrl+Shift five times as far: {t}");
        }
        let (t, lanes) = scrolled(&mut h, o, at, turn(o, false), Modifiers::SHIFT);
        assert_eq!(t, 0.0, "{o:?}: Shift keeps the wheel across");
        assert!((lanes - 5.0 * plain_lanes).abs() < 0.5, "{o:?}: lanes {plain_lanes} then {lanes}");
        let (span, edge) = (span_s(&h), first_edge(&h, o));
        wheel(&mut h, at, vec2(0.0, 60.0), Modifiers::ALT);
        assert!(span_s(&h) < span, "{o:?}: Alt and the wheel up zoom in: {} from {span}", span_s(&h));
        assert_eq!(first_edge(&h, o), edge, "{o:?}: and leave the lanes");
        let span = span_s(&h);
        h.event(Event::PointerMoved(at));
        h.event(Event::Zoom(1.5));
        h.step();
        assert!(span_s(&h) < span, "{o:?}: a pinch still zooms");
    }
}

/// A wheel event of phase `phase` over `at`, `modifiers` held, and enough frames for it to arrive whole.
fn wheel_phase(h: &mut Harness<'_, State>, at: Pos2, (delta, phase): (Vec2, TouchPhase), modifiers: Modifiers) {
    h.event(Event::PointerMoved(at));
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::MouseWheel {
        source: egui::MouseWheelSource::Unknown,
        unit: MouseWheelUnit::Point,
        delta,
        phase,
        modifiers,
    });
    settle_wheel(h);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

/// A mouse wheel whose first event came as a touch's start, as winit reports a high-resolution wheel's part notch on
/// Wayland, never ends as a touch does. egui keeps every key held during such a touch until it ends, so one turn with
/// the zoom key left the plain wheel zooming over the lanes until a touchpad scroll ended the touch. Each turn does
/// what its own keys say.
#[test]
fn a_wheel_touch_that_never_ends_keeps_no_key_held_once() {
    for preset in [WheelPreset::Resolve, WheelPreset::default()] {
        let o = Orientation::Horizontal;
        let (mut h, at) = mapped(o, preset);
        let zoom = eventfull_timeline::input::modifiers(InputMap::preset(preset).wheel.zoom());
        wheel_phase(&mut h, at, (vec2(0.0, -2.0), TouchPhase::Start), Modifiers::NONE);
        let span = span_s(&h);
        wheel_phase(&mut h, at, (vec2(0.0, 60.0), TouchPhase::Move), zoom);
        assert!(span_s(&h) < span, "{preset:?}: the zoom key and the wheel up zoom in: {} from {span}", span_s(&h));
        let (span, edge) = (span_s(&h), first_edge(&h, o));
        wheel_phase(&mut h, at, (vec2(0.0, -40.0), TouchPhase::Move), Modifiers::NONE);
        assert_eq!(span_s(&h), span, "{preset:?}: the plain wheel after it leaves time's zoom alone");
        assert!(first_edge(&h, o) < edge, "{preset:?}: and scrolls the lanes: {} from {edge}", first_edge(&h, o));
    }
}

#[test]
fn a_host_that_goes_back_to_eventfull_s_preset_has_ctrl_zoom_again() {
    let o = Orientation::Horizontal;
    let (mut h, at) = mapped(o, WheelPreset::Resolve);
    set_input_map(&h.ctx, InputMap::default());
    h.step();
    let span = span_s(&h);
    wheel(&mut h, at, vec2(0.0, 60.0), Modifiers::COMMAND);
    assert!(span_s(&h) < span, "Ctrl zooms");
    let (span, t) = (span_s(&h), start_s(&h));
    wheel(&mut h, at, vec2(0.0, -4.0), Modifiers::SHIFT);
    assert!(span_s(&h) == span && start_s(&h) > t, "Shift scrolls time");
}

#[test]
fn wheel_keys_bound_by_hand_zoom_scroll_and_hurry_as_bound() {
    let o = Orientation::Horizontal;
    let (mut h, at) = wheeled(o);
    let keys = WheelKeys::new(WheelKey::Shift, WheelKey::Alt, WheelKey::Command).expect("three keys apart");
    set_input_map(&h.ctx, InputMap { wheel: keys, ..InputMap::default() });
    h.step();
    let (span, edge) = (span_s(&h), first_edge(&h, o));
    wheel(&mut h, at, vec2(0.0, 60.0), Modifiers::SHIFT);
    assert!(span_s(&h) < span, "Shift and the wheel up zoom in: {} from {span}", span_s(&h));
    assert_eq!(first_edge(&h, o), edge, "and leave the lanes");
    let span = span_s(&h);
    let (plain_t, _) = scrolled(&mut h, o, at, turn(o, true), Modifiers::NONE);
    let (t, lanes) = scrolled(&mut h, o, at, turn(o, false), Modifiers::ALT);
    assert_eq!((lanes, span_s(&h)), (0.0, span), "Alt neither moves lanes nor zooms");
    assert!((t / plain_t - 1.0).abs() < 0.01, "Alt scrolls time: {t} for {plain_t}");
    let (t, _) = scrolled(&mut h, o, at, turn(o, true), Modifiers::COMMAND);
    assert!((t / plain_t - 5.0).abs() < 0.01, "Ctrl five times as far: {t}");
}

#[test]
fn a_smoothed_wheel_keeps_its_modifiers_after_their_release() {
    // a notch egui spreads over frames, Shift let go right after it
    let o = Orientation::Vertical;
    let (mut h, at) = wheeled(o);
    let edge = first_edge(&h, o);
    let t = start_s(&h);
    h.event(Event::PointerMoved(at));
    h.event(Event::ModifiersChanged(Modifiers::SHIFT));
    h.event(Event::MouseWheel {
        source: egui::MouseWheelSource::Unknown,
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, -60.0),
        phase: TouchPhase::Move,
        modifiers: Modifiers::SHIFT,
    });
    h.step();
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    settle_wheel(&mut h);
    assert!(start_s(&h) > t, "time panned");
    assert_eq!(first_edge(&h, o), edge, "and the tail left the lane columns");
}

#[test]
fn time_running_down_the_wheel_scrolls_time_and_sideways_scrolls_the_lane_columns() {
    // the window turned: its lane columns run off its width as the rows run off the turned window's height
    let mut h = harness(Orientation::Vertical, [SIZE[1], SIZE[0]]);
    let before = shown(&h);
    let first = before.first().copied().expect("lanes on screen");
    let lefts = |h: &Harness<'_, State>| shown(h).iter().map(|x| x.1.left()).collect::<Vec<_>>();
    let x0 = lefts(&h);
    let t0 = start_s(&h);
    wheel(&mut h, first.1.center(), vec2(0.0, -60.0), Modifiers::NONE);
    let t1 = start_s(&h);
    assert!(t1 > t0, "the wheel turned down scrolls time down, to later: {t1} after {t0}");
    assert_eq!(lefts(&h), x0, "and leaves the lane columns");
    let lane = shown(&h).first().map(|x| x.1).expect("lanes on screen");
    wheel(&mut h, lane.center(), vec2(-60.0, 0.0), Modifiers::NONE);
    assert_eq!(start_s(&h), t1, "the wheel sideways leaves time");
    assert_ne!(lefts(&h), x0, "and scrolls the lane columns across: {x0:?} → {:?}", lefts(&h));
}

#[test]
fn a_drag_on_the_ruler_or_a_ctrl_drag_on_the_lanes_moves_the_cursor_and_the_player_hears() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let lane = shown(&h).first().map(|x| x.1).expect("lanes on screen");
    let x = |f: f32| lane.left() + lane.width() * f;
    let at_quarter = tick_at_x(&mut h, lane, x(0.25));
    let at_half = tick_at_x(&mut h, lane, x(0.5));
    let at_three = tick_at_x(&mut h, lane, x(0.75));
    h.state_mut().view.set_cursor(None);
    let ruler = ruler_at(&mut h, lane);
    let t0 = start_s(&h);
    let frames = drag(
        &mut h,
        PointerButton::Primary,
        pos2(x(0.2), ruler.y),
        &[pos2(x(0.5), ruler.y), pos2(x(0.75), ruler.y)],
    );
    assert_eq!(cursor_ns(&h), Some(at_three), "the cursor ends under the pointer");
    assert_eq!(start_s(&h), t0, "a drag on the ruler leaves the window");
    let moves: Vec<_> = frames.iter().filter_map(|r| r.cursor_moved).collect();
    assert!(moves.iter().any(|m| m.to == Some(Tick(at_half))), "the cursor passed the middle: {moves:?}");
    assert!(
        moves.iter().all(|m| m.by == CursorBy::Pointer),
        "each move is the pointer's, for the player to seek: {moves:?}"
    );
    let over_lane = [pos2(x(0.4), lane.center().y), pos2(x(0.25), lane.center().y)];
    drag_with(&mut h, (PointerButton::Primary, Modifiers::COMMAND), pos2(x(0.6), lane.center().y), &over_lane);
    assert_eq!(cursor_ns(&h), Some(at_quarter), "a Ctrl-drag over the lanes scrubs too");
    assert_eq!(start_s(&h), t0, "and leaves the window");
    drag(&mut h, PointerButton::Primary, pos2(x(0.6), lane.center().y), &over_lane);
    assert_eq!(cursor_ns(&h), Some(at_quarter), "a plain drag over the lanes selects instead");
    let range = h.state().view.selection().range().expect("a range");
    assert_eq!(range.start(), Tick(at_quarter), "from where it ends");
    drag(&mut h, PointerButton::Primary, pos2(x(0.9), ruler.y), &[]);
    assert!(cursor_ns(&h) > Some(at_three), "a click on the ruler puts the cursor");
}

#[test]
fn the_cursor_line_grabs_with_a_resize_pointer_and_does_not_jump() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let lane = shown(&h).first().map(|x| x.1).expect("lanes on screen");
    let x = |f: f32| lane.left() + lane.width() * f;
    let at_three = tick_at_x(&mut h, lane, x(0.75));
    let at_half = tick_at_x(&mut h, lane, x(0.5));
    let line = pos2(x(0.5) + 3.0, lane.center().y);
    h.event(Event::PointerMoved(line));
    h.step();
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::ResizeHorizontal, "the line's grab margin");
    h.event(Event::PointerMoved(pos2(x(0.3), lane.center().y)));
    h.step();
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::Default, "away from the line");
    let frames = drag(&mut h, PointerButton::Primary, line, &[]);
    assert!(frames.iter().any(|r| r.click.is_some()), "a click on the line still reaches the lane");
    h.state_mut().view.set_cursor(Some(Tick(at_half)));
    h.step();
    drag(&mut h, PointerButton::Primary, line, &[pos2(x(0.6), line.y), pos2(x(0.75) + 3.0, line.y)]);
    assert_eq!(cursor_ns(&h), Some(at_three), "grabbed 3 points off, the line keeps that distance");
}

#[test]
fn a_middle_drag_pans_and_a_right_drag_still_zooms() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let lane = shown(&h).first().map(|x| x.1).expect("lanes on screen");
    let (t0, span) = (start_s(&h), h.state().view.window().span().get());
    drag(&mut h, PointerButton::Middle, lane.center(), &[lane.center() - vec2(100.0, 0.0)]);
    assert!(start_s(&h) > t0, "dragged towards earlier, the window shows later time: {} after {t0}", start_s(&h));
    assert_eq!(cursor_ns(&h), None, "a pan leaves the cursor");
    drag(&mut h, PointerButton::Secondary, lane.center(), &[lane.center() + vec2(100.0, 0.0)]);
    assert!(h.state().view.window().span().get() < span * 0.9, "a right-drag towards later time zooms in");
}

#[test]
fn the_lanes_chip_scrolls_a_page_and_says_so_on_hover() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let all = tracks(&h);
    let last = *all.last().expect("tracks");
    assert!(shown(&h).iter().all(|(t, _)| *t != last), "the last lane starts past the bottom edge");
    let chip = h.get_by_label_contains(" lanes ⌄").rect();
    h.hover_at(chip.center());
    h.step();
    h.step();
    assert_eq!(
        h.output().platform_output.cursor_icon,
        egui::CursorIcon::PointingHand,
        "the chip shows it is a button"
    );
    for _ in 0..40 {
        h.step();
    }
    assert!(
        h.query_by_label_contains("lanes past the bottom edge come in").is_some(),
        "its tooltip says what it does"
    );
    let before = shown(&h);
    h.get_by_label_contains(" lanes ⌄").click();
    h.step();
    h.step();
    let after = shown(&h);
    assert_ne!(after.first().map(|x| x.0), before.first().map(|x| x.0), "a page on: {before:?} → {after:?}");
    let cut = before.iter().find(|(_, r)| r.bottom() > chip.bottom() + 4.0).map(|x| x.0);
    if let Some(cut) = cut {
        assert_eq!(after.first().map(|x| x.0), Some(cut), "the lane the edge cut comes first");
    }
    for _ in 0..all.len() {
        if let Some(c) = h.query_by_label_contains(" lanes ⌄") {
            c.click();
            h.step();
            h.step();
        }
    }
    assert!(h.query_by_label_contains(" lanes ⌄").is_none(), "at the end no chip");
    assert!(shown(&h).iter().any(|(t, _)| *t == last), "the last lane is in");
}

#[test]
fn the_near_chip_brings_back_the_lanes_scrolled_past() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let first = shown(&h).first().map(|x| x.0).expect("lanes on screen");
    assert!(h.query_by_label_contains(" lanes ⌃").is_none(), "at the start nothing is scrolled past");
    for _ in 0..tracks(&h).len() {
        if let Some(c) = h.query_by_label_contains(" lanes ⌄") {
            c.click();
            h.step();
            h.step();
        }
    }
    assert!(shown(&h).iter().all(|(t, _)| *t != first), "the first lane is scrolled past");
    let chip = h.get_by_label_contains(" lanes ⌃");
    assert!(chip.rect().top() < shown(&h)[0].1.bottom(), "the chip sits at the top edge");
    let at = chip.rect().center();
    // a pointer that moves within 0.1 s of a click opens no tooltip
    h.run_steps(8);
    h.hover_at(at);
    for _ in 0..40 {
        h.step();
    }
    assert!(
        h.query_by_label_contains("lanes past the top edge come back").is_some(),
        "its tooltip says what it does"
    );
    for _ in 0..tracks(&h).len() {
        if let Some(c) = h.query_by_label_contains(" lanes ⌃") {
            c.click();
            h.step();
            h.step();
        }
    }
    assert!(h.query_by_label_contains(" lanes ⌃").is_none(), "back at the start no chip");
    assert_eq!(shown(&h).first().map(|x| x.0), Some(first), "the first lane is in again");
}

#[test]
fn the_near_chip_brings_columns_back_with_time_down() {
    let mut h = harness(Orientation::Vertical, [520.0, 600.0]);
    let before = shown(&h);
    h.get_by_label_contains(" lanes ›").click();
    h.step();
    h.step();
    h.get_by_label_contains("‹ +").click();
    h.step();
    h.step();
    assert_eq!(shown(&h).first().map(|x| x.0), before.first().map(|x| x.0), "the first column is back: {before:?}");
}

#[test]
fn the_lanes_chip_scrolls_columns_in_with_time_down() {
    let mut h = harness(Orientation::Vertical, [520.0, 600.0]);
    let before = shown(&h);
    h.get_by_label_contains(" lanes ›").click();
    h.step();
    h.step();
    assert_ne!(shown(&h).first().map(|x| x.0), before.first().map(|x| x.0), "columns came in: {before:?}");
}

#[test]
fn the_scroll_bar_takes_a_drag() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let before = shown(&h);
    let bar = h.get_by_label("lanes scroll bar").rect();
    let from = pos2(bar.center().x, bar.top() + 6.0);
    drag(&mut h, PointerButton::Primary, from, &[from + vec2(0.0, 40.0), from + vec2(0.0, bar.height())]);
    let after = shown(&h);
    let last = *tracks(&h).last().expect("tracks");
    assert_ne!(after.first(), before.first(), "the lanes moved up");
    assert!(after.iter().any(|(t, _)| *t == last), "dragged to the end, the last lane is in: {after:?}");
}

/// The time from the window's start to its cursor, as a fraction of its span.
fn cursor_place(h: &Harness<'_, State>) -> f64 {
    let v = &h.state().view;
    let w = v.window();
    let s = w.offset_of(v.clock(), v.cursor().expect("a cursor")).expect("on the clock");
    (s - w.start()).get() / w.span().get()
}

#[test]
fn the_width_button_lists_standard_widths_and_zooms_about_the_cursor() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    h.state_mut().view.set_cursor(Some(Tick(1_000_000_000)));
    h.step();
    let button = h.get_by_label_contains(eventfull_timeline::window::WIDTH_LABEL);
    assert!(button.accesskit_node().label().is_some_and(|l| l.contains("4.00 s")), "it shows the window's width");
    let before = cursor_place(&h);
    button.click();
    h.step();
    h.step();
    assert!(h.query_by_label("1 week").is_some(), "the menu lists the standard widths");
    h.get_by_label("10 ms").click();
    h.step();
    h.step();
    let span = h.state().view.window().span().get();
    assert!(h.state().view.gliding() && span < 4.0 && span > 0.01, "the pick glides (TL-60): {span}");
    crate::glided(&mut h, |s| &s.view);
    let span = h.state().view.window().span().get();
    assert!((span - 0.01).abs() < 1e-12, "the window is 10 ms wide: {span}");
    assert!((cursor_place(&h) - before).abs() < 1e-6, "the cursor stays where it was on screen");
    assert!(h.query_by_label("1 week").is_none(), "a pick closes the menu");
    assert!(
        h.get_by_label_contains(eventfull_timeline::window::WIDTH_LABEL)
            .accesskit_node()
            .label()
            .is_some_and(|l| l.contains("10.00 ms")),
        "the button shows the new width"
    );
}

/// TL-139: the width button, the tools and the chip beside it keep their place while the window zooms through every
/// unit, and the chip its width while its count grows.
#[test]
fn a_zoom_moves_no_control_of_the_bar() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let range = TickSpan::new(Tick(0), Tick(1_000_000_000)).expect("a span");
    h.state_mut().view.select(eventfull_view::Selection::range_only(range));
    let mut first = None;
    for span in [4.0, 0.9, 0.0112, 1.1e-3, 9.99e-4, 1.2e-5, 2e-6, 95.0, 4000.0] {
        let clock = h.state().view.clock().key();
        let window = Window::new(AxisAnchor::new(clock, Tick(0)), FloatSecs::of(0.0), FloatSecs::of(span)).expect("a window");
        h.state_mut().view.set_window(window).expect("the view shows it");
        h.run_steps(2);
        let tool = format!(
            "{} {}",
            eventfull_timeline::window::tools::TOOL_LABEL,
            eventfull_view::shape::SelectTool::Range.title()
        );
        let at = [
            h.get_by_label_contains(eventfull_timeline::window::WIDTH_LABEL).rect(),
            h.get_by_label(&tool).rect(),
            h.get_by_label_contains("selected: ").rect(),
        ];
        assert_eq!(*first.get_or_insert(at), at, "a window {span} s wide");
    }
}

/// The window as a jump of `jump` leaves it at once, with no glide.
fn at_once(view: &ViewState, jump: impl FnOnce(&mut ViewState)) -> Window {
    let mut v = view.clone();
    v.set_glide_length(core::time::Duration::ZERO);
    jump(&mut v);
    v.window()
}

/// TL-139: Fit all, first in the width menu, glides to the whole span of the data, past the end of the frame's run.
#[test]
fn fit_all_in_the_width_menu_glides_to_all_the_data() {
    // tall enough for the whole menu over the bar
    let mut h = harness(Orientation::Horizontal, [1000.0, 700.0]);
    let clock = h.state().view.clock().key();
    let narrow = Window::new(AxisAnchor::new(clock, Tick(0)), FloatSecs::of(2.0), FloatSecs::of(0.5)).expect("a window");
    h.state_mut().view.set_window(narrow).expect("a window");
    h.step();
    h.get_by_label_contains(eventfull_timeline::window::WIDTH_LABEL).click();
    h.step();
    h.step();
    let fit = h.get_by_label(eventfull_timeline::window::FIT_ALL_LABEL);
    assert!(fit.rect().top() < h.get_by_label("1 µs").rect().top(), "Fit all comes first");
    let data = crate::folds::sampled(&h.state().sample);
    let want = at_once(&h.state().view, |v| v.fit(data).expect("fits"));
    assert!(!fit.accesskit_node().is_disabled(), "on with data");
    fit.click();
    h.step();
    h.step();
    assert!(h.state().view.gliding(), "it glides: {:?}", h.state().view.window());
    crate::glided(&mut h, |s| &s.view);
    assert_eq!(h.state().view.window(), want, "all the data with the fit's margin");
    let visible = h.state().view.visible().expect("ticks");
    assert!(visible.start() <= data.start() && visible.end() >= data.end(), "all of it: {visible:?}");
}

/// TL-60: a reveal from the API glides over frames and ends on the window it would show at once.
#[test]
fn a_reveal_glides_over_frames_and_lands_on_the_span() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let far = TickSpan::new(Tick(8_000_000_000), Tick(8_100_000_000)).expect("a span");
    let want = at_once(&h.state().view, |v| v.reveal(far).expect("reveals"));
    let before = h.state().view.window();
    h.state_mut().view.reveal(far).expect("reveals");
    assert_eq!(h.state().view.cursor(), Some(far.start()), "the cursor moves at once");
    h.step();
    let first = h.state().view.window();
    assert!(h.state().view.gliding() && first != before && first != want, "one frame in: under way, {first:?}");
    crate::glided(&mut h, |s| &s.view);
    assert_eq!(h.state().view.window(), want, "lands where the reveal shows at once");
}

/// TL-60: with the theme's glide at 0 a width pick and a reveal jump at once.
#[test]
fn with_no_glide_jumps_land_at_once() {
    let mut theme = Theme::of(eventfull_timeline::theme::Mode::Light);
    theme.motion.glide = core::time::Duration::ZERO;
    let mut h = themed(Orientation::Horizontal, SIZE, TITLE, &theme);
    h.get_by_label_contains(eventfull_timeline::window::WIDTH_LABEL).click();
    h.step();
    h.step();
    h.get_by_label("10 ms").click();
    h.step();
    assert!(!h.state().view.gliding(), "no glide");
    let span = h.state().view.window().span().get();
    assert!((span - 0.01).abs() < 1e-12, "10 ms wide in the frame of the click: {span}");
    let far = TickSpan::new(Tick(8_000_000_000), Tick(8_000_000_100)).expect("a span");
    let want = at_once(&h.state().view, |v| v.reveal(far).expect("reveals"));
    h.state_mut().view.reveal(far).expect("reveals");
    assert!(!h.state().view.gliding(), "no glide");
    assert_eq!(h.state().view.window(), want, "revealed at once");
}

#[test]
fn a_width_the_view_does_not_show_is_listed_disabled_with_the_reason() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let settings = eventfull_view::ViewSettings::new(FloatSecs::of(1e-3), None, 2.0, 0.05).expect("settings");
    h.state_mut().view.set_settings(settings).expect("the view takes them");
    h.step();
    h.get_by_label_contains(eventfull_timeline::window::WIDTH_LABEL).click();
    h.step();
    h.step();
    let item = h.get_by_label("100 µs");
    assert!(item.accesskit_node().is_disabled(), "shorter than the shortest width");
    assert!(!h.get_by_label("1 ms").accesskit_node().is_disabled(), "the shortest width itself is offered");
    let at = item.rect().center();
    // a pointer that moves within 0.1 s of a click opens no tooltip
    h.run_steps(8);
    h.hover_at(at);
    for _ in 0..40 {
        h.step();
    }
    assert!(
        h.query_by_label_contains("Off: shorter than this view's shortest width, 1 ms").is_some(),
        "its tooltip says why"
    );
}

/// The overview strip's rect.
fn strip(h: &Harness<'_, State>) -> Rect {
    h.get_by_label(eventfull_timeline::window::OVERVIEW_LABEL).rect()
}

fn span_s(h: &Harness<'_, State>) -> f64 {
    h.state().view.window().span().get()
}

#[test]
fn the_overview_box_pans_on_a_drag_and_zooms_on_a_drag_of_either_end() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    // the run is 10 s, the window 0 to 4 s: the box covers the strip's first 40 %
    let run_s = RUN_NS as f64 / 1e9;
    let r = strip(&h);
    let at = |f: f32| pos2(r.left() + r.width() * f, r.center().y);
    let near = |a: f64, b: f64, what: &str| assert!((a - b).abs() < 0.05, "{what}: {a} against {b}");
    near(start_s(&h), 0.0, "starts at the run's start");
    drag(&mut h, PointerButton::Primary, at(0.2), &[at(0.25), at(0.3)]);
    near(start_s(&h), 0.1 * run_s, "a drag inside the box pans by the strip's tenth of the run");
    near(span_s(&h), 4.0, "and keeps the window's width");
    // the box now covers 10 % to 50 %
    drag(&mut h, PointerButton::Primary, at(0.5), &[at(0.6), at(0.7)]);
    near(start_s(&h), 1.0, "a drag of the end keeps the start");
    near(span_s(&h), 6.0, "and moves the end to the pointer");
    drag(&mut h, PointerButton::Primary, at(0.1), &[at(0.05), at(0.0)]);
    near(start_s(&h), 0.0, "a drag of the start moves the start");
    near(span_s(&h), 7.0, "and keeps the end");
    drag(&mut h, PointerButton::Primary, at(0.9), &[]);
    near(start_s(&h) + span_s(&h) / 2.0, 9.0, "a click beside the box centres the window there");
    assert_eq!(cursor_ns(&h), None, "the overview leaves the cursor");
}

#[test]
fn time_running_down_the_overview_box_drags_along_its_height() {
    let mut h = harness(Orientation::Vertical, [SIZE[1], SIZE[0]]);
    let r = strip(&h);
    assert!(r.height() > r.width(), "the strip runs down the right edge: {r:?}");
    let at = |f: f32| pos2(r.center().x, r.top() + r.height() * f);
    drag(&mut h, PointerButton::Primary, at(0.2), &[at(0.25), at(0.3)]);
    assert!((start_s(&h) - 1.0).abs() < 0.05, "a drag down the box pans to later: {}", start_s(&h));
}

/// Shows `span_s` seconds from `start_s`, at once.
fn show_window(h: &mut Harness<'_, State>, start_s: f64, span_s: f64) {
    let clock = h.state().view.clock().key();
    let window = Window::new(AxisAnchor::new(clock, Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("a window");
    h.state_mut().view.set_window(window).expect("the view takes it");
    h.step();
}

/// TL-21: a window past the run on both sides fills the strip, the run a lighter part with the ground beside it.
#[test]
fn the_overview_draws_the_run_inside_a_wider_window() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    // the run is 10 s: from a quarter to three quarters of the strip
    show_window(&mut h, -5.0, 20.0);
    let r = strip(&h);
    let img = h.render().expect("render");
    let c = Theme::of(eventfull_timeline::theme::Mode::Light).colors;
    let at = |f: f32| img.get_pixel((r.left() + r.width() * f) as u32, r.center().y as u32).0;
    let ground = c.outside.to_array();
    let run = c.surface.to_array();
    assert_ne!(ground, run, "the theme tells the two apart");
    assert_eq!([at(0.1), at(0.2), at(0.8), at(0.9)], [ground; 4], "beside the run");
    assert_eq!([at(0.3), at(0.5), at(0.7)], [run; 3], "the run");
    let top = |f: f32| img.get_pixel((r.left() + r.width() * f) as u32, r.top().ceil() as u32).0;
    assert_eq!([top(0.3), top(0.5), top(0.7)], [run; 3], "no line around the run");
    let edge = |x: f32| (-2..=2).any(|dx| img.get_pixel((x as i32 + dx) as u32, r.center().y as u32).0 == c.accent.to_array());
    // the frame runs past the picture on the right: that end is checked on the scale (`eventfull_view`, overview)
    assert!(edge(r.left() + 2.0), "the window's box starts with the strip");
}

/// TL-21: the strip's scale changes while a drag takes the window off the run; the drag keeps the one of its press.
#[test]
fn an_overview_drag_past_the_run_and_back_brings_the_window_back() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let r = strip(&h);
    let at = |f: f32| pos2(r.left() + r.width() * f, r.center().y);
    drag(&mut h, PointerButton::Primary, at(0.2), &[at(0.5), at(0.9), at(0.98)]);
    assert!((start_s(&h) - 7.8).abs() < 0.05, "the box follows the pointer past the run's end: {}", start_s(&h));
    show_window(&mut h, 0.0, 4.0);
    drag(&mut h, PointerButton::Primary, at(0.2), &[at(0.5), at(0.9), at(0.98), at(0.9), at(0.5), at(0.2)]);
    assert!(start_s(&h).abs() < 0.05, "back where it was pressed: {}", start_s(&h));
}

/// TL-21: a double click on the strip fits all the data, as Fit all in the width menu does.
#[test]
fn a_double_click_on_the_overview_fits_all_the_data() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    show_window(&mut h, -40_000.0, 97_200.0);
    let data = crate::folds::sampled(&h.state().sample);
    let want = at_once(&h.state().view, |v| v.fit(data).expect("fits"));
    let at = strip(&h).center();
    drag(&mut h, PointerButton::Primary, at, &[]);
    drag(&mut h, PointerButton::Primary, at, &[]);
    crate::glided(&mut h, |s| &s.view);
    assert_eq!(h.state().view.window(), want, "all the data with the fit's margin");
}

/// TL-21: a right click on the strip opens the width button's menu there, and moves nothing by itself.
#[test]
fn a_right_click_on_the_overview_opens_the_width_menu() {
    let mut h = harness(Orientation::Horizontal, [1000.0, 700.0]);
    let before = h.state().view.window();
    let r = strip(&h);
    let beside = pos2(r.left() + r.width() * 0.8, r.center().y);
    drag(&mut h, PointerButton::Secondary, beside, &[]);
    h.step();
    assert_eq!(h.state().view.window(), before, "the right click leaves the window");
    let all = h.get_by_label(eventfull_timeline::window::FIT_ALL_LABEL).rect();
    assert!(all.left() >= beside.x - 1.0 && all.top() >= beside.y - 1.0, "at the pointer: {all:?}");
    let want = at_once(&h.state().view, |v| v.set_span(FloatSecs::of(0.01)).expect("a width"));
    h.get_by_label("10 ms").click();
    h.step();
    h.step();
    crate::glided(&mut h, |s| &s.view);
    assert_eq!(h.state().view.window(), want, "the width picked");
    assert!(h.query_by_label(eventfull_timeline::window::FIT_ALL_LABEL).is_none(), "the menu closes on the pick");
}

/// Hovers `at` past the delay of a head's or button's tooltip.
fn rest_at(h: &mut Harness<'_, State>, at: Pos2) {
    h.hover_at(at);
    for _ in 0..=(eventfull_timeline::theme::TOOLTIP_DELAY.as_millis() / 16) {
        h.step();
    }
}

#[test]
fn the_head_cell_shows_the_projects_title() {
    let mut h = titled(Orientation::Horizontal, SIZE, "Session 3");
    let name = h.get_by_label("Session 3").rect();
    let switch = h.get_by_label("time across").rect();
    assert!(name.right() <= strip(&h).left(), "the title in the brand cell, left of the strip: {name:?}");
    assert!(switch.right() <= name.left(), "after the switch: {switch:?} {name:?}");
    assert!(h.query_by_label("eventfull").is_none(), "no fixed word in the title's place");
    rest_at(&mut h, name.center());
    assert_eq!(h.query_all_by_label("Session 3").count(), 1, "a whole title has no tooltip");
}

#[test]
fn an_untitled_window_shows_eventfull_in_its_head_cell() {
    let h = titled(Orientation::Horizontal, SIZE, "");
    let name = h.get_by_label("eventfull").rect();
    assert!(name.right() <= strip(&h).left(), "in the brand cell, left of the strip: {name:?}");
}

#[test]
fn the_name_shares_the_overviews_row_and_its_tooltip_shows_the_title() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let name = h.get_by_label(TITLE).rect();
    let switch = h.get_by_label("time across").rect();
    let r = strip(&h);
    assert!(
        name.top() >= r.top() - 1.0 && name.bottom() <= r.bottom() + 1.0,
        "the name on the overview's row: {name:?} {r:?}"
    );
    assert!(switch.top() >= r.top() - 1.0 && switch.bottom() <= r.bottom() + 1.0, "the switch too: {switch:?}");
    assert!(name.right() <= r.left(), "the name in the brand cell, left of the strip: {name:?}");
    assert!(switch.right() <= name.left(), "the switch first, before the name: {switch:?} {name:?}");
    // the harness's panel puts the timeline 8 points in
    assert!((r.top() - 8.0).abs() <= 1.0, "nothing above the overview's row: {r:?}");
    rest_at(&mut h, name.center());
    assert_eq!(h.query_all_by_label(TITLE).count(), 2, "the cut title shows whole in the name's tooltip");
}

#[test]
fn without_a_marker_the_ruler_sits_right_under_the_overview() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let r = strip(&h);
    h.event(Event::PointerMoved(pos2(r.center().x, r.bottom() + 4.0)));
    h.step();
    let hover = h.state().responses.last().and_then(|x| x.window.hover);
    assert!(matches!(hover, Some(Hit::Ruler(_))), "no marker lane between: {hover:?}");
}

/// The orientation switch stays where it was: a click on "time down" turns the window, and both cells of the switch
/// sit on the same points as before, under the pointer that clicked.
#[test]
fn the_orientation_switch_stays_in_place_when_time_turns() {
    let size = [800.0, 600.0];
    let mut h = harness(Orientation::Horizontal, size);
    let cells = |h: &Harness<'_, State>| (h.get_by_label("time across").rect(), h.get_by_label("time down").rect());
    let across = cells(&h);
    h.get_by_label("time down").click();
    h.run_steps(2);
    assert_eq!(h.state().layout.arrangement.orientation, Orientation::Vertical, "the click turns time down");
    let down = cells(&h);
    assert_eq!(down, across, "the switch sits where it sat with time across");
    h.get_by_label("time across").click();
    h.run_steps(2);
    assert_eq!(h.state().layout.arrangement.orientation, Orientation::Horizontal, "and back across");
    assert_eq!(cells(&h), across, "the switch is back where it was");
}

/// A point on the ruler beside the first lane's middle: above the lanes with time across, left of them with time down.
fn ruler_beside(h: &mut Harness<'_, State>, o: Orientation) -> (Pos2, Rect) {
    let lane = shown(h).first().map(|x| x.1).expect("lanes on screen");
    for d in 1..300 {
        let p = match o {
            Orientation::Horizontal => pos2(lane.center().x, lane.top() - d as f32),
            Orientation::Vertical => pos2(lane.left() - d as f32, lane.center().y),
        };
        h.event(Event::PointerMoved(p));
        h.step();
        if matches!(h.state().responses.last().and_then(|r| r.window.hover), Some(Hit::Ruler(_))) {
            return (p, lane);
        }
    }
    panic!("{o:?}: no ruler beside the lanes");
}

/// The second at `p`'s place along `lane`, as the view's window maps it.
fn second_at(h: &Harness<'_, State>, o: Orientation, lane: Rect, p: Pos2) -> f64 {
    let (at, len) = match o {
        Orientation::Horizontal => (p.x - lane.left(), lane.width()),
        Orientation::Vertical => (p.y - lane.top(), lane.height()),
    };
    start_s(h) + f64::from(at / len) * span_s(h)
}

#[test]
fn over_the_ruler_the_plain_wheel_zooms_about_the_pointer_and_sideways_pans_under_both_presets() {
    for preset in WheelPreset::ALL {
        let (along, fast) = match preset {
            WheelPreset::Resolve => (Modifiers::COMMAND, Modifiers::SHIFT),
            WheelPreset::Eventfull => (Modifiers::SHIFT, Modifiers::ALT),
        };
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            let (mut h, _) = mapped(o, preset);
            let (p, lane) = ruler_beside(&mut h, o);
            let (span, edge, under) = (span_s(&h), first_edge(&h, o), second_at(&h, o, lane, p));
            wheel(&mut h, p, vec2(0.0, 4.0), Modifiers::NONE);
            let plain = span / span_s(&h);
            assert!(plain > 1.0, "{preset:?} {o:?}: the plain wheel up zooms in: {} from {span}", span_s(&h));
            assert_eq!(first_edge(&h, o), edge, "{preset:?} {o:?}: and leaves the lanes");
            let moved = (second_at(&h, o, lane, p) - under).abs();
            assert!(moved < span_s(&h) * 0.01, "{preset:?} {o:?}: about the pointer: {under} moved {moved}");
            let span = span_s(&h);
            wheel(&mut h, p, vec2(0.0, 4.0), fast);
            let hurried = (span / span_s(&h)).ln() / plain.ln();
            assert!((hurried - 5.0).abs() < 0.05, "{preset:?} {o:?}: the fast key zooms five times as far: {hurried}");
            let (t, span) = (start_s(&h), span_s(&h));
            wheel(&mut h, p, vec2(-4.0, 0.0), Modifiers::NONE);
            assert!(start_s(&h) > t, "{preset:?} {o:?}: the wheel sideways pans later: {} from {t}", start_s(&h));
            assert_eq!(span_s(&h), span, "{preset:?} {o:?}: and keeps the zoom");
            let t = start_s(&h);
            wheel(&mut h, p, vec2(0.0, -4.0), along);
            assert!(start_s(&h) > t, "{preset:?} {o:?}: the along key turns the wheel down along time: {}", start_s(&h));
            assert_eq!(span_s(&h), span, "{preset:?} {o:?}: without zooming");
            let at = shown(&h).first().map(|x| x.1.center()).expect("lanes on screen");
            let (t, lanes) = scrolled(&mut h, o, at, turn(o, false), Modifiers::NONE);
            assert_eq!(
                (t, span_s(&h)),
                (0.0, span),
                "{preset:?} {o:?}: over the lanes the plain wheel neither pans nor zooms"
            );
            assert!(lanes > 0.0, "{preset:?} {o:?}: it scrolls them across: {lanes}");
        }
    }
}

#[test]
fn a_gliding_fit_moves_over_frames_and_lands_on_the_fit() {
    let mut h = harness(Orientation::Horizontal, SIZE);
    let to = TickSpan::new(Tick(5_000_000_000), Tick(6_000_000_000)).expect("a span");
    h.state_mut().view.fit(to).expect("starts");
    h.step();
    let first = h.state().view.window();
    assert!(h.state().view.gliding(), "one frame in: under way, {first:?}");
    assert!(first.span().get() < 4.0 && first.span().get() > 1.1, "between the two zooms: {first:?}");
    // 0.3 s at 60 frames a second, and some to spare
    for _ in 0..30 {
        h.step();
    }
    assert!(!h.state().view.gliding(), "arrived");
    let mut fitted = h.state().view.clone();
    fitted.set_glide_length(core::time::Duration::ZERO);
    fitted.fit(to).expect("fits");
    assert_eq!(h.state().view.window(), fitted.window(), "lands where a fit shows");
}

/// TL-262: the UTC the view holds for its clock's tick 0 reaches the timeline's ruler: the head reads the date and
/// time of the window's start, the cursor's flag its time of day; without it the clock counts from its zero.
#[test]
fn the_ruler_reads_the_views_utc() {
    let mut h = harness(Orientation::Horizontal, [1000.0, 400.0]);
    let head = |h: &mut Harness<'_, State>| {
        h.state_mut().responses.clear();
        h.step();
        h.state().responses.last().expect("a frame").window.ruler.clone()
    };
    assert!(!head(&mut h).prefix_full.contains("2026"), "a clock without its UTC");
    // tick 0 at 2026-11-18 23:59:59 UTC
    let zero_ns = (20_775 * 86_400 + 86_399) * 1_000_000_000;
    h.state_mut().view.set_wall_zero(Some(Tick(zero_ns)));
    h.state_mut().view.set_cursor(Some(Tick(1_500_000_000)));
    let r = head(&mut h);
    assert!(
        r.prefix_full.starts_with("18 Nov 2026 23:59:59") || r.prefix_full.starts_with("2026-11-18 23:59:59"),
        "{}",
        r.prefix_full
    );
    let flag = r.cursor.map(|c| c.text).unwrap_or_default();
    assert!(flag.ends_with("00:00:00.500\u{2009}000\u{2009}000") && flag.contains("19"), "the next day: {flag}");
}
