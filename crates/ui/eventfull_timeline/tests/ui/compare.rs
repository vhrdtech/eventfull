//! Two captures on two clocks compared in two stacked timelines (API-7): each view linked to one context, the lower
//! one through a clock map, so a click in either puts the cursor in both, each at its own clock's tick.

use std::sync::Arc;

use egui::{Pos2, Rect, UiBuilder, pos2, vec2};
use egui_kittest::Harness;
use eventfull_samples::hosts::{HOST_B, map_b};
use eventfull_samples::store::SampleStore;
use eventfull_time::{At, AxisAnchor, ClockMap, FloatSecs, Rounding, Tick, TickSpan};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{Frame, Timeline, TimelineResponse};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{CursorBy, LayoutOwned, ViewContext, ViewState, Viewport, Window};
use exact_units::Magnitude;

use crate::cpu_harness;

const SIZE: [f32; 2] = [1000.0, 800.0];
/// Each timeline's height: the upper one above, the lower one under it.
const PANE_H: f32 = SIZE[1] / 2.0;
const RUN_NS: i64 = 2_000_000_000;

/// One capture in one timeline.
struct Pane {
    sample: SampleStore,
    timeline: Option<Timeline>,
    view: ViewState,
    layout: LayoutOwned,
    last: Option<TimelineResponse>,
}

struct State {
    /// On the reference clock, linked to the context on it.
    upper: Pane,
    /// On host B's clock, linked through host B's map.
    lower: Pane,
    _ctx: ViewContext,
}

fn pane(seed: u64, view: ViewState) -> Pane {
    Pane {
        sample: SampleStore::new(seed).expect("sample store"),
        timeline: None,
        view,
        layout: LayoutOwned::new("compare"),
        last: None,
    }
}

fn show(ui: &mut egui::Ui, p: &mut Pane, rect: Rect, theme: &Theme, title: &'static str) {
    let timeline = p.timeline.get_or_insert_with(|| Timeline::new(Arc::clone(&p.sample.store), ui.ctx(), &p.view));
    let frame = Frame {
        title,
        clock_name: "1 ns",
        markers: &[],
        run: TickSpan::new(Tick(0), Tick(RUN_NS)),
        narrow_ruler: NarrowRuler::AsSet,
    };
    let r = ui.scope_builder(UiBuilder::new().id_salt(title).max_rect(rect), |ui| {
        timeline.show(ui, rect, theme, &mut p.view, &mut p.layout, &frame, None).expect("a frame")
    });
    p.last = Some(r.inner);
}

fn harness() -> Harness<'static, State> {
    let ns = eventfull_samples::ns_clock().expect("clock");
    let pc_b = eventfull_samples::clock(HOST_B, Magnitude::pow10(9), "pc-b").expect("clock");
    let ctx = ViewContext::new(ns.key());
    let w = Window::new(AxisAnchor::new(ns.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(2.0)).expect("window");
    let mut upper = ViewState::new(ns.clone(), w).expect("view");
    upper.link(&ctx).expect("same clock");
    let w = Window::new(AxisAnchor::new(HOST_B, Tick(0)), FloatSecs::of(0.0), FloatSecs::of(1.0)).expect("window");
    let mut lower = ViewState::new(pc_b, w).expect("view");
    lower
        .link_through(&ctx, &ns, map_b().expect("host B's map"))
        .expect("a map from host B's clock to the context's");
    let state = State { upper: pane(5, upper), lower: pane(6, lower), _ctx: ctx };
    let theme = Theme::of(Mode::Light);
    cpu_harness().with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let top = ui.min_rect().min;
            show(ui, &mut s.upper, Rect::from_min_size(top, vec2(SIZE[0], PANE_H)), &theme, "upper");
            show(
                ui,
                &mut s.lower,
                Rect::from_min_size(top + vec2(0.0, PANE_H), vec2(SIZE[0], PANE_H)),
                &theme,
                "lower",
            );
        },
        state,
    )
}

fn settle(h: &mut Harness<'_, State>) {
    for _ in 0..12 {
        h.step();
        let s = h.state();
        let settled = |p: &Pane| p.timeline.as_ref().is_some_and(Timeline::settled);
        if settled(&s.upper) && settled(&s.lower) {
            h.step();
            return;
        }
    }
    panic!("the timelines did not settle");
}

fn click(h: &mut Harness<'_, State>, at: Pos2) {
    let press = |pressed| egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    };
    h.event(egui::Event::PointerMoved(at));
    h.event(press(true));
    h.step();
    h.event(press(false));
    h.step();
    h.step();
}

/// The first lane of `p`, on screen.
fn lane(p: &Pane) -> Rect {
    let t = p.timeline.as_ref().expect("shown");
    p.sample.tracks.iter().find_map(|&k| t.lane_rect(k)).expect("a lane on screen")
}

/// Where the ruler of `p` flags the cursor, in points along its lanes, and where `t` lies on its axis.
fn flag_and_tick(p: &Pane, t: Tick) -> (f64, f64) {
    let r = p.last.as_ref().expect("a frame");
    let flag = r.window.ruler.cursor.as_ref().expect("the ruler flags the cursor").along;
    let vp = Viewport::new(f64::from(lane(p).width())).expect("a lane's width");
    (flag, p.view.px_at_tick(t, vp).expect("on the axis"))
}

fn convert(m: &ClockMap, t: Tick) -> Tick {
    m.convert(At::new(m.from(), t), Rounding::NearestEven).expect("on the map").at.tick
}

#[test]
fn a_click_in_either_timeline_puts_the_cursor_in_both_at_each_clocks_tick() {
    let mut h = harness();
    settle(&mut h);
    let to_ref = map_b().expect("host B's map");
    let from_ref = to_ref.inverse().expect("two-way");
    let lower = h.state().lower.view.visible().expect("visible");
    let expected = from_ref.image(h.state().upper.view.visible().expect("visible")).hull.expect("mapped");
    assert!(
        lower.start().0.abs_diff(expected.start().0) <= 1 && lower.end().0.abs_diff(expected.end().0) <= 1,
        "the lower window shows the upper one's time: {lower:?} {expected:?}"
    );

    let l = lane(&h.state().upper);
    click(&mut h, pos2(l.left() + l.width() * 0.3, l.center().y));
    let at = h.state().upper.view.cursor().expect("the click put the cursor");
    let mapped = convert(&from_ref, at);
    assert_eq!(h.state().lower.view.cursor(), Some(mapped), "the lower view at host B's tick of it");
    let moved = h.state().lower.last.as_ref().and_then(|r| r.cursor_moved);
    assert!(moved.is_none_or(|m| m.by == CursorBy::Linked), "moved by the link: {moved:?}");
    let (flag, x) = flag_and_tick(&h.state().lower, mapped);
    assert!((flag - x).abs() < 1.0, "the lower ruler flags it there: {flag} {x}");
    let (upper_flag, _) = flag_and_tick(&h.state().upper, at);
    assert!((flag - upper_flag).abs() < 1.0, "one instant, one place in both: {flag} {upper_flag}");

    let l = lane(&h.state().lower);
    click(&mut h, pos2(l.left() + l.width() * 0.7, l.center().y));
    let at = h.state().lower.view.cursor().expect("the click put the cursor");
    let mapped = convert(&to_ref, at);
    assert_eq!(h.state().upper.view.cursor(), Some(mapped), "and back, at the reference tick");
    let (flag, x) = flag_and_tick(&h.state().upper, mapped);
    assert!((flag - x).abs() < 1.0, "the upper ruler flags it there: {flag} {x}");
}
