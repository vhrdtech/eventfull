//! The torch on a wide group (TL-55): its card tells the items at the pointer and what of the group they are, the lane
//! lights that stretch, and P pins it.

use std::collections::BTreeSet;

use egui::{Key, Rect};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_timeline::theme::Motion;
use eventfull_timeline::widget::Timeline;

use crate::hover::{at_along, marks, open_at, popup, size_at};
use crate::pinned::pinned;
use crate::widget::{State, harness_of, last_spotlight, settle, state_of, until};

/// The theme's width of the torch, in points.
const TORCH_PX: f64 = 24.0;
/// Ticks of a millisecond.
const MS: i64 = 1_000_000;
/// The window's length, ms.
const WINDOW_MS: f64 = 2_000.0;

/// The timeline over a track of an instant every millisecond, and that track.
fn steady() -> (Harness<'static, State>, TrackId) {
    let sample = SampleStore::new(9).expect("sample store");
    let last = 1_473;
    let ticks: Vec<i64> = (100..1_374).chain([last + 100]).map(|t| t * MS).collect();
    let track = sample.gapped("steady", &ticks, (last * MS, (last + 50) * MS)).expect("a run");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    (h, track)
}

/// The widest group of `track`: where it is drawn along, and how many items it holds.
fn widest(h: &Harness<'_, State>, track: TrackId) -> ((f64, f64), u64) {
    let wide = |((a, b), _): &((f64, f64), _)| b - a;
    let (along, o) = marks(h, track).into_iter().max_by(|x, y| wide(x).total_cmp(&wide(y))).expect("a mark");
    (along, o.end - o.start)
}

/// The texts of the card on screen.
fn card(h: &Harness<'_, State>) -> Vec<String> {
    popup(h).map_or_else(Vec::new, |r| texts_in(h, r))
}

/// The texts drawn in `r`.
fn texts_in(h: &Harness<'_, State>, r: Rect) -> Vec<String> {
    h.query_all_by(|n| n.label().is_some() || n.value().is_some())
        .filter(|n| r.expand(1.0).contains_rect(n.rect()))
        .filter_map(|n| n.accesskit_node().label().or_else(|| n.accesskit_node().value()))
        .collect()
}

/// The number the card's title starts with.
fn told(card: &[String]) -> u64 {
    let title = card.iter().find_map(|t| t.strip_suffix(" items")).unwrap_or_else(|| panic!("a title: {card:?}"));
    title.replace('\u{2009}', "").parse().expect("a count")
}

/// The card tells the items in reach of the pointer and the whole group in a line, and the lane lights that reach.
#[test]
fn a_wide_group_s_card_tells_what_is_at_the_pointer() {
    let (mut h, track) = steady();
    let ((a, b), n) = widest(&h, track);
    assert_eq!(n, 1_274, "one group");
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("on screen");
    let in_reach = TORCH_PX / f64::from(lane.width()) * WINDOW_MS;
    let mut stretches = BTreeSet::new();
    for share in [0.0, 0.3, 0.7, 1.0] {
        let along = a + (b - a) * share;
        let at = at_along(&h, track, along);
        size_at(&mut h, at);
        h.run_steps(30);
        let says = card(&h);
        #[expect(clippy::cast_precision_loss, reason = "a small count")]
        let off = (told(&says) as f64 - in_reach).abs();
        assert!(off <= 2.0, "at {share}: about {in_reach} items in reach: {says:?}");
        assert!(says.iter().any(|t| t == "of 1\u{2009}274 in ~1.27 s"), "the whole group: {says:?}");
        assert!(says.iter().any(|t| t == "1 kHz"), "its rate: {says:?}");
        stretches.insert(says.iter().find(|t| t.contains('\u{2026}')).expect("from when to when").clone());
        let (from, to) = last_spotlight(h.state(), track).and_then(|s| s.torch).expect("the torch");
        assert!(
            (to - from - TORCH_PX).abs() < 1e-6 && from >= a - 1e-6 && to <= b + 1e-6,
            "{from} to {to} in {a} to {b}"
        );
        assert!(from - 0.5 <= along && along <= to + 0.5, "at the pointer {along}: {from} to {to}");
    }
    assert_eq!(stretches.len(), 4, "another stretch at each place: {stretches:?}");
}

