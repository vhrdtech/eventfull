//! The series lane's painter (E4, frame 4): draws a [SeriesLane] with time across or down.
//!
//! The layout answers along the axis and across the lane; `Frame` turns both into screen points by [Orientation]. An
//! envelope is a band of min-max columns a point wide with its mean as a line; zoomed in, a line through the samples
//! with a ring on each when they are far enough apart. A restart is a dashed cut with "no data" along its gap; where
//! the track's scale changes, and where a growing track's range widened, a dashed line crosses the lane with a pill
//! saying what changed. Each lane clips what it draws; samples it cannot draw (NaN, infinities, values past its range)
//! are a bar inside its edge with their count. The value axis is painted in the lane's head ([paint_value_axis]) and
//! is its control there ([value_axis_control]): linear or log, fitted to the window or to the whole track.

use egui::emath::GuiRounding as _;
use egui::{
    Align2, Color32, CornerRadius, Id, Key, Mesh, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo,
    WidgetType, pos2, vec2,
};
use eventfull_view::Orientation;
use eventfull_view::series::{
    Column, CursorSample, CursorValue, EdgeMark, Off, RangeMark, SeriesLane, Trace, TracePoint, ValueAxisState, ValueMap, ValueScale,
};

use crate::frame::Frame;
use crate::theme::{CATEGORIES, Theme};

/// Opacity of an envelope's band when channels share a lane, and when a channel has its lane alone.
const BAND_SHARED_ALPHA: f32 = 0.35;
const BAND_ALONE_ALPHA: f32 = 0.45;
/// The mean line's width, and a sample line's, in points.
const MEAN_PX: f32 = 1.2;
/// The width of the lines along an envelope's extremes, in points, and their opacity.
const EDGE_PX: f32 = 1.0;
const EDGE_ALPHA: f32 = 0.8;
/// The width of an envelope's columns, one a point, in points.
const COLUMN_PX: f32 = 1.0;
const LINE_PX: f32 = 1.3;
/// A sample's ring: radius and stroke, in points.
const DOT_RADIUS_PX: f32 = 2.0;
const DOT_STROKE_PX: f32 = 1.2;
/// Dashes of a cut, of the gap's "no data" line and of the zero line, in points.
const DASH_PX: f32 = 3.0;
const DASH_GAP_PX: f32 = 3.0;
/// A pill's inner pad and its distance from the lane's edge and its stretch's start, in points.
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

/// Paints `drawn` over `body`, whose length along the axis and thickness across are the layout's.
pub fn paint(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, drawn: &SeriesLane) {
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    let f = Frame { rect: body, o, k: 1.0 };
    if let Some(d) = &drawn.dropped {
        crate::events::dropped(&painter, &f, theme, d, (0.0, f.thick()));
    }
    let shared = drawn.lanes.iter().any(|l| l.channels.len() > 1);
    for l in &drawn.lanes {
        if let Some(zero) = drawn.ticks_of(l).iter().find(|t| drawn.text(t.text) == "0") {
            dashed(&painter, theme, f.pt(0.0, zero.across as f32), f.pt(f.len(), zero.across as f32), theme.colors.grid);
        }
    }
    // values past a lane's range are drawn up to its edge, never into the next lane
    let lane = |k: usize| {
        let clip = drawn.lanes.get(k).map_or(body, |l| f.rect(0.0, f.len(), l.across0 as f32, l.across1 as f32));
        painter.with_clip_rect(clip.intersect(painter.clip_rect()))
    };
    for e in &drawn.envelopes {
        envelope(
            &lane(e.lane),
            &f,
            colour(theme, e.channel),
            (&e.map, drawn.columns_of(e)),
            if shared { BAND_SHARED_ALPHA } else { BAND_ALONE_ALPHA },
        );
    }
    for t in &drawn.traces {
        trace(&lane(t.lane), &f, theme, (t, drawn.points_of(t)), drawn.dots);
    }
    edge_marks(&painter, &f, theme, drawn);
    let thick = f.thick();
    for c in &drawn.cuts {
        cut(&painter, &f, theme, (c.along0, c.along1), thick);
    }
    paint_texts(&painter, &f, theme, drawn);
    if let Some(c) = &drawn.cursor {
        cursor_value(&painter, &f, theme, drawn, c);
    }
    if let Some(at) = drawn.truncated_at {
        painter.rect_filled(f.rect(at, f.len(), 0.0, thick), CornerRadius::ZERO, theme.colors.stripe);
    }
}

