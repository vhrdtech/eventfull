//! The event lane's painter (E3, frame 2): draws an [EventLane] with time across or down. A label the lane's edge
//! cuts comes back as a [Cut], for [crate::cut::show].
//!
//! The layout answers along the axis and across the lane; this module turns both into screen points by
//! [Orientation], so one painter serves both. Glyphs turn with the axis: a diamond stays a diamond, a bar runs along
//! time. Text never turns.

use egui::{Align2, Color32, CornerRadius, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind};
use eventfull_view::events::{BIN_PX, Checked, EventLane, Glyph, GroupMark, GroupShape, Label, LabelKind, Mark, Severity};
use eventfull_view::{DroppedMark, Orientation};

use crate::cut::Cut;
use crate::frame::Frame;
use crate::theme::{CATEGORIES, Colors, Theme};

/// Between a label line's text and the next line, in points.
const LINE_GAP_PX: f32 = 3.0;
/// The gap between two histogram bars, in points.
const BIN_GAP_PX: f64 = 0.4;
/// Opacity of a histogram group's fill behind its bars.
const HISTOGRAM_FILL_ALPHA: f32 = 0.7;
/// Opacity of a normal group's bars.
const BAR_ALPHA: f32 = 0.55;
/// Opacity of an error group's bars.
const ERROR_BAR_ALPHA: f32 = 0.95;
/// A histogram's end ticks reach this share of the band from its foot.
const END_TICK_SHARE: f32 = 0.65;
/// The most a block's shade reaches, at full level.
const BLOCK_ALPHA_MAX: f32 = 0.55;
/// The spacing of a hatch's lines, in points.
const HATCH_STEP_PX: f32 = 4.0;
/// The warning strip on a glyph's top edge, in points.
const WARN_STRIP_PX: f32 = 2.0;
/// Opacity of the backing under a count inside a group.
const BACKING_ALPHA: f32 = 0.85;
/// The backing reaches this far past its text, in points.
const BACKING_PAD_PX: f32 = 2.0;
/// The stroke of a histogram's foot and ends, in points.
const HISTOGRAM_LINE_PX: f32 = 1.0;
/// Half the width of the chevron over a group whose count is past its scale's full count, in points.
const OVER_HALF_PX: f32 = 3.0;
/// Its height, in points, from just past the band's top.
const OVER_HIGH_PX: f32 = 3.0;

/// The height of a label line, for the layout's `line_px`.
pub fn line_px(theme: &Theme) -> f64 {
    f64::from(theme.sizes.text_label_px + LINE_GAP_PX)
}

/// The width of a label in the theme's label font, for the layout's `width`.
pub fn label_width<'a>(painter: &'a Painter, theme: &'a Theme) -> impl Fn(&str) -> f64 + 'a {
    move |text: &str| f64::from(painter.layout_no_wrap(text.to_owned(), theme.label_font(), Color32::PLACEHOLDER).size().x)
}

/// The stroke and fill of `m`.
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

/// Paints `lane` over `body`, whose length along the axis and thickness across are the layout's.
pub fn paint(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, lane: &EventLane) -> Vec<Cut> {
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    let f = Frame { rect: body, o, k: 1.0 };
    let band = (lane.band.0 as f32, lane.band.1 as f32);
    let (normal, errors) = lane.marks.split_at(lane.errors_from.min(lane.marks.len()));
    let mark = |m: &Mark| match &m.glyph {
        Glyph::Instant { half_px } => diamond(&painter, &f, theme, m, *half_px as f32, band),
        Glyph::Span => span(&painter, &f, theme, m, band),
        Glyph::Group(g) => group(&painter, &f, theme, m, (g, lane.bins(g)), band),
    };
    if let Some(d) = &lane.dropped {
        dropped(&painter, &f, theme, d, (0.0, f.thick()));
    }
    normal.iter().for_each(mark);
    // past the read bound only errors are known: they go over the hatch
    if let Some(at) = lane.truncated_at {
        let r = f.rect(at, f.len(), band.0, band.1);
        painter.rect_filled(r, CornerRadius::ZERO, theme.colors.stripe);
        hatch(
            &painter,
            r,
            hatch_anchor(&f, (at, f.len()), band, painter.pixels_per_point()),
            Slant::Falling,
            theme.colors.ink4,
        );
    }
    errors.iter().for_each(mark);
    labels(&painter, &f, theme, lane)
}

