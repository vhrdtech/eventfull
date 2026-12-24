//! The dimming around the pointed marks in the widget (TL-206): marks sliding under the pointer never dim their lane, a
//! dense lane crossed is dimmed once, and what the host reads of the pointer answers at once all the same.

use core::time::Duration;

use egui::{Pos2, pos2};
use egui_kittest::Harness;
use eventfull_core::TrackId;
use eventfull_time::FloatSecs;
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Motion;
use eventfull_view::Window;

use crate::live_steady::{Live, SETTLE_FRAMES, said};
use crate::widget::{State, harness, last_spotlight, settle};

/// The rule with a wait and an easing, as a host may set them.
const EASED: Motion = Motion {
    dim_settle: Duration::from_millis(200),
    dim_hold: Duration::from_millis(400),
    ..Motion::DEFAULT.eased(Duration::from_millis(150))
};
/// Marks the pointer crosses.
const CROSSED: usize = 20;
/// A followed window whose marks take seconds to cross it, a few points a frame.
const SLOW_S: f64 = 5.0;
/// A window with marks enough to cross.
const DENSE_S: f64 = 14.0;

/// The frames of 1/60 s in `time`, and three more: the frame that takes the pointer in and the last one's rounding.
fn frames(time: Duration) -> usize {
    usize::try_from(time.as_millis() * 60 / 1000).expect("a short time") + 3
}

/// How strongly `track`'s lane was dimmed in the last frame.
fn strength(h: &Harness<'_, State>, track: TrackId) -> f32 {
    last_spotlight(h.state(), track).map_or(0.0, |s| s.strength)
}

/// The dimming of `track`'s lane in each of the next `n` frames.
fn over(h: &mut Harness<'_, State>, track: TrackId, n: usize) -> Vec<f32> {
    (0..n)
        .map(|_| {
            h.step();
            strength(h, track)
        })
        .collect()
}

/// The middles on screen of [CROSSED] marks of `track`'s lane, one after the other.
fn row_of_marks(h: &Harness<'_, State>, track: TrackId) -> Vec<Pos2> {
    let t = h.state().timeline.as_ref().expect("a timeline");
    let rect = t.lane_rect(track).expect("on screen");
    let Some(Body::Events(lane)) = t.body(track) else {
        panic!("an event lane")
    };
    let marks = lane.marks.iter().filter(|m| m.along0 > 10.0 && m.along1 - m.along0 >= 1.0).take(CROSSED);
    #[expect(clippy::cast_possible_truncation, reason = "points on screen")]
    let at: Vec<_> = marks
        .map(|m| pos2(rect.min.x + f64::midpoint(m.along0, m.along1) as f32, rect.center().y))
        .collect();
    assert_eq!(at.len(), CROSSED, "marks to cross");
    at
}

/// The sample's frames lane, the pointer at rest on the first of the marks given; what the lane was dimmed by since.
fn pointed(motion: Motion) -> (Harness<'static, State>, TrackId, Vec<Pos2>, Vec<f32>) {
    let mut h = harness(5);
    let s = h.state_mut();
    s.motion = Some(motion);
    let window = Window::new(s.view.window().anchor(), FloatSecs::of(0.0), FloatSecs::of(DENSE_S)).expect("a window");
    s.view.set_window(window).expect("shown");
    settle(&mut h, 8);
    let track = h.state().sample.tracks[0];
    let marks = row_of_marks(&h, track);
    h.hover_at(marks[0]);
    let rest = over(&mut h, track, frames(motion.dim_settle + motion.dim_ease));
    (h, track, marks, rest)
}

/// Marks of a followed live lane slide under a pointer, at rest and moving along: three seconds, never dimmed. What is
/// under it is told all the while.
#[test]
fn marks_sliding_under_the_pointer_dim_nothing() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut live = Live::new(&mut h);
    for _ in 0..SETTLE_FRAMES {
        live.frame(&mut h);
    }
    let bus = live.bus.track;
    let at = h.state().timeline.as_ref().and_then(|t| t.lane_rect(bus)).expect("on screen").center();
    for moving in [false, true] {
        let mut picked = 0;
        for k in 0..180_u8 {
            h.hover_at(if moving { at + egui::vec2(f32::from(k), 0.0) } else { at });
            live.frame(&mut h);
            assert_eq!(strength(&h, bus), 0.0, "frame {k}, moving {moving}: dimmed");
            picked += usize::from(h.state().timeline.as_ref().and_then(|t| t.hovered()).is_some());
        }
        assert!((10..180).contains(&picked), "marks came and went under the pointer: {picked} of 180 frames");
    }
    live.close();
}

/// The card over a followed live lane keeps its item while the pointer moves along, whatever slides past; once the
/// pointer rests, it is about what is there.
#[test]
fn the_card_keeps_its_item_while_marks_slide_past() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let mut live = Live::over(&mut h, SLOW_S);
    for _ in 0..SETTLE_FRAMES {
        live.frame(&mut h);
    }
    let card = |h: &Harness<'_, State>| {
        let rect = h.state().timeline.as_ref().and_then(eventfull_timeline::widget::Timeline::hover_popup)?;
        // past the numbers of the lane under the card
        let texts = said(h, rect).into_iter().map(|s| s.text).skip_while(|t| !t.ends_with(" items"));
        Some((rect.size(), texts.collect::<Vec<_>>()))
    };
    let rect = h.state().timeline.as_ref().and_then(|t| t.lane_rect(live.bus.track)).expect("on screen");
    let mut at = pos2(rect.max.x - rect.width() * 0.3, rect.center().y);
    h.hover_at(at);
    let mut up = None;
    for _ in 0..60 {
        live.frame(&mut h);
        up = card(&h);
        if up.as_ref().is_some_and(|(_, texts)| !texts.is_empty()) {
            break;
        }
    }
    assert!(up.is_some(), "a card over the rested pointer");
    live.frame(&mut h);
    let first = card(&h);
    assert!(first.as_ref().is_some_and(|(_, texts)| !texts.is_empty()), "of an item: {first:?}");
    // the item slides toward the start in a second or so: a part of that, against its way
    for k in 0..20 {
        at.x -= 1.0;
        h.hover_at(at);
        live.frame(&mut h);
        assert_eq!(card(&h), first, "frame {k}: the card changed");
    }
    live.close();
}

