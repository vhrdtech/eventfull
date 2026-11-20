//! The debug overlay's painter (TL-68): draws a [RowOverlay] over a row already painted, with time across or down.
//!
//! Lines run across the row: chunk starts thin, piece changes strong, cell or column edges faint. Bands lie in two
//! strips at the row's far edge: the level that answered each cell or column in the outer one, unread, lost and
//! damaged stretches and the open items in the inner one, each stretch also washing the row over it. No text of the
//! overlay covers the row's data: the row's facts go in a one-line readout strip of its own beside the row
//! ([paint_readout]), the labels of lines and bands in a hover readout ([hover](eventfull_view::overlay::hover)).
//!
//! In the layout and memory styles (TL-76) the overlay draws under the lane instead, on its time axis, in bands of
//! their own beside the lane's data ([split_lane], [paint_lane]): the pieces, the chunk band, the pyramid band of
//! summary levels and the memory total, each from the theme's sizes, every box on whole points. [lane_hover] gives the
//! readout of the box under the pointer.

use egui::{Align2, Color32, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, vec2};
use eventfull_view::Orientation;
use eventfull_view::overlay::{
    Answered, BandKind, LaneBands, LineKind, OverlayBand, OverlayLine, OverlaySettings, OverlayStyle, Residency, RowOverlay, Rung,
    StretchKind,
};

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
        Answered::Items | Answered::Samples => 0,
        Answered::Sums16 => 1,
        Answered::Sums128 => 2,
        Answered::Tree => 3,
        Answered::Entry => 4,
        Answered::Nodes { level, .. } => 1 + usize::from(level),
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

/// Where each band lies across the bands under a lane, from their near edge, and their thickness in all.
#[derive(Debug, Clone, Copy, Default)]
struct Slots {
    pieces: Option<(f32, f32)>,
    chunks: Option<(f32, f32)>,
    pyramid: Option<(f32, f32)>,
    memory: Option<(f32, f32)>,
    total: f32,
}

fn slots(theme: &Theme, s: OverlaySettings) -> Slots {
    let style = s.style.known();
    let mut out = Slots::default();
    if !s.on || style == OverlayStyle::Facts {
        return out;
    }
    let z = &theme.sizes;
    let mut at = 0.0;
    let mut take = |on: bool, px: f32| {
        on.then(|| {
            let slot = (at, at + px);
            at += px + z.overlay_gap_px;
            slot
        })
    };
    out.pieces = take(s.pieces && style == OverlayStyle::Layout, z.overlay_piece_px);
    out.chunks = take(s.chunks, z.overlay_chunk_px);
    out.pyramid = take(s.pyramid && style == OverlayStyle::Layout, z.overlay_pyramid_px);
    out.memory = take(s.memory && style == OverlayStyle::Memory, z.overlay_memory_px);
    out.total = (at - z.overlay_gap_px).max(0.0);
    out
}

/// The thickness of the bands under a lane in `settings`, whole points; 0 in the facts style or off.
pub fn lane_bands_px(theme: &Theme, settings: OverlaySettings) -> f32 {
    slots(theme, settings).total.round()
}

/// The lane's data cell and the cell of the bands under it, cut from `body`: with time across the bands are the
/// body's last [lane_bands_px] across, with time down its rightmost; no cell for them in the facts style.
pub fn split_lane(body: Rect, o: Orientation, theme: &Theme, settings: OverlaySettings) -> (Rect, Rect) {
    let px = lane_bands_px(theme, settings);
    match o {
        Orientation::Horizontal => {
            let cut = (body.bottom() - px).max(body.top());
            (
                Rect::from_x_y_ranges(body.x_range(), body.top()..=cut),
                Rect::from_x_y_ranges(body.x_range(), cut..=body.bottom()),
            )
        }
        Orientation::Vertical => {
            let cut = (body.right() - px).max(body.left());
            (
                Rect::from_x_y_ranges(body.left()..=cut, body.y_range()),
                Rect::from_x_y_ranges(cut..=body.right(), body.y_range()),
            )
        }
    }
}