/// Paints only `lane`'s labels over `body`: the texts drawn over a lane whose glyphs another pass drew.
pub fn paint_texts(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, lane: &EventLane) -> Vec<Cut> {
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    labels(&painter, &Frame { rect: body, o, k: 1.0 }, theme, lane)
}

/// Paints the labels of `lane`; the cuts where the lane's edge cuts one.
fn labels(painter: &Painter, f: &Frame, theme: &Theme, lane: &EventLane) -> Vec<Cut> {
    lane.labels.iter().filter_map(|l| label(painter, f, theme, l, lane.text(l))).collect()
}

/// Paints the stretch whose items a run kept in memory dropped, `band` across (the whole lane): hatched on the stripe
/// colour, named with the number of items dropped where the text fits, never drawn as empty or as zero. Its end is
/// open, as the last item dropped may run past it: the stripe fades out over its last [DROPPED_OPEN_END_PX], unhatched,
/// and no edge closes it.
pub(crate) fn dropped(painter: &Painter, f: &Frame, theme: &Theme, d: &DroppedMark, band: (f32, f32)) {
    let solid_end = (d.along.1 - f64::from(DROPPED_OPEN_END_PX)).max(d.along.0);
    let r = f.rect(d.along.0, solid_end, band.0, band.1);
    painter.rect_filled(r, CornerRadius::ZERO, theme.colors.stripe);
    hatch(
        painter,
        r,
        hatch_anchor(f, (d.along.0, solid_end), band, painter.pixels_per_point()),
        Slant::Rising,
        theme.colors.ink4,
    );
    let mut fade = Mesh::default();
    let (from, to) = (theme.colors.stripe, Color32::TRANSPARENT);
    fade.colored_vertex(f.pt(solid_end, band.0), from);
    fade.colored_vertex(f.pt(solid_end, band.1), from);
    fade.colored_vertex(f.pt(d.along.1, band.1), to);
    fade.colored_vertex(f.pt(d.along.1, band.0), to);
    fade.add_triangle(0, 1, 2);
    fade.add_triangle(0, 2, 3);
    painter.add(Shape::mesh(fade));
    let text = format!("{} dropped", d.items);
    let galley = painter.layout_no_wrap(text, theme.tick_font(), theme.colors.ink3);
    let room = match f.o {
        Orientation::Horizontal => r.width(),
        Orientation::Vertical => r.height(),
    };
    if galley.size().x + 2.0 * DROPPED_TEXT_INSET_PX <= room && galley.size().y <= r.height().min(r.width()) {
        let at = r.center() - galley.size() / 2.0;
        painter.rect_filled(Rect::from_min_size(at, galley.size()), CornerRadius::ZERO, theme.colors.stripe);
        painter.galley(at, galley, theme.colors.ink3);
    }
}

/// The length over which a dropped stretch's open end fades out, in points.
pub(crate) const DROPPED_OPEN_END_PX: f32 = 8.0;

/// Room kept on each side of a dropped stretch's text, in points.
const DROPPED_TEXT_INSET_PX: f32 = 4.0;

fn diamond(painter: &Painter, f: &Frame, theme: &Theme, m: &Mark, half: f32, band: (f32, f32)) {
    let (fg, _) = colours(&theme.colors, m);
    // centred on the whole diamond: one the lane's edge cuts is drawn cut
    let c = f.pt(f64::midpoint(m.reach.0, m.reach.1), f32::midpoint(band.0, band.1));
    let pts = vec![
        c + egui::vec2(0.0, -half),
        c + egui::vec2(half, 0.0),
        c + egui::vec2(0.0, half),
        c + egui::vec2(-half, 0.0),
    ];
    painter.add(Shape::convex_polygon(pts, fg, Stroke::new(theme.sizes.hairline_px, fg)));
}

fn span(painter: &Painter, f: &Frame, theme: &Theme, m: &Mark, band: (f32, f32)) {
    let (fg, bg) = colours(&theme.colors, m);
    let fill = if m.severity == Severity::Error { fg } else { bg };
    let r = f.rect(m.along0, m.along1, band.0, band.1);
    let radius = CornerRadius::same(theme.sizes.corner_px as u8);
    painter.rect(r, radius, fill, Stroke::new(theme.sizes.hairline_px, fg), StrokeKind::Inside);
    if m.severity == Severity::Warning {
        painter.rect_filled(f.rect(m.along0, m.along1, band.0, band.0 + WARN_STRIP_PX), CornerRadius::ZERO, theme.colors.warn);
    }
}