/// The pointer resting on a mark dims the lane after the settle time, eased, and it stays so without asking for frames.
#[test]
fn a_mark_rested_on_dims_its_lane_and_it_stays() {
    let (mut h, track, _, rest) = pointed(EASED);
    let settling = frames(EASED.dim_settle) - 6;
    assert!(rest[..settling].iter().all(|s| *s == 0.0), "not before it settled: {rest:?}");
    assert!(rest.is_sorted(), "it only rises: {rest:?}");
    assert!(rest.iter().any(|s| *s > 0.0 && *s < 1.0), "it eases in: {rest:?}");
    let stays = over(&mut h, track, 120);
    assert!(stays.iter().all(|s| *s == 1.0), "dimmed while the pointer rests: {stays:?}");
    let next = h.output().viewport_output.values().map(|v| v.repaint_delay).min();
    assert_eq!(next, Some(Duration::MAX), "no frame asked for at rest");
}

/// A pointer crossing a dense lane dims it once: the light goes along, and it eases out once the pointer left.
#[test]
fn crossing_marks_dims_the_lane_once() {
    let (mut h, track, marks, mut all) = pointed(EASED);
    let mut picks = 0;
    for w in marks.windows(2) {
        let before = last_spotlight(h.state(), track).expect("dimmed").on;
        for at in [w[0].lerp(w[1], 0.5), w[1]] {
            h.hover_at(at);
            all.extend(over(&mut h, track, 2));
        }
        picks += usize::from(last_spotlight(h.state(), track).expect("dimmed").on != before);
    }
    assert_eq!(picks, CROSSED - 1, "the light went along to every mark");
    h.hover_at(pos2(marks[0].x, 4.0));
    all.extend(over(&mut h, track, frames(EASED.dim_hold + EASED.dim_ease)));
    assert_eq!(all.last(), Some(&0.0), "gone after the pointer left: {all:?}");
    let top = all.iter().position(|s| *s == 1.0).expect("dimmed in full");
    assert!(all[..top].is_sorted(), "it rises once: {all:?}");
    assert!(all[top..].iter().rev().is_sorted(), "it falls once: {all:?}");
}

/// By default the lane is dimmed in full in the first frame the pointer is on a mark, the card is up with it, and going
/// from mark to mark never flashes.
#[test]
fn by_default_the_light_is_there_in_the_first_frame() {
    let (mut h, track, marks, _) = pointed(Motion::DEFAULT);
    let away = pos2(marks[0].x, 4.0);
    h.hover_at(away);
    let gone = over(&mut h, track, frames(Motion::DEFAULT.dim_hold));
    assert_eq!(gone.last(), Some(&0.0), "gone after the pointer left: {gone:?}");
    h.run_steps(30);
    let card = |h: &Harness<'_, State>| h.state().timeline.as_ref().and_then(eventfull_timeline::widget::Timeline::hover_popup);
    assert!(card(&h).is_none(), "the card went too");
    let mut all = Vec::new();
    for w in marks.windows(2) {
        for at in [w[0], w[0].lerp(w[1], 0.5), w[1]] {
            h.hover_at(at);
            h.step();
            all.push(strength(&h, track));
            assert!(card(&h).is_some(), "the card is up with the light");
        }
    }
    assert!(all.iter().all(|s| *s == 1.0), "in full from the first frame on: {all:?}");
}

/// The host switches the light off and on; what is under the pointer is told all the same.
#[test]
fn switched_off_no_lane_dims() {
    let (mut h, track, _, _) = pointed(Motion::DEFAULT);
    // the window was just set: its content counts as moving for a while
    over(&mut h, track, frames(Motion::DEFAULT.still));
    assert_eq!(strength(&h, track), 1.0);
    for (on, expected) in [(false, 0.0), (true, 1.0)] {
        h.state_mut().timeline.as_mut().expect("a timeline").set_spotlight(on);
        h.step();
        assert_eq!(strength(&h, track), expected, "in the next frame");
        assert!(h.state().timeline.as_ref().and_then(|t| t.hovered()).is_some(), "still told");
    }
}

/// With less motion the lane dims and clears at once, by the same rule.
#[test]
fn without_motion_the_dimming_steps() {
    let motion = Motion { dim_ease: Duration::ZERO, ..EASED };
    let (mut h, track, marks, mut all) = pointed(motion);
    h.hover_at(pos2(marks[0].x, 4.0));
    all.extend(over(&mut h, track, frames(motion.dim_hold)));
    assert!(all.iter().all(|s| *s == 0.0 || *s == 1.0), "no easing: {all:?}");
    let changes = all.windows(2).filter(|w| w[0].to_bits() != w[1].to_bits()).count();
    assert_eq!((changes, all.last()), (2, Some(&0.0)), "on once, off once: {all:?}");
}