/// Paints only the texts over `drawn`: the edge marks, the lane names, the range marks and the cursor's value, over a
/// lane whose envelopes and traces another pass drew.
pub fn paint_over(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, drawn: &SeriesLane) {
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    let f = Frame { rect: body, o, k: 1.0 };
    edge_marks(&painter, &f, theme, drawn);
    paint_texts(&painter, &f, theme, drawn);
    if let Some(c) = &drawn.cursor {
        cursor_value(&painter, &f, theme, drawn, c);
    }
}

/// The marks on the lanes' edges, each text reaching to the next mark on the same edge or the lane's end.
fn edge_marks(painter: &Painter, f: &Frame, theme: &Theme, drawn: &SeriesLane) {
    for (i, m) in drawn.marks.iter().enumerate() {
        let next = drawn
            .marks
            .iter()
            .skip(i + 1)
            .find(|n| n.lane == m.lane && n.across == m.across)
            .map_or(f.len(), |n| n.along0);
        edge_mark(painter, f, theme, drawn, m, next);
    }
}

/// The texts over the lane: lane names, and the marks where the scale changed and where the range widened, each pill
/// reaching to the next along the axis.
fn paint_texts(painter: &Painter, f: &Frame, theme: &Theme, drawn: &SeriesLane) {
    for l in &drawn.lanes {
        if let Some(name) = drawn.name(l) {
            let at = f.pt(f.len() - f64::from(PILL_INSET_PX), (l.across0 as f32) + PILL_INSET_PX);
            let align = match f.o {
                Orientation::Horizontal => Align2::RIGHT_TOP,
                Orientation::Vertical => Align2::LEFT_BOTTOM,
            };
            painter.text(at, align, name, theme.tick_font(), theme.colors.ink3);
        }
    }
    marks(painter, f, theme, (drawn, &drawn.rescales), theme.colors.ink3);
    marks(painter, f, theme, (drawn, &drawn.widenings), theme.colors.warn);
}

/// Marks across the lane in `colour`, each with the longest of its texts that fits before the next along the axis.
fn marks(painter: &Painter, f: &Frame, theme: &Theme, (drawn, marks): (&SeriesLane, &[RangeMark]), colour: Color32) {
    let thick = f.thick();
    for (i, m) in marks.iter().enumerate() {
        dashed(painter, theme, f.sharp(m.along, 0.0), f.sharp(m.along, thick), colour);
        // along the axis a pill reaches to the next one; across, the lane's thickness
        let room = match f.o {
            Orientation::Horizontal => (marks.get(i + 1).map_or(f.len(), |q| q.along) - m.along) as f32,
            Orientation::Vertical => thick,
        } - 2.0 * PILL_INSET_PX;
        pill(painter, f, theme, m.along, drawn.list(m.texts), room);
    }
}

fn dashed(painter: &Painter, theme: &Theme, a: Pos2, b: Pos2, colour: Color32) {
    painter.extend(Shape::dashed_line(&[a, b], Stroke::new(theme.sizes.hairline_px, colour), DASH_PX, DASH_GAP_PX));
}

/// An envelope's columns, and where their values fall across.
type Columns<'a> = (&'a ValueMap, &'a [Column]);

