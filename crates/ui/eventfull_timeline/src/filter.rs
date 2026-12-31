//! What a lane's filter dims with egui's painter (TL-387): the stretches of a lane of a value over time, and icons.
//!
//! An event or packet lane's marks are dimmed by the surface provider, its texts where they are painted.

use egui::{CornerRadius, Painter, Rect, Shape, Stroke};
use eventfull_view::filter::Verdict;
use eventfull_view::icons::IconLane;

use crate::frame::{Frame, PixelGrid};
use crate::surface::Surface;
use crate::theme::Theme;

/// A dash of the line along what is not judged yet and the gap after it, in points.
pub const NOT_JUDGED_DASH_PX: (f32, f32) = (3.0, 3.0);

/// The painter and the frame of `surface`'s body.
fn over(painter: &Painter, surface: &Surface<'_>) -> (Painter, Frame) {
    let painter = painter.with_clip_rect(surface.rect.intersect(surface.clip).intersect(painter.clip_rect()));
    let f = Frame {
        rect: surface.rect,
        o: surface.orientation,
        k: 1.0,
        pixels: PixelGrid::POINTS,
    };
    (painter, f)
}

/// Dims the stretches of `surface`'s body its filter leaves out, each across the whole lane; one not judged yet has a
/// dashed line along the lane's foot.
pub(crate) fn veil(painter: &Painter, surface: &Surface<'_>, theme: &Theme) {
    let Some(shading) = surface.filter.filter(|f| !f.stretches().is_empty()) else {
        return;
    };
    let (painter, f) = over(painter, surface);
    for s in shading.stretches() {
        painter.rect_filled(f.rect(s.along0, s.along1, 0.0, f.thick()), CornerRadius::ZERO, theme.veil(s.verdict));
        if s.verdict == Verdict::NotJudged {
            foot(&painter, &f, theme, (s.along0, s.along1), (0.0, f.thick()));
        }
    }
}

/// Dims the icons of `lane`, `surface`'s body, that stand for items its filter leaves out, each with its room beside it.
pub(crate) fn veil_icons(painter: &Painter, surface: &Surface<'_>, theme: &Theme, lane: &IconLane) {
    let Some(shading) = surface.filter else { return };
    let (painter, f) = over(painter, surface);
    for (i, icon) in lane.icons.iter().enumerate().filter(|(_, icon)| !icon.ordinals.is_empty()) {
        let verdict = shading.mark(i);
        if verdict == Verdict::Match {
            continue;
        }
        let half = lane.side_px / 2.0;
        let along = (icon.along - half, icon.along + half + icon.room_px);
        painter.rect_filled(f.rect(along.0, along.1, 0.0, f.thick()), CornerRadius::ZERO, theme.veil(verdict));
        if verdict == Verdict::NotJudged {
            foot(&painter, &f, theme, along, (0.0, f.thick()));
        }
    }
}

/// The dashed line along the foot of what is not judged yet: the stretch `along` of `band` across, held to the lane.
fn foot(painter: &Painter, f: &Frame, theme: &Theme, along: (f64, f64), band: (f32, f32)) {
    let line = not_judged_line(f, along, band);
    let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink3);
    let (dash, gap) = NOT_JUDGED_DASH_PX;
    painter.extend(Shape::dashed_line(&line, stroke, dash, gap));
}

/// Where the dashed line of what is not judged yet runs: along the foot of `band` across, the bottom with time across
/// and the left with time down, over `along` held to the lane.
pub fn not_judged_line(f: &Frame, along: (f64, f64), band: (f32, f32)) -> [egui::Pos2; 2] {
    let r: Rect = f.rect(along.0.max(0.0), along.1.min(f.len()), band.0, band.1);
    match f.o {
        eventfull_view::Orientation::Horizontal => [r.left_bottom() - egui::vec2(0.0, 0.5), r.right_bottom() - egui::vec2(0.0, 0.5)],
        eventfull_view::Orientation::Vertical => [r.left_top() + egui::vec2(0.5, 0.0), r.left_bottom() + egui::vec2(0.5, 0.0)],
    }
}
