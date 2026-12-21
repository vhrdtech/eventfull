//! A drag that takes the selection moves it along time (TL-295): from inside it the whole of it, from an end of its range
//! that end; a drag beside it still selects anew. A selected shape moves with the items it covers.

use egui::{CursorIcon, Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2};
use egui_kittest::Harness;
use eventfull_time::TickSpan;
use eventfull_view::Selection;

use crate::selection::{drag, evenly, items, lane_rect};
use crate::widget::{State, harness, settle};

/// The point at `x` of the width of `rect`, in its middle across.
fn at(rect: Rect, x: f32) -> Pos2 {
    pos2(rect.left() + rect.width() * x, rect.center().y)
}

fn range(h: &Harness<'_, State>) -> TickSpan {
    h.state().view.selection().range().expect("a range")
}

fn length(r: TickSpan) -> i64 {
    r.end().0 - r.start().0
}

/// The pointer's icon with it at `p`, no button down.
fn icon_at(h: &mut Harness<'_, State>, p: Pos2) -> CursorIcon {
    h.event(Event::PointerMoved(p));
    h.step();
    h.step();
    h.output().platform_output.cursor_icon
}

fn button(pos: Pos2, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// Ticks of `px` points along `lane` in the view's window.
fn ticks(h: &Harness<'_, State>, lane: Rect, px: f32) -> f64 {
    h.state().view.window().span().get() * 1e9 * f64::from(px / lane.width())
}

/// A lane with the range from 0.3 to 0.5 of its width selected by a drag.
fn ranged(seed: u64) -> (Harness<'static, State>, Rect) {
    let (mut h, track) = evenly(seed);
    let lane = lane_rect(&h, track);
    drag(&mut h, Modifiers::NONE, at(lane, 0.3), at(lane, 0.5));
    (h, lane)
}

#[test]
fn a_drag_from_inside_the_range_moves_it_and_keeps_its_length() {
    let (mut h, lane) = ranged(2951);
    let before = h.state().view.selection().clone();
    let r0 = range(&h);
    drag(&mut h, Modifiers::NONE, at(lane, 0.4), at(lane, 0.6));
    let r1 = range(&h);
    assert_eq!(length(r1), length(r0), "the length is kept to the tick");
    let by = (r1.start().0 - r0.start().0) as f64;
    let px = ticks(&h, lane, 1.0);
    assert!((by - ticks(&h, lane, lane.width() * 0.2)).abs() < px, "it follows the pointer: {by}");
    assert_eq!(h.state().view.selection().tracks(), before.tracks(), "on the same tracks");
}

#[test]
fn a_drag_from_an_end_moves_that_end_alone_and_past_the_other() {
    let (mut h, lane) = ranged(2952);
    let r0 = range(&h);
    drag(&mut h, Modifiers::NONE, at(lane, 0.5) - egui::vec2(2.0, 0.0), at(lane, 0.7));
    let r1 = range(&h);
    assert_eq!(r1.start(), r0.start(), "the other end stays");
    assert!(r1.end() > r0.end());
    drag(&mut h, Modifiers::NONE, at(lane, 0.3) + egui::vec2(2.0, 0.0), at(lane, 0.2));
    let r2 = range(&h);
    assert_eq!(r2.end(), r1.end());
    assert!(r2.start() < r1.start());
    drag(&mut h, Modifiers::NONE, at(lane, 0.2), at(lane, 0.9));
    assert_eq!(range(&h).start(), r2.end(), "past the other end, the ends swap");
}

#[test]
fn a_drag_beside_the_range_or_on_another_lane_selects_anew() {
    let (mut h, lane) = ranged(2953);
    let r0 = range(&h);
    drag(&mut h, Modifiers::NONE, at(lane, 0.7), at(lane, 0.8));
    assert!(range(&h).start() > r0.end(), "a new range beside it");
    let mut h = harness(2954);
    settle(&mut h, 8);
    let [a, b, _] = h.state().sample.tracks;
    let (la, lb) = (lane_rect(&h, a), lane_rect(&h, b));
    drag(&mut h, Modifiers::NONE, at(la, 0.3), at(la, 0.6));
    drag(&mut h, Modifiers::NONE, at(lb, 0.4), at(lb, 0.5));
    assert_eq!(h.state().view.selection().tracks(), Some(&[b][..]), "the range does not cover that lane");
}

#[test]
fn shift_still_extends_and_ctrl_still_scrubs_from_inside() {
    let (mut h, lane) = ranged(2955);
    let r0 = range(&h);
    drag(&mut h, Modifiers::COMMAND, at(lane, 0.4), at(lane, 0.45));
    assert_eq!(range(&h), r0, "a scrub leaves the selection");
    assert!(h.state().view.cursor().is_some());
    drag(&mut h, Modifiers::SHIFT, at(lane, 0.42), at(lane, 0.6));
    assert_eq!(range(&h).start(), r0.start());
    assert!(range(&h).end() > r0.end());
}

#[test]
fn the_pointer_shows_what_a_drag_takes() {
    let (mut h, lane) = ranged(2956);
    assert_eq!(icon_at(&mut h, at(lane, 0.4)), CursorIcon::Grab);
    assert_eq!(icon_at(&mut h, at(lane, 0.3)), CursorIcon::ResizeHorizontal);
    assert_eq!(icon_at(&mut h, at(lane, 0.5)), CursorIcon::ResizeHorizontal);
    assert_eq!(icon_at(&mut h, at(lane, 0.8)), CursorIcon::Default);
    h.event(Event::PointerMoved(at(lane, 0.4)));
    h.event(button(at(lane, 0.4), true));
    h.step();
    h.event(Event::PointerMoved(at(lane, 0.8)));
    h.step();
    assert_eq!(h.output().platform_output.cursor_icon, CursorIcon::Grabbing);
    h.event(button(at(lane, 0.8), false));
    h.step();
}

#[test]
fn a_range_reaching_past_the_window_has_no_end_at_the_window_s_edge() {
    let (mut h, track) = evenly(2957);
    let lane = lane_rect(&h, track);
    let all = TickSpan::new(eventfull_time::Tick(-1_000_000_000_000), eventfull_time::Tick(1_000_000_000_000)).expect("ordered");
    h.state_mut().view.select(Selection::range_only(all));
    h.step();
    assert_eq!(icon_at(&mut h, pos2(lane.left() + 2.0, lane.center().y)), CursorIcon::Grab);
}

#[test]
fn a_moved_range_held_past_the_end_pans_on_with_its_length() {
    let (mut h, lane) = ranged(2958);
    let r0 = range(&h);
    let start = h.state().view.window().start().get();
    h.event(Event::PointerMoved(at(lane, 0.4)));
    h.event(button(at(lane, 0.4), true));
    h.step();
    let past = pos2(lane.right() + 60.0, lane.center().y);
    h.event(Event::PointerMoved(past));
    for _ in 0..20 {
        h.step();
    }
    assert!(h.state().view.window().start().get() > start, "the view pans to later time");
    let r1 = range(&h);
    for _ in 0..10 {
        h.step();
    }
    assert!(range(&h).start() > r1.start(), "the range goes on with the pan");
    assert_eq!(length(range(&h)), length(r0));
    h.event(button(past, false));
    h.step();
}

#[test]
fn a_drag_from_inside_a_rectangle_moves_it_with_the_items_it_covers() {
    let (mut h, track) = evenly(2959);
    let lane = lane_rect(&h, track);
    let key = |pressed| Event::Key {
        key: Key::Num2,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: Modifiers::ALT,
    };
    h.event(key(true));
    h.event(key(false));
    h.step();
    let top = |x: f32| pos2(lane.left() + lane.width() * x, lane.top() + lane.height() * 0.1);
    let low = |x: f32| pos2(lane.left() + lane.width() * x, lane.top() + lane.height() * 0.9);
    drag(&mut h, Modifiers::NONE, top(0.1), low(0.35));
    let (r0, i0) = (range(&h), items(&h));
    assert!(!i0.is_empty(), "marks under the rectangle");
    let before = h.state().view.selection().shape().expect("a shape").clone();
    // the rectangle's tool is still picked: a drag from inside moves, it does not draw
    drag(&mut h, Modifiers::NONE, at(lane, 0.2), at(lane, 0.6));
    let after = h.state().view.selection().shape().expect("still a shape").clone();
    assert_eq!(after.pieces()[0].outline, before.pieces()[0].outline);
    assert_eq!(after.pieces()[0].across, before.pieces()[0].across, "along time only");
    assert_eq!(length(range(&h)), length(r0));
    assert!(range(&h).start() > r0.end(), "it moved past where it was");
    let i1 = items(&h);
    assert!(!i1.is_empty() && i1.iter().all(|i| !i0.contains(i)), "the items it covers now: {i1:?} after {i0:?}");
    drag(&mut h, Modifiers::NONE, top(0.05), low(0.2));
    assert!(range(&h).end() < r0.end(), "a drag beside it draws a new one");
}