/// An envelope: its band of a column a point wide each, the band's edges as lines, then its mean line.
fn envelope(painter: &Painter, f: &Frame, colour: Color32, e: Columns<'_>, alpha: f32) {
    let band = Stroke::new(COLUMN_PX, colour.gamma_multiply(alpha));
    paint_band(painter, f, band, e, Band::of(painter, band.width));
    let (map, columns) = e;
    // the extremes outlined: a short burst one column wide still stands out of the band (TL-84)
    let edge = Stroke::new(EDGE_PX, colour.gamma_multiply(EDGE_ALPHA));
    for value in [|c: &Column| c.max, |c: &Column| c.min] {
        let pts = columns.iter().map(|c| f.pt(c.along, map.across(value(c)) as f32)).collect();
        painter.add(Shape::line(pts, edge));
    }
    let mean = columns.iter().map(|c| f.pt(c.along, map.across(c.mean) as f32)).collect();
    painter.add(Shape::line(mean, Stroke::new(MEAN_PX, colour)));
}

/// How an envelope's band is drawn. A column is the picture of a line segment a point wide, but for two things: a
/// column whose ends round to one pixel centre, where egui draws nothing, draws that pixel (TL-70), and each pixel of
/// the band is covered once, so columns closer than a point do not overlap in stripes of their alpha (TL-83).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Band {
    /// One mesh of whole-pixel rects ([pixels]): egui feathers and rounds lines to pixels, as by default.
    Pixels,
    /// A line segment a column: egui's tessellation options are ones the mesh does not follow (no feathering, no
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
        Self::Pixels
    }
}

/// A stroke's width in pixels may be this much over a whole number and still count as it.
const WIDTH_PX_SLACK: f32 = 1e-3;
/// egui fades a line up to this share of its feathering wide instead of drawing its middle (`stroke_and_fill_path`).
const THIN_SHARE: f32 = 0.9;

/// A column's ends across, `a` and `b` points: half a point either side of its middle at least, so a column as short
/// as a point still shows.
fn column_ends(a: f32, b: f32) -> (f32, f32) {
    (a.min(b).min(f32::midpoint(a, b) - 0.5), a.max(b).max(f32::midpoint(a, b) + 0.5))
}

/// The band's columns `band` wide, the way `how`.
fn paint_band(painter: &Painter, f: &Frame, band: Stroke, e: Columns<'_>, how: Band) {
    let ppp = painter.pixels_per_point();
    let mesh = match how {
        Band::Pixels => pixels(f, ppp, band, e),
        Band::Segments { rounds } => {
            let mut mesh = Mesh::default();
            let (map, columns) = e;
            for c in columns {
                let (lo, hi) = column_ends(map.across(c.min) as f32, map.across(c.max) as f32);
                match rounds.map(|q| ends(f, (ppp, q), band, c.along, (lo, hi))) {
                    // a mesh: egui draws a rect this thin as a line segment, which rounds to nothing again
                    Some((a, b)) if a == b => mesh.add_colored_rect(pixel(ppp, band, a, f.o), band.color),
                    _ => {
                        painter.line_segment([f.pt(c.along, lo), f.pt(c.along, hi)], band);
                    }
                }
            }
            mesh
        }
    };
    if !mesh.is_empty() {
        painter.add(Shape::mesh(mesh));
    }
}

