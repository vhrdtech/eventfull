//! The packet lane's texts and its inspector card (E14, frame v02).
//!
//! They are drawn over the bodies the [surface](crate::surface) provider drew: each row's Δ, direction, id, length,
//! decoded line and raw bytes, each group's count, ids, warnings and length, then the selected row's card over the
//! rows below it.
//!
//! The card is drawn here whole, its fill too, as it lies over the rows' texts, which egui draws after every body.

use egui::{Align2, Color32, CornerRadius, FontId, Painter, Rect, Stroke, StrokeKind};
use eventfull_view::Orientation;
use eventfull_view::colour::LaneColour;
use eventfull_view::decode::Direction;
use eventfull_view::events::Severity;
use eventfull_view::filter::{Shading, Verdict};
use eventfull_view::packets::{Card, DELTA_PX, GROUP_TEXT_FROM_PX, Group, PacketLane, Placed, ROW_PX, Row, TEXT_FROM_PX};

use crate::frame::{Frame, PixelGrid};
use crate::theme::{CATEGORIES, Colors, Theme};

/// The card's outline, in points.
const CARD_STROKE_PX: f32 = 1.5;
/// The card's corners, in points.
const CARD_CORNER_PX: f32 = 3.0;
/// A bit cell's outline, in points.
const CELL_STROKE_PX: f32 = 0.6;

/// The colour of category `k`, and its fill.
fn category(c: &Colors, k: u8) -> (Color32, Color32) {
    let k = usize::from(k) % CATEGORIES;
    (c.cat.get(k).copied().unwrap_or(c.ink2), c.cat_bg.get(k).copied().unwrap_or(c.stripe))
}

/// Paints `lane`'s texts over `body`, then the selected row's card over them.
///
/// A lane in a colour of its own (TL-161) takes it as its accent: the ids of rows without a category, and its groups'
/// ids. What its `filter` leaves out is dimmed (TL-387), the card never.
pub fn paint_texts(
    painter: &Painter,
    (body, o): (Rect, Orientation),
    theme: &Theme,
    (lane, colour, filter): (&PacketLane, Option<LaneColour>, Option<&Shading>),
) {
    let accent = colour.map_or(theme.colors.ink2, |c| theme.colors.lane(c));
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    if let Some(d) = &lane.events().dropped {
        crate::events::dropped_text(&painter, &f, theme, d, (0.0, f.thick()));
    }
    // normal groups and rows, then errors over them, as the bodies are drawn
    for error in [false, true] {
        for (i, g) in lane.groups.iter().enumerate().filter(|(_, g)| g.error == error) {
            group(&painter, &f, (theme, accent, filter.map_or(Verdict::Match, |s| s.mark(i))), lane, g);
        }
        for (i, r) in lane.rows.iter().enumerate().filter(|(_, r)| r.error == error && r.shown) {
            row(&painter, &f, (theme, accent, filter.map_or(Verdict::Match, |s| s.row(i))), lane, r);
        }
    }
    if let Some(card) = lane.card() {
        paint_card(&painter, &f, theme, lane, card);
    }
}

/// Paints the texts of row `r`, its decoded line's wrapped lines under its first.
fn row(p: &Painter, f: &Frame, (theme, accent, verdict): (&Theme, Color32, Verdict), lane: &PacketLane, r: &Row) {
    let c = &theme.colors;
    let font = theme.label_font();
    let across = |a: f64| a as f32;
    let id_colour = match (r.severity, r.category) {
        (Severity::Error, _) => c.error,
        (Severity::Warning, _) => c.warn,
        (Severity::Normal, Some(k)) => category(c, k).0,
        (Severity::Normal, None) => accent,
    };
    let at = |a: f64, align: Align2, text: &str, font: FontId, colour: Color32| {
        if !text.is_empty() {
            p.text(f.pt(r.line, across(a)), align, text, font, theme.text_by_verdict(colour, verdict));
        }
    };
    at(TEXT_FROM_PX + DELTA_PX, Align2::RIGHT_CENTER, lane.text(r.delta), theme.tick_font(), c.ink3);
    let (arrow, colour) = match r.direction {
        Some(Direction::Tx) => ("\u{2192}", c.ink2),
        Some(Direction::Rx) => ("\u{2190}", c.ink3),
        None => ("", c.ink3),
    };
    at(r.direction_at, Align2::LEFT_CENTER, arrow, font.clone(), colour);
    at(r.id_at, Align2::LEFT_CENTER, lane.text(r.id), theme.label_bold_font(), id_colour);
    at(r.len_at, Align2::LEFT_CENTER, lane.text(r.len), theme.tick_font(), c.ink3);
    let ink = if r.error { c.error } else { c.ink };
    at(r.text_at, Align2::LEFT_CENTER, lane.text(r.text), font.clone(), ink);
    let mut line = r.line;
    for text in lane.text_list(r.more) {
        line += ROW_PX;
        p.text(
            f.pt(line, across(r.more_at)),
            Align2::LEFT_CENTER,
            text,
            font.clone(),
            theme.text_by_verdict(ink, verdict),
        );
    }
    at(lane.across_px - TEXT_FROM_PX, Align2::RIGHT_CENTER, lane.text(r.raw), theme.tick_font(), c.ink3);
}

