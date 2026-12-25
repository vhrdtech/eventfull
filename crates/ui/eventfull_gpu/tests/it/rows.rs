//! Overlapping items in rows (TL-199) as kittest snapshots: 4 000 spans of 24 pieces, packed, a row per piece and
//! folded, each zoomed in on a minute and out on the whole run, in both orientations. The rows themselves are pinned
//! by eventfull_view's tests; these show the looks.

use std::sync::OnceLock;

use egui::{Align2, Painter, Rect, Ui, pos2, vec2};
use eventfull_sample_decoders::{piece_label, piece_rows};
use eventfull_samples::{EventsRun, pieces};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::{events, ruler};
use eventfull_view::events::{CountScale, EventLane, EventLaneInput, FlagTable, GroupGlyph, LaneRows, RowIndex, row_px};
use eventfull_view::ruler::RulerStyle;
use eventfull_view::{IdleMode, NO_SPANS, Orientation, Texts, TimeAxis, Viewport, Window};

use crate::events::{background, compact_ruler, snapshot};

/// Items of the sample, and its seed.
const ITEMS: usize = 4000;
const SEED: u64 = 7;
/// The heads' length along the axis.
const HEAD_H_PX: f32 = 140.0;
const HEAD_V_PX: f32 = 40.0;
/// The bodies' length.
const BODY_H_PX: f32 = 1320.0;
const BODY_V_PX: f32 = 600.0;
/// A panel's caption, and the gap after a panel.
const CAPTION_PX: f32 = 18.0;
const GAP_PX: f32 = 10.0;
/// Rows shown before the rest fold, on the folded boards.
const FOLD_ROWS: u16 = 5;
/// The windows: a minute, and the whole run.
const ZOOMS: [(&str, f64, f64); 2] = [("Zoomed in · one minute", 100.0, 60.0), ("Zoomed out · the whole run", 0.0, 1300.0)];

/// The sample's run and its rows, packed and keyed.
struct Sample {
    run: EventsRun,
    packed: RowIndex,
    keyed: RowIndex,
}

fn sample() -> &'static Sample {
    static S: OnceLock<Sample> = OnceLock::new();
    S.get_or_init(|| {
        let run = pieces::run(ITEMS, SEED).expect("the pieces' run");
        let packed = piece_rows(&run, false).expect("packed rows");
        let keyed = piece_rows(&run, true).expect("keyed rows");
        Sample { run, packed, keyed }
    })
}

/// How a board shows its rows.
#[derive(Debug, Clone, Copy)]
enum Mode {
    Packed,
    Keyed,
    Folded,
}

impl Mode {
    fn rows(self) -> LaneRows<'static> {
        let s = sample();
        match self {
            Self::Packed => LaneRows { index: &s.packed, max: u16::MAX, open: false },
            Self::Keyed => LaneRows { index: &s.keyed, max: u16::MAX, open: false },
            Self::Folded => LaneRows { index: &s.keyed, max: FOLD_ROWS, open: false },
        }
    }
}

/// The lane's thickness across for `rows` with time along `o`.
fn lane_px(o: Orientation, rows: LaneRows<'_>) -> f32 {
    (f64::from(rows.shown()) * row_px(o)) as f32
}

fn panel_across(theme: &Theme, o: Orientation, rows: LaneRows<'_>) -> f32 {
    CAPTION_PX + ruler::thickness(theme, RulerStyle::Compact, o) + lane_px(o, rows) + GAP_PX
}

