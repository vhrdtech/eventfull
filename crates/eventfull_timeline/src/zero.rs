//! Zero past the range of a series lane's row (TL-308): a quiet "0" with an arrow at the row's start, at its edge on the
//! side zero lies. A row that holds zero has its line, the surface provider's.

use std::sync::Arc;

use egui::{Align2, Galley, Painter, Rect, Shape, Stroke, Vec2, vec2};
use eventfull_view::Orientation;
use eventfull_view::series::{Lane, SeriesLane, Zero};

use crate::frame::Frame;
use crate::theme::Theme;

/// What the mark says under the pointer.
pub(crate) const ZERO_OUTSIDE: &str = "zero is outside this row's range";

/// From the row's start and its edge to the mark, in points.
const INSET_PX: f32 = 3.0;
/// The arrow's length, its width, and the gap between it and the "0", in points.
const ARROW_PX: Vec2 = vec2(5.0, 7.0);
const GAP_PX: f32 = 2.0;
/// The mark takes at most this part of its row's thickness: a thinner row has no room for it.
const ROW_PART_MAX: f32 = 0.5;

/// The mark of a row: where it stands, its "0", and the way to zero on screen.
struct Mark {
    rect: Rect,
    zero: Arc<Galley>,
    to_zero: Vec2,
}

/// The mark of row `l` of `drawn`; None where the row holds zero, stands alone in its lane, or has no room.
fn mark(painter: &Painter, f: &Frame, theme: &Theme, (drawn, l): (&SeriesLane, &Lane)) -> Option<Mark> {
    // higher values lie up a horizontal lane, to the right in a vertical one
    let (to_zero, at_end) = match (l.zero?, f.o) {
        (Zero::At(_), _) => return None,
        (Zero::Under, Orientation::Horizontal) => (Vec2::DOWN, true),
        (Zero::Over, Orientation::Horizontal) => (Vec2::UP, false),
        (Zero::Under, Orientation::Vertical) => (Vec2::LEFT, false),
        (Zero::Over, Orientation::Vertical) => (Vec2::RIGHT, true),
    };
    if drawn.lanes.len() < 2 {
        return None;
    }
    let zero = painter.layout_no_wrap("0".to_owned(), theme.tick_font(), theme.colors.ink3);
    let size = vec2(zero.size().x + GAP_PX + ARROW_PX.y, zero.size().y);
    let (along, across) = match f.o {
        Orientation::Horizontal => (size.x, size.y),
        Orientation::Vertical => (size.y, size.x),
    };
    let thick = (l.across1 - l.across0) as f32;
    if across > thick * ROW_PART_MAX || f64::from(along + INSET_PX) > f.len() {
        return None;
    }
    let from = if at_end { l.across1 as f32 - across } else { l.across0 as f32 };
    let along0 = f64::from(INSET_PX);
    let rect = f.rect(along0, along0 + f64::from(along), from, from + across);
    Some(Mark { rect, zero, to_zero })
}

/// Paints the marks of `drawn`'s rows whose range leaves zero out.
pub(crate) fn paint(painter: &Painter, f: &Frame, theme: &Theme, drawn: &SeriesLane) {
    for m in drawn.lanes.iter().filter_map(|l| mark(painter, f, theme, (drawn, l))) {
        painter.rect_filled(m.rect, theme.sizes.corner_px, theme.colors.bg.gamma_multiply(BACKING_ALPHA));
        let text = Align2::LEFT_CENTER.anchor_size(m.rect.left_center(), m.zero.size());
        painter.galley(text.min, m.zero, theme.colors.ink3);
        let middle = m.rect.right_center() - vec2(ARROW_PX.y / 2.0, 0.0);
        let (tip, side) = (m.to_zero * ARROW_PX.x / 2.0, m.to_zero.rot90() * ARROW_PX.y / 2.0);
        let points = vec![middle + tip, middle - tip + side, middle - tip - side];
        painter.add(Shape::convex_polygon(points, theme.colors.ink3, Stroke::NONE));
    }
}

/// Opacity of the backing under a mark: the samples pass behind it.
const BACKING_ALPHA: f32 = 0.85;

/// The row of `drawn` whose mark lies `along` and `across` in the body `f`.
pub(crate) fn row_at(painter: &Painter, f: &Frame, theme: &Theme, drawn: &SeriesLane, (along, across): (f64, f32)) -> Option<usize> {
    let p = f.pt(along, across);
    drawn
        .lanes
        .iter()
        .position(|l| mark(painter, f, theme, (drawn, l)).is_some_and(|m| m.rect.contains(p)))
}
