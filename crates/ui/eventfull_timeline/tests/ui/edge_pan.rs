//! A drag along time held past an end of the lanes pans the view (TL-159): a selection's drag past the far end selects
//! on into later time, a scrub past the near end takes the cursor into earlier time, faster the further past, and the
//! pan stops with the release.

use egui::{Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_view::Window;

use crate::widget::{State, harness, settle};

/// The press of the primary button at `pos`, with `modifiers` held.
fn press(pos: Pos2, pressed: bool, modifiers: Modifiers) -> egui::Event {
    egui::Event::PointerButton { pos, button: PointerButton::Primary, pressed, modifiers }
}

/// Presses at `from` with `modifiers`, moves to `to` and holds there for `frames` frames; the window's start after the
/// move's frame and after the hold.
fn hold_past(h: &mut Harness<'_, State>, (from, to): (Pos2, Pos2), modifiers: Modifiers, frames: usize) -> (f64, f64) {
    h.event(egui::Event::ModifiersChanged(modifiers));
    h.event(egui::Event::PointerMoved(from));
    h.event(press(from, true, modifiers));
    h.step();
    let half = Pos2::new(f32::midpoint(from.x, to.x), from.y);
    h.event(egui::Event::PointerMoved(half));
    h.step();
    h.event(egui::Event::PointerMoved(to));
    h.step();
    let start0 = h.state().view.window().start().get();
    for _ in 0..frames {
        h.step();
        assert!(h.ctx.has_requested_repaint(), "a frame past the end asks for the next");
    }
    (start0, h.state().view.window().start().get())
}

/// The lanes' area and the y of the first lane's middle.
fn lanes(h: &Harness<'_, State>) -> (egui::Rect, f32) {
    let t = h.state().timeline.as_ref().expect("timeline");
    let body = t.bodies_rect().expect("lanes on screen");
    let lane = t.lane_rect(h.state().sample.tracks[0]).expect("a lane on screen");
    (body, lane.center().y)
}

#[test]
fn a_selection_dragged_past_the_far_end_pans_to_later_time() {
    let mut h = harness(3);
    settle(&mut h, 8);
    let (body, y) = lanes(&h);
    let span = h.state().view.window().span().get();
    let from = Pos2::new(body.left() + body.width() * 0.5, y);
    let (near, far) = (Pos2::new(body.right() + 10.0, y), Pos2::new(body.right() + 80.0, y));
    let (start0, start1) = hold_past(&mut h, (from, near), Modifiers::NONE, 20);
    assert!(start1 > start0, "the view pans to later time: {start1} after {start0}");
    let slow = start1 - start0;
    let end = |h: &Harness<'_, State>| h.state().view.selection().range().map(|r| r.end()).expect("a range");
    let reach = |h: &Harness<'_, State>| {
        let w = h.state().view.window();
        w.tick_at(h.state().view.clock(), w.start() + w.span(), eventfull_time::Rounding::NearestEven)
            .expect("a tick")
    };
    h.step();
    assert!(end(&h).0.abs_diff(reach(&h).0) <= 20_000_000, "the selection ends at the lanes' end: {:?}", end(&h));
    let before = h.state().view.window().start().get();
    h.event(egui::Event::PointerMoved(far));
    h.step();
    for _ in 0..20 {
        h.step();
    }
    let fast = h.state().view.window().start().get() - before;
    assert!(fast > slow * 2.0, "faster further past: {fast} against {slow}");
    assert!((h.state().view.window().span().get() - span).abs() < 1e-9, "a pan, not a zoom");
    h.event(press(far, false, Modifiers::NONE));
    h.step();
    let still = h.state().view.window().start().get();
    h.run_steps(5);
    assert_eq!(h.state().view.window().start().get(), still, "no pan after the release");
}

#[test]
fn a_scrub_past_the_near_end_pans_to_earlier_time() {
    let mut h = harness(3);
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(1.0), FloatSecs::of(2.0)).expect("window");
    h.state_mut().view.set_window(window).expect("the view takes it");
    settle(&mut h, 8);
    let (body, y) = lanes(&h);
    let from = Pos2::new(body.left() + body.width() * 0.5, y);
    let to = Pos2::new(body.left() - 30.0, y);
    // Ctrl (Cmd on a Mac) makes a lane drag scrub
    let (start0, start1) = hold_past(&mut h, (from, to), Modifiers::COMMAND, 20);
    assert!(start1 < start0, "the view pans to earlier time: {start1} after {start0}");
    let cursor = h.state().view.cursor().expect("a cursor");
    assert!(cursor.0 < 1_000_000_000, "the cursor went before where the view began: {cursor:?}");
    let scrubbed = h.state().moves.last().expect("the cursor moved").to;
    assert_eq!(scrubbed, Some(cursor), "the host hears it");
    h.event(press(to, false, Modifiers::COMMAND));
    h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    h.step();
}
