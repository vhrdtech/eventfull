//! The readout bar, the ruler and a card say exact places between ticks (TL-396), and whole ticks as before.

use eventfull_time::{AxisAnchor, ClockKey, FloatSecs, Moment, Tick};
use eventfull_view::arrange::{ReadoutField, readout};
use eventfull_view::card::CardClock;
use eventfull_view::ruler::THIN_SPACE;
use eventfull_view::{MomentSpan, Selection, ViewState, Viewport, Window};

use crate::ns;

/// 2 h 30 min in ns.
const FAR: i64 = 9_000_000_000_000;

/// The view on [ns] over 1 ns from tick `at` on.
fn view(at: i64) -> ViewState {
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(at)), FloatSecs::of(0.0), FloatSecs::of(1e-9)).expect("window");
    ViewState::new(ns(), w).expect("same clock")
}

fn moment(tick: i64, num: u128, den: u128) -> Moment {
    Moment::new(Tick(tick), num, den).expect("below one")
}

/// The bar's values by label, without the thin spaces between groups of digits and the spaces that hold a width.
fn fields(v: &ViewState) -> Vec<(String, String)> {
    let plain = |f: ReadoutField| (f.label, f.value.replace([THIN_SPACE, '\u{2007}'], ""));
    readout(v, &[], 10_000.0, &|_| 1.0, 0.0).into_iter().map(plain).collect()
}

fn said(v: &ViewState, label: &str) -> String {
    fields(v).into_iter().find(|(l, _)| l == label).expect("the field").1
}

#[test]
fn a_cursor_and_a_selection_of_300_ps_read_exactly() {
    let mut v = view(4_321);
    v.set_cursor_moment(Some(moment(4_321, 200, 1_000)));
    v.select(Selection::range_only_moments(MomentSpan::between(
        moment(4_321, 200, 1_000),
        moment(4_321, 500, 1_000),
    )));
    assert_eq!(said(&v, "cursor"), "00:00:00.000004321200");
    assert_eq!(said(&v, "selection"), "00:00:00.000004321200 → 00:00:00.000004321500");
    assert_eq!(said(&v, "Δ"), "300 ps · 3.33 GHz");
}

#[test]
fn hours_in_a_femtosecond_is_rounded_to_what_the_zoom_tells_apart() {
    let mut v = view(FAR);
    v.set_cursor_moment(Some(moment(FAR + 1, 300_001, 1_000_000)));
    v.select(Selection::range_only_moments(MomentSpan::between(
        moment(FAR, 1, 1_000_000),
        moment(FAR + 1, 300_001, 1_000_000),
    )));
    assert_eq!(said(&v, "cursor"), "~02:30:00.000000001300", "a point is a picosecond");
    assert_eq!(said(&v, "selection"), "~02:30:00.000000000000 → ~02:30:00.000000001300");
    assert_eq!(said(&v, "Δ"), "1.300 ns · 769.23 MHz");
}

#[test]
fn whole_ticks_read_as_before() {
    let mut v = view(4_321);
    v.set_cursor(Some(Tick(4_321)));
    v.select(Selection::range_only(crate::span(4_321, 4_621)));
    assert_eq!(said(&v, "cursor"), "00:00:00.000004321");
    assert_eq!(said(&v, "selection"), "00:00:00.000004321 → 00:00:00.000004621");
    assert_eq!(said(&v, "Δ"), "300 ns · 3.33 MHz");
}

#[test]
fn a_card_says_a_stretch_between_ticks_and_its_length() {
    let clock = ns();
    let on = CardClock { clock: &clock, point: Some(FloatSecs::of(1e-12)) };
    let text = on.stretch_moments(MomentSpan::between(moment(4_321, 200, 1_000), moment(4_321, 500, 1_000)));
    assert_eq!(text.when.replace(THIN_SPACE, ""), "0:00:00.000004321200 … 0:00:00.000004321500");
    assert_eq!(text.lasts.map(|l| l.to_string()), Some("300 ps".to_owned()));
}

#[test]
fn a_width_of_a_femtosecond_is_taken_hours_from_the_anchor() {
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(9_000.0), FloatSecs::of(10.0)).expect("window");
    let mut v = ViewState::new(ns(), w).expect("same clock");
    v.set_cursor(Some(Tick(9_005 * 1_000_000_000)));
    v.set_span(FloatSecs::of(1e-15)).expect("a femtosecond");
    let w = v.window();
    assert!((w.span().get() - 1e-15).abs() < 1e-18, "{w:?}");
    assert!(w.anchor().tick.0 > FAR, "anchored near: {w:?}");
    let _ = v.axis(Viewport::new(1_000.0).expect("positive")).expect("an axis");
}
