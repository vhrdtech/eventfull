//! The distribution histogram (AX-2): a drag across its bars highlights their items in a linked timeline view, a fit
//! over the selection finds the power law the bursts were drawn from.

use egui::{Event, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use egui_kittest::{Harness, SnapshotOptions};
use eventfull_core::{BURST_PATH, ItemsOwned, RunId, TrackId};
use eventfull_samples::bursts::burst_items;
use eventfull_samples::{events_run, ns_clock};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::histogram::{HistogramResponse, HistogramView};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_view::decode::{BURST_ENERGY_UNIT, Decoders, NumberField};
use eventfull_view::histogram::{Bins, Measure, Quantity, Range, Settings, TrackValues};
use eventfull_view::{Highlight, ViewContext, ViewLink, ViewState, Window};

use crate::cpu_harness;

const SIZE: [f32; 2] = [640.0, 360.0];
const RUN: RunId = RunId { record: [7; 16], nonce: 2 };
const TRACK: TrackId = TrackId(1);
/// The bursts' energies' density exponent.
const ALPHA: f64 = 1.8;
const BURSTS: usize = 4000;

struct State {
    ctx: ViewContext,
    histogram: HistogramView,
    /// The timeline's view, linked to the same context.
    timeline: ViewState,
    values: TrackValues,
    /// Each item's energy, by ordinal, decoded apart from the view.
    energy: Vec<f64>,
    last: Option<HistogramResponse>,
}

/// The bursts' energies read in full, and each one's decoded from the items written.
fn energies() -> (TrackValues, Vec<f64>) {
    let items = burst_items(BURSTS, ALPHA, 31).expect("bursts");
    let decoder = Decoders::default().for_track(&ItemsOwned::ShrinkWrap(eventfull_core::type_ref_owned(BURST_PATH)));
    let each = items.iter().map(|it| decoder.number(&it.payload, 0, "energy").expect("an energy")).collect();
    let run = events_run(ns_clock().expect("clock"), "bursts", items).expect("run");
    let reads = run.reads().expect("reads");
    let energy = Quantity::Field(NumberField::with_unit("energy", BURST_ENERGY_UNIT));
    let mut v = TrackValues::new((RUN, TRACK), energy, decoder, run.clock());
    while !v.catch_up(&reads, 1 << 20).expect("reads") {}
    assert_eq!(v.distribution().len(), BURSTS);
    (v, each)
}

fn harness(settings: Settings) -> Harness<'static, State> {
    let clock = ns_clock().expect("clock");
    let ctx = ViewContext::new(clock.key());
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(80.0)).expect("window");
    let mut timeline = ViewState::new(clock, window).expect("view");
    timeline.link(&ctx).expect("same clock");
    let histogram = HistogramView::new(&ctx, settings);
    let theme = Theme::of(Mode::Light);
    let (values, energy) = energies();
    let state = State { ctx, histogram, timeline, values, energy, last: None };
    let mut h = cpu_harness().with_size(vec2(SIZE[0], SIZE[1])).with_step_dt(1.0 / 60.0).build_ui_state(
        move |ui, s: &mut State| {
            if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
                return;
            }
            let rect = Rect::from_min_size(Pos2::ZERO, vec2(SIZE[0], SIZE[1]));
            s.last = Some(s.histogram.show(ui, rect, &theme, &s.values));
            s.timeline.sync();
        },
        state,
    );
    h.run_steps(3);
    h
}

/// The middle of bar `bin` on the screen, half way up the plot.
fn bar(h: &Harness<'_, State>, bin: usize) -> Pos2 {
    let r = h.state().last.as_ref().expect("drawn");
    let plot = r.plot.as_ref().expect("bars");
    let b = plot.bars.iter().find(|b| b.bin == bin).expect("a bar of the bin");
    pos2(r.plot_rect.left() + f64::midpoint(b.x.0, b.x.1) as f32, r.plot_rect.center().y)
}

fn bins(h: &Harness<'_, State>) -> Bins {
    let s = h.state();
    Bins::new(s.values.distribution(), s.histogram.settings()).expect("bins")
}

fn drag(h: &mut Harness<'_, State>, from: Pos2, to: Pos2) {
    let press = |pos, pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(Event::PointerMoved(from));
    h.event(press(from, true));
    h.step();
    for k in 1..=4 {
        h.event(Event::PointerMoved(from + (to - from) * (k as f32 / 4.0)));
        h.step();
    }
    h.event(press(to, false));
    h.run_steps(2);
}

/// The items whose energy lies in `r`, as ordinals.
fn items_in(energy: &[f64], r: Range) -> Vec<u64> {
    energy.iter().enumerate().filter(|(_, e)| r.contains(**e)).map(|(i, _)| i as u64).collect()
}

