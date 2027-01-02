//! A series lane's envelopes, traces and lines (E4, frame 4) into the batch, with time across or down.
//!
//! An envelope is a run of range columns: its band of whole pixels from each column's lowest to highest value, the
//! two edges along them and the mean line. Values are mapped to points here, with the lane's value map, so a log
//! axis draws as a linear one does; the batch maps them one to one. Zoomed in, a trace is a line through the samples
//! with a ring on each when they are far enough apart. A line ends at its last sample, also while a live run's edge lies
//! past it. Each lane clips what it draws, so values past its range reach its edge, never the next lane.

use egui::{Color32, Pos2, Rect, Stroke, vec2};
use eventfull_timeline::frame::{Frame, PixelGrid};
use eventfull_timeline::series::{edge_bar, layer_colour};
use eventfull_timeline::surface::Layer;
use eventfull_timeline::theme::Theme;
use eventfull_view::Orientation;
use eventfull_view::series::{Column as LaneColumn, CursorSample, Envelope, MeanLine, SeriesLane, Trace, WrapEnd, Zero};
use ve_gpu::{Batch, Column, ColumnStyle, RectStyle};

use crate::draw::{self, dashed, fill, line};
use crate::events;

/// Opacity of an envelope's band when channels share a lane, and when a channel has its lane alone.
const BAND_SHARED_ALPHA: f32 = 0.35;
const BAND_ALONE_ALPHA: f32 = 0.45;
/// The mean line's width, in points.
const MEAN_PX: f32 = 1.2;
/// The width of the band's edges, in points.
const EDGE_PX: f32 = 1.0;
/// Opacity of the band's edges.
const EDGE_ALPHA: f32 = 0.8;
/// A trace's width, in points.
const LINE_PX: f32 = 1.3;
/// A sample's ring on a trace: its radius and stroke, in points.
const DOT_RADIUS_PX: f32 = 2.0;
const DOT_STROKE_PX: f32 = 1.2;

/// Draws `drawn` over `f`'s body, `clip` the part on screen: its holes (TL-230), the dropped stretch, the zero lines, the envelopes and
/// traces each in its lane, the edge marks' bars, the restarts' cuts, the range marks' lines, the cursor's line and the
/// stripe past the read bound. A layer over others (`layer`'s index past 0) draws in the colours past theirs and
/// leaves the zero lines and the cursor's line to the host.
pub(crate) fn draw(b: &mut Batch, (f, clip): (&Frame, Rect), theme: &Theme, (drawn, layer): (&SeriesLane, Layer), ppp: f32) {
    let colour = |channel: usize| layer_colour(theme, layer, channel, &drawn.axes);
    let mut bands = |b: &mut Batch| gone(b, (f, clip, ppp), drawn, &colour);
    let left: Option<&mut dyn FnMut(&mut Batch)> = if drawn.gone.is_empty() { None } else { Some(&mut bands) };
    events::holes(b, f, theme, &drawn.holes, left, ppp);
    if let Some(d) = &drawn.dropped {
        events::dropped(b, f, theme, d, ppp);
    }
    let hair = theme.sizes.hairline_px;
    let host = layer.index == 0;
    // the samples' picture moves by whole pixels as the view pans: the same picture, moved (TL-184)
    let moved = f.on_pixels(ppp, drawn.pan_anchor);
    // the zero lines' dashes keep their place in time, as the samples do: a sweep's parts move them (TL-197)
    let period = f64::from(draw::DASH_PX + draw::DASH_GAP_PX);
    let from = drawn.pan_anchor.rem_euclid(period) - period;
    for l in drawn.lanes.iter().filter(|_| host) {
        if let Some(Zero::At(zero)) = l.zero {
            let across = f.sharp_across(zero as f32, ppp);
            let width = PixelGrid { ppp, anchor: 0.0 }.width(hair);
            dashed(b, [moved.pt(from, across), moved.pt(f.len(), across)], Stroke::new(width, theme.colors.zero_line));
        }
    }
    if drawn.digital {
        bits(b, f, theme, drawn, &colour);
    }
    let shared = layer.count > 1 || drawn.lanes.iter().any(|l| l.channels.len() > 1);
    let alpha = if shared { BAND_SHARED_ALPHA } else { BAND_ALONE_ALPHA };
    // values past a lane's range are drawn up to its edge, never into the next lane
    let lane = |k: usize| {
        drawn
            .lanes
            .get(k)
            .map_or(clip, |l| f.rect(0.0, f.len(), l.across0 as f32, l.across1 as f32).intersect(clip))
    };
    for e in &drawn.envelopes {
        b.set_clip(lane(e.lane));
        envelope(b, (&moved, ppp), (colour(e.channel), drawn.mean), (e, drawn.columns_of(e)), alpha);
    }
    for t in &drawn.traces {
        b.set_clip(lane(t.lane));
        trace(b, (&moved, ppp), (theme, colour(t.channel)), t, drawn);
    }
    b.set_clip(clip);
    for m in &drawn.marks {
        if let Some((r, colour)) = edge_bar(f, theme, drawn, m) {
            fill(b, r, 0.0, colour);
        }
    }
    let thick = f.thick();
    breaks(b, f, theme, drawn, hair);
    if let Some(c) = drawn.cursor.as_ref().filter(|_| host) {
        // dashed where the cursor lies between two samples
        let (p, q) = (f.sharp(c.along, 0.0), f.sharp(c.along, thick));
        let stroke = Stroke::new(hair, theme.colors.accent);
        match c.at {
            CursorSample::Exact(_) => line(b, [p, q], stroke),
            CursorSample::Between(..) | CursorSample::Past(_) | CursorSample::NoData => dashed(b, [p, q], stroke),
        }
    }
    if let Some(at) = drawn.truncated_at {
        fill(b, f.rect(at, f.len(), 0.0, thick), 0.0, theme.colors.stripe);
    }
}

