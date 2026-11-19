//! The direct path's CPU side: a laid-out row turned into instances for [rows.wgsl](super::callback), and the row
//! left for egui to paint (its texts, pills and cuts).
//!
//! The glyphs follow `eventfull_timeline`'s painters (`series.rs`, `events.rs`) shape for shape, time across only,
//! and round to pixels where egui's tessellator rounds (rects to pixel edges, axis-aligned line segments to pixel
//! centres), so both paths give the same picture. The constants below are those painters' own.

use egui::{Color32, Pos2, Rect, pos2};
use eventfull_timeline::theme::{CATEGORIES, Colors, Theme};
use eventfull_view::events::{BIN_PX, Checked, EventRow, Glyph, GroupMark, GroupShape, Mark, Severity};
use eventfull_view::series::SeriesRow;

const BAND_SHARED_ALPHA: f32 = 0.35;
const BAND_ALONE_ALPHA: f32 = 0.45;
const MEAN_PX: f32 = 1.2;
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
/// One envelope column: along, min, max, mean.
pub(crate) type Column = [f32; 4];
/// One envelope's uniform: place, map, colours, widths.
pub(crate) type EnvUniform = [u32; 16];

/// An envelope's draw: its uniform and its columns in [Instances::columns].
pub(crate) struct EnvDraw {
    pub(crate) uniform: EnvUniform,
    pub(crate) columns: std::ops::Range<u32>,
}

/// What one row draws through the direct path, in order: shapes before, envelopes, shapes after.
#[derive(Default)]
pub(crate) struct Instances {
    pub(crate) before: Vec<Shape>,
    pub(crate) columns: Vec<Column>,
    pub(crate) envs: Vec<EnvDraw>,
    pub(crate) after: Vec<Shape>,
}