/// The part of the band from its foot reaching `share` of it: the bottom with time across, the left with time down.
fn from_foot(f: &Frame, along0: f64, along1: f64, band: (f32, f32), share: f32) -> Rect {
    let h = (band.1 - band.0) * share;
    match f.o {
        Orientation::Horizontal => f.rect(along0, along1, band.1 - h, band.1),
        Orientation::Vertical => f.rect(along0, along1, band.0, band.0 + h),
    }
}

fn group(painter: &Painter, f: &Frame, theme: &Theme, m: &Mark, (g, bins): (&GroupMark, &[f64]), band: (f32, f32)) {
    let (fg, bg) = colours(&theme.colors, m);
    let r = f.rect(m.along0, m.along1, band.0, band.1);
    // a hatch keeps its phase with the whole group, so it moves with the group while the lane's edge cuts it
    let anchor = hatch_anchor(f, m.reach, band, painter.pixels_per_point());
    let line = Stroke::new(theme.sizes.hairline_px, fg);
    match g.shape {
        GroupShape::Solid => {
            painter.rect_filled(from_foot(f, m.along0, m.along1, band, g.level as f32), CornerRadius::ZERO, fg);
        }
        GroupShape::Histogram => histogram(painter, f, (fg, bg), m, (g, bins), band),
        GroupShape::Block => {
            painter.rect_filled(r, theme.sizes.corner_small_px, fg.gamma_multiply(g.level as f32 * BLOCK_ALPHA_MAX));
            painter.rect_stroke(r, theme.sizes.corner_small_px, line, StrokeKind::Inside);
        }
        GroupShape::Hatched => {
            painter.rect_filled(r, theme.sizes.corner_small_px, bg);
            hatch(painter, r, anchor, Slant::Rising, fg);
            painter.rect_stroke(r, theme.sizes.corner_small_px, line, StrokeKind::Inside);
        }
    }
    if m.severity == Severity::Warning {
        painter.rect_filled(f.rect(m.along0, m.along1, band.0, band.0 + WARN_STRIP_PX), CornerRadius::ZERO, theme.colors.warn);
    }
    if g.over {
        over(painter, f, fg, m, band);
    }
    // items whose flags were not read may hold errors, and chunks no read checked may not hold what the tree says:
    // hatched as unknown, as the lane past its read bound is, across the slant of a hatched group's own hatch
    if m.checked() != Checked::Read {
        hatch(painter, r, anchor, Slant::Falling, theme.colors.ink4);
        painter.rect_stroke(
            r,
            theme.sizes.corner_small_px,
            Stroke::new(theme.sizes.hairline_px, theme.colors.ink4),
            StrokeKind::Inside,
        );
    }
}

/// A density histogram: a bar per [BIN_PX] from the band's foot, its height the log of the bin's count, over a
/// faint fill, with the group's extent marked on its foot and at both ends.
fn histogram(painter: &Painter, f: &Frame, (fg, bg): (Color32, Color32), m: &Mark, (g, bins): (&GroupMark, &[f64]), band: (f32, f32)) {
    painter.rect_filled(
        f.rect(m.along0, m.along1, band.0, band.1),
        CornerRadius::ZERO,
        bg.gamma_multiply(HISTOGRAM_FILL_ALPHA),
    );
    let alpha = if m.severity == Severity::Error {
        ERROR_BAR_ALPHA
    } else {
        BAR_ALPHA
    };
    let bar = fg.gamma_multiply(alpha);
    // bars on the scale's grid of time, held to the glyph
    let mut at = g.bins_from;
    for share in bins {
        let (a0, a1) = (at.max(m.along0), (at + BIN_PX - BIN_GAP_PX).min(m.along1));
        if *share > 0.0 && a1 > a0 {
            painter.rect_filled(from_foot(f, a0, a1, band, *share as f32), CornerRadius::ZERO, bar);
        }
        at += BIN_PX;
    }
    let stroke = Stroke::new(HISTOGRAM_LINE_PX, fg);
    let foot = from_foot(f, m.along0, m.along1, band, 1.0);
    let ends = from_foot(f, m.along0, m.along1, band, END_TICK_SHARE);
    let (a, b) = match f.o {
        Orientation::Horizontal => (
            (foot.left_bottom(), foot.right_bottom()),
            [(ends.left_top(), ends.left_bottom()), (ends.right_top(), ends.right_bottom())],
        ),
        Orientation::Vertical => (
            (foot.left_top(), foot.left_bottom()),
            [(ends.left_top(), ends.right_top()), (ends.left_bottom(), ends.right_bottom())],
        ),
    };
    painter.line_segment([a.0, a.1], stroke);
    // an end tick where the group ends, none where the lane's edge cuts it
    let [start, end] = b;
    for ((p, q), whole) in [(start, m.reach.0 >= m.along0), (end, m.reach.1 <= m.along1)] {
        if whole {
            painter.line_segment([p, q], stroke);
        }
    }
}

