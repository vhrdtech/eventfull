//! How a lane draws a stretch no run of its track recorded (TL-277): a quiet hatched band across the whole lane,
//! named "not recording" where the word fits.
//!
//! One its computation leaves out is drawn alike and named "not computed" (TL-363). The band reads apart from a hole: its hatch is fine, dense and thinned, and its edges take the faint line colour,
//! where a hole's hatch takes the full idle ink. It is drawn under the lane's marks and texts, so what ends a run stays
//! whole, and never hides the cursor or the live edge. Its name goes over the marks and rows, whole or not at all.

use egui::{Painter, Rect, Stroke, pos2};
use eventfull_view::Orientation;
use eventfull_view::tape::TapeEnds;
use eventfull_view::unrecorded::UnrecordedMark;

use crate::frame::{Frame, PixelGrid};
use crate::holes::Lean;
use crate::theme::Theme;

/// Between two lines of a band's hatch, left to right, in points: 4 points apart square to the lines.
const HATCH_STEP_PX: f32 = 4.0 * std::f32::consts::SQRT_2;

/// A line of the hatch, in points.
const HATCH_LINE_PX: f32 = 0.4;

/// The opacity of a band's fill and hatch over the lane.
const HATCH_OPACITY: f32 = 0.6;

/// The narrowest band drawn, along the axis, in points: a narrower one is a rounding at a run's edge.
pub(crate) const BAND_MIN_PX: f64 = 1.0;

/// Room kept around the word, in points.
const WORD_INSET_PX: f32 = 4.0;

/// Draws `marks` across the lane body `body`, time running `o`: each a band filled as a stripe, hatched in the
/// idle ink and edged in the faint line colour. A band under [BAND_MIN_PX] is left out, and so is an edge at one of the project's ends `tape`, torn or live there.
pub(crate) fn paint(painter: &Painter, (body, o): (Rect, Orientation), theme: &Theme, tape: Option<&TapeEnds>, marks: &[UnrecordedMark]) {
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let c = &theme.colors;
    let stroke = Stroke::new(theme.sizes.hairline_px, c.line);
    let lines = Stroke::new(HATCH_LINE_PX, c.ink4.gamma_multiply(HATCH_OPACITY));
    for m in marks.iter().filter(|m| m.along.1 - m.along.0 >= BAND_MIN_PX) {
        let r = f.rect(m.along.0, m.along.1, 0.0, f.thick());
        if r.width() <= 0.0 || r.height() <= 0.0 {
            continue;
        }
        painter.rect_filled(r, egui::CornerRadius::ZERO, c.stripe.gamma_multiply(HATCH_OPACITY));
        hatch(&painter.with_clip_rect(r.intersect(painter.clip_rect())), r, Lean::Rising, lines);
        let (a, b) = match o {
            Orientation::Horizontal => ([r.left_top(), r.left_bottom()], [r.right_top(), r.right_bottom()]),
            Orientation::Vertical => ([r.left_top(), r.right_top()], [r.left_bottom(), r.right_bottom()]),
        };
        for (line, at) in [(a, m.along.0), (b, m.along.1)] {
            if !ends_at(tape, at) {
                painter.line_segment(line, stroke);
            }
        }
    }
}

/// Whether the project starts or ends at `at` along the axis, to half a point.
fn ends_at(tape: Option<&TapeEnds>, at: f64) -> bool {
    tape.is_some_and(|t| [t.start, t.end].into_iter().flatten().any(|end| (end - at).abs() < 0.5))
}

/// Lines leaning `lean` over `r`, [HATCH_STEP_PX] apart on a grid of screen points, so a band's hatch keeps its place as
/// its edges move; twice as far apart each way where they lean both ways, so that they cover no more.
pub(crate) fn hatch(painter: &Painter, r: Rect, lean: Lean, stroke: Stroke) {
    match lean {
        Lean::Rising => lines(painter, r, ((r.bottom(), r.top()), HATCH_STEP_PX), stroke),
        Lean::Falling => lines(painter, r, ((r.top(), r.bottom()), HATCH_STEP_PX), stroke),
        Lean::Crossed => {
            lines(painter, r, ((r.bottom(), r.top()), 2.0 * HATCH_STEP_PX), stroke);
            lines(painter, r, ((r.top(), r.bottom()), 2.0 * HATCH_STEP_PX), stroke);
        }
    }
}

/// Lines from height `from` to height `to` of `r` at 45 degrees, `step` points apart.
fn lines(painter: &Painter, r: Rect, ((from, to), step): ((f32, f32), f32), stroke: Stroke) {
    let h = r.height();
    let mut x = ((r.left() - h) / step).floor() * step;
    while x <= r.right() {
        painter.line_segment([pos2(x, from), pos2(x + h, to)], stroke);
        x += step;
    }
}

/// Names each band of `marks` by its word, one for the whole lane, within the lane's data row `data`, over its rows: at the band's top,
/// else at its bottom, whole and clear of the `taken` texts of the lane, or not at all.
pub(crate) fn names(painter: &Painter, (data, o): (Rect, Orientation), theme: &Theme, marks: &[UnrecordedMark], taken: &[Rect]) {
    let Some(word) = marks.first().map(|m| m.absence.word()) else {
        return;
    };
    let f = Frame { rect: data, o, k: 1.0, pixels: PixelGrid::POINTS };
    let galley = painter.layout_no_wrap(word.to_owned(), theme.tick_font(), theme.colors.ink3);
    let size = galley.size();
    for m in marks {
        let r = f.rect(m.along.0, m.along.1, 0.0, f.thick());
        let spare = r.height() - size.y;
        if size.x + 2.0 * WORD_INSET_PX > r.width() || spare < 0.0 {
            continue;
        }
        let inset = WORD_INSET_PX.min(spare / 2.0);
        let left = r.center().x - size.x / 2.0;
        let place = [r.top() + inset, r.bottom() - inset - size.y]
            .map(|top| Rect::from_min_size(pos2(left, top), size))
            .into_iter()
            .find(|at| !taken.iter().any(|t| t.intersects(*at)));
        if let Some(at) = place {
            painter.rect_filled(at, egui::CornerRadius::ZERO, theme.colors.stripe);
            painter.galley(at.min, galley.clone(), theme.colors.ink3);
        }
    }
}
