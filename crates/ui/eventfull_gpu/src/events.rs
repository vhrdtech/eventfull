//! An event lane's glyphs (E3, frame 2) into the batch, with time across or down: diamonds for lone items, rects
//! for spans, a group's bar, block, hatch or density histogram, a state's band (TL-46), the hatch past the read bound,
//! a dropped stretch and the track's holes (TL-230).
//! Glyphs turn with the axis: a diamond stays a diamond, a bar runs along time.

use egui::{Color32, Rect, Stroke};
use eventfull_timeline::events::{dropped_solid_end, over_at};
use eventfull_timeline::filter::not_judged_line;
use eventfull_timeline::frame::Frame;
use eventfull_timeline::series::layer_colour;
use eventfull_timeline::surface::{Layer, Spotlight, dimmed, highlighted};
use eventfull_timeline::theme::{CATEGORIES, Colors, Theme, VerdictThemes};
use eventfull_view::colour::LaneColour;
use eventfull_view::events::{EventLane, Glyph, GroupMark, GroupShape, Mark, Severity};
use eventfull_view::filter::{Shading, Verdict};
use eventfull_view::gone::GoneOverview;
use eventfull_view::holes::HoleMark;
use eventfull_view::{DroppedMark, Highlight, Orientation};
use ve_gpu::Batch;

use crate::draw::{self, Slant, fill, hatch, hatch_anchor, hole_hatch, line, rect};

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
/// The warning strip on a glyph's top edge, in points.
const WARN_STRIP_PX: f32 = 2.0;
/// The stroke of a histogram's foot and ends, in points.
const HISTOGRAM_LINE_PX: f32 = 1.0;
/// Half the width of the chevron over a group whose count is past its scale's full count, in points.
const OVER_HALF_PX: f32 = 3.0;
/// Its height, in points, from just past the band's top.
const OVER_HIGH_PX: f32 = 3.0;

/// Opacity of the fill of a mark drawn in its lane's colour (TL-161).
const OWN_FILL_ALPHA: f32 = 0.18;

/// The stroke and fill of `m`, of a lane drawn in `colour` (TL-161): marks with no category of their own take it, and
/// a state takes the colour of its value's category in it ([LaneColour::value]).
fn colours(c: &Colors, m: &Mark, colour: Option<LaneColour>) -> (Color32, Color32) {
    let own = |l: LaneColour| {
        let o = c.lane(l);
        (o, o.gamma_multiply(OWN_FILL_ALPHA))
    };
    match (m.severity, m.category, colour) {
        (Severity::Error, _, _) => (c.error, c.error_bg),
        (_, None, Some(l)) => own(l),
        (_, None, None) => (c.ink2, c.stripe),
        (Severity::Warning, Some(_), _) => (c.warn, c.warn_bg),
        (Severity::Normal, Some(k), Some(l)) if matches!(m.glyph, Glyph::State { .. }) => own(l.value(k)),
        (Severity::Normal, Some(k), _) => {
            let k = usize::from(k) % CATEGORIES;
            (c.cat.get(k).copied().unwrap_or(c.ink2), c.cat_bg.get(k).copied().unwrap_or(c.stripe))
        }
    }
}

/// What marks items of an event lane: the item lit, the items highlighted in every linked view, the lane's filter.
pub(crate) type Marked<'a> = (Option<Spotlight>, Option<&'a Highlight>, Option<&'a Shading>);

