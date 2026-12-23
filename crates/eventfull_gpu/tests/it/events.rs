//! The event lane (E3): frame 2 as kittest snapshots, in both themes and both orientations.
//!
//! Put each PNG beside the frame's: `frame2_zooms_h_*` ↔ `02-zoom-levels-wide-*` (panels Zoom 1 to Zoom 5),
//! `frame2_glyphs_*` ↔ its Group glyph panel (A, B, C); the `_v_` ones are the same lanes with time running down.
//! The texts on them are pinned by eventfull_view's tests; these show the looks.

use crate::{gpu_harness, with_lanes};
use std::sync::OnceLock;

use egui::{Align2, LayerId, Painter, Rect, Ui, pos2, vec2};
use egui_kittest::SnapshotOptions;
use eventfull_samples::EventsRun;
use eventfull_samples::can::{
    BOARD_SPAN, CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, frame2_run, frame2_zooms, glyph_board, run,
    write_labels_of,
};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::{events, ruler};
use eventfull_view::events::{
    CategoryBits, CountScale, EventLane, EventLaneInput, FlagMasks, FlagTable, Glyph, GroupGlyph, LabelKind, count_texts,
};
use eventfull_view::ruler::{DateStyle, LabelFit, OffsetReference, RulerInput, RulerStyle};
use eventfull_view::time_text::duration_of;
use eventfull_view::{IdleMode, NO_SPANS, Orientation, Texts, TimeAxis, Viewport, Window};

/// The CAN samples' flag bits by name.
fn can() -> &'static FlagTable {
    static T: std::sync::OnceLock<FlagTable> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
            .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))
            .expect("bits under 32")
    })
}

/// The header cell, along a horizontal lane and above a vertical one.
const HEAD_H_PX: f32 = 140.0;
const HEAD_V_PX: f32 = 40.0;
/// The body's length.
const BODY_H_PX: f32 = 1320.0;
const BODY_V_PX: f32 = 600.0;
/// The lane's thickness: frame 2's 40 points across; a column wide enough for ids down.
const LANE_H_PX: f32 = 40.0;
const LANE_V_PX: f32 = 110.0;
/// A panel's caption, and the gap after a panel.
const CAPTION_PX: f32 = 18.0;
const GAP: f32 = 10.0;

fn frame2() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| frame2_run(2).expect("frame 2's run"))
}

fn board_run() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| run(&glyph_board()).expect("the glyph board's run"))
}

fn len(body: Rect, o: Orientation) -> f64 {
    f64::from(match o {
        Orientation::Horizontal => body.width(),
        Orientation::Vertical => body.height(),
    })
}

