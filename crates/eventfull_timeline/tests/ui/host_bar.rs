//! The readout bar's parts in a host's bar (TL-233): the window draws no bar of its own, the host's copy of the tools,
//! the chip, its menu and the width button act on the timeline, and the parts give the readout's fields; the host's
//! transport plays (TL-237).

use egui::Modifiers;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_time::{Tick, TickSpan};
use eventfull_timeline::widget::selection_menu_labels;
use eventfull_timeline::window::WIDTH_LABEL;
use eventfull_timeline::window::tools::{CLEAR_LABEL, TOOL_LABEL};
use eventfull_timeline::window::transport::{PAUSE_LABEL, PLAY_LABEL};
use eventfull_view::Selection;
use eventfull_view::shape::SelectTool;

use crate::selection::click;
use crate::shapes::right_click;
use crate::widget::{HOST_BAR_PX, SIZE, State, harness_of, settle, state};

/// The timeline over the sample store of `seed`, its bar's parts in the host's strip.
fn hosted(seed: u64) -> Harness<'static, State> {
    let mut s = state(seed);
    s.host_bar = true;
    let mut h = harness_of(s);
    settle(&mut h, 8);
    h
}

/// Whether `r` lies in the host's strip.
fn in_strip(h: &Harness<'_, State>, r: egui::Rect) -> bool {
    let strip = h.state().host_strip;
    (strip.height() - HOST_BAR_PX).abs() < 0.5 && strip.expand(0.5).contains_rect(r)
}

#[test]
fn the_host_s_tool_buttons_pick_the_tool() {
    let mut h = hosted(2331);
    assert!(!h.state().timeline.as_ref().expect("shown").own_bar());
    // one button of each tool: the host's, the window drawing none
    let label = format!("{TOOL_LABEL} {}", SelectTool::Lasso.title());
    let lasso = h.get_by_label(&label);
    assert!(in_strip(&h, lasso.rect()), "the button sits in the host's strip: {:?}", lasso.rect());
    lasso.click();
    h.run_steps(2);
    assert_eq!(h.state().timeline.as_ref().expect("shown").select_tool(), SelectTool::Lasso);
}

#[test]
fn the_host_s_width_menu_sets_the_window_s_width() {
    let mut h = hosted(2332);
    let button = h.get_by_label_contains(WIDTH_LABEL);
    assert!(in_strip(&h, button.rect()), "the button sits in the host's strip");
    assert!(button.accesskit_node().label().is_some_and(|l| l.contains("2.00 s")), "it shows the window's width");
    button.click();
    h.run_steps(2);
    h.get_by_label("10 ms").click();
    h.run_steps(3);
    crate::glided(&mut h, |s| &s.view);
    assert!((h.state().view.window().span().get() - 0.01).abs() < 1e-9, "the pick sets the width");
}

/// The harness with a range selected.
fn selected(seed: u64) -> Harness<'static, State> {
    let mut h = hosted(seed);
    let span = TickSpan::new(Tick(200_000_000), Tick(600_000_000)).expect("a span");
    h.state_mut().view.select(Selection::range_only(span));
    h.run_steps(2);
    h
}

#[test]
fn the_host_s_chip_clears_the_selection() {
    let mut h = selected(2333);
    let clear = h.get_by_label(CLEAR_LABEL);
    assert!(in_strip(&h, clear.rect()), "the chip sits in the host's strip");
    clear.click();
    h.run_steps(2);
    assert!(h.state().view.selection().is_empty());
}

#[test]
fn the_parts_give_the_cursor_s_field() {
    let mut h = hosted(2334);
    click(&mut h, Modifiers::NONE, egui::pos2(SIZE[0] * 0.6, SIZE[1] * 0.5));
    h.run_steps(2);
    let t = h.state().timeline.as_ref().expect("shown");
    let parts = t.bar_parts().expect("a frame shown");
    assert!(parts.fields().any(|f| f.label == "cursor"), "{:?}", parts.fields().collect::<Vec<_>>());
}

#[test]
fn a_right_click_on_the_host_s_chip_opens_the_selection_s_menu() {
    let mut h = selected(2335);
    let chip = h.get_by_label_contains("selected: ").rect();
    assert!(in_strip(&h, chip), "the chip sits in the host's strip");
    assert!(h.query_by_label(selection_menu_labels::ZOOM).is_none(), "closed before");
    right_click(&mut h, chip.center());
    h.step();
    assert!(h.query_by_label(selection_menu_labels::ZOOM).is_some(), "the menu opens");
}

/// TL-237: the host's copy of the transport plays and pauses the timeline.
#[test]
fn the_host_s_play_button_plays_and_pauses() {
    let mut h = hosted(2337);
    let play = h.get_by_label(PLAY_LABEL);
    assert!(in_strip(&h, play.rect()), "the button sits in the host's strip: {:?}", play.rect());
    play.click();
    h.run_steps(2);
    assert!(h.state().view.transport().playing().is_some(), "the click plays");
    h.get_by_label(PAUSE_LABEL).click();
    h.run_steps(2);
    assert_eq!(h.state().view.transport().playing(), None, "the click again pauses");
}
