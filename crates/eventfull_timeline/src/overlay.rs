//! The debug overlay's painter (TL-68): draws a [RowOverlay] over a row already painted, with time across or down.
//!
//! Lines run across the row: chunk starts thin, piece changes strong, cell or column edges faint. Bands lie in two
//! strips at the row's far edge: the level that answered each cell or column in the outer one, unread, lost and
//! damaged stretches and the open items in the inner one, each stretch also washing the row over it. The row's facts
//! sit in a box in its near corner. A label is drawn only where it fits, its longest text that does; text never turns.

use egui::{Align2, Color32, CornerRadius, Painter, Rect, Stroke, pos2, vec2};
use eventfull_view::Orientation;
use eventfull_view::overlay::{Answered, BandKind, LineKind, OverlayBand, OverlayLine, RowOverlay, StretchKind};

use crate::frame::Frame;
use crate::theme::{CATEGORIES, Colors, Theme};

/// A strip's thickness across the row, in points.
const STRIP_PX: f32 = 4.0;
/// Opacity of a stretch's wash over the row.
const WASH_ALPHA: f32 = 0.12;
/// Opacity of the backing under the facts and labels.
const BACKING_ALPHA: f32 = 0.85;
/// Between a line and its label, and around the facts box, in points.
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
    for (i, l) in lines.iter().enumerate() {
        let next = lines
            .iter()
            .skip(i + 1)
            .find(|n| !n.texts.is_empty() || n.kind != LineKind::Cell)
            .map_or(f.len(), |n| n.along);
        line(&painter, &f, theme, l, next);
    }
    facts(&painter, &f, theme, &overlay.texts);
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
    let room = (along1 - b.along0) as f32 - 2.0 * PAD_PX;
    if let Some((text, galley)) = fitting(painter, f, theme, &b.texts, room) {
        let at = f.pt(b.along0, strip.0 - 1.0);
        let at = match f.o {
            Orientation::Horizontal => pos2(at.x + PAD_PX, at.y),
            Orientation::Vertical => pos2(at.x - 1.0, at.y + PAD_PX),
        };
        let align = match f.o {
            Orientation::Horizontal => Align2::LEFT_BOTTOM,
            Orientation::Vertical => Align2::RIGHT_TOP,
        };
        let rect = align.anchor_size(at, galley);
        painter.rect_filled(rect.expand(1.0), CornerRadius::same(2), c.bg.gamma_multiply(BACKING_ALPHA));
        painter.text(at, align, text, theme.caption_font(), colour);
    }
}

fn line(painter: &Painter, f: &Frame, theme: &Theme, l: &OverlayLine, next: f64) {
    let c = &theme.colors;
    let (colour, width) = match l.kind {
        LineKind::Chunk => (c.ink3, theme.sizes.hairline_px),
        LineKind::Piece => (c.accent, theme.sizes.emphasis_px),
        LineKind::Cell => (c.grid, theme.sizes.hairline_px),
    };
    painter.line_segment([f.sharp(l.along, 0.0), f.sharp(l.along, f.thick())], Stroke::new(width, colour));
    let room = (next - l.along) as f32 - 2.0 * PAD_PX;
    let Some((text, galley)) = fitting(painter, f, theme, &l.texts, room) else {
        return;
    };
    let at = f.pt(l.along, 0.0);
    let at = match f.o {
        Orientation::Horizontal => pos2(at.x + PAD_PX, at.y + PAD_PX),
        Orientation::Vertical => pos2(at.x + PAD_PX, at.y + PAD_PX),
    };
    let rect = Align2::LEFT_TOP.anchor_size(at, galley);
    painter.rect_filled(rect.expand(1.0), CornerRadius::same(2), c.bg.gamma_multiply(BACKING_ALPHA));
    painter.text(at, Align2::LEFT_TOP, text, theme.caption_font(), c.ink2);
}

/// The first of `texts` that fits `room` points along the axis, and its size: across the axis, a text's width must
/// fit the row; along it, its width (horizontal) or height (vertical) must fit `room`.
fn fitting<'t>(painter: &Painter, f: &Frame, theme: &Theme, texts: &'t [String], room: f32) -> Option<(&'t str, egui::Vec2)> {
    texts.iter().find_map(|t| {
        let size = painter.layout_no_wrap(t.clone(), theme.caption_font(), Color32::PLACEHOLDER).size();
        let fits = match f.o {
            Orientation::Horizontal => size.x <= room && size.y <= f.thick(),
            Orientation::Vertical => size.y <= room && size.x <= f.thick() - 2.0 * PAD_PX,
        };
        fits.then_some((t.as_str(), size))
    })
}

/// The row's facts, a line each, on a backing in the body's near corner, cut by the body.
fn facts(painter: &Painter, f: &Frame, theme: &Theme, texts: &[String]) {
    if texts.is_empty() {
        return;
    }
    let c = &theme.colors;
    let galleys: Vec<_> = texts.iter().map(|t| painter.layout_no_wrap(t.clone(), theme.caption_font(), c.ink)).collect();
    let w = galleys.iter().map(|g| g.size().x).fold(0.0, f32::max);
    let h: f32 = galleys.iter().map(|g| g.size().y).sum();
    let corner = f.rect.left_top() + vec2(PAD_PX, PAD_PX);
    let at = match f.o {
        // below the chunk labels' line along the top
        Orientation::Horizontal => corner + vec2(0.0, theme.sizes.text_caption_px + 2.0 * PAD_PX),
        Orientation::Vertical => corner,
    };
    let backing = Rect::from_min_size(at, vec2(w, h)).expand(PAD_PX - 1.0);
    painter.rect_filled(backing, CornerRadius::same(2), c.bg.gamma_multiply(BACKING_ALPHA));
    let mut y = at.y;
    for g in galleys {
        let dy = g.size().y;
        painter.galley(pos2(at.x, y), g, c.ink);
        y += dy;
    }
}