/// Paints the texts of group `g`: its count, ids and warnings on its line, how long it lasts under it.
fn group(p: &Painter, f: &Frame, (theme, accent, verdict): (&Theme, Color32, Verdict), lane: &PacketLane, g: &Group) {
    let c = &theme.colors;
    let (count, ids) = if g.error { (c.error, c.error) } else { (c.ink, accent) };
    let at = |line: f64, a: f64, align: Align2, text: &str, font: FontId, colour: Color32| {
        if !text.is_empty() {
            p.text(f.pt(line, a as f32), align, text, font, theme.text_by_verdict(colour, verdict));
        }
    };
    at(
        g.line,
        GROUP_TEXT_FROM_PX,
        Align2::LEFT_CENTER,
        lane.text(g.count_text),
        theme.label_bold_font(),
        count,
    );
    at(g.line, g.ids_at, Align2::LEFT_CENTER, lane.text(g.ids), theme.label_font(), ids);
    at(
        g.line,
        lane.across_px - TEXT_FROM_PX,
        Align2::RIGHT_CENTER,
        lane.text(g.warnings),
        theme.tick_bold_font(),
        c.warn,
    );
    if let Some(line) = g.over_line {
        at(line, GROUP_TEXT_FROM_PX, Align2::LEFT_CENTER, lane.text(g.over), theme.tick_font(), c.ink3);
    }
}

/// Paints the card: its fill and outline, header, field table, bit diagram or hex lines.
fn paint_card(p: &Painter, f: &Frame, theme: &Theme, lane: &PacketLane, card: &Card) {
    let c = &theme.colors;
    let r = f.rect(card.along.0, card.along.1, card.across.0 as f32, card.across.1 as f32);
    p.rect(
        r,
        CornerRadius::from(CARD_CORNER_PX),
        c.raised,
        Stroke::new(CARD_STROKE_PX, c.ink),
        StrokeKind::Inside,
    );
    let text = |t: &Placed, font: FontId, colour: Color32| {
        let s = lane.text(t.text);
        if !s.is_empty() {
            p.text(f.pt(t.line, t.across as f32), Align2::LEFT_CENTER, s, font, colour);
        }
    };
    let colour_of = |k: Option<u8>, plain: Color32| k.map_or(plain, |k| category(c, k).0);
    text(&card.header, theme.label_bold_font(), c.ink);
    if let Some(line) = card.table_line {
        for (k, name) in ["field", "value", "unit", "bits", "raw \u{b7} scale"].iter().enumerate() {
            let across = card.columns.get(k).copied().unwrap_or(0.0);
            p.text(f.pt(line, across as f32), Align2::LEFT_CENTER, *name, theme.caption_font(), c.ink3);
        }
    }
    let col = |k: usize| card.columns.get(k).copied().unwrap_or(0.0);
    for field in &card.fields {
        if let Some(k) = field.colour {
            let (fg, bg) = category(c, k);
            let a = col(0) - 10.0;
            let sw = f.rect(field.line - 4.5, field.line + 4.5, a as f32, (a + 6.0) as f32);
            p.rect(sw, CornerRadius::ZERO, bg, Stroke::new(theme.sizes.hairline_px, fg), StrokeKind::Inside);
        }
        let cell =
            |k: usize, t, font: FontId, colour| text(&Placed { line: field.line, across: col(k), text: t, colour: None }, font, colour);
        cell(0, field.name, theme.label_font(), c.ink);
        cell(1, field.value, theme.label_bold_font(), c.ink);
        cell(2, field.unit, theme.label_font(), c.ink2);
        cell(3, field.bits, theme.tick_font(), c.ink3);
        cell(4, field.raw, theme.tick_font(), c.ink2);
    }
    for (cell, t) in card.cells.iter().zip(&card.bit_texts) {
        let (fill, stroke) = cell.colour.map_or((c.stripe, c.ink4), |k| {
            let (fg, bg) = category(c, k);
            (bg, fg)
        });
        let r = f.rect(cell.along.0, cell.along.1, cell.across.0 as f32, cell.across.1 as f32);
        p.rect(r, CornerRadius::ZERO, fill, Stroke::new(CELL_STROKE_PX, stroke), StrokeKind::Inside);
        p.text(r.center(), Align2::CENTER_CENTER, lane.text(*t), theme.caption_font(), c.ink2);
    }
    for (across, (a0, a1)) in &card.byte_rules {
        p.line_segment([f.pt(*a0, *across as f32), f.pt(*a1, *across as f32)], Stroke::new(theme.sizes.hairline_px, c.ink3));
    }
    for l in &card.labels {
        let font = if l.colour.is_some() {
            theme.tick_bold_font()
        } else {
            theme.tick_font()
        };
        text(l, font, colour_of(l.colour, c.ink3));
    }
    for (offset, bytes) in &card.hex {
        text(offset, theme.tick_font(), c.ink3);
        text(bytes, theme.label_font(), c.ink);
    }
    if let Some(m) = &card.more {
        text(m, theme.tick_font(), c.ink3);
    }
}