/// Draws `lane`'s glyphs over `f`'s body: the dropped stretch, the normal marks, the hatch past the read bound, then
/// the errors over it, as past the read bound only errors are known. A mark holding an item of `highlight` is outlined
/// in the accent (AX-2). With a `focus`, a veil of the background dims the lane outside the focused mark. A lane in a colour of its own draws its marks without a category in it (TL-161). A
/// lane in rows (TL-199) draws every other row on a stripe, each mark in its own band. What the lane's filter leaves
/// out is dimmed (TL-387), outline and veil the same as without one.
pub(crate) fn draw(
    b: &mut Batch,
    f: &Frame,
    theme: &Theme,
    (lane, (focus, highlight, filter), colour): (&EventLane, Marked<'_>, Option<LaneColour>),
    ppp: f32,
) {
    let band = (lane.band.0 as f32, lane.band.1 as f32);
    let (normal, errors) = lane.marks.split_at(lane.errors_from.min(lane.marks.len()));
    let of_lane = colour.map_or(theme.colors.ink2, |l| theme.colors.lane(l));
    let mut bars = |b: &mut Batch| gone_bars(b, f, of_lane, &lane.gone, (band, ppp));
    let left: Option<&mut dyn FnMut(&mut Batch)> = if lane.gone.is_empty() { None } else { Some(&mut bars) };
    holes(b, f, theme, &lane.holes, left, ppp);
    if let Some(d) = &lane.dropped {
        dropped(b, f, theme, d, ppp);
    }
    for r in lane.rows.iter().skip(1).step_by(2) {
        fill(
            b,
            f.rect(0.0, f.len(), r.across.0 as f32, r.across.1 as f32),
            0.0,
            theme.colors.stripe.gamma_multiply(ROW_STRIPE_ALPHA),
        );
    }
    let by = filter.map(|shading| Dimmed { shading, themes: VerdictThemes::new(theme) });
    let paint = |b: &mut Batch, i: usize, m: &Mark| {
        let band = (m.band.0 as f32, m.band.1 as f32);
        let verdict = by.as_ref().map_or(Verdict::Match, |d| d.shading.mark(i));
        let of = by.as_ref().and_then(|d| d.themes.of(verdict)).unwrap_or(theme);
        mark(b, (f, ppp), (of, colour), (lane, m), band, by.as_ref().map(|d| (d, theme)));
        if verdict == Verdict::NotJudged {
            not_judged(b, f, theme, drawn(f, theme, m).along, band);
        }
    };
    for (i, m) in normal.iter().enumerate() {
        paint(b, i, m);
    }
    if let Some(at) = lane.truncated_at {
        let r = f.rect(at, f.len(), band.0, band.1);
        fill(b, r, 0.0, theme.colors.stripe);
        hatch(b, r, hatch_anchor(f, (at, f.len()), band, ppp), Slant::Falling, theme.colors.ink4, ppp);
    }
    for (i, m) in errors.iter().enumerate() {
        paint(b, normal.len() + i, m);
    }
    if highlight.is_some() {
        outline(b, f, theme, lane, highlight);
    }
    if focus.is_some() {
        veil(b, f, theme, lane, focus);
    }
}

/// A lane's filter with the colours of each of its verdicts.
struct Dimmed<'a> {
    shading: &'a Shading,
    themes: VerdictThemes,
}

/// The dashed line along the foot of what is not judged yet: the stretch `along` of `band` across.
pub(crate) fn not_judged(b: &mut Batch, f: &Frame, theme: &Theme, along: (f64, f64), band: (f32, f32)) {
    let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink3);
    draw::dashed(b, not_judged_line(f, along, band), stroke);
}

/// The veil over `lane` outside what `focus` lights, across the whole lane: the stretches before and after the lit
/// glyphs and, between them, the parts of the lane beside them across. No mark lit, no veil: the item under the
/// pointer is not in this lane's list.
fn veil(b: &mut Batch, f: &Frame, theme: &Theme, lane: &EventLane, focus: Option<Spotlight>) {
    let Some((focus, lit)) = focus.zip(lit(f, theme, lane, focus)) else {
        return;
    };
    let colour = theme.colors.bg.gamma_multiply(focus.dim_alpha());
    for r in lit.around(f) {
        fill(b, r, 0.0, colour);
    }
    if let Some(torch) = focus.torch {
        let colour = theme.colors.bg.gamma_multiply(focus.torch_dim_alpha());
        for r in lit.beside(f, torch).into_iter().flatten() {
            fill(b, r, 0.0, colour);
        }
    }
}

