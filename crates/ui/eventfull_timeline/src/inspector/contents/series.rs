//! A series: a channel's envelope and rms, its quiet part, its largest sample close up, and its samples by value.

use egui::{Align2, Rect, Stroke, Ui, pos2, vec2};
use eventfull_view::inspect::contents::{LaneFigure, LargestFigure, SeriesFigure};
use ve_theme::segments::{Segment, Segments};

use super::draw::{self, AXIS_PX, DATA_LINE_PX, GUTTER_PX, Ink};
use crate::inspector::parts::{self, Cell, Look, Row, Table};

/// The envelope.
const ENVELOPE_PX: f32 = 122.0;
/// The quiet part, drawn higher.
const QUIET_PX: f32 = 72.0;
/// The figures side by side.
const SIDE_WIDTH_PX: f32 = 280.0;
const SIDE_PX: f32 = 104.0;
/// How strong the track's colour is from the least to the most, and in the bars.
const ENDS_STRENGTH: f32 = 0.45;
const BARS_STRENGTH: f32 = 0.8;

/// Draws the page of `f` with the value of its samples `picked`, which a click changes.
pub(super) fn page(ui: &mut Ui, ink: Ink<'_>, f: &SeriesFigure, picked: &mut usize) {
    *picked = (*picked).min(f.lanes.len().saturating_sub(1));
    if f.lanes.len() > 1 {
        let lanes = f.lanes.iter().enumerate();
        let lanes = lanes.map(|(i, lane)| (i, Segment::text(&lane.name, format!("Shows value {} of each sample", lane.name))));
        let pick = Segments::new("inspector-contents-lanes")
            .choice(picked, lanes)
            .room(ui.available_width())
            .look(ink.theme.segment_look())
            .show(ui)
            .picked;
        *picked = pick.unwrap_or(*picked);
    }
    let Some(lane) = f.lanes.get(*picked) else {
        return;
    };
    parts::heading(ui, ink.theme, "Along time", "from least to most of each column, and its rms or mean");
    envelope(ui, ink, (f, lane), (ENVELOPE_PX, 1.0));
    if let Some(times) = lane.quiet_times {
        parts::heading(ui, ink.theme, "The quiet part", &format!("the same, {times:.0} times higher"));
        envelope(ui, ink, (f, lane), (QUIET_PX, times));
    }
    let largest = |ui: &mut Ui| {
        if let Some(around) = &lane.largest {
            around_the_largest(ui, ink, around);
        }
    };
    let by_value = |ui: &mut Ui| by_value(ui, ink, lane);
    let in_all = |ui: &mut Ui| in_all(ui, ink, lane);
    if lane.largest.is_some() {
        draw::beside(ui, SIDE_WIDTH_PX, &[&largest, &by_value, &in_all]);
    } else {
        draw::beside(ui, SIDE_WIDTH_PX, &[&by_value, &in_all]);
    }
}

/// The columns of `lane`, `height` high and drawn `times` higher than its range: what does not fit is cut off.
fn envelope(ui: &mut Ui, ink: Ink<'_>, (f, lane): (&SeriesFigure, &LaneFigure), (height, times): (f32, f64)) {
    let width = ui.available_width();
    let says = format!(
        "Samples along time, 0 s to {}, {} to {}, {times:.0} times",
        f.time.end, lane.range_texts.0, lane.range_texts.1
    );
    let Some((painter, r)) = draw::figure(ui, vec2(width, height + AXIS_PX), &says) else {
        return;
    };
    let plot = Rect::from_min_size(r.min, vec2(width - GUTTER_PX, height));
    let (lo, hi) = (lane.range.0 / times, lane.range.1 / times);
    let y = |v: f64| draw::y_of(plot, (v - lo) / (hi - lo));
    let px = 1.0 / painter.pixels_per_point();
    if lo < 0.0 && hi > 0.0 {
        painter.hline(plot.x_range(), y(0.0), ink.hairline(ink.theme.colors.zero_line));
    }
    let inside = painter.with_clip_rect(plot);
    for (strength, of) in [(ENDS_STRENGTH, true), (1.0, false)] {
        let mut mesh = egui::Mesh::default();
        for column in &lane.columns {
            let (least, most) = if of { column.ends } else { column.inner };
            let (left, right) = (draw::x_of(plot, column.at), draw::x_of(plot, column.at + f.column));
            let (top, bottom) = (y(most), y(least));
            // a line of one value is a pixel high
            let bottom = bottom.max(top + px);
            let column = Rect::from_min_max(pos2(left, top), pos2(right.max(left + px), bottom));
            mesh.add_colored_rect(column, ink.faint(strength));
        }
        inside.add(egui::Shape::mesh(mesh));
    }
    if times <= 1.0 {
        draw::ends(&painter, ink.theme, plot, (&lane.range_texts.0, &lane.range_texts.1));
    }
    draw::time_axis(&painter, ink.theme, (plot.x_range(), plot.max.y), &f.time);
}