/// While the pointer moves along the group the light follows in every frame, and the card's numbers change at most every
/// [Motion::card_update], its size and rows standing.
#[test]
fn the_card_s_numbers_can_be_read_under_a_moving_pointer() {
    let (mut h, track) = steady();
    let ((a, _), _) = widest(&h, track);
    let first = at_along(&h, track, a + 100.0);
    let size = size_at(&mut h, first);
    h.run_steps(30);
    let rows = card(&h).len();
    let (mut says, mut changes) = (card(&h), 0);
    let mut lit = last_spotlight(h.state(), track).and_then(|s| s.torch).expect("the torch").0;
    for frame in 1..=60_u8 {
        let to = at_along(&h, track, a + 100.0 + 4.0 * f64::from(frame));
        h.hover_at(to);
        h.step();
        let now = last_spotlight(h.state(), track).filter(|s| s.strength.to_bits() == 1.0_f32.to_bits());
        let now = now.and_then(|s| s.torch).expect("lit in every frame").0;
        assert!((now - lit - 4.0).abs() < 1.5, "frame {frame}: from {lit} to {now}");
        lit = now;
        let text = card(&h);
        assert_eq!(text.len(), rows, "frame {frame}: the same rows: {text:?}");
        changes += usize::from(text != says);
        says = text;
    }
    let most = 1.0 / Motion::DEFAULT.card_update.as_secs_f64();
    #[expect(clippy::cast_precision_loss, reason = "a small count")]
    let changed = changes as f64;
    assert!((2.0..=most).contains(&changed), "{changes} changes in a second");
    let now = popup(&h).expect("up").size();
    assert!((now - size).length() < 12.0, "from {size:?} to {now:?}");
}

/// The torch is as wide as the theme says, from the next frame on, and the card tells what is in it.
#[test]
fn the_torch_is_as_wide_as_the_theme_says() {
    let (mut h, track) = steady();
    let ((a, b), _) = widest(&h, track);
    let at = at_along(&h, track, f64::midpoint(a, b));
    size_at(&mut h, at);
    h.run_steps(30);
    let narrow = told(&card(&h));
    for width in [8.0_f32, 100.0] {
        h.state_mut().torch_px = Some(width);
        h.step();
        let (from, to) = last_spotlight(h.state(), track).and_then(|s| s.torch).expect("the torch");
        assert!((to - from - f64::from(width)).abs() < 1e-6, "{width}: {from} to {to}");
    }
    h.run_steps(30);
    let wide = told(&card(&h));
    assert!(wide > narrow * 3, "{wide} items in 100 points, {narrow} in 24");
}

/// P pins what the card on screen says, though the pointer moved on since.
#[test]
fn p_pins_the_stretch_shown() {
    let (mut h, track) = steady();
    let ((a, _), _) = widest(&h, track);
    let at = at_along(&h, track, a + 200.0);
    open_at(&mut h, at);
    h.run_steps(30);
    let shown = card(&h);
    let stretch = shown.iter().find(|t| t.contains('\u{2026}')).expect("from when to when").clone();
    let on = at_along(&h, track, a + 206.0);
    h.hover_at(on);
    h.key_press(Key::P);
    until(&mut h, "pinned", |s| pinned(s).first().is_some_and(|p| p.rect.is_some()));
    h.event(egui::Event::PointerGone);
    until(&mut h, "the hover card down", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_none());
    let [pin] = &pinned(h.state())[..] else { panic!("one card") };
    assert_eq!(pin.count, told(&shown), "the items shown");
    // item 0 is at 100 ms
    assert!(stretch.starts_with(&format!("0:00:00.{:03} ", 100 + pin.first)), "from {}: {stretch}", pin.first);
}
