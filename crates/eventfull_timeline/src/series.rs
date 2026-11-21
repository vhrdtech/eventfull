//! The series row's painter (E4, frame 4): draws a [SeriesRow] with time across or down.
//!
//! The layout answers along the axis and across the row; `Frame` turns both into screen points by [Orientation]. An
//! envelope is a band of min-max columns a point wide with its mean as a line; zoomed in, a line through the samples
//! with a ring on each when they are far enough apart. A restart is a dashed cut with "no data" along its gap; where
//! the track's scale changes, and where a growing track's range widened, a dashed line crosses the row with a pill
//! saying what changed. Each lane clips what it draws; samples it cannot draw (NaN, infinities, values past its range)
//! are a bar inside its edge with their count. The value axis is painted in the row's head ([paint_value_axis]) and
//! is its control there ([value_axis_control]): linear or log, fitted to the window or to the whole track.

use egui::emath::GuiRounding as _;
use egui::{
    Align2, Color32, CornerRadius, Id, Key, Mesh, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo,
    WidgetType, pos2, vec2,
};
use eventfull_view::Orientation;
use eventfull_view::series::{
    CursorSample, CursorValue, EdgeMark, Envelope, Off, RangeMark, SeriesRow, Trace, ValueAxisState, ValueMap, ValueScale,
};

use crate::frame::Frame;
use crate::theme::{CATEGORIES, Theme};

/// Opacity of an envelope's band when channels share a lane, and when a channel has its lane alone.
const BAND_SHARED_ALPHA: f32 = 0.35;
const BAND_ALONE_ALPHA: f32 = 0.45;
/// The mean line's width, and a sample line's, in points.
const MEAN_PX: f32 = 1.2;
/// The width of an envelope's columns, one a point, in points.
const COLUMN_PX: f32 = 1.0;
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
    if let Some(d) = &row.dropped {
        crate::events::dropped(&painter, &f, theme, d, (0.0, f.thick()));
    }
    let shared = row.lanes.iter().any(|l| l.channels.len() > 1);
    for l in &row.lanes {
        if let Some(zero) = l.ticks.iter().find(|t| t.text == "0") {
            dashed(&painter, theme, f.pt(0.0, zero.across as f32), f.pt(f.len(), zero.across as f32), theme.colors.grid);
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
    paint_texts(&painter, &f, theme, row);
    if let Some(c) = &row.cursor {
        cursor_value(&painter, &f, theme, row, c);
    }
    if let Some(at) = row.truncated_at {
        painter.rect_filled(f.rect(at, f.len(), 0.0, thick), CornerRadius::ZERO, theme.colors.stripe);
    }
}

/// The texts over the row: lane names, and the marks where the scale changed and where the range widened, each pill
/// reaching to the next along the axis.
fn paint_texts(painter: &Painter, f: &Frame, theme: &Theme, row: &SeriesRow) {
    for l in &row.lanes {
        if let Some(name) = &l.name {
            let at = f.pt(f.len() - f64::from(PILL_INSET_PX), (l.across0 as f32) + PILL_INSET_PX);
            let align = match f.o {
                Orientation::Horizontal => Align2::RIGHT_TOP,
                Orientation::Vertical => Align2::LEFT_BOTTOM,
            };
            painter.text(at, align, name, theme.tick_font(), theme.colors.ink3);
        }
    }
    marks(painter, f, theme, &row.rescales, theme.colors.ink3);
    marks(painter, f, theme, &row.widenings, theme.colors.warn);
}

/// Marks across the row in `colour`, each with the longest of its texts that fits before the next along the axis.
fn marks(painter: &Painter, f: &Frame, theme: &Theme, marks: &[RangeMark], colour: Color32) {
    let thick = f.thick();
    for (i, m) in marks.iter().enumerate() {
        dashed(painter, theme, f.sharp(m.along, 0.0), f.sharp(m.along, thick), colour);
        // along the axis a pill reaches to the next one; across, the row's thickness
        let room = match f.o {
            Orientation::Horizontal => (marks.get(i + 1).map_or(f.len(), |q| q.along) - m.along) as f32,
            Orientation::Vertical => thick,
        } - 2.0 * PILL_INSET_PX;
        pill(painter, f, theme, m.along, &m.texts, room);
    }
}

fn dashed(painter: &Painter, theme: &Theme, a: Pos2, b: Pos2, colour: Color32) {
    painter.extend(Shape::dashed_line(&[a, b], Stroke::new(theme.sizes.hairline_px, colour), DASH_PX, DASH_GAP_PX));
}

/// An envelope: its band of a column a point wide each, then its mean line.
fn envelope(painter: &Painter, f: &Frame, colour: Color32, e: &Envelope, alpha: f32) {
    let band = Stroke::new(COLUMN_PX, colour.gamma_multiply(alpha));
    paint_band(painter, f, band, e, Band::of(painter, band.width));
    let mean = e.columns.iter().map(|c| f.pt(c.along, e.map.across(c.mean) as f32)).collect();
    painter.add(Shape::line(mean, Stroke::new(MEAN_PX, colour)));
}

/// How an envelope's band is drawn. Each way gives the picture of a line segment a column, but one: a column whose
/// ends round to one pixel centre, where egui draws nothing, draws that pixel (TL-70). The meshes spare egui a shape
/// and a tessellation a column.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Band {
    /// One mesh of a quad a column ([quad]): the stroke is a whole number of pixels wide and egui feathers a pixel.
    Quads,
    /// One mesh of egui's feathered strip a column ([strip]), `feathering` points: any other width.
    Strips { feathering: f32 },
    /// A line segment a column: egui's tessellation options are ones the meshes do not follow (no feathering, no
    /// rounding to pixels, or a line so thin egui fades it). `rounds` is the feathering egui pulls the ends in by,
    /// when it rounds them to pixels: the columns whose ends round to one pixel fill that pixel, in one mesh.
    Segments { rounds: Option<f32> },
}