/// Opacity of the band, and of its mean line, of samples that went: paler than any band of samples that are there.
const GONE_BAND_ALPHA: f32 = 0.22;
const GONE_MEAN_ALPHA: f32 = 0.4;
/// Two marks this near are one band, in points.
const GONE_JOIN_PX: f64 = 0.5;

/// What the samples that went lay between: a pale band a channel with its mean line, level over each mark, no edges.
fn gone(b: &mut Batch, (f, clip, ppp): (&Frame, Rect, f32), drawn: &SeriesLane, colour: &dyn Fn(usize) -> Color32) {
    let (along0, across0) = origin(f);
    for channel in 0..drawn.gone.numbers() {
        let k = if drawn.lanes.len() > 1 { channel } else { 0 };
        let (Some(map), Some(l)) = (drawn.value_map(k), drawn.lanes.get(k)) else {
            continue;
        };
        b.set_clip(f.rect(0.0, f.len(), l.across0 as f32, l.across1 as f32).intersect(clip));
        let style = ColumnStyle {
            axis: draw::axis(f.o),
            clip: Rect::EVERYTHING,
            value_lo: 0.0,
            value_hi: 1.0,
            across_lo: 0.0,
            across_hi: 1.0,
            band: colour(channel).gamma_multiply(GONE_BAND_ALPHA),
            edge: Stroke::NONE,
            mean: if drawn.gone.without_means {
                Stroke::NONE
            } else {
                Stroke::new(MEAN_PX, colour(channel).gamma_multiply(GONE_MEAN_ALPHA))
            },
        };
        let across = |v: f64| across0 + map.across(v) as f32;
        let mut run: Vec<Column> = Vec::new();
        let mut end = f64::NEG_INFINITY;
        for m in &drawn.gone.marks {
            let range = drawn.gone.range(m, channel);
            if range.is_none() || m.along.0 > end + GONE_JOIN_PX {
                b.columns(&style, ppp, run.drain(..));
            }
            end = m.along.1;
            let Some(r) = range else { continue };
            let at = |along: f64| Column {
                along: along0 + along as f32,
                min: across(r.min),
                max: across(r.max),
                mean: across(r.mean),
            };
            run.extend([at(m.along.0), at(m.along.1)]);
        }
        b.columns(&style, ppp, run.drain(..));
    }
    b.set_clip(clip);
}

/// Opacity of a run of bits whose samples are set and clear both, zoomed out.
const BITS_MIXED_ALPHA: f32 = 0.45;
/// The least length of a run of bits, in points: a set bit still shows zoomed out.
const BITS_MIN_PX: f64 = 1.0;

/// A series of bits: each channel's row on the stripe colour, filled in its colour where set, lighter where its samples
/// are set and clear both.
fn bits(b: &mut Batch, f: &Frame, theme: &Theme, drawn: &SeriesLane, colour: &dyn Fn(usize) -> Color32) {
    for l in &drawn.lanes {
        fill(b, f.rect(0.0, f.len(), l.across0 as f32, l.across1 as f32), 0.0, theme.colors.stripe);
    }
    for r in &drawn.bits {
        let Some(l) = drawn.lanes.get(r.lane) else { continue };
        let c = colour(r.channel);
        let c = if r.mixed { c.gamma_multiply(BITS_MIXED_ALPHA) } else { c };
        let along1 = r.along1.max(r.along0 + BITS_MIN_PX);
        fill(b, f.rect(r.along0, along1, l.across0 as f32, l.across1 as f32), 0.0, c);
    }
}