/// The accent's outline around each mark of `lane` holding an item of `highlight`, as the mark is drawn: one search of
/// the highlight per mark, so a lane of any length outlines in time bounded by its marks.
fn outline(b: &mut Batch, f: &Frame, theme: &Theme, lane: &EventLane, highlight: Option<&Highlight>) {
    let stroke = Stroke::new(theme.sizes.emphasis_px, theme.colors.accent);
    let pad = theme.sizes.emphasis_px;
    for m in lane.marks.iter().filter(|m| highlighted(highlight, &m.ordinals)) {
        let lit = drawn(f, theme, m);
        let r = f.rect(lit.along.0 - f64::from(pad), lit.along.1 + f64::from(pad), lit.across.0 - pad, lit.across.1 + pad);
        rect(b, r, 0.0, Color32::TRANSPARENT, stroke);
    }
}

/// What a focus leaves unveiled in a lane, in points from the lane's start and its edge: along from and to, across
/// from and to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Lit {
    pub(crate) along: (f64, f64),
    pub(crate) across: (f32, f32),
}

impl Lit {
    /// The smallest stretch holding both.
    fn hull(self, other: Self) -> Self {
        Self {
            along: (self.along.0.min(other.along.0), self.along.1.max(other.along.1)),
            across: (self.across.0.min(other.across.0), self.across.1.max(other.across.1)),
        }
    }

    /// The rects of `f` it holds before and after the stretch `torch` along, held to the lane.
    fn beside(self, f: &Frame, torch: (f64, f64)) -> [Option<Rect>; 2] {
        let (a0, a1) = (self.along.0.max(0.0), self.along.1.min(f.len()));
        let (c0, c1) = (self.across.0.max(0.0), self.across.1.min(f.thick()));
        let part = |from: f64, to: f64| (to > from && c1 > c0).then(|| f.rect(from, to, c0, c1));
        [part(a0, torch.0.min(a1)), part(torch.1.max(a0), a1)]
    }

    /// The rects of `f` around it, held to the lane: before and after it the whole way across, beside it across.
    fn around(self, f: &Frame) -> impl Iterator<Item = Rect> {
        let (len, thick) = (f.len(), f.thick());
        let (a0, a1) = (self.along.0.max(0.0), self.along.1.min(len));
        let (c0, c1) = (self.across.0.max(0.0), self.across.1.min(thick));
        [
            (a0 > 0.0).then(|| f.rect(0.0, a0, 0.0, thick)),
            (a1 < len).then(|| f.rect(a1, len, 0.0, thick)),
            (c0 > 0.0 && a1 > a0).then(|| f.rect(a0, a1, 0.0, c0)),
            (c1 < thick && a1 > a0).then(|| f.rect(a0, a1, c1, thick)),
        ]
        .into_iter()
        .flatten()
    }
}

/// The hull of the glyphs `focus` lights in `lane`, as drawn: an item picked alone is its own glyph exactly, the beam
/// every glyph it lights and what lies between them. None when it lights nothing.
pub(crate) fn lit(f: &Frame, theme: &Theme, lane: &EventLane, focus: Option<Spotlight>) -> Option<Lit> {
    focus?;
    lane.marks
        .iter()
        .filter(|m| !dimmed(focus, &m.ordinals))
        .map(|m| drawn(f, theme, m))
        .reduce(Lit::hull)
}

/// Where `m`'s glyph is drawn: its band along its stretch, an instant's diamond with its stroke, a state its least
/// length, a group's chevron past the band.
fn drawn(f: &Frame, theme: &Theme, m: &Mark) -> Lit {
    let band = (m.band.0 as f32, m.band.1 as f32);
    let plain = Lit { along: (m.along0, m.along1), across: band };
    match &m.glyph {
        Glyph::Instant { half_px } => {
            // the diamond's stroke is centred on its edge and reaches past its corners
            let half = *half_px as f32 + theme.sizes.hairline_px;
            let (along, across) = (f64::midpoint(m.reach.0, m.reach.1), f32::midpoint(band.0, band.1));
            Lit {
                along: (along - f64::from(half), along + f64::from(half)),
                across: (across - half, across + half),
            }
            .hull(plain)
        }
        Glyph::State { mixed } => Lit {
            along: (m.along0, m.along1.max(m.along0 + if *mixed { STATE_MIXED_MIN_PX } else { STATE_MIN_PX })),
            across: band,
        },
        Glyph::Group(g) if g.over => {
            let (mid, side) = (over_at(m), f64::from(OVER_HALF_PX));
            let reach = 1.0 + OVER_HIGH_PX + HISTOGRAM_LINE_PX;
            let across = match f.o {
                Orientation::Horizontal => (band.0 - reach, band.1),
                Orientation::Vertical => (band.0, band.1 + reach),
            };
            plain.hull(Lit { along: (mid - side, mid + side), across })
        }
        Glyph::Span | Glyph::Group(_) => plain,
    }
}