#[test]
fn dragging_across_bars_highlights_their_items_in_the_timeline() {
    let mut h = harness(Settings::default());
    assert!(h.get_by_label("Fit selection").accesskit_node().is_disabled(), "nothing selected yet");
    assert_eq!(h.state().ctx.get().1.highlight, None);
    let (from, to) = (bar(&h, 1), bar(&h, 3));
    drag(&mut h, to, from);

    let selected = h.state().histogram.selected().expect("a selection");
    let edges = bins(&h).edges().to_vec();
    assert_eq!(selected.lo, edges[1], "snapped to bin 1's lower edge, dragged either way");
    assert!(selected.hi < edges[4] && selected.hi >= edges[3], "up to bin 3's upper edge");
    assert!(selected.lo > edges[0], "bin 0 left out");

    let shared = h.state().ctx.get().1.highlight.expect("a highlight in the context");
    assert_eq!((shared.run, shared.track), (RUN, TRACK));
    let expected = items_in(&h.state().energy, selected);
    assert!(expected.len() > 1, "a few items: {expected:?}");
    assert_eq!(shared.ordinals(), expected.as_slice(), "exactly the items in the bins");
    assert_eq!(h.state().timeline.highlight(), Some(&shared), "the linked timeline takes it");
    assert!(!h.get_by_label("Fit selection").accesskit_node().is_disabled());

    h.get_by_label("Clear").click();
    h.run_steps(2);
    assert_eq!(h.state().histogram.selected(), None);
    assert_eq!(h.state().ctx.get().1.highlight, None, "cleared in the context");
    assert_eq!(h.state().timeline.highlight(), None, "and in the timeline");
}

#[test]
fn picked_bars_are_marked_by_a_thin_red_edge_only() {
    let mut h = harness(Settings::default());
    let (from, to) = (bar(&h, 1), bar(&h, 3));
    drag(&mut h, from, to);
    assert!(h.state().histogram.selected().is_some(), "bars are picked");

    let accent = Theme::of(Mode::Light).colors.accent;
    assert_eq!(crate::texts_in(&h, accent), Vec::<String>::new(), "the range picked reads in the ink");
    let plot = h.state().last.as_ref().expect("drawn").plot_rect;
    let mut red = crate::fills_in(&h, accent);
    red.retain(|r| plot.contains_rect(*r));
    assert_eq!(red.len(), 1, "one edge under the picked bars, no bar filled: {red:?}");
    let edge = red[0];
    assert!(edge.height() <= Theme::of(Mode::Light).sizes.selected_bar_px, "thin: {edge:?}");
    assert!(edge.left() < from.x && to.x < edge.right(), "it spans the bars picked: {edge:?}");
}

