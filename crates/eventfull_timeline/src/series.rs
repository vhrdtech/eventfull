//! The series row's painter (E4, frame 4): draws a [SeriesRow] with time across or down.
//!
//! The layout answers along the axis and across the row; [Frame] turns both into screen points by [Orientation]. An
//! envelope is a band of min-max columns a point wide with its mean as a line; zoomed in, a line through the samples
//! with a ring on each when they are far enough apart. A restart is a dashed cut with "no data" along its gap; a
//! rescaled stretch is named by a pill, and so is a growing track's range where it widened. Each lane clips what it
//! draws; samples it cannot draw (NaN, infinities, values past its range) are a bar inside its edge with their count. The value axis is painted in the row's head ([paint_value_axis]).

use egui::emath::GuiRounding as _;
use egui::{Align2, Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, pos2, vec2};
use eventfull_view::Orientation;
use eventfull_view::series::{CursorSample, CursorValue, EdgeMark, Envelope, Off, SeriesRow, Trace, ValueMap};

use crate::frame::Frame;
use crate::theme::{CATEGORIES, Theme};

/// Opacity of an envelope's band when channels share a lane, and when a channel has its lane alone.
const BAND_SHARED_ALPHA: f32 = 0.35;
const BAND_ALONE_ALPHA: f32 = 0.45;
/// The mean line's width, and a sample line's, in points.
const MEAN_PX: f32 = 1.2;
const LINE_PX: f32 = 1.3;
/// A sample's ring: radius and stroke, in points.
const DOT_RADIUS_PX: f32 = 2.0;
const DOT_STROKE_PX: f32 = 1.2;
/// Dashes of a cut, of the gap's "no data" line and of the zero line, in points.
const DASH_PX: f32 = 3.0;
const DASH_GAP_PX: f32 = 3.0;
/// A pill's inner pad and its distance from the row's edge and its stretch's start, in points.
const PILL_PAD_PX: f32 = 4.0;
const PILL_INSET_PX: f32 = 3.0;
/// A value tick's length into the head, and the gap between it and its text, in points.
const VALUE_TICK_PX: f32 = 3.0;
const VALUE_TEXT_GAP_PX: f32 = 2.0;
/// Room "no data" needs beyond its text to be drawn in a gap, in points.
const NO_DATA_ROOM_PX: f32 = 12.0;
/// An edge mark's bar: its thickness inward from the lane's edge and its least length, in points.
const EDGE_MARK_PX: f32 = 3.0;
const EDGE_MARK_MIN_PX: f64 = 3.0;
/// Between the cursor's line and its values, in points.
const CURSOR_TEXT_GAP_PX: f32 = 4.0;
/// Between an edge mark's bar and its text, and between its text and the next mark, in points.
const EDGE_TEXT_GAP_PX: f32 = 2.0;

/// The colour of channel `c`.
fn colour(theme: &Theme, c: usize) -> Color32 {
    theme.colors.cat.get(c % CATEGORIES).copied().unwrap_or(theme.colors.ink2)
}