impl Instances {
    /// Draw calls this row issues.
    pub(crate) fn draws(&self) -> usize {
        usize::from(!self.before.is_empty()) + 2 * self.envs.len() + usize::from(!self.after.is_empty())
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

/// A series row's instances: zero lines, then each envelope's columns and mean, then the traces; and the row left
/// for egui: lanes without their zero tick, no envelopes, no traces.
pub(crate) fn series(body: Rect, theme: &Theme, row: &SeriesRow) -> Result<(Instances, SeriesRow), &'static str> {
    if row.dots && !row.traces.is_empty() {
        return Err("a trace with dots: the direct path draws no rings");
    }
    let mut out = Instances::default();
    let clip = scissor(body);
    let colour = |c: usize| theme.colors.cat.get(c % CATEGORIES).copied().unwrap_or(theme.colors.ink2);
    for l in &row.lanes {
        if let Some(zero) = l.ticks.iter().find(|t| t.text == "0") {
            let (a, b) = (pt(body, 0.0, zero.across as f32), pt(body, f64::from(body.width()), zero.across as f32));
            Out { v: &mut out.before, clip }.segment([a, b], 1.0, theme.colors.grid, Some((DASH_PX, DASH_GAP_PX)));
        }
    }
    let shared = row.lanes.iter().any(|l| l.channels.len() > 1);
    let alpha = if shared { BAND_SHARED_ALPHA } else { BAND_ALONE_ALPHA };
    for e in &row.envelopes {
        let lane = row.lanes.get(e.lane).map_or((0.0, body.height()), |l| (l.across0 as f32, l.across1 as f32));
        // the lane's clip as egui scissors it, from the row's top
        let lane = ((body.top() + lane.0).round() - body.top(), (body.top() + lane.1).round() - body.top());
        let from = out.columns.len() as u32;
        out.columns
            .extend(e.columns.iter().map(|c| [c.along as f32, c.min as f32, c.max as f32, c.mean as f32]));
        let c = colour(e.channel);
        let f = [
            body.left(),
            body.top(),
            lane.0,
            lane.1,
            e.map.range.lo.value() as f32,
            e.map.range.hi.value() as f32,
            e.map.across_lo as f32,
            e.map.across_hi as f32,
        ];
        let mut u = [0u32; 16];
        for (k, v) in f.into_iter().enumerate() {
            u[k] = v.to_bits();
        }
        u[8] = u32::from_le_bytes(c.gamma_multiply(alpha).to_array());
        u[9] = u32::from_le_bytes(c.to_array());
        u[12] = MEAN_PX.to_bits();
        out.envs.push(EnvDraw { uniform: u, columns: from..out.columns.len() as u32 });
    }
    for t in &row.traces {
        let lane = row
            .lanes
            .get(t.lane)
            .map_or(body, |l| span_rect(body, 0.0, f64::from(body.width()), l.across0 as f32, l.across1 as f32));
        let mut o = Out { v: &mut out.after, clip: scissor(lane.intersect(body)) };
        for w in t.points.windows(2) {
            if let [p, q] = w {
                let (a, b) = (pt(body, p.along, t.map.across(p.value) as f32), pt(body, q.along, t.map.across(q.value) as f32));
                o.segment([a, b], LINE_PX, colour(t.channel), None);
            }
        }
    }
    let mut rest = row.clone();
    rest.envelopes.clear();
    rest.traces.clear();
    for l in &mut rest.lanes {
        l.ticks.retain(|t| t.text != "0");
    }
    Ok((out, rest))
}

/// A series row through egui with each envelope's columns as one mesh of quads on pixel edges, as egui rounds a
/// vertical segment, instead of a stroked segment each; the mean lines and the rest as the painter's. Paints the
/// zero lines, the bands and the means, and answers the row left for the painter.
pub(crate) fn series_mesh(p: &egui::Painter, body: Rect, theme: &Theme, row: &SeriesRow) -> SeriesRow {
    use egui::{Mesh, Shape, Stroke};
    let p = p.with_clip_rect(body.intersect(p.clip_rect()));
    let colour = |c: usize| theme.colors.cat.get(c % CATEGORIES).copied().unwrap_or(theme.colors.ink2);
    for l in &row.lanes {
        if let Some(zero) = l.ticks.iter().find(|t| t.text == "0") {
            let (a, b) = (pt(body, 0.0, zero.across as f32), pt(body, f64::from(body.width()), zero.across as f32));
            p.extend(Shape::dashed_line(&[a, b], Stroke::new(1.0, theme.colors.grid), DASH_PX, DASH_GAP_PX));
        }
    }
    let shared = row.lanes.iter().any(|l| l.channels.len() > 1);
    let alpha = if shared { BAND_SHARED_ALPHA } else { BAND_ALONE_ALPHA };
    for e in &row.envelopes {
        let lane = row
            .lanes
            .get(e.lane)
            .map_or(body, |l| span_rect(body, 0.0, f64::from(body.width()), l.across0 as f32, l.across1 as f32));
        let lp = p.with_clip_rect(lane.intersect(p.clip_rect()));
        let (c, band) = (colour(e.channel), colour(e.channel).gamma_multiply(alpha));
        let mut m = Mesh::default();
        m.reserve_vertices(4 * e.columns.len());
        m.reserve_triangles(2 * e.columns.len());
        let mut mean = Vec::with_capacity(e.columns.len());
        // the map with its bounds parsed once, not on each call as `ValueMap::across` does (TL-67)
        let (v0, v1) = (e.map.range.lo.value(), e.map.range.hi.value());
        let k = (e.map.across_hi - e.map.across_lo) / (v1 - v0);
        let across = |v: f64| e.map.across_lo + (v - v0) * k;
        for col in &e.columns {
            let (a, b) = (across(col.min) as f32, across(col.max) as f32);
            let (lo, hi) = (a.min(b).min((a + b) / 2.0 - 0.5), a.max(b).max((a + b) / 2.0 + 0.5));
            let x = rpc(body.left() + col.along as f32);
            let (y0, y1) = (rpc(body.top() + lo + 0.25) - 0.5, rpc(body.top() + hi - 0.25) + 0.5);
            m.add_colored_rect(Rect::from_min_max(pos2(x - 0.5, y0), pos2(x + 0.5, y1)), band);
            mean.push(pt(body, col.along, across(col.mean) as f32));
        }
        lp.add(Shape::mesh(m));
        lp.add(Shape::line(mean, Stroke::new(MEAN_PX, c)));
    }
    let mut rest = row.clone();
    rest.envelopes.clear();
    for l in &mut rest.lanes {
        l.ticks.retain(|t| t.text != "0");
    }
    rest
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

/// An event row's instances: normal marks, the hatch past the read bound, error marks; and the row left for egui:
/// its labels alone.
pub(crate) fn events(body: Rect, theme: &Theme, row: &EventRow) -> (Instances, EventRow) {
    let mut out = Instances::default();
    let mut o = Out { v: &mut out.after, clip: scissor(body) };
    let band = (row.band.0 as f32, row.band.1 as f32);
    let (normal, errors) = row.marks.split_at(row.errors_from.min(row.marks.len()));
    for m in normal {
        mark(&mut o, body, theme, m, band);
    }
    if let Some(at) = row.truncated_at {
        let r = span_rect(body, at, f64::from(body.width()), band.0, band.1);
        o.fill(r, 0, theme.colors.stripe);
        o.hatch(r, hatch_anchor(body, (at, f64::from(body.width())), band), -1.0, theme.colors.ink4);
    }
    for m in errors {
        mark(&mut o, body, theme, m, band);
    }
    let rest = EventRow { labels: row.labels.clone(), ..EventRow::default() };
    (out, rest)
}

fn mark(o: &mut Out, body: Rect, theme: &Theme, m: &Mark, band: (f32, f32)) {
    let (fg, bg) = colours(&theme.colors, m);
    let hair = theme.sizes.hairline_px;
    match &m.glyph {
        Glyph::Instant { half_px } => {
            let c = pt(body, (m.reach.0 + m.reach.1) / 2.0, (band.0 + band.1) / 2.0);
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
        Glyph::Group(g) => group(o, body, theme, m, g, band),
    }
}

fn from_foot(body: Rect, along0: f64, along1: f64, band: (f32, f32), share: f32) -> Rect {
    let h = (band.1 - band.0) * share;
    span_rect(body, along0, along1, band.1 - h, band.1)
}

fn group(o: &mut Out, body: Rect, theme: &Theme, m: &Mark, g: &GroupMark, band: (f32, f32)) {
    let (fg, bg) = colours(&theme.colors, m);
    let r = span_rect(body, m.along0, m.along1, band.0, band.1);
    let hair = theme.sizes.hairline_px;
    match g.shape {
        GroupShape::Solid => o.fill(from_foot(body, m.along0, m.along1, band, g.level as f32), 0, fg),
        GroupShape::Histogram => histogram(o, body, (fg, bg), m, g, band),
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
        let mid = (m.along0 + m.along1) / 2.0;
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

fn histogram(o: &mut Out, body: Rect, (fg, bg): (Color32, Color32), m: &Mark, g: &GroupMark, band: (f32, f32)) {
    o.fill(span_rect(body, m.along0, m.along1, band.0, band.1), 0, bg.gamma_multiply(HISTOGRAM_FILL_ALPHA));
    let alpha = if m.severity == Severity::Error {
        ERROR_BAR_ALPHA
    } else {
        BAR_ALPHA
    };
    let bar = fg.gamma_multiply(alpha);
    let mut at = g.bins_from;
    for share in &g.bins {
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
