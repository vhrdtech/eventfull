//! Selections drawn as shapes (TL-207): the tools picked by keys and the tool strip, a rectangle, a lasso and a free
//! stroke selecting the items they cover, the selection cleared by Escape, an empty click and its chip's button, and
//! its menu with a host's entry and the built-in ones.

use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_core::TrackId;
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::{LaneAction, selection_menu_labels};
use eventfull_timeline::window::tools::{CLEAR_LABEL, TOOL_LABEL};
use eventfull_view::Selection;
use eventfull_view::shape::{SelectTool, ShapeKind, contains, meets_rect};

use crate::selection::{click, drag, empty_spot, evenly, lane_rect};
use crate::widget::{State, harness, settle};

/// Presses `key` with `modifiers`, a frame.
pub(crate) fn press(h: &mut Harness<'_, State>, key: Key, modifiers: Modifiers) {
    h.event(Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers });
    h.event(Event::Key {
        key,
        physical_key: None,
        pressed: false,
        repeat: false,
        modifiers,
    });
    h.step();
}

/// A drag through `points`, a frame at each.
pub(crate) fn path(h: &mut Harness<'_, State>, points: &[Pos2]) {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return;
    };
    let button = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(Event::PointerMoved(*first));
    h.event(button(*first, true));
    h.step();
    for p in &points[1..] {
        h.event(Event::PointerMoved(*p));
        h.step();
    }
    h.event(button(*last, false));
    h.step();
    h.step();
}

/// A right click at `at`.
pub(crate) fn right_click(h: &mut Harness<'_, State>, at: Pos2) {
    let button = |pressed| Event::PointerButton {
        pos: at,
        button: PointerButton::Secondary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(Event::PointerMoved(at));
    h.event(button(true));
    h.step();
    h.event(button(false));
    h.step();
    h.step();
}

/// The ordinals of `track`'s marks whose box, in screen points, an outline of `points` meets.
fn covered(h: &Harness<'_, State>, track: TrackId, points: &[Pos2], closed: bool) -> Vec<u64> {
    let rect = lane_rect(h, track);
    let t = h.state().timeline.as_ref().expect("shown");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("an event lane")
    };
    let local: Vec<[f64; 2]> = points.iter().map(|p| [f64::from(p.x - rect.left()), f64::from(p.y - rect.top())]).collect();
    lane.marks
        .iter()
        .filter(|m| meets_rect(&local, closed, [m.reach.0.min(m.along0), m.band.0], [m.reach.1.max(m.along1), m.band.1]))
        .flat_map(|m| m.ordinals.clone())
        .collect()
}

fn selected(h: &Harness<'_, State>) -> Vec<u64> {
    h.state().view.selection().items().iter().map(|i| i.ordinal).collect()
}

/// The points at fractions `x` along and `y` across `rect`.
pub(crate) fn at(rect: Rect, x: f32, y: f32) -> Pos2 {
    pos2(rect.left() + rect.width() * x, rect.top() + rect.height() * y)
}

#[test]
fn the_keys_and_the_tool_strip_pick_the_tool_range_by_default() {
    let mut h = harness(207);
    settle(&mut h, 8);
    let tool = |h: &Harness<'_, State>| h.state().timeline.as_ref().expect("shown").select_tool();
    assert_eq!(tool(&h), SelectTool::Range, "the time range is the default");
    for (key, t) in [
        (Key::Num2, SelectTool::Rect),
        (Key::Num3, SelectTool::Lasso),
        (Key::Num4, SelectTool::Stroke),
        (Key::Num1, SelectTool::Range),
    ] {
        press(&mut h, key, Modifiers::ALT);
        assert_eq!(tool(&h), t, "Alt+{key:?}");
    }
    h.get_by_label(&format!("{TOOL_LABEL} {}", SelectTool::Lasso.title())).click();
    h.run_steps(2);
    assert_eq!(tool(&h), SelectTool::Lasso, "the strip's button");
}

#[test]
fn a_rectangle_selects_the_marks_it_covers_and_keeps_the_range_for_hosts() {
    let (mut h, track) = evenly(2071);
    press(&mut h, Key::Num2, Modifiers::ALT);
    let rect = lane_rect(&h, track);
    let (a, b) = (at(rect, 0.3, 0.1), at(rect, 0.62, 0.9));
    drag(&mut h, Modifiers::NONE, a, b);
    let s = h.state().view.selection().clone();
    let shape = s.shape().expect("a shape");
    assert_eq!(shape.kind(), ShapeKind::Rect);
    assert_eq!(shape.tracks(), [track]);
    let corners = [a, pos2(b.x, a.y), b, pos2(a.x, b.y)];
    let want = covered(&h, track, &corners, true);
    assert!(!want.is_empty(), "marks under the rectangle");
    assert_eq!(selected(&h), want, "the items of the marks it covers");
    let range = s.range().expect("a host that ignores shapes still gets the range");
    assert_eq!(range, shape.span());
}

