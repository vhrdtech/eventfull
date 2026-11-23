//! The direct path's CPU side: a laid-out lane turned into instances for [lanes.wgsl](super::callback), and the lane
//! left for egui to paint (its texts, pills and cuts).
//!
//! The glyphs follow `eventfull_timeline`'s painters (`series.rs`, `events.rs`) shape for shape, time across only,
//! and round to pixels where egui's tessellator rounds (rects to pixel edges, axis-aligned line segments to pixel
//! centres), so both paths give the same picture. The constants below are those painters' own.

use egui::{Color32, Pos2, Rect, pos2};
use eventfull_timeline::theme::{CATEGORIES, Colors, Theme};
use eventfull_view::events::{BIN_PX, Checked, EventLane, Glyph, GroupMark, GroupShape, Mark, Severity};
use eventfull_view::series::{Envelope, SeriesLane};

const BAND_SHARED_ALPHA: f32 = 0.35;
const BAND_ALONE_ALPHA: f32 = 0.45;
const MEAN_PX: f32 = 1.2;
const EDGE_ALPHA: f32 = 0.8;
const LINE_PX: f32 = 1.3;
const DASH_PX: f32 = 3.0;
const DASH_GAP_PX: f32 = 3.0;
const BIN_GAP_PX: f64 = 0.4;
const HISTOGRAM_FILL_ALPHA: f32 = 0.7;
const BAR_ALPHA: f32 = 0.55;
const ERROR_BAR_ALPHA: f32 = 0.95;
const END_TICK_SHARE: f32 = 0.65;
const BLOCK_ALPHA_MAX: f32 = 0.55;
const WARN_STRIP_PX: f32 = 2.0;
const HISTOGRAM_LINE_PX: f32 = 1.0;
const OVER_HALF_PX: f32 = 3.0;
const OVER_HIGH_PX: f32 = 3.0;

const KIND_RECT: u32 = 0;
const KIND_SEGMENT: u32 = 1;
const KIND_DIAMOND: u32 = 2;
const KIND_HATCH: u32 = 3;

/// One shape instance: `a`, `clip`, `p` as f32 bits, then kind, fill, stroke and a spare word.
pub(crate) type Shape = [u32; 16];
/// One envelope column: along, min, max, mean; or one pixel of its band: the pixel along, the ends across, its length.
pub(crate) type Column = [f32; 4];
/// One envelope's uniform: place, map, colours, widths.
pub(crate) type EnvUniform = [u32; 16];

/// An envelope's draw: its uniform, its columns and its band's pixels in [Instances::columns].
pub(crate) struct EnvDraw {
    pub(crate) uniform: EnvUniform,
    pub(crate) columns: std::ops::Range<u32>,
    pub(crate) band: std::ops::Range<u32>,
}

/// What one lane draws through the direct path, in order: shapes before, envelopes, shapes after.
#[derive(Default)]
pub(crate) struct Instances {
    pub(crate) before: Vec<Shape>,
    pub(crate) columns: Vec<Column>,
    pub(crate) envs: Vec<EnvDraw>,
    pub(crate) after: Vec<Shape>,
}

impl Instances {
    /// Draw calls this lane issues.
    pub(crate) fn draws(&self) -> usize {
        usize::from(!self.before.is_empty()) + 4 * self.envs.len() + usize::from(!self.after.is_empty())
    }
}

fn shape(kind: u32, a: [f32; 4], clip: Rect, p: [f32; 4], fill: Color32, stroke: Color32) -> Shape {
    let mut s = [0u32; 16];
    for (k, v) in a.into_iter().chain([clip.min.x, clip.min.y, clip.max.x, clip.max.y]).chain(p).enumerate() {
        s[k] = v.to_bits();
    }
    s[12] = kind;
    s[13] = u32::from_le_bytes(fill.to_array());
    s[14] = u32::from_le_bytes(stroke.to_array());
    s
}

/// A clip rect as egui's renderer scissors it: rounded to whole pixels.
fn scissor(r: Rect) -> Rect {
    Rect::from_min_max(r.min.round(), r.max.round())
}

fn rpc(v: f32) -> f32 {
    (v - 0.5).round() + 0.5
}