/// Opacity of the stripe under every other row of a lane in rows.
const ROW_STRIPE_ALPHA: f32 = 0.6;

/// Opacity of an event layer's bands over a series, and of its errors' bands.
const LAYER_BAND_ALPHA: f32 = 0.22;
const LAYER_ERROR_BAND_ALPHA: f32 = 0.4;
/// The least width of an event layer's band, in points: an instant still shows.
const LAYER_BAND_MIN_PX: f64 = 1.0;

/// Draws `lane`'s marks as bands across the whole of `f`'s body in the first colour of `layer`: an event track drawn
/// as a layer over a series (TRK-18), a limits track over its signal. Errors are bands of the error colour; the
/// stretch past the read bound is the stripe.
pub(crate) fn bands(b: &mut Batch, f: &Frame, theme: &Theme, lane: &EventLane, (layer, filter): (Layer, Option<&Shading>)) {
    let c = &theme.colors;
    let themes = filter.map(|f| (f, VerdictThemes::new(theme)));
    let normal = layer_colour(theme, layer, 0, &[]);
    let thick = f.thick();
    for (i, m) in lane.marks.iter().enumerate() {
        let of = themes.as_ref().and_then(|(f, t)| t.of(f.mark(i)));
        let (c, normal) = of.map_or((c, normal), |t| (&t.colors, layer_colour(t, layer, 0, &[])));
        let (along0, along1) = (m.along0, m.along1.max(m.along0 + LAYER_BAND_MIN_PX));
        let fill_colour = match m.severity {
            Severity::Error => c.error.gamma_multiply(LAYER_ERROR_BAND_ALPHA),
            Severity::Warning => c.warn.gamma_multiply(LAYER_BAND_ALPHA),
            Severity::Normal => normal.gamma_multiply(LAYER_BAND_ALPHA),
        };
        fill(b, f.rect(along0, along1, 0.0, thick), 0.0, fill_colour);
    }
    if let Some(at) = lane.truncated_at {
        fill(b, f.rect(at, f.len(), 0.0, thick), 0.0, c.stripe);
    }
}

/// Each of `holes` across the whole lane in its kind's look (TL-230): its fill, its hatch, a hairline at each end. What is
/// `left` of the data that went lies between a hole's fill and its hatch.
pub(crate) fn holes(b: &mut Batch, f: &Frame, theme: &Theme, holes: &[HoleMark], left: Option<&mut dyn FnMut(&mut Batch)>, ppp: f32) {
    let Some(left) = left else {
        for m in holes {
            hole_fill(b, f, theme, m);
            hole_lines(b, f, theme, m, ppp);
        }
        return;
    };
    for m in holes {
        hole_fill(b, f, theme, m);
    }
    left(b);
    for m in holes {
        hole_lines(b, f, theme, m, ppp);
    }
}

fn hole_fill(b: &mut Batch, f: &Frame, theme: &Theme, m: &HoleMark) {
    let l = eventfull_timeline::holes::look(&theme.colors, m.kind());
    let (along0, along1) = eventfull_timeline::holes::reach(m);
    if l.fill != Color32::TRANSPARENT {
        fill(b, f.rect(along0, along1, 0.0, f.thick()), 0.0, l.fill);
    }
}

fn hole_lines(b: &mut Batch, f: &Frame, theme: &Theme, m: &HoleMark, ppp: f32) {
    let band = (0.0, f.thick());
    let l = eventfull_timeline::holes::look(&theme.colors, m.kind());
    let (along0, along1) = eventfull_timeline::holes::reach(m);
    if let Some(lines) = l.hatch {
        hole_hatch(b, f, ((along0, along1), band), lines, ppp);
    }
    if let Some(colour) = l.edges {
        let stroke = Stroke::new(theme.sizes.hairline_px, colour);
        for at in [along0, along1] {
            line(b, [f.pt(at, band.0), f.pt(at, band.1)], stroke);
        }
    }
}