#[test]
fn a_rectangle_over_two_lanes_has_a_piece_on_each() {
    let mut h = harness(2072);
    settle(&mut h, 8);
    press(&mut h, Key::Num2, Modifiers::ALT);
    let tracks = h.state().sample.tracks;
    let mut l: Vec<(TrackId, Rect)> = tracks.iter().map(|t| (*t, lane_rect(&h, *t))).collect();
    l.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
    let (first, second) = (l[0], l[1]);
    drag(&mut h, Modifiers::NONE, at(first.1, 0.2, 0.5), at(second.1, 0.5, 0.5));
    let shape = h.state().view.selection().shape().cloned().expect("a shape");
    let on = shape.tracks();
    assert!(on.contains(&first.0) && on.contains(&second.0), "both lanes: {on:?}");
}

#[test]
fn a_lasso_selects_the_marks_inside_it() {
    let (mut h, track) = evenly(2073);
    press(&mut h, Key::Num3, Modifiers::ALT);
    let rect = lane_rect(&h, track);
    let points = [at(rect, 0.25, 0.1), at(rect, 0.55, 0.05), at(rect, 0.6, 0.9), at(rect, 0.3, 0.95)];
    path(&mut h, &points);
    let shape = h.state().view.selection().shape().cloned().expect("a shape");
    assert_eq!(shape.kind(), ShapeKind::Lasso);
    let want = covered(&h, track, &points, true);
    assert!(!want.is_empty(), "marks inside the lasso");
    assert_eq!(selected(&h), want);
    let middle = at(rect, 0.42, 0.5);
    let local = |p: Pos2| [f64::from(p.x - rect.left()), f64::from(p.y - rect.top())];
    let outline: Vec<[f64; 2]> = points.iter().map(|p| local(*p)).collect();
    assert!(contains(&outline, local(middle)), "the lasso holds its middle");
}

#[test]
fn a_free_stroke_selects_the_marks_it_crosses() {
    let (mut h, track) = evenly(2074);
    press(&mut h, Key::Num4, Modifiers::ALT);
    let rect = lane_rect(&h, track);
    let points: Vec<Pos2> = (0..=8).map(|k| at(rect, 0.2 + 0.05 * k as f32, if k % 2 == 0 { 0.2 } else { 0.8 })).collect();
    path(&mut h, &points);
    let shape = h.state().view.selection().shape().cloned().expect("a shape");
    assert_eq!(shape.kind(), ShapeKind::Stroke);
    let want = covered(&h, track, &points, false);
    assert!(!want.is_empty(), "marks the stroke crosses");
    assert_eq!(selected(&h), want);
}

/// A rectangle drawn over the evenly spaced track, selected.
pub(crate) fn drawn(seed: u64) -> (Harness<'static, State>, TrackId, Rect) {
    let (mut h, track) = evenly(seed);
    press(&mut h, Key::Num2, Modifiers::ALT);
    let rect = lane_rect(&h, track);
    drag(&mut h, Modifiers::NONE, at(rect, 0.3, 0.1), at(rect, 0.6, 0.9));
    assert!(h.state().view.selection().shape().is_some(), "a shape");
    (h, track, rect)
}

#[test]
fn escape_clears_the_selection() {
    let (mut h, ..) = drawn(2075);
    press(&mut h, Key::Escape, Modifiers::NONE);
    assert!(h.state().view.selection().is_empty());
}

#[test]
fn a_click_on_an_empty_place_clears_the_selection() {
    let (mut h, track, _) = drawn(2076);
    let p = empty_spot(&h, track).expect("room between two marks");
    click(&mut h, Modifiers::NONE, p);
    assert!(h.state().view.selection().is_empty());
}

#[test]
fn the_chip_s_button_clears_the_selection() {
    let (mut h, ..) = drawn(2077);
    h.get_by_label(CLEAR_LABEL).click();
    h.run_steps(2);
    assert!(h.state().view.selection().is_empty());
}

#[test]
fn a_right_click_on_the_selection_opens_its_menu_with_the_host_s_entries() {
    let (mut h, _, rect) = drawn(2078);
    let t = h.state_mut().timeline.as_mut().expect("shown");
    t.set_selection_actions(Some(Box::new(|s: &Selection| {
        vec![LaneAction {
            id: "gold".to_owned(),
            label: format!("Apply Gold key to {} items", s.items().len()),
            hover: "Keys every chip in the selection".to_owned(),
            off: None,
            ..LaneAction::default()
        }]
    })));
    let n = h.state().view.selection().items().len();
    right_click(&mut h, at(rect, 0.45, 0.5));
    for label in [
        selection_menu_labels::PLAY,
        selection_menu_labels::ZOOM,
        selection_menu_labels::COPY,
    ] {
        assert!(!h.get_by_label(label).accesskit_node().is_disabled(), "{label}");
    }
    h.get_by_label(&format!("Apply Gold key to {n} items")).click();
    h.run_steps(2);
    assert_eq!(h.state().selection_actions, ["gold"]);
    assert!(h.state().view.selection().shape().is_some(), "a host's entry keeps the selection");
}

