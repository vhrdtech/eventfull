//! A host whose tools draw over its whole window (TL-365): the shape a path draws on the lanes, the tool buttons on
//! their own, a tool changed from outside, the host's entries in place of Comment, the ghost pin and a time picked.

use egui::{Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_core::TrackId;
use eventfull_headless::cpu_harness;
use eventfull_time::Tick;
use eventfull_timeline::ruler::HEAD_LABEL;
use eventfull_timeline::theme::{Mode, Theme, install_fonts};
use eventfull_timeline::widget::{LaneAction, PathOver, Timeline, selection_menu_labels};
use eventfull_timeline::window::WIDTH_LABEL;
use eventfull_timeline::window::tools::{TOOL_LABEL, ToolButtons};
use eventfull_view::shape::{SelectTool, ShapeKind};

use crate::selection::{click, evenly, lane_rect};
use crate::shapes::{at, drawn, path, press, right_click};
use crate::widget::{SIZE, State};

fn timeline<'a>(h: &'a Harness<'_, State>) -> &'a Timeline {
    h.state().timeline.as_ref().expect("shown")
}

fn timeline_mut<'a>(h: &'a mut Harness<'_, State>) -> &'a mut Timeline {
    h.state_mut().timeline.as_mut().expect("shown")
}

/// The evenly spaced track with `tool` picked.
fn with_tool(seed: u64, tool: SelectTool) -> (Harness<'static, State>, TrackId, Rect) {
    let (mut h, track) = evenly(seed);
    timeline_mut(&mut h).set_select_tool(tool);
    h.run_steps(2);
    let rect = lane_rect(&h, track);
    (h, track, rect)
}

/// What the timeline answers for a `kind` path through `points`.
fn over(h: &Harness<'_, State>, kind: ShapeKind, points: &[Pos2]) -> PathOver {
    timeline(h).path_shape(kind, points).expect("on the clock")
}

#[test]
fn a_path_gives_the_shape_the_timeline_s_own_tool_draws() {
    for (seed, tool, kind) in [
        (3651, SelectTool::Rect, ShapeKind::Rect),
        (3652, SelectTool::Lasso, ShapeKind::Lasso),
        (3653, SelectTool::Stroke, ShapeKind::Stroke),
    ] {
        let (mut h, track, rect) = with_tool(seed, tool);
        let points = [(0.3, 0.2), (0.5, 0.1), (0.6, 0.8), (0.4, 0.9)].map(|(x, y)| at(rect, x, y));
        let PathOver::Lanes(shape) = over(&h, kind, &points) else {
            panic!("{kind:?}: on the lanes whole")
        };
        assert_eq!(shape.tracks(), [track]);
        path(&mut h, &points);
        assert_eq!(h.state().view.selection().shape(), Some(&shape), "{kind:?}: as the drag");
    }
}

#[test]
fn a_path_that_leaves_the_lanes_gives_the_part_on_them() {
    let (h, track, rect) = with_tool(3654, SelectTool::Rect);
    let out = pos2(rect.right() + 200.0, rect.center().y);
    let whole = over(&h, ShapeKind::Stroke, &[at(rect, 0.5, 0.5), at(rect, 1.0, 0.5) - vec2(0.5, 0.0)]);
    let part = over(&h, ShapeKind::Stroke, &[at(rect, 0.5, 0.5), out]);
    let (PathOver::Lanes(whole), PathOver::Partly(part)) = (whole, part) else {
        panic!("one whole, one in part")
    };
    assert_eq!(part.tracks(), [track]);
    assert_eq!(part.span().start(), whole.span().start());
    assert!(part.span().end() >= whole.span().end(), "to the lanes' end");
    for kind in [ShapeKind::Rect, ShapeKind::Lasso] {
        let corners = [
            at(rect, 0.5, 0.2),
            pos2(out.x, at(rect, 0.0, 0.2).y),
            pos2(out.x, at(rect, 0.0, 0.8).y),
        ];
        assert!(matches!(over(&h, kind, &corners), PathOver::Partly(_)), "{kind:?}");
    }
}

#[test]
fn a_path_beside_the_lanes_or_none_gives_nothing() {
    let (h, _, rect) = with_tool(3655, SelectTool::Rect);
    let beside = [pos2(rect.right() + 50.0, rect.top()), pos2(rect.right() + 90.0, rect.bottom())];
    for kind in [ShapeKind::Rect, ShapeKind::Lasso, ShapeKind::Stroke] {
        assert_eq!(over(&h, kind, &beside), PathOver::Nothing, "{kind:?}");
        assert_eq!(over(&h, kind, &[]), PathOver::Nothing, "{kind:?}: no path");
        assert_eq!(over(&h, kind, &[rect.center(), Pos2::new(f32::NAN, 0.0)]), PathOver::Nothing, "{kind:?}");
    }
}

#[test]
fn without_its_own_tools_the_bar_keeps_the_width_and_the_keys_do_nothing() {
    let (mut h, ..) = with_tool(3656, SelectTool::Rect);
    timeline_mut(&mut h).set_own_tools(false);
    h.run_steps(2);
    let lasso = format!("{TOOL_LABEL} {}", SelectTool::Lasso.title());
    assert!(h.query_by_label(&lasso).is_none(), "no tool button");
    assert!(h.query_by_label_contains(WIDTH_LABEL).is_some(), "the width button stays");
    press(&mut h, Key::Num3, Modifiers::ALT);
    assert_eq!(timeline(&h).select_tool(), SelectTool::Rect, "the host's key, not the timeline's");
    timeline_mut(&mut h).set_own_tools(true);
    h.run_steps(2);
    assert!(h.query_by_label(&lasso).is_some(), "back again");
}

#[test]
fn a_tool_set_in_the_middle_of_a_drag_waits_for_the_next() {
    let (mut h, _, rect) = with_tool(3657, SelectTool::Rect);
    let button = |pos, pressed| egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    let (from, to) = (at(rect, 0.3, 0.2), at(rect, 0.6, 0.8));
    h.event(egui::Event::PointerMoved(from));
    h.event(button(from, true));
    h.step();
    h.event(egui::Event::PointerMoved(at(rect, 0.5, 0.5)));
    h.step();
    timeline_mut(&mut h).set_select_tool(SelectTool::Stroke);
    h.event(egui::Event::PointerMoved(to));
    h.step();
    h.event(button(to, false));
    h.run_steps(2);
    let shape = h.state().view.selection().shape().expect("a shape").clone();
    assert_eq!(PathOver::Lanes(shape), over(&h, ShapeKind::Rect, &[from, to]), "the rectangle it began as");
}

/// The tool buttons in a window without a timeline: the picked tool, and the one a click asked for.
fn buttons_alone(range_off: Option<&'static str>) -> Harness<'static, (SelectTool, f32)> {
    let mut h = cpu_harness().with_size(vec2(400.0, 200.0)).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, (tool, width): &mut (SelectTool, f32)| {
            if !install_fonts(ui.ctx()) {
                return;
            }
            let theme = Theme::of(Mode::Light);
            let buttons = ToolButtons::new(*tool).range_off_because(range_off.map(str::to_owned));
            *width = buttons.width(ui.painter(), &theme);
            let room = Rect::from_min_size(ui.min_rect().min, vec2(*width, 28.0));
            let bar = ui.new_child(egui::UiBuilder::new().max_rect(room));
            *tool = buttons.show(&bar, &theme).unwrap_or(*tool);
        },
        (SelectTool::Rect, 0.0),
    );
    h.run_steps(3);
    h
}

#[test]
fn the_tool_buttons_work_without_a_timeline() {
    let mut h = buttons_alone(None);
    assert!(h.state().1 > 0.0, "they say how wide they are");
    for tool in SelectTool::ALL {
        h.get_by_label(&format!("{TOOL_LABEL} {}", tool.title())).click();
        h.run_steps(2);
        assert_eq!(h.state().0, tool);
    }
}

#[test]
fn the_time_range_is_off_with_the_host_s_reason() {
    let why = "No timeline in this window: open one to select a time range.";
    let mut h = buttons_alone(Some(why));
    let label = format!("{TOOL_LABEL} {}", SelectTool::Range.title());
    let range = h.get_by_label(&label);
    assert!(range.accesskit_node().is_disabled(), "shown, off");
    let at = range.rect().center();
    h.hover_at(at);
    h.run_steps(40);
    assert!(h.query_by_label_contains(why).is_some(), "it says why");
    h.get_by_label(&label).click();
    h.run_steps(2);
    assert_eq!(h.state().0, SelectTool::Rect, "a click picks nothing");
}

#[test]
fn the_host_s_entries_stand_in_place_of_comment() {
    let (mut h, _, rect) = drawn(3658);
    timeline_mut(&mut h).set_comment_entries(Some(Box::new(|sel| {
        assert!(sel.shape().is_some(), "they see the selection");
        ["Comment here", "Comment for the review"]
            .iter()
            .map(|id| LaneAction {
                id: (*id).to_owned(),
                label: (*id).to_owned(),
                ..LaneAction::default()
            })
            .collect()
    })));
    right_click(&mut h, at(rect, 0.45, 0.5));
    assert!(h.query_by_label(selection_menu_labels::COMMENT).is_none(), "the built-in entry is gone");
    assert!(h.query_by_label(selection_menu_labels::ZOOM).is_some(), "the others stay");
    h.get_by_label("Comment for the review").click();
    h.run_steps(2);
    assert_eq!(h.state().selection_actions, ["Comment for the review"]);
    timeline_mut(&mut h).set_comment_entries(None);
    right_click(&mut h, at(rect, 0.45, 0.5));
    assert!(h.query_by_label(selection_menu_labels::COMMENT).is_some(), "back again");
}

#[test]
fn a_click_on_a_lane_or_the_ruler_picks_a_time_and_moves_nothing() {
    let (mut h, _, rect) = drawn(3659);
    let (cursor, selection) = (h.state().view.cursor(), h.state().view.selection().clone());
    let ruler = pos2(rect.center().x, h.get_by_label(HEAD_LABEL).rect().center().y);
    for (n, p) in [at(rect, 0.25, 0.5), ruler].into_iter().enumerate() {
        timeline_mut(&mut h).pick_time(true);
        h.step();
        click(&mut h, Modifiers::NONE, p);
        h.run_steps(2);
        assert_eq!(h.state().times_picked.len(), n + 1, "one time a click");
        assert!(!timeline(&h).is_picking_time(), "the click ends it");
    }
    assert_eq!(h.state().view.cursor(), cursor, "the cursor stays");
    assert_eq!(h.state().view.selection(), &selection, "and the selection");
    let [first, second] = h.state().times_picked[..] else {
        panic!("two times")
    };
    let v = &h.state().view;
    let near = |t: Tick, x: f64| (v.window().offset_of(v.clock(), t).expect("on the clock").get() - x).abs() < 0.01;
    let (start, span) = (v.window().start().get(), v.window().span().get());
    assert!(near(first, start + span * 0.25) && near(second, start + span * 0.5), "{first:?} {second:?}");
}

#[test]
fn escape_ends_a_pick_and_keeps_the_selection() {
    let (mut h, ..) = drawn(3660);
    timeline_mut(&mut h).pick_time(true);
    h.step();
    press(&mut h, Key::Escape, Modifiers::NONE);
    assert!(!timeline(&h).is_picking_time());
    assert!(!h.state().view.selection().is_empty(), "the first Escape is the pick's");
    press(&mut h, Key::Escape, Modifiers::NONE);
    assert!(h.state().view.selection().is_empty());
    assert_eq!(h.state().times_picked, Vec::<Tick>::new());
}

#[test]
fn the_ghost_pin_stands_at_its_time() {
    let (mut h, _, rect) = with_tool(3661, SelectTool::Range);
    assert_eq!(h.state().ghost, None);
    let (window, clock) = (h.state().view.window(), h.state().view.clock().clone());
    let middle = eventfull_time::FloatSecs::of(window.start().get() + window.span().get() * 0.5);
    let t = window.tick_at(&clock, middle, eventfull_time::Rounding::NearestEven).expect("on the clock");
    timeline_mut(&mut h).set_ghost_pin(Some(t));
    h.run_steps(2);
    assert_eq!(timeline(&h).ghost_pin(), Some(t));
    let along = h.state().ghost.expect("on screen");
    assert!((along - f64::from(rect.width()) * 0.5).abs() < 1.0, "in the middle: {along}");
    timeline_mut(&mut h).set_ghost_pin(None);
    h.run_steps(2);
    assert_eq!(h.state().ghost, None);
}

/// The pin's head on the ruler and its line across the lanes.
#[test]
fn the_ghost_pin_snapshot() {
    let (mut h, ..) = with_tool(3662, SelectTool::Range);
    timeline_mut(&mut h).set_ghost_pin(Some(Tick(500_000_000)));
    h.event(egui::Event::PointerMoved(pos2(SIZE[0] - 2.0, SIZE[1] - 2.0)));
    h.run_steps(3);
    h.snapshot_options("ghost_pin", &egui_kittest::SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}