/// The ruler and the lane in `rows` from `start_s` for `span_s` seconds at `origin`; the lane's layout.
fn panel(
    ui: &Ui,
    p: &Painter,
    theme: &Theme,
    (o, origin): (Orientation, egui::Pos2),
    rows: LaneRows<'_>,
    (start_s, span_s): (f64, f64),
) -> EventLane {
    let thick = ruler::thickness(theme, RulerStyle::Compact, o);
    let cell = |across0: f32, across: f32| match o {
        Orientation::Horizontal => (
            Rect::from_min_size(origin + vec2(0.0, across0), vec2(HEAD_H_PX, across)),
            Rect::from_min_size(origin + vec2(HEAD_H_PX, across0), vec2(BODY_H_PX, across)),
        ),
        Orientation::Vertical => (
            Rect::from_min_size(origin + vec2(across0, 0.0), vec2(across, HEAD_V_PX)),
            Rect::from_min_size(origin + vec2(across0, HEAD_V_PX), vec2(across, BODY_V_PX)),
        ),
    };
    let (rhead, rbody) = cell(0.0, thick);
    let (head, body) = cell(thick, lane_px(o, rows));
    let run = &sample().run;
    let clock = run.clock();
    let len = match o {
        Orientation::Horizontal => BODY_H_PX,
        Orientation::Vertical => BODY_V_PX,
    };
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("a window");
    let vp = Viewport::new(f64::from(len)).expect("positive");
    let axis = TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime).expect("an axis");
    compact_ruler(ui, p, theme, (rhead, rbody), (&axis, clock, o), span_s);
    p.rect_filled(head, 0.0, theme.colors.surface);
    p.text(
        head.left_top() + vec2(8.0, 6.0),
        Align2::LEFT_TOP,
        pieces::LABEL,
        theme.label_font(),
        theme.colors.ink,
    );
    let reads = run.reads().expect("reads");
    let look = |o: u64, _: u32, out: &mut Texts| piece_label(&reads, o, out);
    let width = events::label_width(p, theme);
    let flags = FlagTable::default();
    let input = EventLaneInput {
        axis: &axis,
        clock,
        map: None,
        orientation: o,
        across_px: f64::from(lane_px(o, rows)),
        flags: &flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: events::line_px(theme),
        look: &look,
        shown_at: None,
        explain: false,
        rows: Some(rows),
    };
    let lane = eventfull_view::events::layout(&reads, &input).expect("a lane");
    crate::paint_events(p, body, o, theme, &lane);
    lane
}

/// Both zooms of `mode`, one panel each.
fn board(ui: &Ui, theme: &Theme, o: Orientation, mode: Mode) {
    let Some(p) = background(ui, theme) else { return };
    let rows = mode.rows();
    for (k, (caption, start_s, span_s)) in ZOOMS.into_iter().enumerate() {
        let at = k as f32 * panel_across(theme, o, rows);
        let (c, origin) = match o {
            Orientation::Horizontal => (pos2(4.0, at), pos2(0.0, at + CAPTION_PX)),
            Orientation::Vertical => (pos2(at + 4.0, 0.0), pos2(at, CAPTION_PX)),
        };
        p.text(c, Align2::LEFT_TOP, caption, theme.ui_font(), theme.colors.ink);
        let lane = panel(ui, &p, theme, (o, origin), rows, (start_s, span_s));
        assert_eq!(lane.rows.len(), usize::from(rows.shown()), "{caption}: every row shown laid out");
        assert!(lane.truncated_at.is_none(), "{caption}: read whole");
    }
}

fn extent(theme: &Theme, o: Orientation, mode: Mode) -> egui::Vec2 {
    let across = ZOOMS.len() as f32 * panel_across(theme, o, mode.rows());
    match o {
        Orientation::Horizontal => vec2(HEAD_H_PX + BODY_H_PX, across),
        Orientation::Vertical => vec2(across, CAPTION_PX + HEAD_V_PX + BODY_V_PX),
    }
}

fn shoot(name: &str, theme: &Theme, o: Orientation, mode: Mode) {
    let theme = *theme;
    snapshot(name, extent(&theme, o, mode), move |ui| board(ui, &theme, o, mode));
}

#[test]
fn rows_packed_h_light() {
    shoot("rows_packed_h_light", &Theme::LIGHT, Orientation::Horizontal, Mode::Packed);
}

#[test]
fn rows_packed_v_dark() {
    shoot("rows_packed_v_dark", &Theme::DARK, Orientation::Vertical, Mode::Packed);
}

#[test]
fn rows_keyed_h_dark() {
    shoot("rows_keyed_h_dark", &Theme::DARK, Orientation::Horizontal, Mode::Keyed);
}

#[test]
fn rows_keyed_v_light() {
    shoot("rows_keyed_v_light", &Theme::LIGHT, Orientation::Vertical, Mode::Keyed);
}

#[test]
fn rows_folded_h_light() {
    shoot("rows_folded_h_light", &Theme::LIGHT, Orientation::Horizontal, Mode::Folded);
}

#[test]
fn rows_folded_v_light() {
    shoot("rows_folded_v_light", &Theme::LIGHT, Orientation::Vertical, Mode::Folded);
}