/// A host's entries of the selection's menu sit in the submenus they name, as in a lane's menu (TL-259).
#[test]
fn the_selection_s_menu_shows_a_host_entry_in_its_submenu() {
    let (mut h, _, rect) = drawn(2081);
    let t = h.state_mut().timeline.as_mut().expect("shown");
    t.set_selection_actions(Some(Box::new(|_: &Selection| {
        ["Spectrogram", "Bursts"]
            .into_iter()
            .map(|id| LaneAction {
                id: id.to_owned(),
                label: id.to_owned(),
                hover: format!("Runs {id} over the selection"),
                menu: vec!["Analyse span".to_owned()],
                ..LaneAction::default()
            })
            .collect()
    })));
    right_click(&mut h, at(rect, 0.45, 0.5));
    assert!(h.query_by_label("Bursts").is_none(), "inside its submenu until it opens");
    h.get_by_label("Analyse span ⏵").click();
    h.run_steps(2);
    h.get_by_label("Bursts").click();
    h.run_steps(2);
    assert_eq!(h.state().selection_actions, ["Bursts"]);
    assert!(h.query_by_label("Analyse span ⏵").is_none(), "a choice closes the menu");
}

/// TL-207: a tool button says what a drag draws, its key in a place of its own.
#[test]
fn a_tool_button_says_what_a_drag_selects_and_its_key() {
    let (mut h, ..) = drawn(2081);
    let lasso = h.get_by_label(&format!("{TOOL_LABEL} {}", SelectTool::Lasso.title())).rect().center();
    h.hover_at(lasso);
    // past the card's delay in the harness's own time
    h.run_steps(40);
    assert!(h.query_by_label("A drag selects what its outline holds.").is_some(), "what a drag does");
    assert!(h.query_by_label("Alt+3").is_some(), "its key");
}

#[test]
fn the_menu_zooms_to_the_selection_and_clears_it() {
    let (mut h, ..) = drawn(2079);
    let range = h.state().view.selection().range().expect("a range");
    let chip = h.get_by_label_contains("selected: ").rect().center();
    right_click(&mut h, chip);
    h.get_by_label(selection_menu_labels::ZOOM).click();
    h.run_steps(2);
    crate::glided(&mut h, |s| &s.view);
    let v = &h.state().view;
    let (s0, s1) = (v.window().start().get(), v.window().end().get());
    let clock = v.clock();
    let w0 = v.window().offset_of(clock, range.start()).expect("on the clock");
    let w1 = v.window().offset_of(clock, range.end()).expect("on the clock");
    let margin = (w1 - w0) * v.settings().fit_margin();
    let near = |a: f64, b: f64| (a - b).abs() < 1e-6;
    assert!(
        near(s0, (w0 - margin).get()) && near(s1, (w1 + margin).get()),
        "the range and the fit's margin: {s0}..{s1} vs {}..{}",
        w0.get(),
        w1.get()
    );
    let chip = h.get_by_label_contains("selected: ").rect().center();
    right_click(&mut h, chip);
    h.get_by_label(selection_menu_labels::CLEAR).click();
    h.run_steps(2);
    assert!(h.state().view.selection().is_empty());
}

/// TL-212: the menu loops the selection's time extent, and while it loops offers to stop.
#[test]
fn the_menu_loops_the_selection_and_stops_the_loop() {
    let (mut h, ..) = drawn(2080);
    let range = h.state().view.selection().range().expect("a range");
    let chip = h.get_by_label_contains("selected: ").rect().center();
    right_click(&mut h, chip);
    h.get_by_label(selection_menu_labels::LOOP).click();
    h.run_steps(2);
    let v = &h.state().view;
    assert!(v.transport().is_looping(), "Loop it loops");
    assert_eq!(v.loop_span(), Some(range), "over the selection's range");
    assert!(v.cursor().is_some_and(|c| range.start() <= c && c < range.end()), "the playhead in it");
    let chip = h.get_by_label_contains("selected: ").rect().center();
    right_click(&mut h, chip);
    assert!(h.query_by_label(selection_menu_labels::LOOP).is_none(), "while looping, no Loop it");
    h.get_by_label(selection_menu_labels::STOP_LOOP).click();
    h.run_steps(2);
    let v = &h.state().view;
    assert_eq!((v.transport().is_looping(), v.transport().playing()), (false, None), "stopped");
}
