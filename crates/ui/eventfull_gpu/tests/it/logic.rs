//! Signal lanes (TL-394) as kittest snapshots: every level, near to, over some words and over the whole run, in both
//! themes, time across and down. Read through the store, as the widget reads them.

use std::sync::{Arc, OnceLock};

use egui::{LayerId, Rect, Ui, pos2, vec2};
use egui_kittest::SnapshotOptions;
use eventfull_samples::logic::{self, CYCLE, level, signal};
use eventfull_samples::store::SampleStore;
use eventfull_signal::SignalRead;
use eventfull_signal_store::RunSignals;
use eventfull_signal_view::{LogicLane, LogicRow, LogicScratch, LogicView, ValueStyle};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::{self, Theme};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};
use exact_units::Index;

use crate::{drawn, gpu_harness, paint, with_lanes};

/// The rows of a panel: each level there is, and a bus of each kind.
const ROWS: [(u32, &str); 12] = [
    (signal::CLK, "clk"),
    (signal::RST_N, "rst_n"),
    (signal::STATE, "state"),
    (signal::ADDR, "addr"),
    (signal::DATA, "data"),
    (signal::SCK, "sck"),
    (signal::MOSI, "mosi"),
    (signal::MISO, "miso"),
    (signal::SDA, "sda"),
    (signal::IRQ, "irq"),
    (signal::ENABLE, "enable"),
    (signal::SPARE, "spare"),
];
/// The windows of the panels, in cycles: single levels, some words read, the whole run.
const ZOOMS: [(f64, f64); 3] = [(0.0, 74.0), (850.0, 600.0), (0.0, 2_000.0)];
/// A panel's size along and across, and the gap after one.
const PANEL: [f32; 2] = [1_000.0, 264.0];
const GAP: f32 = 12.0;

/// The design's signals, read from its closed run.
fn signals() -> &'static [Arc<dyn SignalRead>] {
    static RUN: OnceLock<(SampleStore, Vec<Arc<dyn SignalRead>>)> = OnceLock::new();
    let (_, signals) = RUN.get_or_init(|| {
        let sample = SampleStore::new(3).expect("a sample store");
        let (run, track) = logic::write(&sample.store).expect("the design's run");
        let run = RunSignals::open(&sample.store, run).expect("the run");
        let bank = run.bank(&sample.store, track).expect("the bank");
        let signal = |(number, _): &(u32, &str)| -> Arc<dyn SignalRead> { Arc::new(bank.signal(Index::new(*number)).expect("a signal")) };
        let signals = ROWS.iter().map(signal).collect();
        (sample, signals)
    });
    signals
}

/// A lane of every row over `zoom`.
fn lane(ui: &Ui, theme: &Theme, zoom: (f64, f64), rows: &mut [LogicRow]) -> LogicLane {
    let clock = eventfull_samples::ns_clock().expect("a clock");
    let cycle = CYCLE as f64 * 1e-9;
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(zoom.0 * cycle), FloatSecs::of(zoom.1 * cycle));
    let vp = Viewport::new(f64::from(PANEL[0])).expect("a length");
    let axis = TimeAxis::new(&clock, w.expect("a window"), vp, NO_SPANS, IdleMode::TrueTime).expect("an axis");
    let view = LogicView {
        axis: &axis,
        clock: &clock,
        across_px: f64::from(PANEL[1]),
        char_px: eventfull_timeline::logic::char_px(ui, theme),
    };
    let mut lane = LogicLane::default();
    lane.lay_out(&view, rows, &mut LogicScratch::default());
    lane
}

fn rows() -> Vec<LogicRow> {
    let states = [("00", "IDLE"), ("01", "READ"), ("10", "TURN"), ("11", "DONE")];
    let row = |(s, (number, name)): (&Arc<dyn SignalRead>, (u32, &str))| {
        let mut style = ValueStyle::default();
        if number == signal::STATE {
            style.names = states.iter().map(|(l, n)| ((*l).to_owned(), (*n).to_owned())).collect();
        }
        LogicRow::new(Arc::clone(s), name, style)
    };
    signals().iter().zip(ROWS).map(row).collect()
}

fn extent(o: Orientation) -> egui::Vec2 {
    let across = ZOOMS.len() as f32 * (PANEL[1] + GAP);
    match o {
        Orientation::Horizontal => vec2(PANEL[0], across),
        Orientation::Vertical => vec2(across, PANEL[0]),
    }
}

fn board(ui: &Ui, theme: &Theme, o: Orientation) {
    if !theme::install_fonts(ui.ctx()) {
        return;
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    let mut rows = rows();
    for (i, zoom) in ZOOMS.into_iter().enumerate() {
        rows.iter_mut().for_each(LogicRow::forget);
        let lane = lane(ui, theme, zoom, &mut rows);
        let at = i as f32 * (PANEL[1] + GAP);
        let body = match o {
            Orientation::Horizontal => Rect::from_min_size(pos2(0.0, at), vec2(PANEL[0], PANEL[1])),
            Orientation::Vertical => Rect::from_min_size(pos2(at, 0.0), vec2(PANEL[1], PANEL[0])),
        };
        paint(&p, theme, (body, o), Body::Logic(&lane));
    }
}

fn snapshot(theme: &Theme, o: Orientation, name: &str) {
    let theme = *theme;
    let (builder, render_state) = gpu_harness();
    let mut h = builder.with_size(extent(o)).build_ui(with_lanes(render_state, move |ui| board(ui, &theme, o)));
    h.run();
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

#[test]
fn logic_h_light() {
    snapshot(&Theme::LIGHT, Orientation::Horizontal, "logic_h_light");
}

#[test]
fn logic_h_dark() {
    snapshot(&Theme::DARK, Orientation::Horizontal, "logic_h_dark");
}

#[test]
fn logic_v_light() {
    snapshot(&Theme::LIGHT, Orientation::Vertical, "logic_v_light");
}

#[test]
fn logic_v_dark() {
    snapshot(&Theme::DARK, Orientation::Vertical, "logic_v_dark");
}

/// The lanes drawn again allocate nothing in the provider.
#[test]
fn a_warm_frame_of_signal_lanes_allocates_nothing() {
    let (theme, o) = (Theme::LIGHT, Orientation::Horizontal);
    let (builder, render_state) = gpu_harness::<()>();
    let mut h = builder.with_size(extent(o)).build_ui(with_lanes(render_state, move |ui| board(ui, &theme, o)));
    for _ in 0..4 {
        h.run();
    }
    drawn();
    h.step();
    assert_eq!(drawn(), (ZOOMS.len() as u64, 0), "the bodies drawn, and allocations");
}

/// The store reads back what the design wrote, at each half cycle.
#[test]
fn the_rows_read_what_the_design_wrote() {
    let mut rows = rows();
    for (row, (number, name)) in rows.iter_mut().zip(ROWS).filter(|(r, _)| !r.is_bus()) {
        for cycle in (0..2_000).step_by(7).chain([1_300]) {
            let t = Tick(cycle * CYCLE);
            assert_eq!(row.state_at(t), level(number, cycle, 0).unwrap_or_default(), "{name} at cycle {cycle}");
        }
    }
}
