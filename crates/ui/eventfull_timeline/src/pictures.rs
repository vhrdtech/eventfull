//! A picture lane's marks with egui's painter (TL-38).
//!
//! A stripe goes where a tile's picture is still decoding, and an outline round the cursor's tile. The pictures
//! themselves are drawn by the [surface](crate::surface) provider over the cells [cells] gives.

use egui::{Painter, Rect, Stroke, StrokeKind};
use eventfull_view::Orientation;
use eventfull_view::frames::{PictureLane, PictureTile};

use crate::frame::{Frame, PixelGrid};
use crate::theme::Theme;

/// The cursor tile's outline across a picture lane, points.
pub const CURSOR_STROKE_PX: f32 = 2.0;

/// Where `tile` of `lane` lies in `f`: its picture's whole rect, a picture's length from its cell's start, and its
/// cell up to where its picture ends.
pub fn cells(f: &Frame, lane: &PictureLane, tile: &PictureTile) -> (Rect, Rect) {
    let thick = f.thick();
    let full = f.rect(tile.along0, tile.along0 + lane.tile_along, 0.0, thick);
    let cell = f.rect(tile.along0, tile.picture_end(lane.tile_along), 0.0, thick);
    (full, cell)
}

/// Draws the marks of `lane` over `body`, time along `o`, with `painter`, inside its clip: a stripe over each cell
/// whose picture is still decoding, then an outline round the cursor's tile.
pub fn paint_marks(painter: &Painter, (body, o): (Rect, Orientation), theme: &Theme, lane: &PictureLane) {
    let f = &Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
    let c = &theme.colors;
    let shown = painter.clip_rect();
    for t in lane.tiles.iter().filter(|t| t.picture.is_none()) {
        let cell = cells(f, lane, t).1.intersect(shown);
        if cell.is_positive() {
            painter.rect_filled(cell, 0.0, c.stripe);
        }
    }
    for t in lane.tiles.iter().filter(|t| t.at_cursor) {
        let cell = cells(f, lane, t).1;
        painter.rect_stroke(
            cell.shrink(CURSOR_STROKE_PX / 2.0),
            0.0,
            Stroke::new(CURSOR_STROKE_PX, c.accent),
            StrokeKind::Middle,
        );
    }
}