/// The band of `e` as whole-pixel rects, each pixel covered once. The columns whose middles fall in one pixel along
/// fold into one; a column reaches along to the next one's pixel, the last `stroke` wide, and across over the pixels
/// its ends fall in. An envelope's columns are neighbours on the store's grid, about a point apart, so the band has
/// no gap at any scale.
fn pixels(f: &Frame, ppp: f32, stroke: Stroke, (map, columns): Columns<'_>) -> Mesh {
    let (start, along_x) = match f.o {
        Orientation::Horizontal => (f.rect.top(), true),
        Orientation::Vertical => (f.rect.left(), false),
    };
    #[expect(clippy::cast_possible_truncation, reason = "a pixel of the screen, floored")]
    let pixel_of = |c: f32| (c * ppp).floor() as i64;
    let mut folded: Vec<(i64, f32, f32)> = Vec::with_capacity(columns.len());
    for c in columns {
        let (lo, hi) = column_ends(map.across(c.min) as f32, map.across(c.max) as f32);
        let at = f.pt(c.along, 0.0);
        let p = pixel_of(if along_x { at.x } else { at.y });
        match folded.last_mut() {
            Some(last) if last.0 == p => {
                last.1 = last.1.min(lo);
                last.2 = last.2.max(hi);
            }
            _ => folded.push((p, lo, hi)),
        }
    }
    // the stroke's pixels rounded up, so columns a point apart meet at any scale
    #[expect(clippy::cast_possible_truncation, reason = "a stroke a few pixels wide, rounded up")]
    let widest = ((stroke.width * ppp - WIDTH_PX_SLACK).ceil() as i64).max(1);
    let mut mesh = Mesh::default();
    mesh.reserve_vertices(4 * folded.len());
    mesh.reserve_triangles(2 * folded.len());
    for (k, &(p, lo, hi)) in folded.iter().enumerate() {
        let next = folded.get(k + 1).map_or(p + widest, |n| n.0);
        let len = (next - p).max(1);
        #[expect(clippy::cast_precision_loss, reason = "a pixel of the screen")]
        let (b0, b1) = (p as f32 / ppp, (p + len) as f32 / ppp);
        let a0 = ((start + lo) * ppp).floor();
        let a1 = ((start + hi) * ppp).ceil().max(a0 + 1.0);
        let (c0, c1) = (a0 / ppp, a1 / ppp);
        let r = if along_x {
            Rect::from_min_max(pos2(b0, c0), pos2(b1, c1))
        } else {
            Rect::from_min_max(pos2(c0, b0), pos2(c1, b1))
        };
        mesh.add_colored_rect(r, stroke.color);
    }
    mesh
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

fn trace(painter: &Painter, f: &Frame, theme: &Theme, (t, points): (&Trace, &[TracePoint]), dots: bool) {
    let c = colour(theme, t.channel);
    let pts: Vec<Pos2> = points.iter().map(|p| f.pt(p.along, across(&t.map, p.value))).collect();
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
fn edge_mark(painter: &Painter, f: &Frame, theme: &Theme, drawn: &SeriesLane, m: &EdgeMark, next: f64) {
    let Some(lane) = drawn.lanes.get(m.lane) else { return };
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
    let fits = drawn
        .list(m.texts)
        .map(|t| painter.layout_no_wrap(t.to_owned(), theme.tick_font(), colour))
        .find(|g| {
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

/// The cursor's line across the lane and, beside it at the top of each lane, its channels' values in their colours,
/// one under the other: on the side with more room, the line dashed where the cursor lies between two samples.
fn cursor_value(painter: &Painter, f: &Frame, theme: &Theme, drawn: &SeriesLane, c: &CursorValue) {
    let thick = f.thick();
    let (a, b) = (f.sharp(c.along, 0.0), f.sharp(c.along, thick));
    match c.at {
        CursorSample::Exact(_) => {
            painter.line_segment([a, b], Stroke::new(theme.sizes.hairline_px, theme.colors.accent));
        }
        CursorSample::Between(..) | CursorSample::NoData => dashed(painter, theme, a, b, theme.colors.accent),
    }
    let after = c.along <= f.len() / 2.0;
    for l in &drawn.lanes {
        // one value under the other on screen: across a horizontal lane, along a vertical one
        let (mut across, mut down) = (l.across0 as f32 + PILL_INSET_PX, 0.0_f32);
        for ch in l.channels.clone() {
            let Some(text) = drawn.texts.nth(c.texts, ch) else { continue };
            let colour = if c.at == CursorSample::NoData {
                theme.colors.ink3
            } else {
                colour(theme, ch)
            };
            let g = painter.layout_no_wrap(text.to_owned(), theme.tick_font(), colour);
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
/// lane where the samples start again.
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

/// A pill naming a stretch, at its start inside the lane's top edge (its left edge with time down): the longest of
/// `texts` whose pill is at most `room` wide, none when no text fits.
fn pill<'t>(painter: &Painter, f: &Frame, theme: &Theme, along: f64, mut texts: impl Iterator<Item = &'t str>, room: f32) {
    let Some(g) = texts
        .by_ref()
        .map(|t| painter.layout_no_wrap(t.to_owned(), theme.tick_font(), theme.colors.ink2))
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

/// Paints the value ticks of `drawn`'s lanes in `head`, at its edge next to the body.
///
/// The ticks sit at the right edge of a horizontal lane's head, the bottom of a vertical one's. A log axis says so in
/// the head's far corner from its name.
pub fn paint_value_axis(painter: &Painter, head: Rect, o: Orientation, theme: &Theme, drawn: &SeriesLane) {
    let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink4);
    if drawn.axis.is_some_and(|a| a.scale() == ValueScale::Log) {
        let (at, align) = match o {
            Orientation::Horizontal => (head.left_bottom() + vec2(PILL_INSET_PX, -PILL_INSET_PX), Align2::LEFT_BOTTOM),
            Orientation::Vertical => (head.right_top() + vec2(-PILL_INSET_PX, PILL_INSET_PX), Align2::RIGHT_TOP),
        };
        painter.text(at, align, "log", theme.tick_font(), theme.colors.accent);
    }
    for l in &drawn.lanes {
        for t in drawn.ticks_of(l) {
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
            let text = drawn.text(t.text);
            if text.is_empty() {
                continue;
            }
            // the end ticks' texts stay inside the lane: the outer ones lean inwards
            let align = edge_align(o, align, a, (l.across0 as f32, l.across1 as f32));
            painter.text(at, align, text, theme.tick_font(), theme.colors.ink3);
        }
    }
}

/// What a series lane's value axis control changed.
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

/// Makes `head`, where [paint_value_axis] paints `drawn`'s ticks, the control of its value axis `state`, named
/// "`name` value axis" for assistive technology.
///
/// Double-click fits the range to the data in the window (autoscale), on a linear and a log axis alike. Right-click
/// opens the menu: linear, log, fit to the window, follow the whole track. [VALUE_SCALE_KEY] toggles linear and log
/// while the pointer is over it. Returns the change, and the head's response for the caller's own use.
pub fn value_axis_control(
    ui: &Ui,
    (head, id, name): (Rect, Id, &str),
    state: &mut ValueAxisState,
    drawn: &SeriesLane,
) -> (Option<ValueAxisChange>, Response) {
    let r = ui.interact(head, id, Sense::click());
    r.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{name} value axis")));
    let mut change = None;
    if r.double_clicked() {
        state.autoscale(drawn);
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
            .add_enabled(drawn.seen.whole().is_some(), egui::Button::new("Fit to window (double-click)"))
            .on_disabled_hover_text("No data in the window: pan or zoom to some samples");
        if fit.clicked() {
            state.autoscale(drawn);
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

    /// An envelope of 400 columns `pitch` points apart across a 60 point lane: tall, short as a point, flat, at
    /// fractional points along.
    fn columns_at(o: Orientation, pitch: f64) -> (ValueMap, Vec<Column>) {
        let range = ValueRange {
            lo: Round { mantissa: -1, exp10: 0 },
            hi: Round { mantissa: 1, exp10: 0 },
        };
        let columns = (0..400u32)
            .map(|k| {
                let x = f64::from(k);
                let (v, swing) = ((x * 0.37).sin() * 0.6, [0.0, 0.004, 0.05, 0.4][k as usize % 4]);
                Column {
                    along: 3.3 + x * pitch,
                    min: v - swing,
                    max: v + swing,
                    mean: v,
                    first: 0,
                    last: 0,
                }
            })
            .collect();
        (ValueMap::new(ValueAxis::linear(range), (0.0, 60.0), 2.0, o), columns)
    }

    /// [columns_at] 1.7 points apart.
    fn columns(o: Orientation) -> (ValueMap, Vec<Column>) {
        columns_at(o, 1.7)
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
        tessellated_of(&columns(o), ppp, o, how)
    }

    /// [tessellated] of envelope `e`.
    fn tessellated_of(
        (map, columns): &(ValueMap, Vec<Column>),
        ppp: f32,
        o: Orientation,
        how: Option<Band>,
    ) -> (Band, Vec<ClippedPrimitive>) {
        let ctx = egui::Context::default();
        let f = frame(o);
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
            paint_band(&painter, &f, band, (map, columns), how.unwrap_or(picked));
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

    /// The band's rects along, in screen pixels: start and end of each, in drawing order.
    fn spans_px(ppp: f32, o: Orientation, p: &[ClippedPrimitive]) -> Vec<(f32, f32)> {
        meshes(p)
            .iter()
            .flat_map(|m| m.vertices.as_chunks::<4>().0)
            .map(|q| {
                let along = |v: &egui::epaint::Vertex| match o {
                    Orientation::Horizontal => v.pos.x * ppp,
                    Orientation::Vertical => v.pos.y * ppp,
                };
                q.iter().map(along).fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x)))
            })
            .collect()
    }

    /// TL-83: each pixel of the band is covered once, on whole pixels, columns closer than a point too; columns at
    /// most a point apart leave no pixel between them uncovered.
    #[test]
    fn each_band_pixel_is_covered_once() {
        for pitch in [1.7, 1.0, 0.52, 0.3] {
            for ppp in [1.0, 1.25, 1.5, 2.0, 3.0] {
                for o in [Orientation::Horizontal, Orientation::Vertical] {
                    let (picked, p) = tessellated_of(&columns_at(o, pitch), ppp, o, None);
                    assert_eq!(picked, Band::Pixels);
                    let spans = spans_px(ppp, o, &p);
                    let at = format!("{pitch} pt apart, {ppp} {o:?}");
                    for (a, b) in &spans {
                        assert!((a - a.round()).abs() < 1e-3 && (b - b.round()).abs() < 1e-3, "{at}: {a}..{b} off the pixels");
                    }
                    for w in spans.windows(2) {
                        assert!(w[1].0 >= w[0].1 - 1e-3, "{at}: {:?} overlaps {:?}", w[0], w[1]);
                        if pitch <= 1.0 {
                            assert!(w[1].0 <= w[0].1 + 1e-3, "{at}: a gap between {:?} and {:?}", w[0], w[1]);
                        }
                    }
                }
            }
        }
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
        let (f, (map, columns)) = (frame(o), columns(o));
        (0..columns.len())
            .filter(|&k| {
                let c = columns[k];
                let mid = f64::midpoint(map.across(c.min), map.across(c.max));
                let at = f.pt(c.along, mid as f32);
                !boxes.iter().any(|b| b.contains(at))
            })
            .collect()
    }

    /// TL-70: every column draws at least a pixel, a flat one too, on each way of drawing the band.
    #[test]
    fn every_column_covers_a_pixel() {
        for (ppp, how) in [
            (1.0, Band::Pixels),
            (1.25, Band::Pixels),
            (1.5, Band::Pixels),
            (2.0, Band::Pixels),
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

    /// egui's default options take pixels at every scale; a scale where egui fades the line takes segments.
    #[test]
    fn band_ways_by_scale() {
        for ppp in [1.0, 1.25, 1.5, 2.0, 3.0] {
            assert_eq!(tessellated(ppp, Orientation::Horizontal, None).0, Band::Pixels, "{ppp}");
        }
        assert_eq!(tessellated(0.8, Orientation::Horizontal, None).0, segments(0.8));
    }
}
