//! Paints a grid under an XY view's path (TL-355): lines along an axis one pixel wide on whole pixels, so none is blurred
//! or beats against the screen's pixels at any zoom.

use egui::{Align2, Mesh, Painter, Pos2, Rect, Shape, Stroke, pos2, vec2};
use eventfull_view::xy::{GridAnchor, GridLayout, GridLine, GridWeight};

use crate::theme::Theme;

/// The width of a line that runs along no axis, and of a ring, in points.
const OBLIQUE_PX: f32 = 1.0;
/// A dot's side in points.
const DOT_PX: f32 = 1.5;
/// Half the size of an ideal point's cross.
const CROSS_PX: f32 = 3.0;

/// The part of the grid's strength a line is drawn at.
fn share(weight: GridWeight) -> f32 {
    match weight {
        GridWeight::Minor => 0.22,
        GridWeight::Major => 0.55,
        GridWeight::Axis => 0.95,
    }
}

/// Paints `grid` about `center` at `strength` percent; nothing at 0.
pub(super) fn paint(painter: &Painter, theme: &Theme, center: Pos2, grid: &GridLayout, strength: u8) {
    if strength == 0 {
        return;
    }
    let strength = f32::from(strength.min(100)) / 100.0;
    let at = |p: [f32; 2]| center + vec2(p[0], p[1]);
    let ink = |weight| theme.colors.ink2.gamma_multiply(strength * share(weight));
    painter.extend(
        grid.lines
            .iter()
            .map(|l| line(painter, l, (at(l.from), at(l.to)), Stroke::new(OBLIQUE_PX, ink(l.weight)))),
    );
    let ring = Stroke::new(OBLIQUE_PX, ink(GridWeight::Major));
    painter.extend(grid.rings.iter().map(|r| Shape::line(r.iter().map(|p| at(*p)).collect(), ring)));
    if !grid.dots.is_empty() {
        painter.add(dots(painter, grid.dots.iter().map(|p| at(*p)), ink(GridWeight::Axis)));
    }
    let cross = Stroke::new(OBLIQUE_PX, ink(GridWeight::Axis));
    painter.extend(grid.points.iter().flat_map(|p| {
        let c = at(*p);
        [vec2(CROSS_PX, 0.0), vec2(0.0, CROSS_PX)].map(|d| Shape::line_segment([c - d, c + d], cross))
    }));
    // a label stays readable under a faint grid
    let text = theme.colors.ink3.gamma_multiply(f32::midpoint(1.0, strength));
    for l in &grid.labels {
        let anchor = match l.anchor {
            GridAnchor::LeftBottom => Align2::LEFT_BOTTOM,
            GridAnchor::RightBottom => Align2::RIGHT_BOTTOM,
            GridAnchor::Center => Align2::CENTER_CENTER,
        };
        painter.text(at(l.at), anchor, &l.text, theme.tick_font(), text);
    }
}

/// One line: along an axis a single pixel wide in the middle of its pixels, otherwise as it is.
fn line(painter: &Painter, l: &GridLine, (from, to): (Pos2, Pos2), stroke: Stroke) -> Shape {
    let pixel = Stroke::new(1.0 / painter.pixels_per_point(), stroke.color);
    if l.from[0] == l.to[0] {
        Shape::vline(painter.round_to_pixel_center(from.x), from.y..=to.y, pixel)
    } else if l.from[1] == l.to[1] {
        Shape::hline(from.x..=to.x, painter.round_to_pixel_center(from.y), pixel)
    } else {
        Shape::line_segment([from, to], stroke)
    }
}

/// Squares of whole pixels at `at`, as one shape.
fn dots(painter: &Painter, at: impl Iterator<Item = Pos2>, color: egui::Color32) -> Shape {
    let ppp = painter.pixels_per_point();
    let side = (DOT_PX * ppp).round().max(1.0) / ppp;
    let whole = |v: f32| ((v - side / 2.0) * ppp).round() / ppp;
    let mut mesh = Mesh::default();
    for p in at {
        mesh.add_colored_rect(Rect::from_min_size(pos2(whole(p.x), whole(p.y)), vec2(side, side)), color);
    }
    Shape::mesh(mesh)
}