/// egui's `Stroke::round_center_to_pixel` at one pixel a point.
fn round_center(width: f32, v: f32) -> f32 {
    if width <= 1.0 || (width.round() as i64) % 2 == 1 {
        rpc(v)
    } else {
        v.round()
    }
}

/// Shapes of one pass, clipped to one rect, emitted as egui's tessellator would draw them.
struct Out<'a> {
    v: &'a mut Vec<Shape>,
    clip: Rect,
}

impl Out<'_> {
    /// A line segment: an axis-aligned one on pixel centres, shortened by a quarter pixel each end first, as egui's.
    fn segment(&mut self, [mut a, mut b]: [Pos2; 2], width: f32, colour: Color32, dash: Option<(f32, f32)>) {
        if width <= 0.0 || colour == Color32::TRANSPARENT {
            return;
        }
        if a.x == b.x {
            let x = round_center(width, a.x);
            (a.x, b.x) = (x, x);
            if dash.is_none() {
                let s = if a.y < b.y { 0.25 } else { -0.25 };
                (a.y, b.y) = (rpc(a.y + s), rpc(b.y - s));
            }
        }
        if a.y == b.y {
            let y = round_center(width, a.y);
            (a.y, b.y) = (y, y);
            if dash.is_none() {
                let s = if a.x < b.x { 0.25 } else { -0.25 };
                (a.x, b.x) = (rpc(a.x + s), rpc(b.x - s));
            }
        }
        let (dash, gap) = dash.unwrap_or((0.0, 0.0));
        self.v.push(shape(
            KIND_SEGMENT,
            [a.x, a.y, b.x, b.y],
            self.clip,
            [width, 0.0, dash, gap],
            Color32::TRANSPARENT,
            colour,
        ));
    }

    /// A rect with corners, fill and an inner stroke, as egui's `tessellate_rect`.
    fn rect(&mut self, mut r: Rect, radius: u8, mut fill: Color32, (mut width, stroke): (f32, Color32)) {
        if width > 0.0 && r.size().min_elem() <= 2.0 * width + 0.5 {
            (fill, width) = (stroke, 0.0);
        }
        if width <= 0.0 || stroke == Color32::TRANSPARENT {
            width = 0.0;
            if r.width() <= 2.0 {
                return self.segment([r.center_top(), r.center_bottom()], r.width(), fill, None);
            }
            if r.height() <= 2.0 {
                return self.segment([r.left_center(), r.right_center()], r.height(), fill, None);
            }
        }
        if fill == Color32::TRANSPARENT && width <= 0.0 {
            return;
        }
        r = Rect::from_min_max(r.min.round(), r.max.round());
        self.v.push(shape(
            KIND_RECT,
            [r.min.x, r.min.y, r.max.x, r.max.y],
            self.clip,
            [width, f32::from(radius), 0.0, 0.0],
            fill,
            stroke,
        ));
    }

    fn fill(&mut self, r: Rect, radius: u8, fill: Color32) {
        self.rect(r, radius, fill, (0.0, Color32::TRANSPARENT));
    }

    /// Lines at 45 degrees every [HATCH_PERIOD_PX] across `r`, clipped to it, as the painter's `hatch`: bands of whole
    /// pixels where `x + k y` of a pixel centre is within a pixel past an edge, in phase with `anchor`; `k` is 1 for
    /// lines rising to the right, -1 for falling.
    fn hatch(&mut self, r: Rect, anchor: Pos2, k: f32, colour: Color32) {
        let clip = scissor(r.intersect(self.clip));
        let phase = anchor.x.round() + k * anchor.y.round();
        self.v.push(shape(
            KIND_HATCH,
            [r.min.x, r.min.y, r.max.x, r.max.y],
            clip,
            [1.0, phase, k, 0.0],
            Color32::TRANSPARENT,
            colour,
        ));
    }

    fn diamond(&mut self, c: Pos2, half: f32, colour: Color32) {
        self.v.push(shape(KIND_DIAMOND, [c.x, c.y, half, 0.0], self.clip, [0.0; 4], colour, colour));
    }
}

fn pt(body: Rect, along: f64, across: f32) -> Pos2 {
    pos2(body.left() + along as f32, body.top() + across)
}