/// Where along the axis the chevron of `m` sits: the middle of the whole glyph, so a pan never moves it against the
/// group, held to the part of the glyph the lane shows.
pub(crate) fn over_at(m: &Mark) -> f64 {
    f64::midpoint(m.reach.0, m.reach.1).clamp(m.along0, m.along1)
}

/// A chevron past the band's top over a group whose count is past its scale's full count, drawn full height.
fn over(painter: &Painter, f: &Frame, fg: Color32, m: &Mark, band: (f32, f32)) {
    let mid = over_at(m);
    let (base, tip) = match f.o {
        Orientation::Horizontal => (band.0 - 1.0, band.0 - 1.0 - OVER_HIGH_PX),
        Orientation::Vertical => (band.1 + 1.0, band.1 + 1.0 + OVER_HIGH_PX),
    };
    let side = f64::from(OVER_HALF_PX);
    let pts = [f.pt(mid - side, base), f.pt(mid, tip), f.pt(mid + side, base)];
    painter.add(Shape::line(pts.to_vec(), Stroke::new(HISTOGRAM_LINE_PX, fg)));
}

/// Which way a hatch's lines lean.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Slant {
    /// Up to the right: a hatched group's own glyph.
    Rising,
    /// Down to the right: unknown, unread or past the read bound, so it crosses a hatched group's lines.
    Falling,
}

impl Slant {
    /// How much `y` adds to `x` along a line's normal: lines are where `x + k y` is constant.
    fn k(self) -> f32 {
        match self {
            Self::Rising => 1.0,
            Self::Falling => -1.0,
        }
    }
}

/// A hatch's line spacing in pixels at `ppp` pixels a point.
fn hatch_step(ppp: f32) -> f32 {
    (HATCH_STEP_PX * ppp).round().max(1.0)
}

/// Where a hatch over the glyph reaching `reach` along and `band` across takes its phase: the whole glyph's corner at
/// the foot of its start (the bottom left on screen), moved along by whole periods of the hatch to within one period
/// of the window's start, so a glyph far outside the window keeps exact points.
fn hatch_anchor(f: &Frame, reach: (f64, f64), band: (f32, f32), ppp: f32) -> Pos2 {
    let period = f64::from(hatch_step(ppp) / ppp);
    match f.o {
        Orientation::Horizontal => f.pt(reach.0.rem_euclid(period), band.1),
        Orientation::Vertical => f.pt(reach.1.rem_euclid(period), band.0),
    }
}

