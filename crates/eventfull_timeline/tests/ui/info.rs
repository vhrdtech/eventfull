//! A lane's info window (TL-143): it takes the pointer while over it, the lanes under it none.

use egui::{Event, Modifiers, MouseWheelUnit, Pos2, TouchPhase, Vec2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_view::Window;

use crate::widget::{State, harness_of, settle, state_of, until};

/// Turns the wheel by `delta` at `at` with `modifiers` held, then steps until egui's smoothing has spent it; the view's
/// window after.
fn wheel(h: &mut Harness<'_, State>, at: Pos2, delta: Vec2, modifiers: Modifiers) -> Window {
    h.event(Event::PointerMoved(at));
    h.event(Event::ModifiersChanged(modifiers));
    h.event(Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta,
        phase: TouchPhase::Move,
        modifiers,
    });
    for _ in 0..40 {
        h.step();
    }
    h.event(Event::ModifiersChanged(Modifiers::NONE));
    h.step();
    h.state().view.window()
}

/// The harness over the video sample with the video lane's info window open and read; the video track.
fn opened() -> (Harness<'static, State>, TrackId) {
    let mut h = harness_of(state_of(SampleStore::with_video(5).expect("sample store")));
    settle(&mut h, 8);
    let video = h.state().sample.more[0];
    h.state_mut().timeline.as_mut().expect("timeline").toggle_info(video);
    until(&mut h, "the sheet", |s| s.timeline.as_ref().is_some_and(|t| t.sheet(video).is_some()));
    h.run_steps(2);
    (h, video)
}

/// The pointer and the wheel over a lane's info window leave the lanes under it: no time under the pointer, no pan, no
/// zoom, no scroll; beside the window the same wheel still pans and zooms.
#[test]
fn the_wheel_over_an_info_window_leaves_the_timeline() {
    let (mut h, video) = opened();
    let t = h.state().timeline.as_ref().expect("timeline");
    let sheet = t.info_rect(video).expect("the window shown");
    let lane = t.lane_rect(video).expect("the video's lane");
    let over = sheet.center();
    assert!(t.bodies_rect().expect("the lanes").contains(over), "the window lies over the lanes");
    let beside = egui::pos2(lane.right() - 40.0, lane.center().y);
    assert!(!sheet.contains(beside), "{beside:?} lies beside the window {sheet:?}");

    h.hover_at(beside);
    h.run_steps(2);
    assert!(h.state().view.skim().is_some(), "the pointer beside the window gives the time under it");
    h.hover_at(over);
    h.run_steps(2);
    assert_eq!(h.state().view.skim(), None, "the pointer over the window gives no time of the lanes under it");

    let before = h.state().view.window();
    for (what, delta, mods) in [
        ("a sideways wheel", vec2(-60.0, 0.0), Modifiers::NONE),
        ("Shift and the wheel", vec2(0.0, -60.0), Modifiers::SHIFT),
        ("Ctrl and the wheel", vec2(0.0, 60.0), Modifiers::COMMAND),
        ("the wheel", vec2(0.0, -60.0), Modifiers::NONE),
    ] {
        assert_eq!(wheel(&mut h, over, delta, mods), before, "{what} over the window moves the view");
        let t = h.state().timeline.as_ref().expect("timeline");
        assert_eq!(t.lane_rect(video), Some(lane), "{what} over the window scrolls the lanes");
    }

    let panned = wheel(&mut h, beside, vec2(-60.0, 0.0), Modifiers::NONE);
    assert_ne!(panned, before, "a sideways wheel beside the window pans");
    let zoomed = wheel(&mut h, beside, vec2(0.0, 60.0), Modifiers::COMMAND);
    assert!(
        zoomed.span().get() < panned.span().get(),
        "Ctrl and the wheel beside the window zoom in: {zoomed:?} after {panned:?}"
    );
}

/// A lane's info window has vhrd_egui's compact header: the track's name and a Close button in a band 26 points high
/// at the window's top, no egui title bar; Close closes it.
#[test]
fn an_info_window_has_the_compact_header() {
    let (mut h, video) = opened();
    let window = h.state().timeline.as_ref().expect("timeline").info_rect(video).expect("the window shown");
    let close = h.get_by_label("Close").rect();
    assert!(window.contains_rect(close), "the Close button {close:?} lies in the window {window:?}");
    assert!(
        close.bottom() <= window.top() + ve_theme::window::WINDOW_HEADER_H,
        "the Close button {close:?} lies in the header band at the top of {window:?}"
    );
    h.get_by_label("Close").click();
    h.run_steps(2);
    assert!(h.state().timeline.as_ref().expect("timeline").info_open().is_empty(), "Close closes it");
}