/// Paints `row` over `body`, whose length along the axis and thickness across are the layout's.
pub fn paint(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, row: &SeriesRow) {
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    let f = Frame { rect: body, o, k: 1.0 };
    let shared = row.lanes.iter().any(|l| l.channels.len() > 1);
    for l in &row.lanes {
        if let Some(zero) = l.ticks.iter().find(|t| t.text == "0") {
            dashed(&painter, f.pt(0.0, zero.across as f32), f.pt(f.len(), zero.across as f32), theme.colors.grid);
        }
    }
    // values past a lane's range are drawn up to its edge, never into the next lane
    let lane = |k: usize| {
        let clip = row.lanes.get(k).map_or(body, |l| f.rect(0.0, f.len(), l.across0 as f32, l.across1 as f32));
        painter.with_clip_rect(clip.intersect(painter.clip_rect()))
    };
    for e in &row.envelopes {
        envelope(
            &lane(e.lane),
            &f,
            colour(theme, e.channel),
            e,
            if shared { BAND_SHARED_ALPHA } else { BAND_ALONE_ALPHA },
        );
    }
    for t in &row.traces {
        trace(&lane(t.lane), &f, theme, t, row.dots);
    }
    for (i, m) in row.marks.iter().enumerate() {
        // its text reaches to the next mark on the same edge, or the row's end
        let next = row
            .marks
            .iter()
            .skip(i + 1)
            .find(|n| n.lane == m.lane && n.across == m.across)
            .map_or(f.len(), |n| n.along0);
        edge_mark(&painter, &f, theme, row, m, next);
    }
    let thick = f.thick();
    for c in &row.cuts {
        cut(&painter, &f, theme, (c.along0, c.along1), thick);
    }
    for l in &row.lanes {
        if let Some(name) = &l.name {
            let at = f.pt(f.len() - f64::from(PILL_INSET_PX), (l.across0 as f32) + PILL_INSET_PX);
            let align = match o {
                Orientation::Horizontal => Align2::RIGHT_TOP,
                Orientation::Vertical => Align2::LEFT_BOTTOM,
            };
            painter.text(at, align, name, theme.tick_font(), theme.colors.ink3);
        }
    }
    for (i, p) in row.pills.iter().enumerate() {
        // along the axis a pill reaches to the next one; across, the row's thickness
        let room = match o {
            Orientation::Horizontal => (row.pills.get(i + 1).map_or(f.len(), |q| q.along) - p.along) as f32,
            Orientation::Vertical => thick,
        } - 2.0 * PILL_INSET_PX;
        pill(&painter, &f, theme, p.along, &p.texts, room);
    }
    for (i, w) in row.widenings.iter().enumerate() {
        dashed(&painter, f.sharp(w.along, 0.0), f.sharp(w.along, thick), theme.colors.warn);
        let room = match o {
            Orientation::Horizontal => (row.widenings.get(i + 1).map_or(f.len(), |q| q.along) - w.along) as f32,
            Orientation::Vertical => thick,
        } - 2.0 * PILL_INSET_PX;
        pill(&painter, &f, theme, w.along, &w.texts, room);
    }
    if let Some(c) = &row.cursor {
        cursor_value(&painter, &f, theme, row, c);
    }
    if let Some(at) = row.truncated_at {
        painter.rect_filled(f.rect(at, f.len(), 0.0, thick), CornerRadius::ZERO, theme.colors.stripe);
    }
}

fn dashed(painter: &Painter, a: Pos2, b: Pos2, colour: Color32) {
    painter.extend(Shape::dashed_line(&[a, b], Stroke::new(1.0, colour), DASH_PX, DASH_GAP_PX));
}

/// An envelope: its band of a column a point wide each, then its mean line.
///
/// Where a column's stroke is a whole number of pixels wide, the band is one mesh of a quad a column ([quad]); its
/// picture is egui's for the segments, and the tessellator is spared a stroke a column. Elsewhere egui feathers
/// the stroke's edges, which a quad cannot, and the columns stay line segments.
fn envelope(painter: &Painter, f: &Frame, colour: Color32, e: &Envelope, alpha: f32) {
    let band = Stroke::new(1.0, colour.gamma_multiply(alpha));
    let ppp = painter.pixels_per_point();
    let width_px = band.width * ppp;
    let whole_px = width_px >= 1.0 && (width_px - width_px.round()).abs() < WHOLE_PX_EPSILON;
    let mut quads = Mesh::default();
    if whole_px {
        quads.reserve_vertices(4 * e.columns.len());
        quads.reserve_triangles(2 * e.columns.len());
    }
    let mut mean = Vec::with_capacity(e.columns.len());
    for c in &e.columns {
        mean.push(f.pt(c.along, e.map.across(c.mean) as f32));
        let (a, b) = (e.map.across(c.min) as f32, e.map.across(c.max) as f32);
        // a column as short as a point still shows: half a point either side of its middle at least
        let (lo, hi) = (a.min(b).min((a + b) / 2.0 - 0.5), a.max(b).max((a + b) / 2.0 + 0.5));
        if whole_px {
            if let Some(q) = quad(f, ppp, band, c.along, (lo, hi)) {
                quads.add_colored_rect(q, band.color);
            }
        } else {
            painter.line_segment([f.pt(c.along, lo), f.pt(c.along, hi)], band);
        }
    }
    if whole_px {
        painter.add(Shape::mesh(quads));
    }
    painter.add(Shape::line(mean, Stroke::new(MEAN_PX, colour)));
}