/// A hatch's period along, in points: the painter's `HATCH_STEP_PX` at one pixel a point.
const HATCH_PERIOD_PX: f64 = 4.0;

/// The painter's `hatch_anchor` with time across: the glyph's start reduced by whole periods, at the band's foot.
fn hatch_anchor(body: Rect, reach: (f64, f64), band: (f32, f32)) -> Pos2 {
    pt(body, reach.0.rem_euclid(HATCH_PERIOD_PX), band.1)
}

fn span_rect(body: Rect, along0: f64, along1: f64, across0: f32, across1: f32) -> Rect {
    Rect::from_two_pos(pt(body, along0, across0), pt(body, along1, across1))
}

/// An envelope's band as the painter's whole pixels at one pixel a point: the columns whose middles fall in one pixel
/// fold into one, across from the pixel their lowest end falls in to the one their highest end does, and reach along
/// to the next one's pixel, `column_pt` long at most (a point at least).
fn band_pixels(body: Rect, (e, columns): (&Envelope, &[eventfull_view::series::Column]), column_pt: f32) -> Vec<Column> {
    let width = column_pt.max(1.0);
    let mut folded: Vec<Column> = Vec::with_capacity(columns.len());
    for c in columns {
        let (a, b) = (e.map.across(c.min) as f32, e.map.across(c.max) as f32);
        let mid = f32::midpoint(a, b);
        let (lo, hi) = (a.min(b).min(mid - 0.5), a.max(b).max(mid + 0.5));
        // a column wider than a point starts that much before its middle, as the painter's
        let p = (body.left() + c.along as f32 - (width - 1.0) / 2.0).floor();
        match folded.last_mut() {
            Some(last) if last[0] == p => {
                last[1] = last[1].min(lo);
                last[2] = last[2].max(hi);
            }
            _ => folded.push([p, lo, hi, 1.0]),
        }
    }
    // the painter's stroke in whole pixels, rounded up
    let widest = (width - 1e-3).ceil().max(1.0);
    let starts: Vec<f32> = folded.iter().map(|c| c[0]).collect();
    for (k, c) in folded.iter_mut().enumerate() {
        let next = starts.get(k + 1).map_or(c[0] + widest, |n| *n);
        c[3] = (next - c[0]).clamp(1.0, widest);
    }
    folded
}

