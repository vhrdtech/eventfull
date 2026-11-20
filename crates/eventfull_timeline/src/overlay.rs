//! The debug overlay's painter (TL-68): draws a [RowOverlay] over a row already painted, with time across or down.
//!
//! Lines run across the row: chunk starts thin, piece changes strong, cell or column edges faint. Bands lie in two
//! strips at the row's far edge: the level that answered each cell or column in the outer one, unread, lost and
//! damaged stretches and the open items in the inner one, each stretch also washing the row over it. No text of the
//! overlay covers the row's data: the row's facts go in a one-line readout strip of its own beside the row
//! ([paint_readout]), the labels of lines and bands in a hover readout ([hover](eventfull_view::overlay::hover)).

use egui::{Align2, Color32, CornerRadius, Painter, Rect, Stroke, vec2};
use eventfull_view::Orientation;
use eventfull_view::overlay::{Answered, BandKind, LineKind, OverlayBand, OverlayLine, RowOverlay, StretchKind};

use crate::frame::Frame;
use crate::theme::{CATEGORIES, Colors, Theme};

/// A strip's thickness across the row, in points.
const STRIP_PX: f32 = 4.0;
/// Opacity of a stretch's wash over the row.
const WASH_ALPHA: f32 = 0.12;
/// Around the readout's text, in points.
const PAD_PX: f32 = 3.0;

/// Paints `overlay` over `body`, the row's body as its painter had it.
pub fn paint(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, overlay: &RowOverlay) {
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    let f = Frame { rect: body, o, k: 1.0 };
    let thick = f.thick();
    let outer = (thick - STRIP_PX, thick);
    let inner = (thick - 2.0 * STRIP_PX - 1.0, thick - STRIP_PX - 1.0);
    for b in &overlay.bands {
        band(&painter, &f, theme, b, (outer, inner));
    }
    let mut lines: Vec<&OverlayLine> = overlay.lines.iter().collect();
    lines.sort_by(|a, b| a.along.total_cmp(&b.along));
    for l in lines {
        line(&painter, &f, theme, l);
    }
}

/// The colour of `a`: a category colour per level, from the finest.
fn level_colour(c: &Colors, a: Answered) -> Color32 {
    let k = match a {
        Answered::Items => 0,
        Answered::Sums16 => 1,
        Answered::Sums128 => 2,
        Answered::Tree => 3,
        Answered::Entry => 4,
        Answered::Nodes { level, .. } => 1 + usize::from(level),
        Answered::Samples => 0,
    };
    c.cat.get(k % CATEGORIES).copied().unwrap_or(c.accent)
}

fn stretch_colour(c: &Colors, k: StretchKind) -> Color32 {
    match k {
        StretchKind::Unread => c.ink3,
        StretchKind::Lost => c.warn,
        StretchKind::Damaged => c.error,
    }
}

fn band(painter: &Painter, f: &Frame, theme: &Theme, b: &OverlayBand, (outer, inner): ((f32, f32), (f32, f32))) {
    let c = &theme.colors;
    let (colour, strip, wash) = match b.kind {
        BandKind::Level(a) => (level_colour(c, a), outer, false),
        BandKind::Stretch(k) => (stretch_colour(c, k), inner, true),
        BandKind::Open => (c.accent, inner, false),
    };
    // a band at least a point long, so a stretch of one item shows
    let along1 = b.along1.max(b.along0 + 1.0);
    if wash {
        painter.rect_filled(f.rect(b.along0, along1, 0.0, f.thick()), CornerRadius::ZERO, colour.gamma_multiply(WASH_ALPHA));
    }
    let r = f.rect(b.along0, along1, strip.0, strip.1);
    painter.rect_filled(r, CornerRadius::ZERO, colour);
}

fn line(painter: &Painter, f: &Frame, theme: &Theme, l: &OverlayLine) {
    let c = &theme.colors;
    let (colour, width) = match l.kind {
        LineKind::Chunk => (c.ink3, theme.sizes.hairline_px),
        LineKind::Piece => (c.accent, theme.sizes.emphasis_px),
        LineKind::Cell => (c.grid, theme.sizes.hairline_px),
    };
    painter.line_segment([f.sharp(l.along, 0.0), f.sharp(l.along, f.thick())], Stroke::new(width, colour));
}

/// The thickness of the readout strip [paint_readout] draws in: one caption line, whole points.
pub fn readout_px(theme: &Theme) -> f32 {
    (theme.sizes.text_caption_px + 2.0 * PAD_PX).round()
}

/// The row's data cell and the readout strip of `body`.
///
/// With time across, the strip is the body's last [readout_px] across, the data cell the rest; with time down, the data
/// cell is the body and the strip lies past its end, where the host leaves room.
pub fn readout_strip(body: Rect, o: Orientation, theme: &Theme) -> (Rect, Rect) {
    let px = readout_px(theme);
    match o {
        Orientation::Horizontal => {
            let cut = (body.bottom() - px).max(body.top());
            (
                Rect::from_x_y_ranges(body.x_range(), body.top()..=cut),
                Rect::from_x_y_ranges(body.x_range(), cut..=body.bottom()),
            )
        }
        Orientation::Vertical => (body, Rect::from_min_size(body.left_bottom(), vec2(body.width(), px))),
    }
}

/// The row's facts in one line on `strip`, a strip of its own beside the row [readout_px] thick, cut by it.
pub fn paint_readout(painter: &Painter, strip: Rect, theme: &Theme, overlay: &RowOverlay) {
    if overlay.texts.is_empty() {
        return;
    }
    let c = &theme.colors;
    let painter = painter.with_clip_rect(strip.intersect(painter.clip_rect()));
    painter.rect_filled(strip, CornerRadius::ZERO, c.surface);
    let at = strip.left_center() + vec2(PAD_PX, 0.0);
    painter.text(at, Align2::LEFT_CENTER, overlay.texts.join("  |  "), theme.caption_font(), c.ink2);
}
