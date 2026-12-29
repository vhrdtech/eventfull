//! Packet rows (E14): frame v02 as kittest snapshots, in both themes.
//!
//! Put each PNG beside the frame's: `v02_zooms_*` ↔ `v02-packets-*` (panels 2 min, 2 s, 100 ms, 1.5 ms),
//! `v02_card_*` ↔ its "A selected row grows" and "Equal times and long payloads" panels, with a narrow column. The
//! texts on them are pinned by eventfull_view's tests; these show the looks.

use std::sync::OnceLock;

use egui::{Align2, Painter, Rect, Ui, vec2};
use eventfull_samples::EventsRun;
use eventfull_samples::can::{CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, frame2_error, packets_run};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::ruler;
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Theme;
use eventfull_view::colour::LaneColour;
use eventfull_view::events::{CategoryBits, CountScale, FlagMasks, FlagTable};
use eventfull_view::packets::{self, PacketLane, PacketLaneInput, RowRule};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use crate::events::{background, compact_ruler, snapshot};

/// A column's head over it.
const HEAD_PX: f32 = 40.0;
/// A column's length down.
const BODY_PX: f32 = 470.0;
/// A packet column across: frame v01's can0.frames.
const COLUMN_PX: f32 = 384.0;
/// A narrow column: no raw bytes, no fields.
const NARROW_PX: f32 = 220.0;
const CAPTION_PX: f32 = 18.0;
const GAP: f32 = 12.0;

fn run() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| packets_run(2).expect("frame v02's run"))
}

fn can() -> &'static FlagTable {
    static T: OnceLock<FlagTable> = OnceLock::new();
    T.get_or_init(|| {
        FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
            .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))
            .expect("bits under 32")
    })
}

/// One panel at `x`: caption, compact ruler and the packet column of `run` from `start_s` for `span_s`, `across`
/// wide, the item at `select` selected, in lane colour `colour`; its layout.
fn panel(
    ui: &Ui,
    p: &Painter,
    theme: &Theme,
    x: f32,
    (caption, start_s, span_s): (&str, f64, f64),
    (across, select, colour): (f32, Option<f64>, Option<LaneColour>),
) -> PacketLane {
    let o = Orientation::Vertical;
    p.text(egui::pos2(x + 4.0, 2.0), Align2::LEFT_TOP, caption, theme.ui_font(), theme.colors.ink);
    let thick = ruler::thickness(theme, RulerStyle::Compact, o);
    let top = CAPTION_PX;
    let rhead = Rect::from_min_size(egui::pos2(x, top), vec2(thick, HEAD_PX));
    let rbody = Rect::from_min_size(egui::pos2(x, top + HEAD_PX), vec2(thick, BODY_PX));
    let head = Rect::from_min_size(egui::pos2(x + thick, top), vec2(across, HEAD_PX));
    let body = Rect::from_min_size(egui::pos2(x + thick, top + HEAD_PX), vec2(across, BODY_PX));
    let r = run();
    let clock = r.clock();
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("a window");
    let axis =
        TimeAxis::new(clock, w, Viewport::new(f64::from(BODY_PX)).expect("positive"), NO_SPANS, IdleMode::TrueTime).expect("an axis");
    compact_ruler(ui, p, theme, (rhead, rbody), (&axis, clock, o), span_s);
    p.rect_filled(head, 0.0, theme.colors.surface);
    p.text(
        head.left_top() + vec2(8.0, 6.0),
        Align2::LEFT_TOP,
        "◆ can0.frames",
        theme.label_font(),
        theme.colors.ink,
    );
    p.text(
        head.left_top() + vec2(8.0, 22.0),
        Align2::LEFT_TOP,
        "Δ · dir · id · len · decoded · raw",
        theme.caption_font(),
        theme.colors.ink3,
    );
    let reads = r.reads().expect("reads");
    let selected = select.and_then(|s| reads.lower_bound((s * 1e9) as i64).ok());
    let width = eventfull_timeline::events::label_width(p, theme);
    let input = PacketLaneInput {
        axis: &axis,
        clock,
        across_px: f64::from(across),
        flags: can(),
        scale: CountScale::default(),
        rows: RowRule::Line,
        width: &width,
        selected,
    };
    let mut lane = PacketLane::default();
    packets::layout_into(&reads, &input, &eventfull_sample_decoders::can(), None, &mut lane).expect("a lane");
    crate::paint_coloured(p, theme, (body, Orientation::Vertical), (Body::Packets(&lane), colour));
    lane
}