/// A series lane's instances: zero lines, then each envelope's columns and mean, then the traces; and the lane left
/// for egui: lanes without their zero tick, no envelopes, no traces.
pub(crate) fn series(body: Rect, theme: &Theme, lane: &SeriesLane) -> Result<(Instances, SeriesLane), &'static str> {
    if lane.dots && !lane.traces.is_empty() {
        return Err("a trace with dots: the direct path draws no rings");
    }
    let mut out = Instances::default();
    // a column before the first envelope's, so the edges' view of each piece's previous column stays in the buffer
    out.columns.push([0.0; 4]);
    let clip = scissor(body);
    let colour = |c: usize| theme.colors.cat.get(c % CATEGORIES).copied().unwrap_or(theme.colors.ink2);
    for l in &lane.lanes {
        if let Some(zero) = lane.ticks_of(l).iter().find(|t| lane.text(t.text) == "0") {
            let (a, b) = (pt(body, 0.0, zero.across as f32), pt(body, f64::from(body.width()), zero.across as f32));
            Out { v: &mut out.before, clip }.segment([a, b], 1.0, theme.colors.grid, Some((DASH_PX, DASH_GAP_PX)));
        }
    }
    let shared = lane.lanes.iter().any(|l| l.channels.len() > 1);
    let alpha = if shared { BAND_SHARED_ALPHA } else { BAND_ALONE_ALPHA };
    for e in &lane.envelopes {
        let across = lane.lanes.get(e.lane).map_or((0.0, body.height()), |l| (l.across0 as f32, l.across1 as f32));
        // the lane's clip as egui scissors it, from the lane's top
        let across = ((body.top() + across.0).round() - body.top(), (body.top() + across.1).round() - body.top());
        let from = out.columns.len() as u32;
        out.columns
            .extend(lane.columns_of(e).iter().map(|c| [c.along as f32, c.min as f32, c.max as f32, c.mean as f32]));
        let to = out.columns.len() as u32;
        out.columns.extend(band_pixels(body, (e, lane.columns_of(e)), lane.column_pt() as f32));
        let c = colour(e.channel);
        let f = [
            body.left(),
            body.top(),
            across.0,
            across.1,
            e.map.bounds().0 as f32,
            e.map.bounds().1 as f32,
            e.map.across_lo() as f32,
            e.map.across_hi() as f32,
        ];
        let mut u = [0u32; 16];
        for (k, v) in f.into_iter().enumerate() {
            u[k] = v.to_bits();
        }
        u[8] = u32::from_le_bytes(c.gamma_multiply(alpha).to_array());
        u[9] = u32::from_le_bytes(c.to_array());
        u[10] = u32::from_le_bytes(c.gamma_multiply(EDGE_ALPHA).to_array());
        u[12] = MEAN_PX.to_bits();
        u[15] = to - from;
        out.envs.push(EnvDraw {
            uniform: u,
            columns: from..to,
            band: to..out.columns.len() as u32,
        });
    }
    for t in &lane.traces {
        let points = lane.points_of(t);
        let lane = lane
            .lanes
            .get(t.lane)
            .map_or(body, |l| span_rect(body, 0.0, f64::from(body.width()), l.across0 as f32, l.across1 as f32));
        let mut o = Out { v: &mut out.after, clip: scissor(lane.intersect(body)) };
        for w in points.windows(2) {
            if let [p, q] = w {
                let (a, b) = (pt(body, p.along, t.map.across(p.value) as f32), pt(body, q.along, t.map.across(q.value) as f32));
                o.segment([a, b], LINE_PX, colour(t.channel), None);
            }
        }
    }
    let mut rest = lane.clone();
    rest.envelopes.clear();
    rest.traces.clear();
    // the zero ticks dropped, each lane's ticks named again in the shorter list
    rest.ticks.clear();
    for l in &mut rest.lanes {
        let from = rest.ticks.len();
        rest.ticks.extend(lane.ticks_of(l).iter().filter(|t| lane.text(t.text) != "0").copied());
        l.ticks = from..rest.ticks.len();
    }
    Ok((out, rest))
}

/// The stroke and fill of `m`, as the event painter's.
fn colours(c: &Colors, m: &Mark) -> (Color32, Color32) {
    match (m.severity, m.category) {
        (Severity::Error, _) => (c.error, c.error_bg),
        (_, None) => (c.ink2, c.stripe),
        (Severity::Warning, Some(_)) => (c.warn, c.warn_bg),
        (Severity::Normal, Some(k)) => {
            let k = usize::from(k) % CATEGORIES;
            (c.cat.get(k).copied().unwrap_or(c.ink2), c.cat_bg.get(k).copied().unwrap_or(c.stripe))
        }
    }
}

/// An event lane's instances: normal marks, the hatch past the read bound, error marks; and the lane left for egui:
/// its labels alone.
pub(crate) fn events(body: Rect, theme: &Theme, lane: &EventLane) -> (Instances, EventLane) {
    let mut out = Instances::default();
    let mut o = Out { v: &mut out.after, clip: scissor(body) };
    let band = (lane.band.0 as f32, lane.band.1 as f32);
    let (normal, errors) = lane.marks.split_at(lane.errors_from.min(lane.marks.len()));
    for m in normal {
        mark(&mut o, body, theme, (lane, m), band);
    }
    if let Some(at) = lane.truncated_at {
        let r = span_rect(body, at, f64::from(body.width()), band.0, band.1);
        o.fill(r, 0, theme.colors.stripe);
        o.hatch(r, hatch_anchor(body, (at, f64::from(body.width())), band), -1.0, theme.colors.ink4);
    }
    for m in errors {
        mark(&mut o, body, theme, (lane, m), band);
    }
    let mut rest = lane.clone();
    rest.marks.clear();
    (rest.errors_from, rest.truncated_at, rest.dropped) = (0, None, None);
    (out, rest)
}

