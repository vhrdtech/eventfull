//! The ring about a held sample's dot (TRK-2) draws only where the lane draws that dot: zoomed in, never over dense
//! samples or an envelope.

use egui::{Rect, Shape};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_view::{ViewState, Window};

use crate::widget::{harness_of, settle, state, until};

/// What the phase's lane draws over `span_s` seconds from `start_s`, the cursor between two of its samples: whether
/// it has dots, how many traces, whether envelopes, and how many circles its body shows.
fn drawn_at(start_s: f64, span_s: f64) -> (bool, usize, bool, usize) {
    let mut s = state(3);
    let clock = s.view.clock().clone();
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("window");
    s.view = ViewState::new(clock, window).expect("view");
    let mut h = harness_of(s);
    settle(&mut h, 8);
    let phase = h.state().sample.tracks[2];
    // the phase samples at 10 kHz: half way between its samples at 100 µs and 200 µs past `start_s`
    #[expect(clippy::cast_possible_truncation, reason = "a tick of the test's window")]
    let cursor = Tick((start_s * 1e9) as i64 + 150_000);
    h.state_mut().view.set_cursor(Some(cursor));
    until(&mut h, "the cursor on the phase", |st| {
        let Some(Body::Series(l)) = st.timeline.as_ref().and_then(|t| t.body(phase)) else {
            return false;
        };
        l.cursor.as_ref().is_some_and(|c| c.tick == cursor && c.held.is_some())
    });
    h.step();
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Series(l)) = t.body(phase) else {
        panic!("phase laid out")
    };
    let (dots, traces, envelopes) = (l.dots, l.traces.len(), !l.envelopes.is_empty());
    let body: Rect = t.lane_rect(phase).expect("on screen").intersect(t.bodies_rect().expect("bodies"));
    let circles = h
        .output()
        .shapes
        .iter()
        .filter(|c| matches!(&c.shape, Shape::Circle(k) if body.contains(k.center)))
        .count();
    (dots, traces, envelopes, circles)
}

/// Zoomed in, samples far apart: each channel's held dot gets its ring.
#[test]
fn a_held_dot_is_ringed_where_dots_are_drawn() {
    // 30 samples over the body: tens of points apart
    let (dots, traces, _, circles) = drawn_at(0.01, 0.003);
    assert!(dots && traces > 0, "dots drawn: {dots} {traces}");
    assert_eq!(circles, traces, "a ring about each channel's held dot");
}

/// Samples a couple of points apart: lines without dots, and no ring.
#[test]
fn no_ring_over_a_line_without_dots() {
    // 500 samples over the body: about two points apart
    let (dots, traces, envelopes, circles) = drawn_at(0.01, 0.05);
    assert!(!dots && traces > 0 && !envelopes, "lines without dots: {dots} {traces} {envelopes}");
    assert_eq!(circles, 0, "no ring where no dot is drawn");
}

/// Zoomed out, a min/max envelope: no ring.
#[test]
fn no_ring_over_an_envelope() {
    let (dots, _, envelopes, circles) = drawn_at(0.0, 2.0);
    assert!(!dots && envelopes, "an envelope: {dots} {envelopes}");
    assert_eq!(circles, 0, "no ring over an envelope");
}