/// Opacity of the bars of items that went, against those of items that are there.
const GONE_ALPHA: f32 = 0.4;

/// A pale bar from the foot of `band` for each mark of `gone`, as high as its items' bar was. Bars end on whole pixels: two that
/// share one would show as a seam.
fn gone_bars(b: &mut Batch, f: &Frame, colour: Color32, gone: &GoneOverview, (band, ppp): ((f32, f32), f32)) {
    let ppp = f64::from(ppp);
    let whole = |along: f64| (along * ppp).round() / ppp;
    let mut to = f64::NEG_INFINITY;
    for m in &gone.marks {
        let from = whole(m.along.0).max(to);
        to = whole(m.along.1).max(from);
        if from == to && from > whole(m.along.0) {
            // its pixel is its neighbour's
            continue;
        }
        to = to.max(from + 1.0 / ppp);
        fill(b, from_foot(f, (from, to), band, m.level as f32), 0.0, colour.gamma_multiply(GONE_ALPHA));
    }
}

/// The stretch whose items a run kept in memory dropped, across the whole lane: hatched on the stripe colour, its
/// open end fading out over its last [DROPPED_OPEN_END_PX](eventfull_timeline::events::DROPPED_OPEN_END_PX), unhatched, as the last item dropped may run past it.
pub(crate) fn dropped(b: &mut Batch, f: &Frame, theme: &Theme, d: &DroppedMark, ppp: f32) {
    let band = (0.0, f.thick());
    let solid_end = dropped_solid_end(d);
    let r = f.rect(d.along.0, solid_end, band.0, band.1);
    fill(b, r, 0.0, theme.colors.stripe);
    hatch(b, r, hatch_anchor(f, (d.along.0, solid_end), band, ppp), Slant::Rising, theme.colors.ink4, ppp);
    let fade = f.rect(solid_end, d.along.1, band.0, band.1);
    b.gradient(fade, draw::axis(f.o), theme.colors.stripe, Color32::TRANSPARENT);
}

