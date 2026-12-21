//! How a lane draws a stretch no run of its track recorded (TL-277): a quiet hatched band across the whole lane,
//! named "not recording" where the word fits.
//!
//! The band reads apart from a hole: it has no fill, and its hatch and edges take the faint line colour, where a
//! hole's hatch takes the idle ink. It is drawn under the lane's texts, so a run's name at its end stays readable,
//! and never hides the cursor or the live edge.

use egui::{Painter, Rect, Stroke, pos2};
use eventfull_view::Orientation;
use eventfull_view::unrecorded::UnrecordedMark;

use crate::frame::{Frame, PixelGrid};
use crate::theme::Theme;

/// The word over a band where it fits.
pub const NOT_RECORDING: &str = "not recording";

/// Between two lines of a band's hatch, along the axis, in points.
const HATCH_STEP_PX: f32 = 10.0;

/// The narrowest band drawn, along the axis, in points: a narrower one is a rounding at a run's edge.
const BAND_MIN_PX: f64 = 1.0;

/// Room kept around the word, in points.
const WORD_INSET_PX: f32 = 4.0;

/// Draws `marks` across the lane body `body`, time running `o`: each a band hatched and edged in the faint line
/// colour, with [NOT_RECORDING] at its top within the data row `data`, past the icon row, where it fits. A band
/// under [BAND_MIN_PX] is left out.
pub(crate) fn paint(
    painter: &Painter,
    (body, data, o): (Rect, Rect, Orientation),
    theme: &Theme,
    marks: impl Iterator<Item = UnrecordedMark>,
) {
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let c = &theme.colors;
    let stroke = Stroke::new(theme.sizes.hairline_px, c.line);
    for m in marks.filter(|m| m.along.1 - m.along.0 >= BAND_MIN_PX) {
        let r = f.rect(m.along.0, m.along.1, 0.0, f.thick());
        if r.width() <= 0.0 || r.height() <= 0.0 {
            continue;
        }
        hatch(&painter.with_clip_rect(r.intersect(painter.clip_rect())), r, stroke);
        let (a, b) = match o {
            Orientation::Horizontal => ([r.left_top(), r.left_bottom()], [r.right_top(), r.right_bottom()]),
            Orientation::Vertical => ([r.left_top(), r.right_top()], [r.left_bottom(), r.right_bottom()]),
        };
        painter.line_segment(a, stroke);
        painter.line_segment(b, stroke);
        word(painter, theme, r.intersect(data));
    }
}

/// Lines rising to the right over `r`, [HATCH_STEP_PX] apart on a grid of screen points, so a band's hatch keeps its
/// place as its edges move.
fn hatch(painter: &Painter, r: Rect, stroke: Stroke) {
    let h = r.height();
    let first = ((r.left() - h) / HATCH_STEP_PX).floor() * HATCH_STEP_PX;
    let mut x = first;
    while x <= r.right() {
        painter.line_segment([pos2(x, r.bottom()), pos2(x + h, r.top())], stroke);
        x += HATCH_STEP_PX;
    }
}

/// [NOT_RECORDING] at the top of `r`, centred left to right, on the surface's colour where it fits: clear of the
/// labels an event lane centres on its glyphs, such as a run's name at its end.
fn word(painter: &Painter, theme: &Theme, r: Rect) {
    let galley = painter.layout_no_wrap(NOT_RECORDING.to_owned(), theme.tick_font(), theme.colors.ink3);
    let size = galley.size();
    if size.x + 2.0 * WORD_INSET_PX > r.width() || size.y + 2.0 * WORD_INSET_PX > r.height() {
        return;
    }
    let at = pos2(r.center().x - size.x / 2.0, r.top() + WORD_INSET_PX);
    painter.rect_filled(Rect::from_min_size(at, size), egui::CornerRadius::ZERO, theme.colors.surface);
    painter.galley(at, galley, theme.colors.ink3);
}