/// The colour of what is held in memory: the first category colour, apart from the accent, which reads as damage in
/// some themes.
fn held_colour(c: &Colors) -> Color32 {
    c.cat.first().copied().unwrap_or(c.accent)
}

/// The colour of a chunk's or a block's state.
fn state_colour(c: &Colors, r: Residency) -> Color32 {
    match r {
        Residency::Ram => held_colour(c),
        Residency::Disk => c.ink3,
        Residency::Unread => c.ink4,
        Residency::Damaged => c.error,
        Residency::NoData => c.grid,
    }
}

/// The colour of summary level `r`: a category colour per level, from the finest.
fn rung_colour(c: &Colors, r: Rung) -> Color32 {
    let k = match r {
        Rung::Sums16 => 1,
        Rung::Sums128 => 2,
        Rung::Tree(j) => 3 + usize::from(j),
        Rung::Series(l) => 1 + usize::from(l),
    };
    c.cat.get(k % CATEGORIES).copied().unwrap_or(c.accent)
}

/// The levels' lanes across the pyramid band `slot`: each its near edge and thickness, a point apart while they fit.
fn level_lanes(slot: (f32, f32), n: usize) -> Vec<(f32, f32)> {
    #[expect(clippy::cast_precision_loss, reason = "a few levels")]
    let nf = n as f32;
    let room = slot.1 - slot.0;
    let gap = if nf * 3.0 - 1.0 <= room { 1.0 } else { 0.0 };
    let px = ((room - gap * (nf - 1.0)) / nf.max(1.0)).floor().max(1.0);
    (0..n)
        .map(|i| {
            #[expect(clippy::cast_precision_loss, reason = "a few levels")]
            let a = slot.0 + i as f32 * (px + gap);
            (a, (a + px).min(slot.1))
        })
        .collect()
}

/// Paints `bands` in `under`, the cell [split_lane] gave, with time across or down.
pub fn paint_lane(painter: &Painter, under: Rect, o: Orientation, theme: &Theme, settings: OverlaySettings, bands: &LaneBands) {
    let painter = painter.with_clip_rect(under.intersect(painter.clip_rect()));
    let f = Frame { rect: under, o, k: 1.0 };
    let c = &theme.colors;
    let sl = slots(theme, settings);
    painter.rect_filled(under, CornerRadius::ZERO, c.surface);
    if let (Some(slot), false) = (sl.pieces, bands.pieces.is_empty()) {
        for (i, p) in bands.pieces.iter().enumerate() {
            let fill = if i % 2 == 0 { c.stripe } else { c.raised };
            painter.rect_filled(f.rect(p.along0, p.along1, slot.0, slot.1), CornerRadius::ZERO, fill);
            painter.rect_filled(f.rect(p.along0, p.along0 + 1.0, slot.0, slot.1), CornerRadius::ZERO, c.ink4);
            let name = p.name();
            let g = painter.layout_no_wrap(name, theme.tick_font(), c.ink2);
            let fits = match o {
                Orientation::Horizontal => g.size().x + 2.0 * PAD_PX <= (p.along1 - p.along0) as f32 && g.size().y <= slot.1 - slot.0,
                Orientation::Vertical => g.size().y + 2.0 * PAD_PX <= (p.along1 - p.along0) as f32 && g.size().x <= slot.1 - slot.0,
            };
            if fits {
                let at = f.pt(p.along0 + f64::from(PAD_PX), slot.0);
                painter.galley(at.round(), g, c.ink2);
            }
        }
    }
    if let (Some(slot), Some(band)) = (sl.chunks, &bands.chunks) {
        let h = slot.1 - slot.0;
        for b in &band.boxes {
            let colour = state_colour(c, b.state());
            // a point between neighbours where there is room
            let along1 = if b.along1 - b.along0 >= 3.0 { b.along1 - 1.0 } else { b.along1 };
            painter.rect_filled(f.rect(b.along0, along1, slot.0, slot.1), CornerRadius::ZERO, colour.gamma_multiply(0.25));
            #[expect(clippy::cast_possible_truncation, reason = "a fill drawn")]
            let fill = ((b.fill as f32) * h).round().clamp(1.0, h);
            painter.rect_filled(f.rect(b.along0, along1, slot.1 - fill, slot.1), CornerRadius::ZERO, colour);
        }
    }
    if let Some(slot) = sl.pyramid {
        let lanes = level_lanes(slot, bands.pyramid.len());
        for (l, (a, z)) in bands.pyramid.iter().zip(lanes) {
            let colour = rung_colour(c, l.rung);
            for b in &l.boxes {
                let r = f.rect(b.along0, b.along1, a, z);
                let fill = if b.held > 0 { colour } else { c.grid };
                painter.rect_filled(r, CornerRadius::ZERO, fill);
                if b.read {
                    painter.rect_stroke(r, CornerRadius::ZERO, Stroke::new(theme.sizes.hairline_px, c.ink), StrokeKind::Inside);
                }
            }
            for (a0, a1) in &l.answered {
                painter.rect_filled(f.rect(*a0, *a1, a, a + 1.0), CornerRadius::ZERO, c.warn);
            }
        }
    }
    if let (Some(slot), Some(m)) = (sl.memory, &bands.memory) {
        let h = slot.1 - slot.0;
        let len = f.len();
        for (i, (a, total)) in m.steps.iter().enumerate() {
            let next = m.steps.get(i + 1).map_or(len, |s| s.0);
            #[expect(clippy::cast_precision_loss, reason = "a height drawn")]
            let px = ((*total as f32 / m.total.max(1) as f32) * h).round().clamp(1.0, h);
            let held = held_colour(c);
            painter.rect_filled(f.rect(*a, next, slot.1 - px, slot.1), CornerRadius::ZERO, held.gamma_multiply(0.35));
            painter.rect_filled(f.rect(*a, next, slot.1 - px, slot.1 - px + 1.0), CornerRadius::ZERO, held);
        }
    }
}