/// The ruler and the lane of `run` from `start_s` for `span_s` seconds at `origin`; the lane's layout.
fn panel(
    ui: &Ui,
    p: &Painter,
    theme: &Theme,
    o: Orientation,
    origin: egui::Pos2,
    (run, start_s, span_s): (&EventsRun, f64, f64),
    (glyph, unread, scale): (GroupGlyph, bool, CountScale),
) -> EventLane {
    let thick = ruler::thickness(theme, RulerStyle::Compact, o);
    let (lane_px, head_px) = match o {
        Orientation::Horizontal => (LANE_H_PX, HEAD_H_PX),
        Orientation::Vertical => (LANE_V_PX, HEAD_V_PX),
    };
    let cell = |across0: f32, across: f32| match o {
        Orientation::Horizontal => (
            Rect::from_min_size(origin + vec2(0.0, across0), vec2(head_px, across)),
            Rect::from_min_size(origin + vec2(head_px, across0), vec2(BODY_H_PX, across)),
        ),
        Orientation::Vertical => (
            Rect::from_min_size(origin + vec2(across0, 0.0), vec2(across, head_px)),
            Rect::from_min_size(origin + vec2(across0, head_px), vec2(across, BODY_V_PX)),
        ),
    };
    let (rhead, rbody) = cell(0.0, thick);
    let (head, body) = cell(thick, lane_px);
    let clock = run.clock();
    let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("a window");
    let axis = TimeAxis::new(clock, w, Viewport::new(len(body, o)).expect("positive"), NO_SPANS, IdleMode::TrueTime).expect("an axis");
    compact_ruler(ui, p, theme, (rhead, rbody), (&axis, clock, o), span_s);
    p.rect_filled(head, 0.0, theme.colors.surface);
    p.text(
        head.left_center() + vec2(8.0, 0.0),
        Align2::LEFT_CENTER,
        "can0.frames",
        theme.label_font(),
        theme.colors.ink,
    );
    let reads = run.reads().expect("reads");
    let look = |o: u64, _: u32, out: &mut Texts| {
        write_labels_of(&reads, o, |t| out.list_fmt(t)).expect("a payload read");
    };
    let width = events::label_width(p, theme);
    let input = EventLaneInput {
        axis: &axis,
        clock,
        map: None,
        orientation: o,
        across_px: f64::from(lane_px),
        flags: can(),
        glyph,
        scale,
        labels: true,
        width: &width,
        line_px: events::line_px(theme),
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    let mut lane = eventfull_view::events::layout(&reads, &input).expect("a lane");
    if unread {
        flags_unread(&mut lane);
    }
    crate::paint_events(p, body, o, theme, &lane);
    lane
}

/// A compact ruler over `axis` in `rbody`, its head in `rhead`, the clock named with the window's `span_s`.
pub(crate) fn compact_ruler(
    ui: &Ui,
    p: &Painter,
    theme: &Theme,
    (rhead, rbody): (Rect, Rect),
    (axis, clock, o): (&TimeAxis, &eventfull_time::Clock, Orientation),
    span_s: f64,
) {
    let tick_w = ruler::tick_width(p, theme);
    let input = RulerInput {
        style: RulerStyle::Compact,
        clock,
        cursor: None,
        selection: None,
        markers: &[],
        data: NO_SPANS,
        idle: NO_SPANS,
        reference: OffsetReference::WindowStart,
        played_from: None,
        looping: false,
        date: DateStyle::default(),
        wall_zero: None,
        extent: eventfull_view::HeldExtent::default(),
    };
    let rl = eventfull_view::ruler::layout(axis, &input, &LabelFit::new(o, &tick_w));
    ruler::paint(p, rbody, theme, &rl);
    let clock_name = format!("host · {}", duration_of((span_s * 1e9) as i128, 1_000_000_000));
    ruler::show_head(ui, p, rhead, theme, &rl, &clock_name, &mut rl.style.clone());
}

/// `lane` as if the store had given each of its groups from a chunk's directory entry alone, flags unknown: a sample
/// run always reads its item tree, so the store gives none such ([eventfull_store::Segment::Entries]).
fn flags_unread(lane: &mut EventLane) {
    let (normal, _) = lane.marks.split_at_mut(lane.errors_from);
    let mut texts = Texts::default();
    for m in normal.iter_mut().filter(|m| matches!(m.glyph, Glyph::Group(_))) {
        m.flags_known = false;
        m.unknown = true;
        count_texts(m.count, &mut texts);
    }
    let counts = texts.list_since(0);
    let relabel: Vec<(usize, String)> = (lane.labels.iter().enumerate())
        .filter(|(_, l)| l.kind == LabelKind::Count && texts.list(counts).any(|t| t == lane.text(l)))
        .map(|(i, l)| (i, format!("{} ?", lane.text(l))))
        .collect();
    for (i, text) in relabel {
        lane.set_text(i, &text);
    }
}

/// Each panel's thickness across, with its caption.
fn panel_across(theme: &Theme, o: Orientation) -> f32 {
    let lane = match o {
        Orientation::Horizontal => LANE_H_PX,
        Orientation::Vertical => LANE_V_PX,
    };
    CAPTION_PX + ruler::thickness(theme, RulerStyle::Compact, o) + lane + GAP
}

/// Where panel `k` starts, and its caption.
fn caption(p: &Painter, theme: &Theme, o: Orientation, k: usize, text: &str) -> egui::Pos2 {
    let at = k as f32 * panel_across(theme, o);
    let (c, origin) = match o {
        Orientation::Horizontal => (pos2(4.0, at), pos2(0.0, at + CAPTION_PX)),
        Orientation::Vertical => (pos2(at + 4.0, 0.0), pos2(at, CAPTION_PX)),
    };
    p.text(c, Align2::LEFT_TOP, text, theme.ui_font(), theme.colors.ink);
    origin
}

pub(crate) fn background(ui: &Ui, theme: &Theme) -> Option<Painter> {
    if !theme::install_fonts(ui.ctx()) {
        return None;
    }
    let p = ui.ctx().layer_painter(LayerId::background());
    p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
    Some(p)
}

/// Frame 2's five zooms.
pub(crate) fn zooms(ui: &Ui, theme: &Theme, o: Orientation) {
    let Some(p) = background(ui, theme) else { return };
    for (k, z) in frame2_zooms(2).iter().enumerate() {
        let origin = caption(&p, theme, o, k, &format!("Zoom {}", k + 1));
        let lane = panel(
            ui,
            &p,
            theme,
            o,
            origin,
            (frame2(), z.start.get(), z.span.get()),
            (GroupGlyph::Histogram, false, CountScale::default()),
        );
        assert!(lane.truncated_at.is_none(), "zoom {}: read whole", k + 1);
    }
}

/// The group glyph board in the three glyphs.
fn glyphs(ui: &Ui, theme: &Theme, o: Orientation) {
    let Some(p) = background(ui, theme) else { return };
    let boards = [
        (GroupGlyph::Histogram, "A density histogram (proposal)"),
        (GroupGlyph::Block, "B block, shade by log count"),
        (GroupGlyph::Hatched, "C hatched block"),
    ];
    for (k, (glyph, text)) in boards.into_iter().enumerate() {
        let origin = caption(&p, theme, o, k, text);
        panel(
            ui,
            &p,
            theme,
            o,
            origin,
            (board_run(), 0.0, BOARD_SPAN.get()),
            (glyph, false, CountScale::default()),
        );
    }
}

/// The group glyph board with every group's flags unread, in the three glyphs: hatched as unknown, "?" by the count.
fn unread(ui: &Ui, theme: &Theme, o: Orientation) {
    let Some(p) = background(ui, theme) else { return };
    let boards = [
        (GroupGlyph::Histogram, "A flags unread"),
        (GroupGlyph::Block, "B flags unread"),
        (GroupGlyph::Hatched, "C flags unread"),
    ];
    for (k, (glyph, text)) in boards.into_iter().enumerate() {
        let origin = caption(&p, theme, o, k, text);
        panel(ui, &p, theme, o, origin, (board_run(), 0.0, BOARD_SPAN.get()), (glyph, true, CountScale::default()));
    }
}

/// Frame 2's whole run on the scale to 10^4, its groups past it chevroned; then a window from the middle of one of
/// them, which the lane's edge cuts: its chevron at the middle of the whole group, held to the part shown. The
/// snapshots show the looks only: a chevron put back at the middle of the part shown moves 9 to 14 pixels, under the
/// snapshot's tolerance, so the unit test `events::tests::the_chevron_moves_with_its_group` guards its place.
fn over_full(ui: &Ui, theme: &Theme, o: Orientation) {
    let Some(p) = background(ui, theme) else { return };
    let z = &frame2_zooms(2)[0];
    let origin = caption(&p, theme, o, 0, "Zoom 1, counts to 10^4: past it marked");
    let lane = panel(
        ui,
        &p,
        theme,
        o,
        origin,
        (frame2(), z.start.get(), z.span.get()),
        (GroupGlyph::Histogram, false, CountScale::To10k),
    );
    let over = |m: &&eventfull_view::events::Mark| matches!(&m.glyph, Glyph::Group(g) if g.over);
    let big = lane.marks.iter().find(over).expect("a group past 10^4");
    let mid_s = (big.start.0 + big.end.0) as f64 / 2e9;
    let origin = caption(&p, theme, o, 1, "From the middle of one: the edge cuts it");
    let cut = panel(
        ui,
        &p,
        theme,
        o,
        origin,
        (frame2(), mid_s, z.span.get()),
        (GroupGlyph::Histogram, false, CountScale::To10k),
    );
    assert!(cut.marks.iter().filter(over).any(|m| m.reach.0 < 0.0), "an over-full group cut by the edge");
}

pub(crate) fn extent(theme: &Theme, o: Orientation, panels: usize) -> egui::Vec2 {
    let across = panels as f32 * panel_across(theme, o);
    match o {
        Orientation::Horizontal => vec2(HEAD_H_PX + BODY_H_PX, across),
        Orientation::Vertical => vec2(across, CAPTION_PX + HEAD_V_PX + BODY_V_PX),
    }
}

pub(crate) fn snapshot(name: &str, size: egui::Vec2, board: impl FnMut(&mut Ui) + 'static) {
    let (builder, render_state) = gpu_harness();
    let mut h = builder.with_size(size).build_ui(with_lanes(render_state, board));
    h.run();
    h.snapshot_options(name, &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
}

fn zooms_board(theme: &Theme, o: Orientation, name: &str) {
    let theme = *theme;
    snapshot(name, extent(&theme, o, 5), move |ui| zooms(ui, &theme, o));
}

fn glyphs_board(theme: &Theme, o: Orientation, name: &str) {
    let theme = *theme;
    snapshot(name, extent(&theme, o, 3), move |ui| glyphs(ui, &theme, o));
}

#[test]
fn frame2_zooms_h_light() {
    zooms_board(&Theme::LIGHT, Orientation::Horizontal, "frame2_zooms_h_light");
}

#[test]
fn frame2_zooms_h_dark() {
    zooms_board(&Theme::DARK, Orientation::Horizontal, "frame2_zooms_h_dark");
}

#[test]
fn frame2_zooms_v_light() {
    zooms_board(&Theme::LIGHT, Orientation::Vertical, "frame2_zooms_v_light");
}

#[test]
fn frame2_zooms_v_dark() {
    zooms_board(&Theme::DARK, Orientation::Vertical, "frame2_zooms_v_dark");
}

#[test]
fn frame2_glyphs_h_light() {
    glyphs_board(&Theme::LIGHT, Orientation::Horizontal, "frame2_glyphs_h_light");
}

#[test]
fn frame2_unread_flags_h_light() {
    snapshot("frame2_unread_flags_h_light", extent(&Theme::LIGHT, Orientation::Horizontal, 3), |ui| {
        unread(ui, &Theme::LIGHT, Orientation::Horizontal);
    });
}

#[test]
fn frame2_unread_flags_v_dark() {
    snapshot("frame2_unread_flags_v_dark", extent(&Theme::DARK, Orientation::Vertical, 3), |ui| {
        unread(ui, &Theme::DARK, Orientation::Vertical);
    });
}

#[test]
fn frame2_glyphs_v_light() {
    glyphs_board(&Theme::LIGHT, Orientation::Vertical, "frame2_glyphs_v_light");
}

#[test]
fn frame2_glyphs_h_dark() {
    glyphs_board(&Theme::DARK, Orientation::Horizontal, "frame2_glyphs_h_dark");
}

#[test]
fn frame2_glyphs_v_dark() {
    glyphs_board(&Theme::DARK, Orientation::Vertical, "frame2_glyphs_v_dark");
}

#[test]
fn frame2_unread_flags_h_dark() {
    snapshot("frame2_unread_flags_h_dark", extent(&Theme::DARK, Orientation::Horizontal, 3), |ui| {
        unread(ui, &Theme::DARK, Orientation::Horizontal);
    });
}

#[test]
fn frame2_unread_flags_v_light() {
    snapshot("frame2_unread_flags_v_light", extent(&Theme::LIGHT, Orientation::Vertical, 3), |ui| {
        unread(ui, &Theme::LIGHT, Orientation::Vertical);
    });
}

#[test]
fn frame2_over_full_h_light() {
    snapshot("frame2_over_full_h_light", extent(&Theme::LIGHT, Orientation::Horizontal, 2), |ui| {
        over_full(ui, &Theme::LIGHT, Orientation::Horizontal);
    });
}

#[test]
fn frame2_over_full_v_dark() {
    snapshot("frame2_over_full_v_dark", extent(&Theme::DARK, Orientation::Vertical, 2), |ui| {
        over_full(ui, &Theme::DARK, Orientation::Vertical);
    });
}
