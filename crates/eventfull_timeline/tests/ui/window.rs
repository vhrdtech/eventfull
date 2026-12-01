//! The window's pointer input through the timeline (TL-119), as a person gives it: the wheel scrolls the lanes and the
//! wheel sideways scrolls time.

use std::sync::Arc;
use std::time::Duration;

use egui::{Event, Modifiers, MouseWheelUnit, Pos2, Rect, TouchPhase, Vec2, pos2, vec2};
use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, Tick, TickSpan};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::widget::{Frame, Timeline, TimelineResponse};
use eventfull_view::arrange::{Hit, NarrowRuler};
use eventfull_view::{LayoutOwned, Orientation, ViewState, Window};

use crate::cpu_harness;

const SETTLE: Duration = Duration::from_secs(30);
/// Short, so the five lanes overflow the window.
const SIZE: [f32; 2] = [1000.0, 340.0];
const RUN_NS: i64 = 10_000_000_000;

struct State {
    sample: SampleStore,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    responses: Vec<TimelineResponse>,
}

fn harness(o: Orientation, size: [f32; 2]) -> Harness<'static, State> {
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), 0.0, 4.0).expect("window");
    let mut layout = LayoutOwned::new("window");
    layout.arrangement.orientation = o;
    let state = State {
        sample: SampleStore::with_more_series(5).expect("sample store"),
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout,
        responses: Vec::new(),
    };
    let theme = Theme::of(eventfull_timeline::theme::Mode::Light);
    let mut h = cpu_harness().with_size(vec2(size[0], size[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s
                .timeline
                .get_or_insert_with(|| Timeline::new(Arc::clone(&s.sample.store), ui.ctx(), &s.view).expect("timeline"));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(size[0], size[1]));
            let frame = Frame {
                title: "window",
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
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settle(SETTLE)) {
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
    h.state().view.window().start_s()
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
        unit: MouseWheelUnit::Point,
        delta,
        phase: TouchPhase::Move,
        modifiers,
    });
    settle_wheel(h);
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}

#[test]
fn the_wheel_scrolls_the_lanes_and_sideways_or_with_shift_scrolls_time() {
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
    wheel(&mut h, lane.center(), vec2(0.0, -60.0), Modifiers::SHIFT);
    assert!(start_s(&h) > t1, "Shift+wheel down is later: {} after {t1}", start_s(&h));
    assert_eq!(shown(&h).first(), after.first(), "and leaves the lanes");
    wheel(&mut h, lane.center(), vec2(0.0, 60.0), Modifiers::NONE);
    assert_eq!(shown(&h).first(), before.first(), "the wheel turned up brings the first lane back");
    let head = pos2(lane.left() - 40.0, lane.center().y);
    wheel(&mut h, head, vec2(0.0, -60.0), Modifiers::NONE);
    assert!(matches!(h.state().responses.last().and_then(|r| r.window.hover), Some(Hit::Head(_))), "over a head");
    assert_ne!(shown(&h).first(), before.first(), "the wheel over the heads scrolls the lanes too");
}