/// The lane's breaks across it: restarts, seams between layers, rescales and widenings, each a line `hair` wide.
fn breaks(b: &mut Batch, f: &Frame, theme: &Theme, drawn: &SeriesLane, hair: f32) {
    let thick = f.thick();
    for c in &drawn.cuts {
        // a restart: a dashed line through the middle of its gap, a dashed cut where the samples start again
        dashed(b, [f.pt(c.along0, thick / 2.0), f.pt(c.along1, thick / 2.0)], Stroke::new(hair, theme.colors.ink4));
        dashed(b, [f.sharp(c.along1, 0.0), f.sharp(c.along1, thick)], Stroke::new(hair, theme.colors.ink3));
    }
    for c in &drawn.seams {
        // a seam between two layers' samples: a solid line where the newer layer's samples start
        line(b, [f.sharp(c.along1, 0.0), f.sharp(c.along1, thick)], Stroke::new(hair, theme.colors.ink3));
    }
    for (marks, colour) in [(&drawn.rescales, theme.colors.ink3), (&drawn.widenings, theme.colors.warn)] {
        for m in marks {
            dashed(b, [f.sharp(m.along, 0.0), f.sharp(m.along, thick)], Stroke::new(hair, colour));
        }
    }
}

/// Where along and across start on screen.
fn origin(f: &Frame) -> (f32, f32) {
    match f.o {
        Orientation::Horizontal => (f.rect.left(), f.rect.top()),
        Orientation::Vertical => (f.rect.top(), f.rect.left()),
    }
}

/// An envelope: its band, the band's edges and its mean line where `mean` draws it, the columns mapped to points across
/// here.
fn envelope(
    b: &mut Batch,
    (f, ppp): (&Frame, f32),
    (colour, mean): (Color32, MeanLine),
    (e, columns): (&Envelope, &[LaneColumn]),
    alpha: f32,
) {
    let (along0, across0) = origin(f);
    let style = ColumnStyle {
        axis: draw::axis(f.o),
        clip: Rect::EVERYTHING,
        value_lo: 0.0,
        value_hi: 1.0,
        across_lo: 0.0,
        across_hi: 1.0,
        band: colour.gamma_multiply(alpha),
        edge: Stroke::new(EDGE_PX, colour.gamma_multiply(EDGE_ALPHA)),
        mean: match mean {
            MeanLine::Drawn => Stroke::new(MEAN_PX, colour),
            MeanLine::Hidden => Stroke::NONE,
        },
    };
    let across = |v: f64| across0 + e.map.across(v) as f32;
    b.columns(
        &style,
        ppp,
        columns.iter().map(|c| Column {
            along: along0 + c.along as f32,
            min: across(c.min),
            max: across(c.max),
            mean: across(c.mean),
        }),
    );
}

/// A trace through the samples, a ring on each when the lane asks for them; a wrapping series' trace from and to the
/// lane's edges where it wraps.
fn trace(b: &mut Batch, (f, ppp): (&Frame, f32), (theme, c): (&Theme, Color32), t: &Trace, drawn: &SeriesLane) {
    let points = drawn.points_of(t);
    let at = |k: usize| points.get(k).map(|p| f.pt(p.along, t.map.across(p.value) as f32));
    let n = points.len();
    for k in 1..n {
        if let (Some(p), Some(q)) = (at(k - 1), at(k)) {
            draw::link(b, [p, q], Stroke::new(LINE_PX, c), ppp);
        }
    }
    let edge = |e: &WrapEnd| f.pt(e.along, t.map.across(e.value) as f32);
    if let (Some(e), Some(p)) = (&t.from_edge, at(0)) {
        line(b, [edge(e), p], Stroke::new(LINE_PX, c));
    }
    if let (Some(e), Some(last)) = (&t.to_edge, n.checked_sub(1))
        && let Some(p) = at(last)
    {
        line(b, [p, edge(e)], Stroke::new(LINE_PX, c));
    }
    if drawn.dots {
        // a held number goes on past its item: the corner there is of the same item, and no other
        let new = |k: &usize| *k == 0 || points.get(k - 1).map(|p| p.index) != points.get(*k).map(|p| p.index);
        for p in (0..n).filter(new).filter_map(at) {
            ring(b, p, theme.colors.bg, Stroke::new(DOT_STROKE_PX, c));
        }
    }
}

/// A circle of [DOT_RADIUS_PX] about `centre`, `stroke` centred on its edge.
fn ring(b: &mut Batch, centre: Pos2, fill_colour: Color32, stroke: Stroke) {
    let outer = DOT_RADIUS_PX + stroke.width / 2.0;
    let style = RectStyle { fill: fill_colour, stroke, corner_radius: outer, snap: false };
    b.rect(Rect::from_center_size(centre, vec2(2.0 * outer, 2.0 * outer)), &style);
}