impl Band {
    /// The way for a stroke `width` points wide, by `painter`'s scale and egui's tessellation options.
    fn of(painter: &Painter, width: f32) -> Self {
        let ppp = painter.pixels_per_point();
        let (feathered, size_px, rounds) = painter
            .ctx()
            .tessellation_options(|o| (o.feathering, o.feathering_size_in_pixels, o.round_line_segments_to_pixels));
        let feathering = size_px / ppp;
        if !(feathered && rounds) || width <= THIN_SHARE * feathering {
            let pulled_in = if feathered { feathering } else { 0.0 };
            return Self::Segments { rounds: rounds.then_some(pulled_in) };
        }
        let width_px = width * ppp;
        if size_px == 1.0 && width_px >= 1.0 && (width_px - width_px.round()).abs() < WHOLE_PX_EPSILON {
            Self::Quads
        } else {
            Self::Strips { feathering }
        }
    }
}

/// How far from a whole number of pixels a stroke's width may be and still be drawn as quads.
const WHOLE_PX_EPSILON: f32 = 1e-3;
/// egui fades a line up to this share of its feathering wide instead of drawing its middle (`stroke_and_fill_path`).
const THIN_SHARE: f32 = 0.9;

/// The band's columns `band` wide, the way `how`.
fn paint_band(painter: &Painter, f: &Frame, band: Stroke, e: &Envelope, how: Band) {
    let ppp = painter.pixels_per_point();
    let mut mesh = Mesh::default();
    let (vertices, triangles) = match how {
        Band::Quads => (4, 2),
        Band::Strips { .. } => (8, 10),
        Band::Segments { .. } => (0, 0),
    };
    mesh.reserve_vertices(vertices * e.columns.len());
    mesh.reserve_triangles(triangles * e.columns.len());
    for c in &e.columns {
        let (a, b) = (e.map.across(c.min) as f32, e.map.across(c.max) as f32);
        // a column as short as a point still shows: half a point either side of its middle at least
        let (lo, hi) = (a.min(b).min(f32::midpoint(a, b) - 0.5), a.max(b).max(f32::midpoint(a, b) + 0.5));
        match how {
            Band::Quads => mesh.add_colored_rect(quad(f, ppp, band, c.along, (lo, hi)), band.color),
            Band::Strips { feathering } => strip(&mut mesh, f, (ppp, feathering), band, c.along, (lo, hi)),
            Band::Segments { rounds } => match rounds.map(|q| ends(f, (ppp, q), band, c.along, (lo, hi))) {
                // a mesh: egui draws a rect this thin as a line segment, which rounds to nothing again
                Some((a, b)) if a == b => mesh.add_colored_rect(pixel(ppp, band, a, f.o), band.color),
                _ => {
                    painter.line_segment([f.pt(c.along, lo), f.pt(c.along, hi)], band);
                }
            },
        }
    }
    if !mesh.is_empty() {
        painter.add(Shape::mesh(mesh));
    }
}

