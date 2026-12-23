//! What the figures of the Contents section are drawn with: places, bars, axes and lines.

use egui::{Align2, Color32, FontId, Mesh, Painter, Pos2, Rangef, Rect, Sense, Shape, Stroke, Ui, Vec2, WidgetInfo, WidgetType, pos2};
use eventfull_view::heatmap::AxisTick;
use eventfull_view::inspect::contents::TimeSpan;

use crate::inspector::parts;
use crate::theme::Theme;

/// The height of an axis under a figure, with its texts.
pub(super) const AXIS_PX: f32 = 20.0;
/// The room at a figure's right for the texts of its values.
pub(super) const GUTTER_PX: f32 = 64.0;
/// A tick of an axis.
const TICK_PX: f32 = 4.0;
/// The least room between two texts of an axis, and between a figure and a text beside it.
pub(super) const TEXT_GAP_PX: f32 = 6.0;
/// Between two figures side by side.
const BESIDE_PX: f32 = 26.0;
/// The room bars leave between them, where they are wide enough for it.
const BAR_GAP_PX: f32 = 1.0;
/// A line of data.
pub(super) const DATA_LINE_PX: f32 = 1.4;

/// The colours of a page: the theme's, and the track's own for its data.
#[derive(Clone, Copy)]
pub(super) struct Ink<'a> {
    pub(super) theme: &'a Theme,
    pub(super) colour: Color32,
}

impl Ink<'_> {
    /// The track's colour at `share` of its strength on the page: opaque, so bars that overlap show no seam.
    pub(super) fn faint(self, share: f32) -> Color32 {
        self.theme.colors.bg.lerp_to_gamma(self.colour, share)
    }

    pub(super) fn hairline(self, colour: Color32) -> Stroke {
        Stroke::new(self.theme.sizes.hairline_px, colour)
    }
}

/// Takes `size` for a figure that `says` what it shows to assistive technology. None where it is out of sight.
pub(super) fn figure(ui: &mut Ui, size: Vec2, says: &str) -> Option<(Painter, Rect)> {
    let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Image, true, says));
    ui.is_rect_visible(rect).then(|| (ui.painter().clone(), rect))
}

/// The point `share` of the way along `r`.
pub(super) fn x_of(r: Rect, share: f64) -> f32 {
    r.min.x + r.width() * share as f32
}

/// The point `share` of the way up `r`.
pub(super) fn y_of(r: Rect, share: f64) -> f32 {
    r.max.y - r.height() * share as f32
}

/// Bars from the bottom of `r`: each one's left and right edge and its height, 0 to 1. One of a height is a pixel wide
/// and high at least.
pub(super) fn bars(painter: &Painter, r: Rect, colour: Color32, bars: impl Iterator<Item = (f64, f64, f64)>) {
    let px = 1.0 / painter.pixels_per_point();
    let mut mesh = Mesh::default();
    for (from, to, height) in bars.filter(|b| b.2 > 0.0) {
        let (left, right) = (x_of(r, from), x_of(r, to));
        let gap = if right - left > 2.0 * BAR_GAP_PX { BAR_GAP_PX } else { 0.0 };
        let top = y_of(r, height).min(r.max.y - px);
        mesh.add_colored_rect(Rect::from_min_max(pos2(left, top), pos2((right - gap).max(left + px), r.max.y)), colour);
    }
    painter.add(Shape::mesh(mesh));
}