fn mark(
    b: &mut Batch,
    (f, ppp): (&Frame, f32),
    (theme, own): (&Theme, Option<LaneColour>),
    (lane, m): (&EventLane, &Mark),
    band: (f32, f32),
    filter: Option<(&Dimmed<'_>, &Theme)>,
) {
    let (fg, bg) = colours(&theme.colors, m, own);
    let hair = Stroke::new(theme.sizes.hairline_px, fg);
    match &m.glyph {
        Glyph::Instant { half_px } => {
            // centred on the whole diamond: one the lane's edge cuts is drawn cut
            let c = f.pt(f64::midpoint(m.reach.0, m.reach.1), f32::midpoint(band.0, band.1));
            b.diamond(c, *half_px as f32, fg, hair);
        }
        Glyph::Span => {
            let fill_colour = if m.severity == Severity::Error { fg } else { bg };
            rect(b, f.rect(m.along0, m.along1, band.0, band.1), theme.sizes.corner_px, fill_colour, hair);
            if m.severity == Severity::Warning {
                fill(b, f.rect(m.along0, m.along1, band.0, band.0 + WARN_STRIP_PX), 0.0, theme.colors.warn);
            }
        }
        Glyph::Group(g) => group(b, (f, ppp), (theme, own), m, (g, lane.bins(g)), band, filter),
        Glyph::State { mixed } => state(b, f, theme, (m, *mixed), (fg, bg), band),
    }
}

/// The least length of a state's band, in points: a state shorter than a point still shows.
const STATE_MIN_PX: f64 = 1.0;
/// ... and of a mark for several states within a point, which must stand out from a state's start line.
const STATE_MIXED_MIN_PX: f64 = 2.0;
/// The width of the line where a state starts, in points.
const STATE_EDGE_PX: f32 = 1.5;

/// A state in force: its band in its category's fill with a line in its colour where it starts; several states within
/// a point are one mark in the ink colour.
fn state(b: &mut Batch, f: &Frame, theme: &Theme, (m, mixed): (&Mark, bool), (fg, bg): (Color32, Color32), band: (f32, f32)) {
    let along1 = m.along1.max(m.along0 + if mixed { STATE_MIXED_MIN_PX } else { STATE_MIN_PX });
    let r = f.rect(m.along0, along1, band.0, band.1);
    if mixed {
        fill(b, r, 0.0, theme.colors.ink3);
        return;
    }
    fill(b, r, 0.0, bg);
    // the start, where the lane shows it
    if m.reach.0 >= m.along0 {
        let edge = f.rect(m.along0, m.along0 + f64::from(STATE_EDGE_PX), band.0, band.1);
        fill(b, edge, 0.0, fg);
    }
}

/// The part of the band from its foot reaching `share` of it: the bottom with time across, the left with time down.
fn from_foot(f: &Frame, along: (f64, f64), band: (f32, f32), share: f32) -> Rect {
    let h = (band.1 - band.0) * share;
    match f.o {
        Orientation::Horizontal => f.rect(along.0, along.1, band.1 - h, band.1),
        Orientation::Vertical => f.rect(along.0, along.1, band.0, band.0 + h),
    }
}

fn group(
    b: &mut Batch,
    (f, ppp): (&Frame, f32),
    (theme, own): (&Theme, Option<LaneColour>),
    m: &Mark,
    (g, bins): (&GroupMark, &[f64]),
    band: (f32, f32),
    filter: Option<(&Dimmed<'_>, &Theme)>,
) {
    let (fg, bg) = colours(&theme.colors, m, own);
    let r = f.rect(m.along0, m.along1, band.0, band.1);
    // a hatch keeps its phase with the whole group, so it moves with the group while the lane's edge cuts it
    let anchor = hatch_anchor(f, m.reach, band, ppp);
    let corner = theme.sizes.corner_small_px;
    let hair = Stroke::new(theme.sizes.hairline_px, fg);
    match g.shape {
        GroupShape::Solid => fill(b, from_foot(f, (m.along0, m.along1), band, g.level as f32), 0.0, fg),
        GroupShape::Histogram => {
            // each bar by its own items; the colours of a lane without a filter are the group's
            let bars = filter.map(|(d, _)| d.shading.bars(&g.bins)).unwrap_or_default();
            let of = |i: usize| {
                let (Some((d, plain)), Some(v)) = (filter, bars.get(i)) else {
                    return fg;
                };
                colours(&d.themes.of(*v).unwrap_or(plain).colors, m, own).0
            };
            histogram(b, f, (fg, bg, &of), m, (g, bins), band);
        }
        GroupShape::Block => {
            fill(b, r, corner, fg.gamma_multiply(g.level as f32 * BLOCK_ALPHA_MAX));
            rect(b, r, corner, Color32::TRANSPARENT, hair);
        }
        GroupShape::Hatched => {
            fill(b, r, corner, bg);
            hatch(b, r, anchor, Slant::Rising, fg, ppp);
            rect(b, r, corner, Color32::TRANSPARENT, hair);
        }
    }
    if m.severity == Severity::Warning {
        fill(b, f.rect(m.along0, m.along1, band.0, band.0 + WARN_STRIP_PX), 0.0, theme.colors.warn);
    }
    if g.over {
        over(b, f, fg, m, band);
    }
    // items whose flags were not read may hold errors: hatched as unknown, as the lane past its read bound is, across
    // the slant of a hatched group's own hatch
    if m.unknown {
        hatch(b, r, anchor, Slant::Falling, theme.colors.ink4, ppp);
        rect(b, r, corner, Color32::TRANSPARENT, Stroke::new(theme.sizes.hairline_px, theme.colors.ink4));
    }
}

/// A density histogram: a bar per `bin_px` from the band's foot, its height the log of the bin's count, over a
/// faint fill, in the colour `of` gives it, with the group's extent marked on its foot and at both ends.
fn histogram(
    b: &mut Batch,
    f: &Frame,
    (fg, bg, of): (Color32, Color32, &dyn Fn(usize) -> Color32),
    m: &Mark,
    (g, bins): (&GroupMark, &[f64]),
    band: (f32, f32),
) {
    fill(b, f.rect(m.along0, m.along1, band.0, band.1), 0.0, bg.gamma_multiply(HISTOGRAM_FILL_ALPHA));
    let alpha = if m.severity == Severity::Error {
        ERROR_BAR_ALPHA
    } else {
        BAR_ALPHA
    };
    // bars on the scale's grid of time, held to the glyph
    let mut at = g.bins_from;
    for (i, share) in bins.iter().enumerate() {
        let (a0, a1) = (at.max(m.along0), (at + g.bin_px).min(m.along1));
        if *share > 0.0 && a1 > a0 {
            fill(b, from_foot(f, (a0, a1), band, *share as f32), 0.0, of(i).gamma_multiply(alpha));
        }
        at += g.bin_px;
    }
    let stroke = Stroke::new(HISTOGRAM_LINE_PX, fg);
    let foot = from_foot(f, (m.along0, m.along1), band, 1.0);
    let ends = from_foot(f, (m.along0, m.along1), band, END_TICK_SHARE);
    let (a, [start, end]) = match f.o {
        Orientation::Horizontal => (
            [foot.left_bottom(), foot.right_bottom()],
            [[ends.left_top(), ends.left_bottom()], [ends.right_top(), ends.right_bottom()]],
        ),
        Orientation::Vertical => (
            [foot.left_top(), foot.left_bottom()],
            [[ends.left_top(), ends.right_top()], [ends.left_bottom(), ends.right_bottom()]],
        ),
    };
    line(b, a, stroke);
    // an end tick where the group ends, none where the lane's edge cuts it
    if m.reach.0 >= m.along0 {
        line(b, start, stroke);
    }
    if m.reach.1 <= m.along1 {
        line(b, end, stroke);
    }
}

/// A chevron past the band's top over a group whose count is past its scale's full count, drawn full height.
fn over(b: &mut Batch, f: &Frame, fg: Color32, m: &Mark, band: (f32, f32)) {
    let mid = over_at(m);
    let (base, tip) = match f.o {
        Orientation::Horizontal => (band.0 - 1.0, band.0 - 1.0 - OVER_HIGH_PX),
        Orientation::Vertical => (band.1 + 1.0, band.1 + 1.0 + OVER_HIGH_PX),
    };
    let side = f64::from(OVER_HALF_PX);
    let (p, q, s) = (f.pt(mid - side, base), f.pt(mid, tip), f.pt(mid + side, base));
    let stroke = Stroke::new(HISTOGRAM_LINE_PX, fg);
    line(b, [p, q], stroke);
    line(b, [q, s], stroke);
}

#[cfg(test)]
mod tests {
    use egui::{Rect, pos2};
    use eventfull_time::Tick;
    use eventfull_timeline::frame::{Frame, PixelGrid};
    use eventfull_timeline::surface::Spotlight;
    use eventfull_timeline::theme::Theme;
    use eventfull_view::Orientation;
    use eventfull_view::events::{EventLane, Focus, Glyph, Mark, Severity};

    use super::{Lit, lit};

    /// A lane 400 points long and 90 thick, time across or down.
    fn frame(o: Orientation) -> Frame {
        let size = match o {
            Orientation::Horizontal => pos2(400.0, 90.0),
            Orientation::Vertical => pos2(90.0, 400.0),
        };
        Frame {
            rect: Rect::from_min_max(pos2(0.0, 0.0), size),
            o,
            k: 1.0,
            pixels: PixelGrid::POINTS,
        }
    }

    /// An item alone `ordinal`, a span drawn `along` in `band`.
    fn span(along: (f64, f64), band: (f64, f64), ordinal: u64) -> Mark {
        Mark {
            along0: along.0,
            along1: along.1,
            reach: along,
            start: Tick(0),
            end: Tick(1),
            ordinals: ordinal..ordinal + 1,
            count: 1,
            flags: 0,
            flags_known: true,
            unread: 0,
            unknown: false,
            severity: Severity::Normal,
            category: None,
            glyph: Glyph::Span,
            band,
            row: 0,
        }
    }

    /// Three rows 30 points thick, a span in each over the same time, and two spans beside the middle one in its row:
    /// what a lane in rows draws zoomed in.
    fn rows() -> EventLane {
        let mut lane = EventLane::default();
        lane.marks.extend([
            span((80.0, 300.0), (5.0, 25.0), 0),
            span((40.0, 119.0), (35.0, 55.0), 1),
            span((120.0, 240.0), (35.0, 55.0), 2),
            span((241.0, 330.0), (35.0, 55.0), 3),
            span((80.0, 300.0), (65.0, 85.0), 4),
        ]);
        lane.errors_from = lane.marks.len();
        lane
    }

    /// An item picked alone leaves exactly its own glyph unveiled, in both orientations: not a point of the rows
    /// beside it, nor of the items before and after it in its row.
    #[test]
    fn an_item_alone_lights_its_own_glyph_exactly() {
        let lane = rows();
        let alone = Focus { alone: true, ..Focus::beam(&(2..3)) };
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            let f = frame(o);
            let got = lit(&f, &Theme::DARK, &lane, Some(Spotlight::full(alone))).expect("the middle item lit");
            assert_eq!(got, Lit { along: (120.0, 240.0), across: (35.0, 55.0) }, "{o:?}");
            let hole = f.rect(120.0, 240.0, 35.0, 55.0);
            let veil: Vec<Rect> = got.around(&f).collect();
            for r in &veil {
                assert!(!r.intersect(hole).is_positive(), "{o:?}: the veil {r:?} covers the item {hole:?}");
            }
            let area = |r: &Rect| r.area();
            let covered: f32 = veil.iter().map(area).sum();
            assert_eq!(covered, area(&f.rect) - area(&hole), "{o:?}: the veil covers the rest of the lane, once");
        }
    }

    /// Of a wide group the torch alone stays without a veil; at the group's end there is one on its other side (TL-55).
    #[test]
    fn the_torch_lights_its_part_of_the_group() {
        let f = frame(Orientation::Horizontal);
        let group = Lit { along: (40.0, 240.0), across: (35.0, 55.0) };
        let both = [f.rect(40.0, 100.0, 35.0, 55.0), f.rect(124.0, 240.0, 35.0, 55.0)];
        assert_eq!(group.beside(&f, (100.0, 124.0)), both.map(Some));
        assert_eq!(group.beside(&f, (40.0, 64.0)), [None, Some(f.rect(64.0, 240.0, 35.0, 55.0))]);
        let past = Lit { along: (-500.0, f.len() + 500.0), ..group };
        let [before, after] = past.beside(&f, (100.0, 124.0));
        assert_eq!(before, Some(f.rect(0.0, 100.0, 35.0, 55.0)), "held to the lane");
        assert_eq!(after, Some(f.rect(124.0, f.len(), 35.0, 55.0)));
    }

    /// The beam lights every glyph it holds and what lies between them; a diamond's stroke and a group's chevron are
    /// part of their glyphs.
    #[test]
    fn the_beam_lights_the_hull_of_its_glyphs() {
        let lane = rows();
        let f = frame(Orientation::Horizontal);
        let beam = lit(&f, &Theme::DARK, &lane, Some(Spotlight::full(Focus::beam(&(1..3))))).expect("two items lit");
        assert_eq!(beam, Lit { along: (40.0, 240.0), across: (35.0, 55.0) });
        assert_eq!(
            lit(&f, &Theme::DARK, &lane, Some(Spotlight::full(Focus::beam(&(7..9))))),
            None,
            "nothing of the lane lit"
        );
        assert_eq!(lit(&f, &Theme::DARK, &lane, None), None, "no focus");

        let mut instant = EventLane::default();
        let diamond = Mark {
            glyph: Glyph::Instant { half_px: 4.0 },
            ..span((100.0, 100.0), (35.0, 55.0), 0)
        };
        instant.marks.push(diamond);
        let got = lit(&f, &Theme::DARK, &instant, Some(Spotlight::full(Focus::beam(&(0..1))))).expect("the instant lit");
        let reach = 4.0 + Theme::DARK.sizes.hairline_px;
        assert_eq!(
            got,
            Lit {
                along: (100.0 - f64::from(reach), 100.0 + f64::from(reach)),
                across: (35.0, 55.0)
            }
        );
    }
}