/// The ends egui gives a segment from `lo` to `hi` across at `along` (`Tessellator::tessellate_line_segment`): the
/// centre rounded as [Stroke::round_center_to_pixel], the ends pulled in a quarter of the feathering and rounded to
/// pixel centres. A column a point long can round to one pixel centre at both ends, where egui draws nothing.
fn ends(f: &Frame, (ppp, feathering): (f32, f32), stroke: Stroke, along: f64, (lo, hi): (f32, f32)) -> (Pos2, Pos2) {
    let quarter = 0.25 * feathering;
    let (start, across_x) = match f.o {
        Orientation::Horizontal => (f.rect.top(), false),
        Orientation::Vertical => (f.rect.left(), true),
    };
    let lo = (start + lo + quarter).round_to_pixel_center(ppp);
    // a column is at least a point long, so its ends never cross
    let hi = (start + hi - quarter).round_to_pixel_center(ppp).max(lo);
    let at = f.pt(along, 0.0);
    let mut mid = if across_x { at.y } else { at.x };
    stroke.round_center_to_pixel(ppp, &mut mid);
    if across_x {
        (pos2(lo, mid), pos2(hi, mid))
    } else {
        (pos2(mid, lo), pos2(mid, hi))
    }
}

/// The pixel a column fills whose ends round to one pixel centre `at`: `stroke` wide along, a pixel across.
fn pixel(ppp: f32, stroke: Stroke, at: Pos2, o: Orientation) -> Rect {
    let (half_px, half) = (0.5 / ppp, stroke.width / 2.0);
    match o {
        Orientation::Horizontal => Rect::from_center_size(at, vec2(2.0 * half, 2.0 * half_px)),
        Orientation::Vertical => Rect::from_center_size(at, vec2(2.0 * half_px, 2.0 * half)),
    }
}

/// The pixels egui fills for `stroke` from `lo` to `hi` across at `along`, a whole number of pixels wide, feathered
/// a pixel: its [ends] and half a pixel past each. Ends on one pixel centre fill that pixel, as a segment a hair
/// long would.
fn quad(f: &Frame, ppp: f32, stroke: Stroke, along: f64, (lo, hi): (f32, f32)) -> Rect {
    let half_px = 0.5 / ppp;
    let (a, b) = ends(f, (ppp, 1.0 / ppp), stroke, along, (lo, hi));
    let half = stroke.width / 2.0;
    match f.o {
        Orientation::Vertical => Rect::from_min_max(pos2(a.x - half_px, a.y - half), pos2(b.x + half_px, b.y + half)),
        Orientation::Horizontal => Rect::from_min_max(pos2(a.x - half, a.y - half_px), pos2(b.x + half, b.y + half_px)),
    }
}

