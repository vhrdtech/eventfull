//! Lanes per project (TRK-21): a layout keeping two attached projects apart shows a lane of the same track for each,
//! each head badged with its project; one project's lane drawn over the other's has no lane of its own.

use egui::{Rect, vec2};
use egui_kittest::Harness;
use eventfull_samples::references::AttachedPair;
use eventfull_store::LaneTrack;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayerRef, LayoutOwned, OverlayDefOwned, ViewState, Window};

use crate::cpu_harness;

const WIDTH: f32 = 1200.0;
const HIGH: f32 = 420.0;

struct S {
    pair: AttachedPair,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
}

impl S {
    fn timeline(&self) -> &Timeline {
        self.timeline.as_ref().expect("a timeline")
    }
}

/// The pair's comparison in a timeline, both attached projects kept apart.
fn harness() -> Harness<'static, S> {
    let pair = AttachedPair::new().expect("sample");
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(0.4)).expect("window");
    let mut layout = LayoutOwned::new("compare");
    assert!(layout.set_apart(pair.a, true) && layout.set_apart(pair.b, true));
    let s = S {
        pair,
        timeline: None,
        view: ViewState::new(clock, window).expect("view"),
        layout,
    };
    let theme = Theme::of(Mode::Light);
    cpu_harness().with_size(vec2(WIDTH, HIGH)).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut S| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let timeline = s
                .timeline
                .get_or_insert_with(|| Timeline::new(std::sync::Arc::clone(&s.pair.store), ui.ctx(), &s.view));
            let rect = Rect::from_min_size(ui.min_rect().min, vec2(WIDTH, HIGH));
            let frame = Frame {
                title: "compare",
                clock_name: "host · 1 ns",
                markers: &[],
                run: TickSpan::new(Tick(0), Tick(400_000_000)),
                narrow_ruler: NarrowRuler::AsSet,
            };
            timeline.show(ui, rect, &theme, &mut s.view, &mut s.layout, &frame, None).expect("a frame");
        },
        s,
    )
}

fn settle(h: &mut Harness<'_, S>) {
    for _ in 0..12 + crate::widget::lane_frames() {
        h.step();
        if h.state_mut().timeline.as_mut().is_some_and(|t| t.settled()) {
            h.step();
            return;
        }
    }
    panic!("the timeline did not settle");
}

/// Each attached project's frames get a lane of their own with its head badged by the project; no merged lane shows.
#[test]
fn each_project_kept_apart_shows_its_own_badged_lane() {
    let mut h = harness();
    settle(&mut h);
    let s = h.state();
    let t = s.timeline();
    let (a, b) = (LaneTrack::apart(s.pair.frames, s.pair.a), LaneTrack::apart(s.pair.frames, s.pair.b));
    let (head_a, head_b) = (t.head_rect(a).expect("a's lane"), t.head_rect(b).expect("b's lane"));
    assert!(head_a.intersect(head_b).area() <= 0.0, "two lanes apart: {head_a:?} {head_b:?}");
    assert!(t.lane_rect(LaneTrack::of(s.pair.frames)).is_none(), "no merged lane: the host holds no frames");
    assert_eq!(t.source_badge(a).map(|(_, text)| text), Some("pass-a · 1 hidden"));
    assert_eq!(t.source_badge(b).map(|(_, text)| text), Some("pass-b"));
    let rows = t.lane_sources(a).expect("a's layers").rows.len();
    assert_eq!(rows, 2, "a's rerun and its first run, layers of one lane");
}

/// Pass b's lane drawn over pass a's: a's lane stays, b's shows no lane of its own; taken out again, it comes back.
#[test]
fn one_projects_lane_drawn_over_the_others() {
    let mut h = harness();
    settle(&mut h);
    let (frames, pa, pb) = (h.state().pair.frames, h.state().pair.a, h.state().pair.b);
    let (a, b) = (LaneTrack::apart(frames, pa), LaneTrack::apart(frames, pb));
    h.state_mut().layout.overlays.push(OverlayDefOwned {
        host: frames,
        layers: vec![LayerRef::of(b)],
        host_project: Some(pa),
    });
    settle(&mut h);
    let t = h.state().timeline();
    assert!(t.lane_rect(a).is_some(), "the host lane stays");
    assert!(t.lane_rect(b).is_none(), "the layer has no lane of its own");
    h.state_mut().layout.overlays.clear();
    settle(&mut h);
    assert!(h.state().timeline().lane_rect(b).is_some(), "back as a lane");
}