/// An axis along `x` with its line at `y`: `marks` and, at its end, `end`. A text that would touch another is left out.
pub(super) fn axis(painter: &Painter, theme: &Theme, (x, y): (Rangef, f32), marks: &[AxisTick], end: Option<&str>) {
    let c = &theme.colors;
    let line = Stroke::new(theme.sizes.hairline_px, c.ink4);
    let font = theme.tick_font();
    painter.hline(x, y, line);
    let mut room = x;
    if let Some(end) = end {
        painter.vline(x.max, y..=y + TICK_PX, line);
        let drawn = painter.text(pos2(x.max, y + TICK_PX), Align2::RIGHT_TOP, end, font.clone(), c.ink3);
        room.max = drawn.min.x - TEXT_GAP_PX;
    }
    for mark in marks {
        let at = x.min + x.span() * mark.at as f32;
        painter.vline(at, y..=y + TICK_PX, line);
        let text = painter.layout_no_wrap(mark.text.clone(), font.clone(), c.ink3);
        let left = (at - text.size().x / 2.0).max(x.min);
        if left < room.min || left + text.size().x > room.max {
            continue;
        }
        room.min = left + text.size().x + TEXT_GAP_PX;
        painter.galley(pos2(left, y + TICK_PX), text, c.ink3);
    }
}

/// The axis of `time` along `x`.
pub(super) fn time_axis(painter: &Painter, theme: &Theme, at: (Rangef, f32), time: &TimeSpan) {
    axis(painter, theme, at, &time.marks, Some(&time.end));
}

/// The texts of a figure's lowest and highest value at its right, in its gutter.
pub(super) fn ends(painter: &Painter, theme: &Theme, r: Rect, (lo, hi): (&str, &str)) {
    let (font, ink, x) = (theme.tick_font(), theme.colors.ink3, r.max.x + TEXT_GAP_PX);
    painter.text(pos2(x, r.min.y), Align2::LEFT_TOP, hi, font.clone(), ink);
    painter.text(pos2(x, r.max.y), Align2::LEFT_BOTTOM, lo, font, ink);
}

/// The texts under the two ends of `r`.
pub(super) fn under(painter: &Painter, theme: &Theme, r: Rect, (left, right): (&str, &str)) {
    let (font, ink, y) = (theme.tick_font(), theme.colors.ink3, r.max.y + TICK_PX);
    painter.text(pos2(r.min.x, y), Align2::LEFT_TOP, left, font.clone(), ink);
    painter.text(pos2(r.max.x, y), Align2::RIGHT_TOP, right, font, ink);
}

/// A line through `points`, broken where one is not a number; a point alone is a dot.
pub(super) fn line(painter: &Painter, points: impl Iterator<Item = Pos2>, stroke: Stroke) {
    let points: Vec<Pos2> = points.collect();
    for run in points.split(|p| p.any_nan()).filter(|run| !run.is_empty()) {
        match run {
            [alone] => {
                painter.circle_filled(*alone, stroke.width, stroke.color);
            }
            run => {
                painter.line(run.to_vec(), stroke);
            }
        }
    }
}

/// `text` at the left middle of `r`.
pub(super) fn text(painter: &Painter, r: Rect, text: &str, (font, ink): (FontId, Color32)) {
    painter.text(r.left_center(), Align2::LEFT_CENTER, text, font, ink);
}

/// Words under a figure.
pub(super) fn caption(ui: &mut Ui, theme: &Theme, text: String) {
    ui.label(egui::RichText::new(text).font(theme.ui_font()).color(theme.colors.ink3));
}

/// Draws `blocks` side by side, each `width` wide, where they fit, else one under the other.
pub(super) fn beside(ui: &mut Ui, width: f32, blocks: &[&dyn Fn(&mut Ui)]) {
    let n = blocks.len() as f32;
    ui.add_space(parts::HEADING_ABOVE_PX);
    if ui.available_width() >= n * (width + BESIDE_PX) - BESIDE_PX {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = BESIDE_PX;
            for block in blocks {
                ui.vertical(|ui| {
                    ui.set_width(width);
                    block(ui);
                });
            }
        });
        return;
    }
    for (i, block) in blocks.iter().enumerate() {
        if i > 0 {
            ui.add_space(parts::HEADING_ABOVE_PX);
        }
        ui.vertical(|ui| block(ui));
    }
}
