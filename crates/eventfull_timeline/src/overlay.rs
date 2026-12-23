//! The debug overlay's painter (TL-68): draws a [LaneOverlay] over a lane already painted, with time across or down.
//!
//! Lines run across the lane: chunk starts thin, piece changes strong, cell or column edges faint. Bands lie in two
//! strips at the lane's far edge: the level that answered each cell or column in the outer one, unread, lost and
//! damaged stretches and the open items in the inner one, each stretch also washing the lane over it. No text of the
//! overlay covers the lane's data: the lane's facts go in a one-line readout strip of its own beside the lane
//! ([paint_readout]), the labels of lines and bands in a hover readout ([hover](eventfull_view::overlay::hover)).
//!
//! In the layout and memory styles (TL-76) the overlay draws under the lane instead, on its time axis, in bands of
//! their own beside the lane's data ([split_lane], [paint_lane]): the pieces, the chunk band, the pyramid band of
//! summary levels and the memory total, each from the theme's sizes, every box on whole points. [lane_hover] gives the
//! readout of the box under the pointer.

use egui::{Align2, Color32, CornerRadius, Painter, Pos2, Rect, Stroke, StrokeKind, pos2, vec2};
use eventfull_view::Orientation;
use eventfull_view::amount::Size;
use eventfull_view::events::group_digits;
use eventfull_view::overlay::{
    Answered, BandKind, ChunkBand, LaneBands, LaneOverlay, LineKind, MemoryArea, OverlayBand, OverlayLine, OverlaySettings, OverlayStyle,
    Residency, StretchKind,
};

use crate::frame::{Frame, PixelGrid};
use crate::theme::{CATEGORIES, Colors, Theme};

/// A strip's thickness across the lane, in points.
const STRIP_PX: f32 = 4.0;
/// Opacity of a stretch's wash over the lane.
const WASH_ALPHA: f32 = 0.12;
/// Around the readout's text, in points.
const PAD_PX: f32 = 3.0;