/// How far from a whole number of pixels a stroke's width may be and still be drawn as quads.
const WHOLE_PX_EPSILON: f32 = 1e-3;

/// The pixels egui fills for `stroke` from `lo` to `hi` across at `along`, a whole number of pixels wide.
///
/// egui rounds the segment's centre as [Stroke::round_center_to_pixel], pulls its ends in a quarter pixel, rounds
/// them to pixel centres and draws half a pixel past each. A segment whose ends round to one point has no
/// direction: egui draws nothing, and so `None` (TL-70).
fn quad(f: &Frame, ppp: f32, stroke: Stroke, along: f64, (lo, hi): (f32, f32)) -> Option<Rect> {
    let (half_px, quarter_px) = (0.5 / ppp, 0.25 / ppp);
    let (start, across_x) = match f.o {
        Orientation::Horizontal => (f.rect.top(), false),
        Orientation::Vertical => (f.rect.left(), true),
    };
    let lo = (start + lo + quarter_px).round_to_pixel_center(ppp) - half_px;
    let hi = (start + hi - quarter_px).round_to_pixel_center(ppp) + half_px;
    if hi - lo <= 2.0 * half_px {
        return None;
    }
    let at = f.pt(along, 0.0);
    let mut mid = if across_x { at.y } else { at.x };
    stroke.round_center_to_pixel(ppp, &mut mid);
    let half = stroke.width / 2.0;
    Some(if across_x {
        Rect::from_min_max(pos2(lo, mid - half), pos2(hi, mid + half))
    } else {
        Rect::from_min_max(pos2(mid - half, lo), pos2(mid + half, hi))
    })
}

fn trace(painter: &Painter, f: &Frame, theme: &Theme, t: &Trace, dots: bool) {
    let c = colour(theme, t.channel);
    let pts: Vec<Pos2> = t.points.iter().map(|p| f.pt(p.along, across(&t.map, p.value))).collect();
    if dots {
        painter.add(Shape::line(pts.clone(), Stroke::new(LINE_PX, c)));
        for p in pts {
            painter.circle(p, DOT_RADIUS_PX, theme.colors.bg, Stroke::new(DOT_STROKE_PX, c));
        }
    } else {
        painter.add(Shape::line(pts, Stroke::new(LINE_PX, c)));
    }
}