/// Lines at 45 degrees every [HATCH_STEP_PX] across `shown`, in phase with `anchor`, drawn so that every renderer
/// covers the same pixels.
///
/// Each line is a band of whole pixels, one pixel per pixel row for each point of width, filled as a mesh with no
/// feathering. Its edges keep half a pixel clear of every pixel centre and the bands are cut to `shown` rounded to
/// pixels, so no centre lies on an edge: a GPU and a software rasteriser cannot round a pixel differently, where an
/// anti-aliased line under a scissor can. The bands' phase comes from `anchor` alone, so a hatch moves with its glyph
/// whatever part of it is shown.
fn hatch(painter: &Painter, shown: Rect, anchor: Pos2, slant: Slant, colour: Color32) {
    let ppp = painter.pixels_per_point();
    let clip = shown.intersect(painter.clip_rect());
    let (x0, y0) = ((clip.left() * ppp).round(), (clip.top() * ppp).round());
    let (x1, y1) = ((clip.right() * ppp).round(), (clip.bottom() * ppp).round());
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    let k = slant.k();
    let step = hatch_step(ppp);
    let width = ppp.round().max(1.0);
    let corners = [Pos2::new(x0, y0), Pos2::new(x1, y0), Pos2::new(x1, y1), Pos2::new(x0, y1)];
    let at = |p: &Pos2| p.x + k * p.y;
    let lo = corners.iter().map(at).fold(f32::INFINITY, f32::min);
    let hi = corners.iter().map(at).fold(f32::NEG_INFINITY, f32::max);
    // a band holds the pixels whose centres' x + k y lie between its two edges, half a pixel off whole values
    let phase = (anchor.x * ppp).round() + k * (anchor.y * ppp).round();
    let mut edge = phase - 0.5 - ((phase - lo) / step).ceil() * step;
    let mut mesh = Mesh::default();
    while edge < hi {
        let band = cut_band(&corners, k, edge, edge + width);
        if band.len() >= 3 {
            let first = mesh.vertices.len() as u32;
            for p in &band {
                mesh.colored_vertex(Pos2::new(p.x / ppp, p.y / ppp), colour);
            }
            for i in 1..band.len() as u32 - 1 {
                mesh.add_triangle(first, first + i, first + i + 1);
            }
        }
        edge += step;
    }
    painter.add(Shape::mesh(mesh));
}

/// The part of the convex polygon `pts` where `lo <= x + k y <= hi`.
fn cut_band(pts: &[Pos2], k: f32, lo: f32, hi: f32) -> Vec<Pos2> {
    let keep = |pts: &[Pos2], side: &dyn Fn(Pos2) -> f32| {
        let mut out = Vec::with_capacity(pts.len() + 2);
        for (&a, &b) in pts.iter().zip(pts.iter().cycle().skip(1)) {
            let (sa, sb) = (side(a), side(b));
            if sa >= 0.0 {
                out.push(a);
            }
            if (sa >= 0.0) != (sb >= 0.0) {
                out.push(a + (b - a) * (sa / (sa - sb)));
            }
        }
        out
    };
    let low = keep(pts, &|p| p.x + k * p.y - lo);
    keep(&low, &|p| hi - p.x - k * p.y)
}

/// Paints `l`; the cut where the lane's edge cuts it.
fn label(painter: &Painter, f: &Frame, theme: &Theme, l: &Label, text: &str) -> Option<Cut> {
    let c = &theme.colors;
    let colour = match (l.severity, l.kind, l.inside) {
        (Severity::Error, LabelKind::Item, true) => c.on_accent,
        (Severity::Error, ..) => c.error,
        (_, LabelKind::Count, _) | (_, LabelKind::Item, true) => c.ink,
        (_, LabelKind::Item, false) => c.ink2,
    };
    let r = f.rect(l.along0, l.along1, l.across0 as f32, l.across1 as f32);
    // a count over its bars, and an error's label over the glyphs it passes, read on a backing
    let over = (l.inside && l.kind == LabelKind::Count) || (l.severity == Severity::Error && !l.inside);
    if l.backed || over {
        painter.rect_filled(r.expand(BACKING_PAD_PX), theme.sizes.corner_px, c.bg.gamma_multiply(BACKING_ALPHA));
    }
    // drawn from its anchor, cut by its box where the lane's edge cuts it
    let whole = f.rect(l.reach.0, l.reach.1, l.across0 as f32, l.across1 as f32);
    let p = painter.with_clip_rect(r.expand(BACKING_PAD_PX).intersect(painter.clip_rect()));
    p.text(whole.left_center(), Align2::LEFT_CENTER, text, theme.label_font(), colour);
    (l.reach.0 < l.along0 || l.reach.1 > l.along1).then(|| Cut { rect: r, shown: text.to_owned(), full: text.to_owned() })
}

#[cfg(test)]
#[expect(clippy::indexing_slicing, reason = "tests index what they built")]
mod tests {
    use eventfull_time::Tick;
    use eventfull_view::events::{Glyph, Mark, Severity};

    use egui::epaint::Primitive;
    use egui::{Color32, Pos2, Rect, pos2};

    use super::{Slant, hatch, hatch_anchor, over_at};
    use crate::frame::Frame;
    use eventfull_view::Orientation;

    fn mark(reach: (f64, f64), len: f64) -> Mark {
        Mark {
            along0: reach.0.clamp(0.0, len),
            along1: reach.1.clamp(0.0, len),
            reach,
            start: Tick(0),
            end: Tick(1),
            ordinals: 0..20_000,
            count: 20_000,
            flags: 0,
            flags_known: true,
            unread: 0,
            severity: Severity::Normal,
            category: None,
            glyph: Glyph::Span,
        }
    }