fn panel_px(across: f32) -> f32 {
    across + 76.0 + GAP
}

/// Frame v02's four zooms.
fn zooms(ui: &Ui, theme: &Theme) {
    let Some(p) = background(ui, theme) else { return };
    let te = frame2_error(2).get();
    let zooms = [
        ("2 min", 0.0, 120.0),
        ("2 s", te - 1.0, 2.0),
        ("100 ms", te - 0.05, 0.1),
        ("1.5 ms", te - 0.0009, 0.0015),
    ];
    for (k, (name, start, span)) in zooms.into_iter().enumerate() {
        let lane = panel(ui, &p, theme, k as f32 * panel_px(COLUMN_PX), (name, start, span), (COLUMN_PX, None, None));
        assert!(!lane.rows.is_empty() || !lane.groups.is_empty(), "{name}: something drawn");
    }
}

/// A selected row's card; a pair on one tick and a 64-byte frame's card; a narrow column.
fn cards(ui: &Ui, theme: &Theme) {
    let Some(p) = background(ui, theme) else { return };
    let te = frame2_error(2).get();
    let at = |k: f32| k * panel_px(COLUMN_PX);
    let l = panel(
        ui,
        &p,
        theme,
        at(0.0),
        ("a selected row grows its card", te - 0.0009, 0.0015),
        (COLUMN_PX, Some(te - 0.0006), None),
    );
    assert!(l.card().is_some(), "the selected row's card");
    let l = panel(
        ui,
        &p,
        theme,
        at(1.0),
        ("one tick, and a 64-byte frame", te - 0.0035, 0.0055),
        (COLUMN_PX, Some(te + 0.0015), None),
    );
    assert!(l.card().is_some_and(|c| c.hex.len() == 4), "the long frame's card");
    panel(
        ui,
        &p,
        theme,
        at(2.0),
        ("220 points: no raw bytes, no fields", te - 0.05, 0.1),
        (NARROW_PX, None, None),
    );
}

fn size(columns: &[f32]) -> egui::Vec2 {
    vec2(columns.iter().map(|c| panel_px(*c)).sum(), CAPTION_PX + HEAD_PX + BODY_PX)
}

#[test]
fn v02_zooms_light() {
    snapshot("v02_zooms_light", size(&[COLUMN_PX; 4]), |ui| zooms(ui, &Theme::LIGHT));
}

#[test]
fn v02_zooms_dark() {
    snapshot("v02_zooms_dark", size(&[COLUMN_PX; 4]), |ui| zooms(ui, &Theme::DARK));
}

#[test]
fn v02_card_light() {
    snapshot("v02_card_light", size(&[COLUMN_PX, COLUMN_PX, NARROW_PX]), |ui| cards(ui, &Theme::LIGHT));
}

#[test]
fn v02_card_dark() {
    snapshot("v02_card_dark", size(&[COLUMN_PX, COLUMN_PX, NARROW_PX]), |ui| cards(ui, &Theme::DARK));
}

/// A packet lane in a colour of its own (TL-161) takes it as its accent: its groups' bars and brackets, the ticks and
/// ids of rows without a category. Without one, nothing is drawn in it.
#[test]
fn a_packet_lane_takes_its_colour_as_accent() {
    let own = LaneColour::rgb(0xe0, 0x10, 0xe0);
    let accented = |colour: Option<LaneColour>| {
        let theme = Theme::LIGHT;
        let img = crate::colours::render(size(&[COLUMN_PX]), move |ui| {
            if let Some(p) = background(ui, &theme) {
                panel(ui, &p, &theme, 0.0, ("2 min", 0.0, 120.0), (COLUMN_PX, None, colour));
            }
        });
        img.pixels().iter().filter(|p| p.r() >= 0xb0 && p.b() >= 0xb0 && p.g() <= 0x60).count()
    };
    assert_eq!(accented(None), 0, "nothing in the accent without a colour");
    assert!(accented(Some(own)) >= 50, "the groups' bars and brackets in it");
}