#[test]
fn a_click_selects_one_bin_and_a_click_off_the_bars_ends_it() {
    let mut h = harness(Settings::default());
    let p = bar(&h, 2);
    h.event(Event::PointerMoved(p));
    let press = |pressed| Event::PointerButton {
        pos: p,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(press(true));
    h.step();
    h.event(press(false));
    h.run_steps(2);
    let edges = bins(&h).edges().to_vec();
    let selected = h.state().histogram.selected().expect("one bin");
    assert_eq!(selected.lo, edges[2]);
    assert_eq!(selected.hi, edges[3].next_down());

    let off = h.state().last.as_ref().expect("drawn").plot_rect.left_bottom() - vec2(20.0, -10.0);
    h.event(Event::PointerMoved(off));
    let press = |pressed| Event::PointerButton {
        pos: off,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(press(true));
    h.step();
    h.event(press(false));
    h.run_steps(2);
    assert_eq!(h.state().histogram.selected(), None);
    assert_eq!(h.state().timeline.highlight(), None);
}

#[test]
fn another_views_highlight_ends_the_selection() {
    let mut h = harness(Settings::default());
    let (from, to) = (bar(&h, 0), bar(&h, 1));
    drag(&mut h, from, to);
    assert!(h.state().histogram.selected().is_some());
    let mut other = ViewLink::new(&h.state().ctx);
    other.push(|s| s.highlight = Some(Highlight::new((RUN, TRACK), vec![1, 2, 3])));
    h.run_steps(2);
    assert_eq!(h.state().histogram.selected(), None, "the other view's highlight wins");
    assert_eq!(
        h.state().ctx.get().1.highlight.map(|x| x.ordinals().to_vec()),
        Some(vec![1, 2, 3]),
        "left as it set it"
    );
}

#[test]
fn a_fit_over_the_selected_tail_finds_the_exponent_and_draws_it() {
    let settings = Settings { measure: Measure::Ccdf, ..Settings::log_log() };
    let mut h = harness(settings);
    let last = bins(&h).counts().len() - 1;
    let (from, to) = (bar(&h, 0), bar(&h, last * 2 / 3));
    drag(&mut h, from, to);
    h.get_by_label("Fit selection").click();
    h.run_steps(2);
    let fit = h.state().histogram.fit().expect("a fit");
    assert!((fit.alpha - ALPHA).abs() < 3.0 * fit.sigma + 0.02, "{fit:?}");
    // egui draws one sign for every character no font has
    let drawn = |c: char, font: egui::FontId| {
        let galley = h.ctx.fonts_mut(|f| f.layout_no_wrap(c.to_string(), font, egui::Color32::BLACK));
        galley.rows[0].glyphs[0].uv_rect
    };
    let theme = Theme::of(Mode::Light);
    for font in [theme.tick_font(), theme.caption_font()] {
        assert_ne!(drawn('\u{207b}', font.clone()), drawn('\u{10fffd}', font), "the fonts have the raised minus");
    }
    let plot = h.state().last.as_ref().and_then(|r| r.plot.clone()).expect("a plot");
    assert!(!plot.fit.is_empty(), "the curve is drawn");
    h.snapshot_options("histogram_ccdf_fit", &SnapshotOptions::new().threshold(1.0).max_failed_pixels(400));
}

/// One notch of the wheel at `at` with `modifiers` held, and the frames it is spread over.
fn wheel(h: &mut Harness<'_, State>, at: Pos2, modifiers: Modifiers) {
    h.event(Event::PointerMoved(at));
    h.event(Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: vec2(0.0, 100.0),
        phase: egui::TouchPhase::Move,
        modifiers,
    });
    h.run_steps(40);
}

#[test]
fn a_bar_under_the_pointer_says_its_count_range_and_share() {
    let mut h = harness(Settings::default());
    let n = bins(&h).counts()[1];
    let at = bar(&h, 1);
    assert!(h.query_by_label("at or above").is_none(), "no card without the pointer");
    h.event(Event::PointerMoved(at));
    h.run_steps(3);
    h.get_by_label("at or above");
    h.get_by_label_contains(&format!("{n} value"));
    let place = h.get_by_label("range").rect();
    // it stands still while the pointer crosses the bar
    h.event(Event::PointerMoved(at + vec2(1.0, 20.0)));
    h.run_steps(2);
    assert_eq!(h.get_by_label("range").rect(), place);
    h.event(Event::PointerMoved(pos2(SIZE[0] / 2.0, 5.0)));
    h.run_steps(3);
    assert!(h.query_by_label("at or above").is_none(), "gone off the bars");
}

#[test]
fn the_wheel_follows_the_timelines_preset() {
    let mut h = harness(Settings::default());
    assert!(h.get_by_label("Show all").accesskit_node().is_disabled(), "every bin is shown");
    let at = bar(&h, 3);
    wheel(&mut h, at, Modifiers::NONE);
    assert_eq!(h.state().histogram.settings().shown, None, "a plain wheel is the page's");
    wheel(&mut h, at, Modifiers::COMMAND);
    let near = h.state().histogram.settings().shown.expect("zoomed in");
    let whole = bins(&h).edges().to_vec();
    assert!(near.hi - near.lo < whole[whole.len() - 1] - whole[0], "{near:?}");
    wheel(&mut h, at, Modifiers::SHIFT);
    let moved = h.state().histogram.settings().shown.expect("still zoomed in");
    assert_ne!(moved.lo, near.lo, "the along key moves");
    h.get_by_label("Show all").click();
    h.run_steps(2);
    assert_eq!(h.state().histogram.settings().shown, None);
    // over the axis the plain wheel zooms, as over a time ruler
    let axis = h.state().last.as_ref().expect("drawn").plot_rect.center_bottom() + vec2(0.0, 8.0);
    wheel(&mut h, axis, Modifiers::NONE);
    assert!(h.state().histogram.settings().shown.is_some());
}

#[test]
fn a_button_turns_the_fine_lines_off() {
    let mut h = harness(Settings::default());
    assert!(h.state().histogram.settings().fine_lines, "on from the start");
    let lines = |h: &Harness<'_, State>| h.output().shapes.len();
    let with = lines(&h);
    h.get_by_label("fine lines").click();
    h.run_steps(2);
    assert!(!h.state().histogram.settings().fine_lines);
    assert!(lines(&h) < with, "fewer shapes without them");
}

#[test]
fn the_name_of_a_percentile_at_the_right_end_stays_in_the_plot() {
    let mut h = harness(Settings::default());
    let laid = h.state().last.as_ref().and_then(|last| last.plot.as_ref()).expect("drawn");
    let median = laid.percentiles.first().expect("a percentile").value;
    let shown = Range { lo: 0.0, hi: median * 1.000_1 };
    h.state_mut().histogram.settings_mut().shown = Some(shown);
    h.run_steps(2);
    let plot = h.state().last.as_ref().expect("drawn").plot_rect;
    let is_name = |text: &str| text.strip_prefix('p').is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
    let names = h.output().shapes.iter().filter_map(|s| match &s.shape {
        egui::Shape::Text(text) if is_name(text.galley.text()) => Some(text.visual_bounding_rect()),
        _ => None,
    });
    let names: Vec<Rect> = names.collect();
    assert_eq!(names.len(), 1, "one percentile is in view: {names:?}");
    assert!(names.iter().all(|name| name.right() <= plot.right()), "{names:?} in {plot:?}");
}