/// egui's mesh for `stroke` from `lo` to `hi` across at `along`, feathered `feathering` points: the eight vertices
/// and ten triangles `stroke_and_fill_path` makes for an open path of two points, a cap of feathering at each end.
/// Ends on one pixel centre keep the column's direction, where egui's has none: their caps fill that pixel.
fn strip(out: &mut Mesh, f: &Frame, (ppp, feathering): (f32, f32), stroke: Stroke, along: f64, (lo, hi): (f32, f32)) {
    let (a, b) = ends(f, (ppp, feathering), stroke, along, (lo, hi));
    // across, the way the column runs: egui's `(b - a).normalized()` wherever the ends differ
    let across = match f.o {
        Orientation::Horizontal => vec2(0.0, 1.0),
        Orientation::Vertical => vec2(1.0, 0.0),
    };
    let n = across.rot90();
    let inner = 0.5 * (stroke.width - feathering);
    let outer = egui::emath::fast_midpoint(stroke.width, feathering);
    let idx = u32::try_from(out.vertices.len()).expect("a band of fewer than 4 G vertices");
    for (p, back) in [(a, n.rot90() * feathering), (b, -n.rot90() * feathering)] {
        out.colored_vertex(p + n * outer + back, Color32::TRANSPARENT);
        out.colored_vertex(p + n * inner, stroke.color);
        out.colored_vertex(p - n * inner, stroke.color);
        out.colored_vertex(p - n * outer + back, Color32::TRANSPARENT);
    }
    for [i, j, k] in STRIP_TRIANGLES {
        out.add_triangle(idx + i, idx + j, idx + k);
    }
}

/// [strip]'s triangles in egui's order: the first cap, the body's three quads, the last cap.
const STRIP_TRIANGLES: [[u32; 3]; 10] = [
    [0, 1, 2],
    [0, 2, 3],
    [0, 1, 4],
    [1, 4, 5],
    [1, 2, 5],
    [2, 5, 6],
    [2, 3, 6],
    [3, 6, 7],
    [4, 5, 6],
    [4, 6, 7],
];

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
    let inward: f32 = if m.across <= f64::midpoint(lane.across0, lane.across1) {
        1.0
    } else {
        -1.0
    };
    let colour = match m.off {
        Off::NotANumber => theme.colors.error,
        Off::Above | Off::Below => theme.colors.warn,
    };
    let middle = f64::midpoint(m.along0, m.along1);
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
            painter.line_segment([a, b], Stroke::new(theme.sizes.hairline_px, theme.colors.accent));
        }
        CursorSample::Between(..) | CursorSample::NoData => dashed(painter, theme, a, b, theme.colors.accent),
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
            painter.rect_filled(r, theme.sizes.corner_px, theme.colors.bg);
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
    dashed(painter, theme, f.pt(along0, mid), f.pt(along1, mid), theme.colors.ink4);
    dashed(painter, theme, f.sharp(along1, 0.0), f.sharp(along1, thick), theme.colors.ink3);
    let text = painter.layout_no_wrap("no data".to_owned(), theme.tick_font(), theme.colors.ink3);
    let room = (along1 - along0) as f32;
    let need = match f.o {
        Orientation::Horizontal => text.size().x,
        Orientation::Vertical => text.size().y,
    };
    if room >= need + NO_DATA_ROOM_PX {
        let at = f.pt(f64::midpoint(along0, along1), mid);
        let r = Rect::from_center_size(at, text.size() + vec2(4.0, 2.0));
        painter.rect_filled(r, theme.sizes.corner_px, theme.colors.bg);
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

/// Paints the value ticks of `row`'s lanes in `head`, at its edge next to the body.
///
/// The ticks sit at the right edge of a horizontal row's head, the bottom of a vertical one's. A log axis says so in
/// the head's far corner from its name.
pub fn paint_value_axis(painter: &Painter, head: Rect, o: Orientation, theme: &Theme, row: &SeriesRow) {
    let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink4);
    if row.axis.is_some_and(|a| a.scale() == ValueScale::Log) {
        let (at, align) = match o {
            Orientation::Horizontal => (head.left_bottom() + vec2(PILL_INSET_PX, -PILL_INSET_PX), Align2::LEFT_BOTTOM),
            Orientation::Vertical => (head.right_top() + vec2(-PILL_INSET_PX, PILL_INSET_PX), Align2::RIGHT_TOP),
        };
        painter.text(at, align, "log", theme.tick_font(), theme.colors.accent);
    }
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
            if t.text.is_empty() {
                continue;
            }
            // the end ticks' texts stay inside the lane: the outer ones lean inwards
            let align = edge_align(o, align, a, (l.across0 as f32, l.across1 as f32));
            painter.text(at, align, &t.text, theme.tick_font(), theme.colors.ink3);
        }
    }
}

