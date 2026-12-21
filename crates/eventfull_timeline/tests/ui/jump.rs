//! A lane's jump buttons and keys (TL-27): shown near a lane's ends while the pointer is there, they move the view to the
//! track's previous or next data outside the window, the zoom kept; with nowhere to go they show disabled and say why.

use egui::{Pos2, Rect, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::widget::JUMP_REACH_PX;
use eventfull_view::edit::KeyChord;
use eventfull_view::{ViewState, Window};

use crate::widget::{State, drag, harness_of, settle, state_of};

/// The state over `sample` with the window `span_s` long from `start_s` on the 1 ns clock.
fn zoomed(sample: SampleStore, start_s: f64, span_s: f64) -> State {
    let mut s = state_of(sample);
    let clock = s.view.clock().clone();
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("window");
    s.view = ViewState::new(clock, window).expect("view");
    s
}

/// The body of `track`'s lane on screen.
fn lane(h: &Harness<'_, State>, track: TrackId) -> Rect {
    h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("lane on screen")
}

/// Steps with the pointer at `at` until the button whose label starts with `what` shows `enabled`; its box.
fn button(h: &mut Harness<'_, State>, at: Pos2, what: &str, enabled: bool) -> Rect {
    h.hover_at(at);
    for _ in 0..100 {
        h.step();
        if let Some(n) = h.query_by_label_contains(what)
            && n.accesskit_node().is_disabled() != enabled
        {
            return n.rect();
        }
    }
    panic!("{what} not {} after 100 frames", if enabled { "enabled" } else { "disabled" });
}

/// Steps with the pointer near `at` until the button whose label starts with `what` shows, then over it until its
/// tooltip says `why`; its box.
fn disabled(h: &mut Harness<'_, State>, at: Pos2, what: &str, why: &str) -> Rect {
    let r = button(h, at, what, false);
    h.hover_at(r.center());
    for _ in 0..100 {
        h.step();
        if h.query_by_label(why).is_some() {
            assert!(h.get_by_label_contains(what).accesskit_node().is_disabled(), "{what} disabled");
            return r;
        }
    }
    let said: Vec<String> = h.query_all_by_label_contains(" the view").filter_map(|n| n.accesskit_node().label()).collect();
    panic!("{what} never said {why:?}: {said:?}");
}

/// The view `v` centred on `t`, its zoom kept.
fn centred(v: &ViewState, t: i64) -> Window {
    let mut v = v.clone();
    v.set_glide_length(core::time::Duration::ZERO);
    v.centre_on(Tick(t)).expect("centres");
    v.window()
}

/// The item starts of `track` in the sample's run.
fn starts(s: &SampleStore, track: TrackId) -> Vec<i64> {
    let run = s.store.read_run(s.run).expect("the run reads");
    let reads = run.chain_of(track).event_reads(track).expect("event reads");
    reads.iter_times(0..reads.end_ordinal()).map(|t| t.expect("an item reads").start).collect()
}

#[test]
fn an_event_lane_jumps_by_its_end_buttons_and_keys() {
    let sample = SampleStore::new(41).expect("sample store");
    let frames = sample.tracks[0];
    let starts = starts(&sample, frames);
    let mut h = harness_of(zoomed(sample, -0.01, 0.01));
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    settle(&mut h, 8);
    let body = lane(&h, frames);
    assert!(h.query_by_label_contains("Next item").is_none(), "no button while the pointer is away");

    // before the first item: the previous button says why it does nothing
    let left = pos2(body.left() + JUMP_REACH_PX / 2.0, body.center().y);
    let prev = disabled(&mut h, left, "Previous item", "No item starts before the view on this track");
    drag(&mut h, prev.center(), egui::Vec2::ZERO, egui::PointerButton::Primary);
    assert_eq!(h.state().view.cursor(), None, "a click on a button does not put the cursor");

    // the next button centres the first item, the zoom kept, the cursor where it was
    let right = pos2(body.right() - JUMP_REACH_PX / 2.0, body.center().y);
    let next = button(&mut h, right, "Next item", true);
    let span = h.state().view.window().span().get();
    let want = centred(&h.state().view, starts[0]);
    drag(&mut h, next.center(), egui::Vec2::ZERO, egui::PointerButton::Primary);
    crate::glided(&mut h, |s| &s.view);
    assert_eq!(h.state().view.window(), want, "centred on the first item");
    assert!((h.state().view.window().span().get() - span).abs() < 1e-12, "the zoom kept");
    assert_eq!(h.state().view.cursor(), None, "the cursor stays");

    // `]` goes on to the first item starting at or past the window's end
    button(&mut h, right, "Next item", true);
    let end = h.state().view.window().visible(h.state().view.clock()).expect("ticks").end().0;
    let after = *starts.iter().find(|t| **t >= end).expect("an item past the window");
    let want = centred(&h.state().view, after);
    h.key_press(egui::Key::CloseBracket);
    h.step();
    crate::glided(&mut h, |s| &s.view);
    assert_eq!(h.state().view.window(), want, "] centres the next item outside the window");

    // `[` goes back to the last item starting before the window
    button(&mut h, right, "Next item", true);
    let start = h.state().view.window().visible(h.state().view.clock()).expect("ticks").start().0;
    let before = *starts.iter().rev().find(|t| **t < start).expect("an item before the window");
    let want = centred(&h.state().view, before);
    h.key_press(egui::Key::OpenBracket);
    h.step();
    crate::glided(&mut h, |s| &s.view);
    assert_eq!(h.state().view.window(), want, "[ centres the previous item outside the window");
}

#[test]
fn a_series_lane_jumps_between_stretches_across_gaps() {
    const MS: i64 = 1_000_000;
    let sample = SampleStore::new(42).expect("sample store");
    let gaps = sample
        .gapped_series("gaps", eventfull_time::Ticks(MS), &[(0, 100), (500 * MS, 100), (1500 * MS, 100)])
        .expect("a gapped series");
    let mut h = harness_of(zoomed(sample, 0.0, 0.2));
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    settle(&mut h, 8);
    let body = lane(&h, gaps);
    let right = pos2(body.right() - JUMP_REACH_PX / 2.0, body.center().y);
    for start in [500 * MS, 1500 * MS] {
        let next = button(&mut h, right, "Next stretch", true);
        let want = centred(&h.state().view, start);
        drag(&mut h, next.center(), egui::Vec2::ZERO, egui::PointerButton::Primary);
        crate::glided(&mut h, |s| &s.view);
        assert_eq!(h.state().view.window(), want, "centred on the stretch at {start}");
    }
    disabled(
        &mut h,
        right,
        "Next stretch",
        "No stretch of samples starts after a gap past the view on this track",
    );
    let left = pos2(body.left() + JUMP_REACH_PX / 2.0, body.center().y);
    let prev = button(&mut h, left, "Previous stretch", true);
    let want = centred(&h.state().view, 599 * MS);
    drag(&mut h, prev.center(), egui::Vec2::ZERO, egui::PointerButton::Primary);
    crate::glided(&mut h, |s| &s.view);
    assert_eq!(h.state().view.window(), want, "centred on the last sample of the stretch before");
}

#[test]
fn a_jump_key_the_host_rebinds_jumps_and_its_old_key_does_not() {
    let sample = SampleStore::new(41).expect("sample store");
    let frames = sample.tracks[0];
    let starts = starts(&sample, frames);
    let mut h = harness_of(zoomed(sample, -0.01, 0.01));
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    let mut map = eventfull_view::InputMap::default();
    map.keys
        .bind("lanes.jump_after", vec![KeyChord::parse("Period").expect("a chord")])
        .expect("a free chord");
    eventfull_timeline::input::set_input_map(&h.ctx, map);
    settle(&mut h, 8);
    let body = lane(&h, frames);
    let right = pos2(body.right() - JUMP_REACH_PX / 2.0, body.center().y);
    assert_eq!(
        eventfull_timeline::input::key_label(&h.ctx, "lanes.jump_after").as_deref(),
        Some("."),
        "the jump button's tooltip names the new key"
    );
    button(&mut h, right, "Next item", true);
    let window = h.state().view.window();
    h.key_press(egui::Key::CloseBracket);
    h.step();
    assert_eq!(h.state().view.window(), window, "] is no jump key any more");
    let end = h.state().view.window().visible(h.state().view.clock()).expect("ticks").end().0;
    let after = *starts.iter().find(|t| **t >= end).expect("an item past the window");
    let want = centred(&h.state().view, after);
    h.key_press(egui::Key::Period);
    h.step();
    crate::glided(&mut h, |s| &s.view);
    assert_eq!(h.state().view.window(), want, ". centres the next item outside the window");
}
