//! A state lane with gaps (TL-46), as kittest snapshots in both themes: each state up to the gap, the gap in the look
//! of one on any lane, the same state again after it, and a last gap no write ended.

use egui::{Rect, Ui, pos2, vec2};
use egui_kittest::SnapshotOptions;
use eventfull_core::RunId;
use eventfull_samples::{Item, events_run, ns_clock};
use eventfull_store::{Hole, HoleWhy};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::theme::Theme;
use eventfull_view::events::{EventLane, EventLayers, StateLaneInput, layout_states_into};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, Texts, TimeAxis, Viewport, Window};

use crate::{gpu_harness, with_lanes};

const LEN_PX: f32 = 600.0;
const LANE_PX: f32 = 40.0;
const S: i64 = 1_000_000_000;
/// The states and the second each starts at; the run ends at [END_S].
const STATES: [(i64, &str); 3] = [(0, "idle"), (1, "run"), (4, "stop")];
/// Where the state is unknown, in seconds: inside "run", which goes on after it, then to no end.
const GAPS: [(i64, Option<i64>); 2] = [(2, Some(3)), (5, None)];
const END_S: i64 = 6;

fn lane(ui: &Ui, theme: &Theme) {
    if !eventfull_timeline::theme::install_fonts(ui.ctx()) {
        return;
    }
    let clock = ns_clock().expect("a clock");
    let items = STATES.iter().map(|&(s, m)| Item {
        start: Tick(s * S),
        end: Tick(s * S),
        flags: 0,
        payload: m.as_bytes().to_vec(),
    });
    let run = events_run(clock.clone(), "mode", items).expect("the states' run");
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(END_S as f64)).expect("a window");
    let axis =
        TimeAxis::new(&clock, w, Viewport::new(f64::from(LEN_PX)).expect("a length"), NO_SPANS, IdleMode::TrueTime).expect("an axis");
    let reads = run.reads().expect("reads");
    let unknown = GAPS.map(|(a, b)| TickSpan::new(Tick(a * S), Tick(b.map_or(i64::MAX, |b| b * S))).expect("ordered"));
    let input = StateLaneInput {
        axis: &axis,
        clock: &clock,
        map: None,
        across_px: f64::from(LANE_PX),
        labels: true,
        width: &|s: &str| s.len() as f64 * 7.0,
        line_px: 14.0,
        look: &|o: u64, _: u32, out: &mut Texts| {
            reads.with_payload(o, |p| out.list_str(&String::from_utf8_lossy(p))).expect("a payload");
        },
        category: &|_| None,
        end: Some(Tick(END_S * S)),
        unknown: &unknown,
    };
    let mut lane = EventLane::default();
    layout_states_into(EventLayers::One(&reads), &input, &mut lane).expect("a state lane");
    let id = RunId { record: [1; 16], nonce: 1 };
    let holes = unknown.map(|span| Hole { layer: id, run: id, span, why: HoleWhy::Gap });
    lane.mark_state_holes(&holes, &input).expect("placed");
    let p = ui.ctx().layer_painter(egui::LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    let body = Rect::from_min_size(pos2(0.0, 0.0), vec2(LEN_PX, LANE_PX));
    crate::paint_events(&p, body, Orientation::Horizontal, theme, &lane);
}

fn snapshot(theme: &Theme, name: &str) {
    let theme = *theme;
    let (builder, render_state) = gpu_harness();
    let mut h = builder
        .with_size(vec2(LEN_PX, LANE_PX))
        .build_ui(with_lanes(render_state, move |ui| lane(ui, &theme)));
    h.run();
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

#[test]
fn a_state_lane_draws_its_gaps_light() {
    snapshot(&Theme::LIGHT, "state_gap_light");
}

#[test]
fn a_state_lane_draws_its_gaps_dark() {
    snapshot(&Theme::DARK, "state_gap_dark");
}