/// Samples a lane cannot draw: a bar inward from its edge, warn for values past the range and error for NaN, and
/// the longest of its texts that fits before `next` along and in the lane across.
fn edge_mark(painter: &Painter, f: &Frame, theme: &Theme, row: &SeriesRow, m: &EdgeMark, next: f64) {
    let Some(lane) = row.lanes.get(m.lane) else { return };
    let inward: f32 = if m.across <= (lane.across0 + lane.across1) / 2.0 {
        1.0
    } else {
        -1.0
    };
    let colour = match m.off {
        Off::NotANumber => theme.colors.error,
        Off::Above | Off::Below => theme.colors.warn,
    };
    let middle = (m.along0 + m.along1) / 2.0;
    let half = ((m.along1 - m.along0) / 2.0).max(EDGE_MARK_MIN_PX / 2.0);
    let (a0, a1) = (middle - half, middle + half);
    let edge = m.across as f32;
    let inner = edge + inward * EDGE_MARK_PX;
    painter.rect_filled(f.rect(a0, a1, edge.min(inner), edge.max(inner)), CornerRadius::ZERO, colour);
    let room_along = (next - a0) as f32 - EDGE_TEXT_GAP_PX;
    let room_across = (lane.across1 - lane.across0) as f32 - EDGE_MARK_PX - EDGE_TEXT_GAP_PX;
    let fits = m.texts.iter().map(|t| painter.layout_no_wrap(t.clone(), theme.tick_font(), colour)).find(|g| {
        let (along, across) = match f.o {
            Orientation::Horizontal => (g.size().x, g.size().y),
            Orientation::Vertical => (g.size().y, g.size().x),
        };
        along <= room_along && across <= room_across
    });
    let Some(text) = fits else { return };
    let at = f.pt(a0, inner + inward * EDGE_TEXT_GAP_PX);
    let size = text.size();
    let top_left = match (f.o, inward > 0.0) {
        (_, true) => at,
        (Orientation::Horizontal, false) => at - vec2(0.0, size.y),
        (Orientation::Vertical, false) => at - vec2(size.x, 0.0),
    };
    painter.galley(top_left, text, colour);
}

/// The cursor's line across the row and, beside it at the top of each lane, its channels' values in their colours,
/// one under the other: on the side with more room, the line dashed where the cursor lies between two samples.
fn cursor_value(painter: &Painter, f: &Frame, theme: &Theme, row: &SeriesRow, c: &CursorValue) {
    let thick = f.thick();
    let (a, b) = (f.sharp(c.along, 0.0), f.sharp(c.along, thick));
    match c.at {
        CursorSample::Exact(_) => {
            painter.line_segment([a, b], Stroke::new(1.0, theme.colors.accent));
        }
        CursorSample::Between(..) | CursorSample::NoData => dashed(painter, a, b, theme.colors.accent),
    }
    let after = c.along <= f.len() / 2.0;
    for l in &row.lanes {
        // one value under the other on screen: across a horizontal row, along a vertical one
        let (mut across, mut down) = (l.across0 as f32 + PILL_INSET_PX, 0.0_f32);
        for ch in l.channels.clone() {
            let Some(text) = c.texts.get(ch) else { continue };
            let colour = if c.at == CursorSample::NoData {
                theme.colors.ink3
            } else {
                colour(theme, ch)
            };
            let g = painter.layout_no_wrap(text.clone(), theme.tick_font(), colour);
            let size = g.size();
            let gap = f64::from(CURSOR_TEXT_GAP_PX);
            let at = f.pt(if after { c.along + gap } else { c.along - gap }, across) + vec2(0.0, down);
            // after the line along the axis, or before it
            let top_left = match (f.o, after) {
                (_, true) => at,
                (Orientation::Horizontal, false) => at - vec2(size.x, 0.0),
                (Orientation::Vertical, false) => at - vec2(0.0, size.y),
            };
            let r = Rect::from_min_size(top_left, size).expand(1.0);
            painter.rect_filled(r, CornerRadius::same(2), theme.colors.bg);
            painter.galley(top_left, g, colour);
            match f.o {
                Orientation::Horizontal => across += size.y,
                Orientation::Vertical => down += if after { size.y } else { -size.y },
            }
        }
    }
}

fn across(map: &ValueMap, v: f64) -> f32 {
    map.across(v) as f32
}

/// A restart: "no data" along its gap where it fits, a dashed line through the middle, and a dashed cut across the
/// row where the samples start again.
fn cut(painter: &Painter, f: &Frame, theme: &Theme, (along0, along1): (f64, f64), thick: f32) {
    let mid = thick / 2.0;
    dashed(painter, f.pt(along0, mid), f.pt(along1, mid), theme.colors.ink4);
    dashed(painter, f.sharp(along1, 0.0), f.sharp(along1, thick), theme.colors.ink3);
    let text = painter.layout_no_wrap("no data".to_owned(), theme.tick_font(), theme.colors.ink3);
    let room = (along1 - along0) as f32;
    let need = match f.o {
        Orientation::Horizontal => text.size().x,
        Orientation::Vertical => text.size().y,
    };
    if room >= need + NO_DATA_ROOM_PX {
        let at = f.pt((along0 + along1) / 2.0, mid);
        let r = Rect::from_center_size(at, text.size() + vec2(4.0, 2.0));
        painter.rect_filled(r, CornerRadius::same(2), theme.colors.bg);
        painter.galley(r.center() - text.size() / 2.0, text, theme.colors.ink3);
    }
}