fn mark(o: &mut Out, body: Rect, theme: &Theme, (lane, m): (&EventLane, &Mark), band: (f32, f32)) {
    let (fg, bg) = colours(&theme.colors, m);
    let hair = theme.sizes.hairline_px;
    match &m.glyph {
        Glyph::Instant { half_px } => {
            let c = pt(body, f64::midpoint(m.reach.0, m.reach.1), f32::midpoint(band.0, band.1));
            o.diamond(c, *half_px as f32, fg);
        }
        Glyph::Span => {
            let fill = if m.severity == Severity::Error { fg } else { bg };
            let r = span_rect(body, m.along0, m.along1, band.0, band.1);
            o.rect(r, theme.sizes.corner_px as u8, fill, (hair, fg));
            if m.severity == Severity::Warning {
                o.fill(span_rect(body, m.along0, m.along1, band.0, band.0 + WARN_STRIP_PX), 0, theme.colors.warn);
            }
        }
        Glyph::Group(g) => group(o, body, theme, m, (g, lane.bins(g)), band),
    }
}

fn from_foot(body: Rect, along0: f64, along1: f64, band: (f32, f32), share: f32) -> Rect {
    let h = (band.1 - band.0) * share;
    span_rect(body, along0, along1, band.1 - h, band.1)
}

fn group(o: &mut Out, body: Rect, theme: &Theme, m: &Mark, (g, bins): (&GroupMark, &[f64]), band: (f32, f32)) {
    let (fg, bg) = colours(&theme.colors, m);
    let r = span_rect(body, m.along0, m.along1, band.0, band.1);
    let hair = theme.sizes.hairline_px;
    match g.shape {
        GroupShape::Solid => o.fill(from_foot(body, m.along0, m.along1, band, g.level as f32), 0, fg),
        GroupShape::Histogram => histogram(o, body, (fg, bg), m, (g, bins), band),
        GroupShape::Block => {
            o.fill(r, 1, fg.gamma_multiply(g.level as f32 * BLOCK_ALPHA_MAX));
            o.rect(r, 1, Color32::TRANSPARENT, (hair, fg));
        }
        GroupShape::Hatched => {
            o.fill(r, 1, bg);
            o.hatch(r, hatch_anchor(body, m.reach, band), 1.0, fg);
            o.rect(r, 1, Color32::TRANSPARENT, (hair, fg));
        }
    }
    if m.severity == Severity::Warning {
        o.fill(span_rect(body, m.along0, m.along1, band.0, band.0 + WARN_STRIP_PX), 0, theme.colors.warn);
    }
    if g.over {
        let mid = f64::midpoint(m.along0, m.along1);
        let (base, tip) = (band.0 - 1.0, band.0 - 1.0 - OVER_HIGH_PX);
        let side = f64::from(OVER_HALF_PX);
        let (p, q, s) = (pt(body, mid - side, base), pt(body, mid, tip), pt(body, mid + side, base));
        o.segment([p, q], HISTOGRAM_LINE_PX, fg, None);
        o.segment([q, s], HISTOGRAM_LINE_PX, fg, None);
    }
    if m.checked() != Checked::Read {
        o.hatch(r, hatch_anchor(body, m.reach, band), -1.0, theme.colors.ink4);
        o.rect(r, 1, Color32::TRANSPARENT, (hair, theme.colors.ink4));
    }
}

fn histogram(o: &mut Out, body: Rect, (fg, bg): (Color32, Color32), m: &Mark, (g, bins): (&GroupMark, &[f64]), band: (f32, f32)) {
    o.fill(span_rect(body, m.along0, m.along1, band.0, band.1), 0, bg.gamma_multiply(HISTOGRAM_FILL_ALPHA));
    let alpha = if m.severity == Severity::Error {
        ERROR_BAR_ALPHA
    } else {
        BAR_ALPHA
    };
    let bar = fg.gamma_multiply(alpha);
    let mut at = g.bins_from;
    for share in bins {
        let (a0, a1) = (at.max(m.along0), (at + BIN_PX - BIN_GAP_PX).min(m.along1));
        if *share > 0.0 && a1 > a0 {
            o.fill(from_foot(body, a0, a1, band, *share as f32), 0, bar);
        }
        at += BIN_PX;
    }
    let foot = from_foot(body, m.along0, m.along1, band, 1.0);
    let ends = from_foot(body, m.along0, m.along1, band, END_TICK_SHARE);
    o.segment([foot.left_bottom(), foot.right_bottom()], HISTOGRAM_LINE_PX, fg, None);
    if m.reach.0 >= m.along0 {
        o.segment([ends.left_top(), ends.left_bottom()], HISTOGRAM_LINE_PX, fg, None);
    }
    if m.reach.1 <= m.along1 {
        o.segment([ends.right_top(), ends.right_bottom()], HISTOGRAM_LINE_PX, fg, None);
    }
}