/// The place of a figure beside others in the room of `ui`.
fn side(ui: &mut Ui, says: &str) -> Option<(egui::Painter, Rect)> {
    let width = ui.available_width().min(SIDE_WIDTH_PX);
    let (painter, r) = draw::figure(ui, vec2(width, SIDE_PX + AXIS_PX), says)?;
    Some((painter, r.with_max_y(r.min.y + SIDE_PX)))
}

fn around_the_largest(ui: &mut Ui, ink: Ink<'_>, f: &LargestFigure) {
    parts::heading(ui, ink.theme, "Around the largest sample", "");
    let says = format!("Samples around the largest one, {} wide from {}", f.width, f.start);
    let Some((painter, r)) = side(ui, &says) else {
        return;
    };
    let (lo, hi) = f.range;
    let points = f.points.iter().map(|(at, v)| pos2(draw::x_of(r, *at), draw::y_of(r, (v - lo) / (hi - lo))));
    draw::line(&painter, points, Stroke::new(DATA_LINE_PX, ink.colour));
    painter.hline(r.x_range(), r.max.y, ink.hairline(ink.theme.colors.ink4));
    draw::under(&painter, ink.theme, r, (&f.start, &format!("{} wide", f.width)));
}

fn by_value(ui: &mut Ui, ink: Ink<'_>, lane: &LaneFigure) {
    parts::heading(ui, ink.theme, "Every sample by value", "log count");
    let (Some(bars), Some((lo, hi, zero))) = (&lane.bars, &lane.bar_texts) else {
        draw::caption(ui, ink.theme, "Every sample is one value.".to_owned());
        return;
    };
    let Some((painter, r)) = side(ui, &format!("Samples by value, {lo} to {hi}")) else {
        return;
    };
    let most = (bars.most() as f64).ln_1p();
    let heights = bars.bars.iter().map(|(from, to, n)| (*from, *to, (*n as f64).ln_1p() / most));
    draw::bars(&painter, r, ink.faint(BARS_STRENGTH), heights);
    painter.hline(r.x_range(), r.max.y, ink.hairline(ink.theme.colors.ink4));
    draw::under(&painter, ink.theme, r, (lo, hi));
    if let Some(zero) = zero {
        let x = draw::x_of(r, *zero);
        painter.vline(x, r.y_range(), ink.hairline(ink.theme.colors.zero_line));
        // the ends' texts take a third of the width each
        if (r.min.x + r.width() / 3.0..=r.max.x - r.width() / 3.0).contains(&x) {
            let at = pos2(x, r.max.y + draw::TEXT_GAP_PX);
            painter.text(at, Align2::CENTER_TOP, "0", ink.theme.tick_font(), ink.theme.colors.ink3);
        }
    }
}

fn in_all(ui: &mut Ui, ink: Ink<'_>, lane: &LaneFigure) {
    parts::heading(ui, ink.theme, "In all", "");
    let stored = lane.in_all.iter().any(|r| !r.stored.is_empty());
    let rows = lane.in_all.iter().map(|r| {
        let mut cells = vec![Cell::new(r.name, Look::Words), Cell::new(&r.text, Look::Name)];
        if stored {
            cells.push(Cell::new(&r.stored, Look::Dim));
        }
        Row::plain(cells)
    });
    let titles: &[&'static str] = if stored { &["", "in the unit", "as stored"] } else { &["", ""] };
    Table::new(titles.iter().copied(), None, rows.collect()).show(ui, ink.theme, "in-all");
}