/// What a series row's value axis control changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueAxisChange {
    /// Linear or log, picked from the menu or toggled by its key.
    Scale(ValueScale),
    /// The range fitted to the window's data (autoscale).
    Fitted,
    /// The range following the whole track again.
    WholeTrack,
}

/// The key that toggles linear and log while the pointer is over the value axis.
pub const VALUE_SCALE_KEY: Key = Key::L;

/// Makes `head`, where [paint_value_axis] paints `row`'s ticks, the control of its value axis `state`, named
/// "`name` value axis" for assistive technology.
///
/// Double-click fits the range to the data in the window (autoscale), on a linear and a log axis alike. Right-click
/// opens the menu: linear, log, fit to the window, follow the whole track. [VALUE_SCALE_KEY] toggles linear and log
/// while the pointer is over it. Returns the change, and the head's response for the caller's own use.
pub fn value_axis_control(
    ui: &Ui,
    (head, id, name): (Rect, Id, &str),
    state: &mut ValueAxisState,
    row: &SeriesRow,
) -> (Option<ValueAxisChange>, Response) {
    let r = ui.interact(head, id, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{name} value axis")));
    let mut change = None;
    if r.double_clicked() {
        state.autoscale(row);
        change = Some(if state.fitted.is_some() {
            ValueAxisChange::Fitted
        } else {
            ValueAxisChange::WholeTrack
        });
    }
    if r.hovered() && ui.input(|i| i.key_pressed(VALUE_SCALE_KEY) && i.modifiers.is_none()) {
        state.toggle();
        change = Some(ValueAxisChange::Scale(state.scale));
    }
    r.context_menu(|ui| {
        for scale in [ValueScale::Linear, ValueScale::Log] {
            let text = match scale {
                ValueScale::Log => "Log (L)",
                _ => "Linear (L)",
            };
            if ui.radio(state.scale == scale, text).clicked() && state.scale != scale {
                state.scale = scale;
                change = Some(ValueAxisChange::Scale(scale));
                ui.close();
            }
        }
        ui.separator();
        let fit = ui
            .add_enabled(row.seen.whole().is_some(), egui::Button::new("Fit to window (double-click)"))
            .on_disabled_hover_text("No data in the window: pan or zoom to some samples");
        if fit.clicked() {
            state.autoscale(row);
            change = Some(ValueAxisChange::Fitted);
            ui.close();
        }
        let whole = ui
            .add_enabled(state.fitted.is_some(), egui::Button::new("Whole track"))
            .on_disabled_hover_text("The range already follows the whole track");
        if whole.clicked() {
            state.whole_track();
            change = Some(ValueAxisChange::WholeTrack);
            ui.close();
        }
    });
    let r = r.on_hover_text(format!(
        "Value axis: {}. Double-click: fit to the window. Right-click: menu. L: linear or log.",
        state.text()
    ));
    (change, r)
}

/// `align` turned so a text at `a` near a lane end lies inside the lane.
fn edge_align(o: Orientation, align: Align2, a: f32, (a0, a1): (f32, f32)) -> Align2 {
    let near0 = a - a0 < 6.0;
    let near1 = a1 - a < 6.0;
    match (o, near0, near1) {
        (Orientation::Horizontal, true, _) => Align2::RIGHT_TOP,
        (Orientation::Vertical, true, _) => Align2::LEFT_BOTTOM,
        (_, _, true) => Align2::RIGHT_BOTTOM,
        _ => align,
    }
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod tests {
    use egui::epaint::{ClippedPrimitive, Primitive};
    use eventfull_view::series::{Column, Round, ValueAxis, ValueRange};

    use super::*;

    /// An envelope of 400 columns across a 60 point lane: tall, short as a point, flat, at fractional points along.
    fn columns(o: Orientation) -> Envelope {
        let range = ValueRange {
            lo: Round { mantissa: -1, exp10: 0 },
            hi: Round { mantissa: 1, exp10: 0 },
        };
        let columns = (0..400u32)
            .map(|k| {
                let x = f64::from(k);
                let (v, swing) = ((x * 0.37).sin() * 0.6, [0.0, 0.004, 0.05, 0.4][k as usize % 4]);
                Column {
                    along: 3.3 + x * 1.7,
                    min: v - swing,
                    max: v + swing,
                    mean: v,
                    first: 0,
                    last: 0,
                }
            })
            .collect();
        Envelope {
            channel: 0,
            lane: 0,
            map: ValueMap::new(ValueAxis::linear(range), (0.0, 60.0), 2.0, o),
            columns,
        }
    }

    /// Where [tessellated] draws its lane.
    fn frame(o: Orientation) -> Frame {
        Frame {
            rect: Rect::from_min_size(pos2(10.3, 20.7), vec2(700.0, 700.0)),
            o,
            k: 1.0,
        }
    }

    /// The band tessellated at `ppp`, drawn the way `how`, or the way the painter picks.
    fn tessellated(ppp: f32, o: Orientation, how: Option<Band>) -> (Band, Vec<ClippedPrimitive>) {
        let ctx = egui::Context::default();
        let f = frame(o);
        let e = columns(o);
        let band = Stroke::new(1.0, Color32::from_rgb(40, 120, 200).gamma_multiply(0.35));
        let mut picked = Band::Segments { rounds: None };
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 800.0))),
            ..Default::default()
        };
        ctx.set_pixels_per_point(ppp);
        let mut out = ctx.run_ui(input, |ui| {
            let painter = ui.ctx().layer_painter(egui::LayerId::background());
            picked = Band::of(&painter, band.width);
            paint_band(&painter, &f, band, &e, how.unwrap_or(picked));
        });
        out.textures_delta.clear();
        (picked, ctx.tessellate(out.shapes, ppp))
    }

    fn meshes(p: &[ClippedPrimitive]) -> Vec<&Mesh> {
        p.iter()
            .map(|c| match &c.primitive {
                Primitive::Mesh(m) => m,
                Primitive::Callback(_) => panic!("a band paints no callback"),
            })
            .collect()
    }

    /// Line segments a column at `ppp`, rounded as egui does by default.
    fn segments(ppp: f32) -> Band {
        Band::Segments { rounds: Some(1.0 / ppp) }
    }

    /// Whether a strip covers no pixel: all its vertices on one point, as egui's for a segment rounded to no length.
    fn degenerate(strip: &[egui::epaint::Vertex; 8]) -> bool {
        strip.iter().all(|x| x.pos == strip[0].pos)
    }

    /// At a fractional scale the band's mesh is egui's tessellation of its segments, vertex for vertex, but where
    /// egui's strip has no length: there the band's strip covers its pixel (TL-70).
    #[test]
    fn strips_are_egui_segments_at_fractional_scales() {
        let mut flat = 0;
        for ppp in [0.95, 1.1, 1.25, 1.5, 1.75, 2.25, 2.5, 3.3] {
            for o in [Orientation::Horizontal, Orientation::Vertical] {
                let (picked, strips) = tessellated(ppp, o, None);
                assert!(matches!(picked, Band::Strips { .. }), "{ppp} {o:?}: {picked:?}");
                let (_, egui_segments) = tessellated(ppp, o, Some(Band::Segments { rounds: None }));
                let (a, b) = (meshes(&strips), meshes(&egui_segments));
                assert_eq!(a.len(), b.len(), "{ppp} {o:?}: meshes");
                for (a, b) in a.iter().zip(&b) {
                    assert_eq!(a.indices, b.indices, "{ppp} {o:?}: triangles");
                    let (ours, egui) = (a.vertices.as_chunks::<8>().0, b.vertices.as_chunks::<8>().0);
                    assert_eq!(ours.len(), egui.len(), "{ppp} {o:?}: strips");
                    for (k, (x, y)) in ours.iter().zip(egui).enumerate() {
                        assert!(!degenerate(x), "{ppp} {o:?}: strip {k} covers nothing");
                        if degenerate(y) {
                            flat += 1;
                        } else {
                            assert_eq!(x, y, "{ppp} {o:?}: strip {k}");
                        }
                    }
                }
            }
        }
        assert!(flat > 0, "no column rounds to one pixel: the test misses TL-70");
    }

    /// The columns of [columns] that no triangle with area and colour covers within a pixel of their middle.
    fn uncovered(ppp: f32, o: Orientation, p: &[ClippedPrimitive]) -> Vec<usize> {
        let px = 1.0 / ppp;
        let mut boxes = Vec::new();
        for m in meshes(p) {
            for t in m.indices.as_chunks::<3>().0 {
                let [a, b, c] = t.map(|i| m.vertices[i as usize]);
                let area = (b.pos - a.pos).x * (c.pos - a.pos).y - (b.pos - a.pos).y * (c.pos - a.pos).x;
                if area.abs() > 1e-6 && [a, b, c].iter().any(|v| v.color.a() > 0) {
                    boxes.push(Rect::from_points(&[a.pos, b.pos, c.pos]).expand(px));
                }
            }
        }
        let (f, e) = (frame(o), columns(o));
        (0..e.columns.len())
            .filter(|&k| {
                let c = e.columns[k];
                let mid = f64::midpoint(e.map.across(c.min), e.map.across(c.max));
                let at = f.pt(c.along, mid as f32);
                !boxes.iter().any(|b| b.contains(at))
            })
            .collect()
    }

    /// TL-70: every column draws at least a pixel, a flat one too, on each way of drawing the band.
    #[test]
    fn every_column_covers_a_pixel() {
        for (ppp, how) in [
            (1.0, Band::Quads),
            (2.0, Band::Quads),
            (1.25, Band::Strips { feathering: 0.8 }),
            (1.5, Band::Strips { feathering: 1.0 / 1.5 }),
            (1.0, segments(1.0)),
            (1.25, segments(1.25)),
        ] {
            for o in [Orientation::Horizontal, Orientation::Vertical] {
                let (_, p) = tessellated(ppp, o, Some(how));
                let missing = uncovered(ppp, o, &p);
                assert!(missing.is_empty(), "{ppp} {how:?} {o:?}: {} columns draw nothing: {missing:?}", missing.len());
            }
        }
    }

    /// Whole-pixel scales take quads; a scale where egui fades the line takes segments.
    #[test]
    fn band_ways_by_scale() {
        for ppp in [1.0, 2.0, 3.0] {
            assert_eq!(tessellated(ppp, Orientation::Horizontal, None).0, Band::Quads, "{ppp}");
        }
        assert_eq!(tessellated(0.8, Orientation::Horizontal, None).0, segments(0.8));
    }
}