/// The quads egui fills for `shape`, at one pixel a point: `Some` of none where egui draws nothing, `None` where it
/// is not rect-like (corners, a stroke, a slanted or dashed or fractional-width line, anything else).
fn quads(shape: &egui::Shape, clip: Rect) -> Option<Vec<(Rect, Color32)>> {
    let mut v = Vec::new();
    let mut out = Out { v: &mut v, clip };
    match shape {
        egui::Shape::Rect(r)
            if r.corner_radius == egui::CornerRadius::ZERO
                && r.stroke.is_empty()
                && r.blur_width == 0.0
                && r.round_to_pixels != Some(false) =>
        {
            out.fill(r.rect, 0, r.fill);
        }
        egui::Shape::LineSegment { points, stroke } => out.segment(*points, stroke.width, stroke.color, None),
        _ => return None,
    }
    let f = |bits: u32| f32::from_bits(bits);
    let mut q = Vec::with_capacity(v.len());
    for i in &v {
        let colour = |w: u32| {
            let [r, g, b, a] = w.to_le_bytes();
            Color32::from_rgba_premultiplied(r, g, b, a)
        };
        let ([ax, ay, bx, by], [width, radius, dash, _]) = ([f(i[0]), f(i[1]), f(i[2]), f(i[3])], [f(i[8]), f(i[9]), f(i[10]), f(i[11])]);
        match i[12] {
            KIND_RECT if width == 0.0 && radius == 0.0 => q.push((Rect::from_min_max(pos2(ax, ay), pos2(bx, by)), colour(i[13]))),
            KIND_SEGMENT if dash == 0.0 && width >= 1.0 && width.fract() == 0.0 => {
                let half = width / 2.0;
                // egui draws a line rounded to no length as nothing; past its ends it fills half a pixel
                if ax == bx && ay != by {
                    q.push((
                        Rect::from_min_max(pos2(ax - half, ay.min(by) - 0.5), pos2(ax + half, ay.max(by) + 0.5)),
                        colour(i[14]),
                    ));
                } else if ay == by && ax != bx {
                    q.push((
                        Rect::from_min_max(pos2(ax.min(bx) - 0.5, ay - half), pos2(ax.max(bx) + 0.5, ay + half)),
                        colour(i[14]),
                    ));
                } else if ax != bx || ay != by {
                    return None;
                }
            }
            _ => return None,
        }
    }
    Some(q)
}

/// The shapes painted on `list` from `from` on, their rect-like ones moved into one mesh per clip rect: filled rects
/// without corners or stroke, and solid axis-aligned lines a whole number of pixels wide, placed as egui's tessellator
/// places them at one pixel a point. Each mesh takes the place of its first shape, so rect-like marks painted after a
/// diamond or a hatch now draw under it; texts and the rest stay as painted. Answers the quads moved.
pub(crate) fn rects_into_mesh(list: &mut egui::layers::PaintList, from: usize) -> usize {
    let mut groups: Vec<(Rect, usize, egui::Mesh)> = Vec::new();
    let mut moved = Vec::new();
    let mut n = 0;
    for (i, c) in list.all_entries().enumerate().skip(from) {
        let Some(q) = quads(&c.shape, c.clip_rect) else { continue };
        moved.push(i);
        let at = if let Some(k) = groups.iter().position(|(clip, _, _)| *clip == c.clip_rect) {
            k
        } else {
            groups.push((c.clip_rect, i, egui::Mesh::default()));
            groups.len() - 1
        };
        for (r, colour) in q {
            groups[at].2.add_colored_rect(r, colour);
            n += 1;
        }
    }
    for i in moved {
        list.reset_shape(egui::layers::ShapeIdx(i));
    }
    for (clip, first, mesh) in groups {
        list.set(egui::layers::ShapeIdx(first), clip, egui::Shape::mesh(mesh));
    }
    n
}