/// A pill naming a stretch, at its start inside the row's top edge (its left edge with time down): the longest of
/// `texts` whose pill is at most `room` wide, none when no text fits.
fn pill(painter: &Painter, f: &Frame, theme: &Theme, along: f64, texts: &[String], room: f32) {
    let Some(g) = texts
        .iter()
        .map(|t| painter.layout_no_wrap(t.clone(), theme.tick_font(), theme.colors.ink2))
        .find(|g| g.size().x + 2.0 * PILL_PAD_PX <= room)
    else {
        return;
    };
    let size = g.size() + vec2(2.0 * PILL_PAD_PX, 2.0);
    let corner = f.pt(along + f64::from(PILL_INSET_PX), PILL_INSET_PX);
    let r = Rect::from_min_size(corner, size);
    let radius = CornerRadius::same((size.y / 2.0).min(255.0) as u8);
    painter.rect(
        r,
        radius,
        theme.colors.bg,
        Stroke::new(theme.sizes.hairline_px, theme.colors.ink3),
        StrokeKind::Inside,
    );
    painter.galley(r.min + vec2(PILL_PAD_PX, 1.0), g, theme.colors.ink2);
}

/// Paints the value ticks of `row`'s lanes in `head`, at its edge next to the body: the right edge of a horizontal
/// row's head, the bottom of a vertical one's.
pub fn paint_value_axis(painter: &Painter, head: Rect, o: Orientation, theme: &Theme, row: &SeriesRow) {
    let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink4);
    for l in &row.lanes {
        for t in &l.ticks {
            let a = t.across as f32;
            let (p, q, at, align) = match o {
                Orientation::Horizontal => {
                    let y = (head.top() + a).round() + 0.5;
                    let x = head.right();
                    (
                        Pos2::new(x - VALUE_TICK_PX, y),
                        Pos2::new(x, y),
                        Pos2::new(x - VALUE_TICK_PX - VALUE_TEXT_GAP_PX, y),
                        Align2::RIGHT_CENTER,
                    )
                }
                Orientation::Vertical => {
                    let x = (head.left() + a).round() + 0.5;
                    let y = head.bottom();
                    (
                        Pos2::new(x, y - VALUE_TICK_PX),
                        Pos2::new(x, y),
                        Pos2::new(x, y - VALUE_TICK_PX - VALUE_TEXT_GAP_PX),
                        Align2::CENTER_BOTTOM,
                    )
                }
            };
            painter.line_segment([p, q], stroke);
            // the end ticks' texts stay inside the lane: the outer ones lean inwards
            let align = edge_align(o, align, a, (l.across0 as f32, l.across1 as f32));
            painter.text(at, align, &t.text, theme.tick_font(), theme.colors.ink3);
        }
    }
}

/// `align` turned so a text at `a` near a lane end lies inside the lane.
fn edge_align(o: Orientation, align: Align2, a: f32, (a0, a1): (f32, f32)) -> Align2 {
    let near0 = a - a0 < 6.0;
    let near1 = a1 - a < 6.0;
    match (o, near0, near1) {
        (Orientation::Horizontal, true, _) => Align2::RIGHT_TOP,
        (Orientation::Horizontal, _, true) => Align2::RIGHT_BOTTOM,
        (Orientation::Vertical, true, _) => Align2::LEFT_BOTTOM,
        (Orientation::Vertical, _, true) => Align2::RIGHT_BOTTOM,
        _ => align,
    }
}