/// The readout of the box under `pos` in the bands [paint_lane] drew in `under`: a line each; empty off every box.
pub fn lane_hover(under: Rect, o: Orientation, theme: &Theme, settings: OverlaySettings, bands: &LaneBands, pos: Pos2) -> Vec<String> {
    if !under.contains(pos) {
        return Vec::new();
    }
    let (along, across) = match o {
        Orientation::Horizontal => (f64::from(pos.x - under.left()), pos.y - under.top()),
        Orientation::Vertical => (f64::from(pos.y - under.top()), pos.x - under.left()),
    };
    let sl = slots(theme, settings);
    let inside = |s: Option<(f32, f32)>| s.is_some_and(|(a, z)| a <= across && across < z);
    let hit = |a0: f64, a1: f64| a0 <= along && along < a1;
    if inside(sl.pieces) {
        return bands.pieces.iter().find(|p| hit(p.along0, p.along1)).map(|p| p.readout()).unwrap_or_default();
    }
    if inside(sl.chunks) {
        let band = bands.chunks.iter().flat_map(|c| &c.boxes);
        return band.into_iter().find(|b| hit(b.along0, b.along1)).map(|b| b.readout()).unwrap_or_default();
    }
    if let Some(slot) = sl.pyramid.filter(|_| inside(sl.pyramid)) {
        let lanes = level_lanes(slot, bands.pyramid.len());
        for (l, (a, z)) in bands.pyramid.iter().zip(lanes) {
            if a <= across && across < z {
                let mut out = vec![l.caption()];
                if let Some(b) = l.boxes.iter().find(|b| hit(b.along0, b.along1)) {
                    out.extend(b.readout());
                }
                if l.answered.iter().any(|(a0, a1)| hit(*a0, *a1)) {
                    out.push("this level answered here".to_owned());
                }
                return out;
            }
        }
        return Vec::new();
    }
    if inside(sl.memory) {
        return bands.memory.as_ref().map(|m| m.readout(along)).unwrap_or_default();
    }
    Vec::new()
}