    /// A group the lane's edge cuts keeps its chevron at the middle of the whole group while a pan moves it, and the
    /// chevron stays on the part the lane shows.
    #[test]
    fn the_chevron_moves_with_its_group() {
        for d in 0..40 {
            let shift = f64::from(d) * 0.5;
            let m = mark((-30.0 - shift, 90.0 - shift), 400.0);
            assert_eq!(over_at(&m), 30.0 - shift, "{m:?}");
        }
        let gone = mark((-200.0, 20.0), 400.0);
        assert_eq!(over_at(&gone), 0.0, "held to the lane: {gone:?}");
    }

    const INK: Color32 = Color32::from_rgb(200, 120, 40);

    /// The triangles a hatch of `r` under the clip `clip` comes to at `ppp` pixels a point, in pixels.
    fn hatched(r: Rect, clip: Rect, slant: Slant, ppp: f32) -> Vec<[Pos2; 3]> {
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(ppp);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            hatch(
                &ui.ctx().layer_painter(egui::LayerId::background()).with_clip_rect(clip),
                r,
                r.left_bottom(),
                slant,
                INK,
            );
        });
        out.textures_delta.clear();
        assert_eq!(out.pixels_per_point, ppp, "drawn at the scale asked");
        let mut tris = Vec::new();
        for c in ctx.tessellate(out.shapes, ppp) {
            let Primitive::Mesh(m) = c.primitive else {
                panic!("a hatch is a mesh")
            };
            for v in &m.vertices {
                assert_eq!(v.color, INK, "{r:?} at {ppp}: no vertex fades, so no pixel takes a share of the colour");
            }
            let at = |i: u32| m.vertices[i as usize].pos * ppp;
            tris.extend(m.indices.as_chunks::<3>().0.iter().map(|t| t.map(at)));
        }
        tris
    }

    fn inside(t: &[Pos2; 3], p: Pos2) -> bool {
        let side = |a: Pos2, b: Pos2| (b.x - a.x) * (p.y - a.y) - (b.y - a.y) * (p.x - a.x);
        let s = [side(t[0], t[1]), side(t[1], t[2]), side(t[2], t[0])];
        s.iter().all(|&v| v >= 0.0) || s.iter().all(|&v| v <= 0.0)
    }

    /// A hatch covers the same pixels on every renderer: each pixel centre is clear of its edges by more than any
    /// renderer's rounding, every part lies in the rect rounded to pixels (a scissor cuts nothing off), and no part
    /// is feathered. Rects and clips at fractions of a pixel, at three scales.
    #[test]
    fn a_hatch_covers_whole_pixels() {
        let clear = 0.2;
        for ppp in [1.0, 1.5, 2.0] {
            for k in 0..12 {
                let f = k as f32 * 0.37;
                let r = Rect::from_min_max(pos2(10.3 + f, 4.6 + f * 0.5), pos2(31.7 + f * 3.0, 22.2 + f));
                let clip = Rect::from_min_max(pos2(0.0, 0.0), pos2(26.45 + f * 2.0, 40.0));
                let slant = if k % 2 == 0 { Slant::Rising } else { Slant::Falling };
                let tris = hatched(r, clip, slant, ppp);
                assert!(!tris.is_empty(), "{r:?} at {ppp}: hatched");
                let room = r.intersect(clip);
                let (x0, y0) = ((room.left() * ppp).round(), (room.top() * ppp).round());
                let (x1, y1) = ((room.right() * ppp).round(), (room.bottom() * ppp).round());
                for p in tris.iter().flatten() {
                    assert!(p.x >= x0 - 1e-3 && p.x <= x1 + 1e-3, "{r:?} at {ppp}: {p:?} in the rect across");
                    assert!(p.y >= y0 - 1e-3 && p.y <= y1 + 1e-3, "{r:?} at {ppp}: {p:?} in the rect down");
                }
                let mut covered = 0;
                for j in (y0 as i32 - 2)..(y1 as i32 + 2) {
                    for i in (x0 as i32 - 2)..(x1 as i32 + 2) {
                        let c = pos2(i as f32 + 0.5, j as f32 + 0.5);
                        let near = [(-clear, -clear), (clear, -clear), (-clear, clear), (clear, clear), (0.0, 0.0)]
                            .map(|(dx, dy)| tris.iter().any(|t| inside(t, c + egui::vec2(dx, dy))));
                        assert!(near.iter().all(|&n| n == near[4]), "{r:?} at {ppp}: pixel {i},{j} is on an edge");
                        covered += usize::from(near[4]);
                    }
                }
                assert!(covered > 0, "{r:?} at {ppp}: some pixels hatched");
            }
        }
    }

    /// The pixels of `shown` a hatch in phase with `anchor` covers, by pixel centre.
    fn covered(shown: Rect, anchor: Pos2, ppp: f32) -> std::collections::HashSet<(i32, i32)> {
        let clip = Rect::from_min_max(pos2(0.0, 0.0), pos2(1000.0, 1000.0));
        let ctx = egui::Context::default();
        ctx.set_pixels_per_point(ppp);
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
            hatch(
                &ui.ctx().layer_painter(egui::LayerId::background()).with_clip_rect(clip),
                shown,
                anchor,
                Slant::Rising,
                INK,
            );
        });
        out.textures_delta.clear();
        let mut tris: Vec<[Pos2; 3]> = Vec::new();
        for c in ctx.tessellate(out.shapes, ppp) {
            let Primitive::Mesh(m) = c.primitive else {
                panic!("a hatch is a mesh")
            };
            let at = |i: u32| m.vertices[i as usize].pos * ppp;
            tris.extend(m.indices.as_chunks::<3>().0.iter().map(|t| t.map(at)));
        }
        let (x0, y0) = ((shown.left() * ppp) as i32, (shown.top() * ppp) as i32);
        let (x1, y1) = ((shown.right() * ppp) as i32 + 1, (shown.bottom() * ppp) as i32 + 1);
        (y0..y1)
            .flat_map(|j| (x0..x1).map(move |i| (i, j)))
            .filter(|&(i, j)| tris.iter().any(|t| inside(t, pos2(i as f32 + 0.5, j as f32 + 0.5))))
            .collect()
    }

    /// A pan of 1 point moves a glyph's hatch with the glyph, whole in view or cut by either end of the lane, in both
    /// orientations at 1 and 2 pixels a point: compared over the part shown both before and after.
    #[test]
    fn a_hatch_moves_with_its_glyph() {
        let band = (4.0, 30.0);
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            let body = match o {
                Orientation::Horizontal => Rect::from_min_max(pos2(20.0, 10.0), pos2(420.0, 50.0)),
                Orientation::Vertical => Rect::from_min_max(pos2(20.0, 10.0), pos2(60.0, 410.0)),
            };
            let f = Frame { rect: body, o, k: 1.0 };
            for ppp in [1.0f32, 2.0] {
                for (what, reach0) in [("whole", 100.0), ("cut at the start", -30.0), ("cut at the end", f.len() - 50.0)] {
                    let at = |d: f64| {
                        let reach = (reach0 + d, reach0 + 80.0 + d);
                        let shown = f.rect(reach.0.max(0.0), reach.1.min(f.len()), band.0, band.1);
                        (shown, covered(shown, hatch_anchor(&f, reach, band, ppp), ppp))
                    };
                    let (mut was, mut prev) = at(0.0);
                    for d in 1..4 {
                        let (shown, now) = at(f64::from(d));
                        let both = was.intersect(shown).shrink(2.0);
                        let shift = ppp as i32;
                        let back = |(i, j): (i32, i32)| match o {
                            Orientation::Horizontal => (i - shift, j),
                            Orientation::Vertical => (i, j - shift),
                        };
                        let (x0, y0) = ((both.left() * ppp) as i32, (both.top() * ppp) as i32);
                        let (x1, y1) = ((both.right() * ppp) as i32, (both.bottom() * ppp) as i32);
                        assert!(x1 > x0 && y1 > y0, "{o:?} at {ppp}, {what}: shown before and after");
                        for j in y0..y1 {
                            for i in x0..x1 {
                                assert_eq!(
                                    now.contains(&(i, j)),
                                    prev.contains(&back((i, j))),
                                    "{o:?} at {ppp}, {what}, pan {d}: pixel {i},{j} moves with the glyph"
                                );
                            }
                        }
                        (was, prev) = (shown, now);
                    }
                }
            }
        }
    }
}
