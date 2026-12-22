//! How a lane draws a stretch no run of its track recorded (TL-277): a quiet hatched band across the whole lane,
//! named "not recording" where the word fits.
//!
//! The band reads apart from a hole: its hatch is fine, dense and thinned, and its edges take the faint line colour,
//! where a hole's hatch takes the full idle ink. It is drawn under the lane's marks and texts, so what ends a run stays
//! whole, and never hides the cursor or the live edge.

use egui::{Painter, Rect, Stroke, pos2};
use eventfull_view::Orientation;
use eventfull_view::tape::TapeEnds;
use eventfull_view::unrecorded::UnrecordedMark;

use crate::frame::{Frame, PixelGrid};
use crate::theme::Theme;

/// The word over a band where it fits.
pub const NOT_RECORDING: &str = "not recording";

/// Between two lines of a band's hatch, left to right, in points: 4 points apart square to the lines.
const HATCH_STEP_PX: f32 = 4.0 * std::f32::consts::SQRT_2;

/// A line of the hatch, in points.
const HATCH_LINE_PX: f32 = 0.4;

/// The opacity of a band's fill and hatch over the lane.
const HATCH_OPACITY: f32 = 0.6;

/// The narrowest band drawn, along the axis, in points: a narrower one is a rounding at a run's edge.
const BAND_MIN_PX: f64 = 1.0;

/// Room kept around the word, in points.
const WORD_INSET_PX: f32 = 4.0;

/// Draws `marks` across the lane body `body`, time running `o`: each a band filled as a stripe, hatched in the
/// idle ink and edged in the faint line colour, with [NOT_RECORDING] at its top within the data row `data`, past the icon row, where it fits. A band
/// under [BAND_MIN_PX] is left out, and so is an edge at one of the project's ends `tape`, torn or live there.
pub(crate) fn paint(
    painter: &Painter,
    (body, data, o): (Rect, Rect, Orientation),
    theme: &Theme,
    tape: Option<&TapeEnds>,
    marks: impl Iterator<Item = UnrecordedMark>,
) {
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let c = &theme.colors;
    let stroke = Stroke::new(theme.sizes.hairline_px, c.line);
    let lines = Stroke::new(HATCH_LINE_PX, c.ink4.gamma_multiply(HATCH_OPACITY));
    for m in marks.filter(|m| m.along.1 - m.along.0 >= BAND_MIN_PX) {
        let r = f.rect(m.along.0, m.along.1, 0.0, f.thick());
        if r.width() <= 0.0 || r.height() <= 0.0 {
            continue;
        }
        painter.rect_filled(r, egui::CornerRadius::ZERO, c.stripe.gamma_multiply(HATCH_OPACITY));
        hatch(&painter.with_clip_rect(r.intersect(painter.clip_rect())), r, lines);
        let (a, b) = match o {
            Orientation::Horizontal => ([r.left_top(), r.left_bottom()], [r.right_top(), r.right_bottom()]),
            Orientation::Vertical => ([r.left_top(), r.right_top()], [r.left_bottom(), r.right_bottom()]),
        };
        for (line, at) in [(a, m.along.0), (b, m.along.1)] {
            if !ends_at(tape, at) {
                painter.line_segment(line, stroke);
            }
        }
        word(painter, theme, r.intersect(data));
    }
}

/// Whether the project starts or ends at `at` along the axis, to half a point.
fn ends_at(tape: Option<&TapeEnds>, at: f64) -> bool {
    tape.is_some_and(|t| [t.start, t.end].into_iter().flatten().any(|end| (end - at).abs() < 0.5))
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

/// [NOT_RECORDING] at the top of `r`, centred left to right, on the stripe's colour where it fits: clear of the
/// labels an event lane centres on its glyphs, such as a run's name at its end.
fn word(painter: &Painter, theme: &Theme, r: Rect) {
    let galley = painter.layout_no_wrap(NOT_RECORDING.to_owned(), theme.tick_font(), theme.colors.ink3);
    let size = galley.size();
    if size.x + 2.0 * WORD_INSET_PX > r.width() || size.y + 2.0 * WORD_INSET_PX > r.height() {
        return;
    }
    let at = pos2(r.center().x - size.x / 2.0, r.top() + WORD_INSET_PX);
    painter.rect_filled(Rect::from_min_size(at, size), egui::CornerRadius::ZERO, theme.colors.stripe);
    painter.galley(at, galley, theme.colors.ink3);
}