/// Paints `overlay` over `body`, the lane's body as its painter had it.
pub fn paint(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, overlay: &LaneOverlay) {
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    let f = Frame { rect: body, o, k: 1.0, pixels: PixelGrid::POINTS };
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

/// The lane's data cell and the readout strip of `body`.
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

/// The lane's facts in one line on `strip`, a strip of its own beside the lane [readout_px] thick, cut by it.
pub fn paint_readout(painter: &Painter, strip: Rect, theme: &Theme, overlay: &LaneOverlay) {
    if overlay.texts.is_empty() {
        return;
    }
    let c = &theme.colors;
    let painter = painter.with_clip_rect(strip.intersect(painter.clip_rect()));
    painter.rect_filled(strip, CornerRadius::ZERO, c.surface);
    let mut at = strip.left_center() + vec2(PAD_PX, 0.0);
    if !overlay.lane.is_empty() {
        at.x = legend(&painter, at, theme) + 2.0 * PAD_PX;
    }
    painter.text(at, Align2::LEFT_CENTER, overlay.texts.join("  |  "), theme.caption_font(), c.ink2);
}

/// The legend of the bands under the lane from `at`, centred on its height: a swatch and a name per chunk state,
/// then the marks of a box standing for several and of one read this frame. Returns where it ends.
fn legend(painter: &Painter, at: Pos2, theme: &Theme) -> f32 {
    let c = &theme.colors;
    let px = 8.0;
    let mut x = at.x;
    let swatch = |x: f32| Rect::from_min_size(pos2(x, at.y - px / 2.0).round(), vec2(px, px));
    let name = |x: f32, t: &str| painter.text(pos2(x, at.y), Align2::LEFT_CENTER, t, theme.tick_font(), c.ink3).right() + 2.0 * PAD_PX;
    for (t, r) in [
        ("RAM", Residency::Ram),
        ("disk", Residency::Disk),
        ("unread", Residency::Unread),
        ("pruned", Residency::Pruned),
        ("bad", Residency::Damaged),
    ] {
        let s = swatch(x);
        match r {
            Residency::Unread => {
                painter.rect_stroke(s, CornerRadius::ZERO, Stroke::new(theme.sizes.hairline_px, state_colour(c, r)), StrokeKind::Inside)
            }
            _ => painter.rect_filled(s, CornerRadius::ZERO, state_colour(c, r)),
        };
        x = name(x + px + 2.0, t);
    }
    let s = swatch(x);
    painter.rect_filled(s, CornerRadius::ZERO, c.held);
    let f = Frame {
        rect: s,
        o: Orientation::Horizontal,
        k: 1.0,
        pixels: PixelGrid::POINTS,
    };
    merge_mark(painter, &f, (0.0, f64::from(px)), px / 2.0, c.surface);
    x = name(x + px + 2.0, "merged");
    let s = swatch(x);
    painter.rect_stroke(s, CornerRadius::ZERO, Stroke::new(theme.sizes.hairline_px, c.ink4), StrokeKind::Inside);
    painter.rect_filled(Rect::from_min_size(s.min, vec2(px, 2.0)), CornerRadius::ZERO, c.ink);
    name(x + px + 2.0, "read now")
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

/// The lane's data cell and the cell of the bands under it, cut from `body`.
///
/// With time across the bands are the body's last [lane_bands_px] across, with time down its rightmost; no cell for
/// them in the facts style.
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

/// Opacity of a chunk box's state colour over its whole box, behind its fill.
const BOX_BACK_ALPHA: f32 = 0.25;
/// Opacity of the memory total's area under its edge.
const MEMORY_ALPHA: f32 = 0.35;
/// Between the dots of the mark of a box standing for several.
const MERGE_DOT_PX: f64 = 3.0;
/// Boxes this long or longer leave a point between them and the next, so neighbours read apart.
const BOX_GAP_FROM_PX: f64 = 3.0;

/// The colour of a chunk's state; unread chunks are drawn as an outline in it, apart from those on disk. Pruned ones are
/// faint, never the error colour: nothing broke.
fn state_colour(c: &Colors, r: Residency) -> Color32 {
    match r {
        Residency::Ram => c.held,
        Residency::Disk | Residency::Unread => c.ink3,
        Residency::Pruned => c.ink4,
        Residency::Damaged => c.error,
        Residency::NoData => c.grid,
    }
}

/// The weights of the pyramid's lanes: the level that answered takes two shares.
fn lane_weights(bands: &LaneBands) -> Vec<f32> {
    bands.pyramid.iter().map(|l| if l.answers() { 2.0 } else { 1.0 }).collect()
}

/// The levels' lanes across the pyramid band `slot`, by `weights`: each its near edge and far edge, whole points, a
/// point apart while they fit.
fn level_lanes(slot: (f32, f32), weights: &[f32]) -> Vec<(f32, f32)> {
    #[expect(clippy::cast_precision_loss, reason = "a few levels")]
    let gaps = weights.len().saturating_sub(1) as f32;
    let shares: f32 = weights.iter().sum();
    let room = slot.1 - slot.0;
    let gap = if shares * 3.0 + gaps <= room { 1.0 } else { 0.0 };
    let unit = ((room - gap * gaps) / shares.max(1.0)).max(1.0);
    let mut at = slot.0;
    weights
        .iter()
        .map(|w| {
            let a = at.round();
            at += unit * w;
            let z = at.round().min(slot.1).max(a + 1.0);
            at += gap;
            (a, z)
        })
        .collect()
}

/// The end of a box along the axis as drawn: a point short of its end when it is long enough, so a gap shows.
fn drawn_end(along0: f64, along1: f64) -> f64 {
    if along1 - along0 >= BOX_GAP_FROM_PX { along1 - 1.0 } else { along1 }
}

/// Paints `bands` in `under`, the cell [split_lane] gave, with time across or down.
pub fn paint_lane(painter: &Painter, under: Rect, o: Orientation, theme: &Theme, settings: OverlaySettings, bands: &LaneBands) {
    let painter = painter.with_clip_rect(under.intersect(painter.clip_rect()));
    let f = Frame { rect: under, o, k: 1.0, pixels: PixelGrid::POINTS };
    let sl = slots(theme, settings);
    painter.rect_filled(under, CornerRadius::ZERO, theme.colors.surface);
    if let Some(slot) = sl.pieces {
        paint_pieces(&painter, &f, theme, slot, bands);
    }
    if let (Some(slot), Some(band)) = (sl.chunks, &bands.chunks) {
        paint_chunks(&painter, &f, theme, slot, band);
    }
    if let Some(slot) = sl.pyramid {
        paint_pyramid(&painter, &f, theme, slot, bands);
    }
    if let (Some(slot), Some(m)) = (sl.memory, &bands.memory) {
        paint_memory(&painter, &f, theme, slot, m);
    }
}

fn paint_pieces(painter: &Painter, f: &Frame, theme: &Theme, slot: (f32, f32), bands: &LaneBands) {
    let c = &theme.colors;
    for (i, p) in bands.pieces.iter().enumerate() {
        let fill = if i % 2 == 0 { c.stripe } else { c.raised };
        painter.rect_filled(f.rect(p.along0, p.along1, slot.0, slot.1), CornerRadius::ZERO, fill);
        painter.rect_filled(f.rect(p.along0, p.along0 + 1.0, slot.0, slot.1), CornerRadius::ZERO, c.ink4);
        let g = painter.layout_no_wrap(p.name(), theme.tick_font(), c.ink2);
        let (len, across) = match f.o {
            Orientation::Horizontal => (g.size().x, g.size().y),
            Orientation::Vertical => (g.size().y, g.size().x),
        };
        if len + 2.0 * PAD_PX <= (p.along1 - p.along0) as f32 && across <= slot.1 - slot.0 {
            painter.galley(f.pt(p.along0 + f64::from(PAD_PX), slot.0).round(), g, c.ink2);
        }
    }
}

fn paint_chunks(painter: &Painter, f: &Frame, theme: &Theme, slot: (f32, f32), band: &ChunkBand) {
    let c = &theme.colors;
    let h = slot.1 - slot.0;
    let hair = Stroke::new(theme.sizes.hairline_px, c.ink3);
    for b in &band.boxes {
        let state = b.state();
        let colour = state_colour(c, state);
        let along1 = drawn_end(b.along0, b.along1);
        painter.rect_filled(f.rect(b.along0, along1, slot.0, slot.1), CornerRadius::ZERO, colour.gamma_multiply(BOX_BACK_ALPHA));
        #[expect(clippy::cast_possible_truncation, reason = "a fill drawn")]
        let fill = ((b.fill as f32) * h).round().clamp(1.0, h);
        let r = f.rect(b.along0, along1, slot.1 - fill, slot.1);
        match state {
            Residency::Unread => painter.rect_stroke(r, CornerRadius::ZERO, hair, StrokeKind::Inside),
            _ => painter.rect_filled(r, CornerRadius::ZERO, colour),
        };
        if b.merged() {
            merge_mark(painter, f, (b.along0, along1), slot.0 + 2.0, c.ink3);
        }
    }
}

/// The mark of a box standing for several: a dotted line along it, a dot every [MERGE_DOT_PX] points, at `across`.
fn merge_mark(painter: &Painter, f: &Frame, (a0, a1): (f64, f64), across: f32, ink: Color32) {
    let mut a = a0 + 1.0;
    while a < a1 {
        painter.rect_filled(f.rect(a, a + 1.0, across, across + 1.0), CornerRadius::ZERO, ink);
        a += MERGE_DOT_PX;
    }
}

fn paint_pyramid(painter: &Painter, f: &Frame, theme: &Theme, slot: (f32, f32), bands: &LaneBands) {
    let c = &theme.colors;
    let outline = Stroke::new(theme.sizes.hairline_px, c.ink4);
    for (l, (a, z)) in bands.pyramid.iter().zip(level_lanes(slot, &lane_weights(bands))) {
        let bar = if z - a >= 6.0 { 2.0 } else { 1.0 };
        for b in &l.boxes {
            let along1 = drawn_end(b.along0, b.along1);
            let r = f.rect(b.along0, along1, a, z);
            #[expect(clippy::cast_possible_truncation, reason = "a share drawn")]
            let held = ((b.held_share() as f32) * (z - a)).round();
            if held > 0.0 {
                painter.rect_filled(f.rect(b.along0, along1, z - held, z), CornerRadius::ZERO, c.held)
            } else {
                painter.rect_stroke(r, CornerRadius::ZERO, outline, StrokeKind::Inside)
            };
            if b.merged() {
                let ink = if held > 0.0 { c.surface } else { c.ink4 };
                merge_mark(painter, f, (b.along0, along1), f32::midpoint(a, z).floor(), ink);
            }
            if b.read {
                painter.rect_filled(f.rect(b.along0, along1, a, a + bar), CornerRadius::ZERO, c.ink);
            }
        }
        for (a0, a1) in &l.answered {
            painter.rect_filled(f.rect(*a0, *a1, z - 2.0, z), CornerRadius::ZERO, c.warn);
        }
    }
}

fn paint_memory(painter: &Painter, f: &Frame, theme: &Theme, slot: (f32, f32), m: &MemoryArea) {
    let held = theme.colors.held;
    let h = slot.1 - slot.0;
    let len = f.len();
    for (i, (a, total)) in m.steps.iter().enumerate() {
        let next = m.steps.get(i + 1).map_or(len, |s| s.0);
        #[expect(clippy::cast_precision_loss, reason = "a height drawn")]
        let px = ((*total as f32 / m.scale.max(1) as f32) * h).round().clamp(1.0, h);
        painter.rect_filled(f.rect(*a, next, slot.1 - px, slot.1), CornerRadius::ZERO, held.gamma_multiply(MEMORY_ALPHA));
        painter.rect_filled(f.rect(*a, next, slot.1 - px, slot.1 - px + 1.0), CornerRadius::ZERO, held);
    }
}

/// Paints the names and scales of `bands` in `head`, the lane head's cell beside the bands.
///
/// [split_lane] cuts `head` from the lane head as from the body. It holds the chunk band's count and full scale, each
/// level's name, the level that answered in the warning colour, and the memory total's scale. A text is drawn where it
/// fits, along the head with time across, rotated with time down.
pub fn paint_lane_head(painter: &Painter, head: Rect, o: Orientation, theme: &Theme, settings: OverlaySettings, bands: &LaneBands) {
    let painter = painter.with_clip_rect(head.intersect(painter.clip_rect()));
    let c = &theme.colors;
    let sl = slots(theme, settings);
    painter.rect_filled(head, CornerRadius::ZERO, c.surface);
    let cell = HeadCell { painter: &painter, head, o, theme };
    if let (Some(slot), false) = (sl.pieces, bands.pieces.is_empty()) {
        cell.text(slot, 0.0, "pieces", c.ink3);
    }
    if let (Some(slot), Some(band)) = (sl.chunks, &bands.chunks) {
        let mid = f32::midpoint(slot.0, slot.1);
        cell.text((slot.0, mid), 0.0, &format!("chunks {}", group_digits(band.total as u64)), c.ink2);
        cell.text((mid, slot.1), 0.0, &format!("full {}", Size(band.scale).label(3)), c.ink3);
    }
    if let Some(slot) = sl.pyramid {
        for (l, lane) in bands.pyramid.iter().zip(level_lanes(slot, &lane_weights(bands))) {
            let ink = if l.answers() { c.warn } else { c.ink2 };
            cell.text(lane, 0.0, &l.short(), ink);
        }
    }
    if let (Some(slot), Some(m)) = (sl.memory, &bands.memory) {
        let mid = f32::midpoint(slot.0, slot.1);
        cell.text((slot.0, mid), 0.0, &format!("memory {}", m.held(m.total)), c.ink2);
        cell.text((mid, slot.1), 0.0, &format!("full {}", Size(m.scale).label(3)), c.ink3);
    }
}

/// The head cell texts are drawn in.
struct HeadCell<'p> {
    painter: &'p Painter,
    head: Rect,
    o: Orientation,
    theme: &'p Theme,
}

impl HeadCell<'_> {
    /// `text` in `slot` across the bands, from `from` points along the head; returns where it ends along it, or
    /// `from` when it does not fit and is not drawn.
    fn text(&self, slot: (f32, f32), from: f32, text: &str, ink: Color32) -> f32 {
        let g = self.painter.layout_no_wrap(text.to_owned(), self.theme.tick_font(), ink);
        let (len, across) = (g.size().x, g.size().y);
        let room = match self.o {
            Orientation::Horizontal => self.head.width(),
            Orientation::Vertical => self.head.height(),
        };
        // a name may reach a little past a narrow lane: the head holds no data
        if across > slot.1 - slot.0 + 4.0 || from + len + 2.0 * PAD_PX > room {
            return from;
        }
        let mid = (slot.0 + slot.1 - across) / 2.0;
        match self.o {
            Orientation::Horizontal => {
                let at = Pos2::new(self.head.left() + from + PAD_PX, self.head.top() + mid).round();
                self.painter.galley(at, g, ink);
            }
            Orientation::Vertical => {
                // read from the bottom up, along the head's height
                let at = Pos2::new(self.head.left() + mid, self.head.bottom() - from - PAD_PX).round();
                let shape = egui::epaint::TextShape::new(at, g, ink).with_angle(-std::f32::consts::FRAC_PI_2);
                self.painter.add(shape);
            }
        }
        from + len + 2.0 * PAD_PX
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
        let lanes = level_lanes(slot, &lane_weights(bands));
        let Some((l, _)) = bands.pyramid.iter().zip(lanes).find(|(_, (a, z))| *a <= across && across < *z) else {
            return Vec::new();
        };
        let mut out = vec![l.caption()];
        if let Some(b) = l.boxes.iter().find(|b| hit(b.along0, b.along1)) {
            out.extend(b.readout());
        }
        if l.answered.iter().any(|(a0, a1)| hit(*a0, *a1)) {
            out.push("this level answered here".to_owned());
        }
        return out;
    }
    if inside(sl.memory) {
        return bands.memory.as_ref().map(|m| m.readout(along)).unwrap_or_default();
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pruned chunk is drawn faint, apart from every other state and never in the error colour: nothing broke.
    #[test]
    fn a_pruned_chunk_is_never_drawn_as_damage() {
        for c in [&Colors::LIGHT, &Colors::DARK] {
            let pruned = state_colour(c, Residency::Pruned);
            assert_ne!(pruned, c.error, "not the colour of damage");
            for other in [Residency::Ram, Residency::Disk, Residency::Damaged, Residency::NoData] {
                assert_ne!(pruned, state_colour(c, other), "apart from {other:?}");
            }
        }
    }
}
