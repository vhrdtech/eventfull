//! The time ruler's painter (E2, frame 12 and v12): draws an [eventfull_view::ruler::RulerLayout] in its style,
//! with time across or down.
//!
//! The layout answers along the axis; this module places each part across the ruler by style and [Orientation], so
//! one painter serves both orientations. The head cell holds the clock, the prefix the labels leave out, what offsets
//! count from and the style switch; in a window, the follow button below it (TL-140, TL-334).

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use eventfull_time::TickSpan;
use eventfull_view::Orientation;
use eventfull_view::ruler::{
    BESIDE_GAP, ClockComb, ClockTag, FLAG_LOOP, FLAG_PAD, FoldMark, LabelFit, LandmarkKind, PointerTag, Reference, RulerLayout, RulerStyle,
    Scale, SpineKind, THIN_SPACE, split_prefix,
};
use ve_theme::segments::{Segment, SegmentSize, Segments, picture};

use crate::cut::{self, Cut};
use crate::frame::{Frame, PixelGrid};
use crate::head::{self, ExtrasAt, HeadGrid, HeadIcon, LaneHead};
use crate::theme::Theme;

mod follow;

/// The spine's thickness across the ruler, in points.
const SPINE_PX: f32 = 4.0;
/// The cursor flag's thickness, in points.
pub(crate) const FLAG_PX: f32 = 15.0;
/// How opaque the pointer's distance from the cursor is beside its time.
const BESIDE_FADE: f32 = 0.7;
/// The style switch's height, in points.
const SWITCH_PX: f32 = 16.0;
/// A clock's relation keeps this far from its head's edge and from its name.
const RELATION_INSET_PX: f32 = 7.0;
/// The least room a clock's relation is worth beside its name.
const RELATION_ROOM_MIN_PX: f32 = 36.0;
/// A head cell narrower than this keeps its style switch at its foot.
const SWITCH_FOOT_BELOW_PX: f32 = 120.0;
/// Room a head cell keeps between its edges and its texts, in points.
pub const HEAD_PAD_PX: f32 = 8.0;
/// What [show_head_follow] names the follow button for assistive technology.
pub const FOLLOW_LABEL: &str = "follow";
/// What [show_head] names the head cell for assistive technology.
pub const HEAD_LABEL: &str = "ruler head";
/// The gap between the switch and a text beside it, in points.
const SWITCH_GAP_PX: f32 = 4.0;
/// How far the time beside a foot switch may reach into the name's line box: the box's room under the letters.
const NAME_OVERLAP_PX: f32 = 2.0;
/// A pill's height, in points.
const PILL_PX: f32 = 14.0;
/// The bar a looped selection draws along the ruler's start edge, in points across (TL-212).
const LOOP_BAR_PX: f32 = 3.0;
/// The loop mark's radius, in points.
const LOOP_MARK_R_PX: f32 = 3.5;

/// The radius of a ghost pin's head, in points (TL-365).
const GHOST_HEAD_R_PX: f32 = 4.0;
/// The outline of a ghost pin's head, and its distance from the ruler's start edge, in points.
const GHOST_LINE_PX: f32 = 1.5;
/// The dashes of a ghost pin's stem and the gaps between them, in points.
const GHOST_DASH_PX: (f32, f32) = (3.0, 2.0);

/// Where a comb's ticks start across the ruler and which way they grow.
#[derive(Clone, Copy)]
struct CombAt {
    base: f32,
    /// -1: toward the labels (up, or left); 1: away from them.
    dir: f32,
}

/// Where each part of one style sits across the ruler.
struct Geometry {
    wall_label: f32,
    wall_comb: Option<CombAt>,
    offset_comb: CombAt,
    /// Offset labels and landmarks.
    offset_label: f32,
    spine: Option<f32>,
    hairline: Option<f32>,
    /// The reference's short ink tick: from, to.
    reference: Option<(f32, f32)>,
    /// Where the cursor line ends across the ruler.
    cursor_end: f32,
}

/// Where the parts of `style` sit across a ruler `thick` points thick drawn at size `k`, each design point scaled
/// and rounded to a whole point so 1 point lines stay sharp.
fn geometry(style: RulerStyle, o: Orientation, thick: f32, k: f32) -> Geometry {
    let u = |x: f32| (x * k).round();
    match (style.known(), o) {
        (RulerStyle::Vernier, Orientation::Horizontal) => Geometry {
            wall_label: u(7.0),
            wall_comb: Some(CombAt { base: u(24.0), dir: -1.0 }),
            offset_comb: CombAt { base: u(26.0), dir: 1.0 },
            offset_label: thick - u(8.0),
            spine: None,
            hairline: Some(u(25.0)),
            reference: Some((u(25.0), u(37.0))),
            cursor_end: thick,
        },
        (RulerStyle::Compact, Orientation::Horizontal) => Geometry {
            wall_label: u(8.0),
            wall_comb: None,
            offset_comb: CombAt { base: thick - u(1.0), dir: -1.0 },
            offset_label: thick - u(16.0),
            spine: None,
            hairline: None,
            reference: None,
            cursor_end: thick,
        },
        (_, Orientation::Horizontal) => Geometry {
            wall_label: u(8.0),
            wall_comb: Some(CombAt { base: u(30.0), dir: -1.0 }),
            offset_comb: CombAt { base: u(34.0), dir: 1.0 },
            offset_label: thick - u(9.0),
            spine: Some(u(30.0)),
            hairline: None,
            reference: Some((u(34.0), u(40.0))),
            cursor_end: u(40.0),
        },
        (RulerStyle::Vernier, Orientation::Vertical) => Geometry {
            wall_label: u(60.0),
            wall_comb: Some(CombAt { base: u(73.0), dir: -1.0 }),
            offset_comb: CombAt { base: u(75.0), dir: 1.0 },
            offset_label: u(90.0),
            spine: None,
            hairline: Some(u(74.0)),
            reference: Some((u(74.0), u(86.0))),
            cursor_end: thick,
        },
        (RulerStyle::Compact, Orientation::Vertical) => Geometry {
            wall_label: u(60.0),
            wall_comb: None,
            offset_comb: CombAt { base: thick - u(1.0), dir: -1.0 },
            offset_label: u(60.0),
            spine: None,
            hairline: None,
            reference: None,
            cursor_end: thick,
        },
        (_, Orientation::Vertical) => Geometry {
            wall_label: u(64.0),
            wall_comb: Some(CombAt { base: u(78.0), dir: -1.0 }),
            offset_comb: CombAt { base: u(82.0), dir: 1.0 },
            offset_label: u(90.0),
            spine: Some(u(78.0)),
            hairline: None,
            reference: Some((u(82.0), u(89.0))),
            cursor_end: u(89.0),
        },
    }
}

/// The ruler's thickness across its axis for `style` and `o`, from the theme.
///
/// Take it from [Theme::ruler_sized] for a ruler size other than the design's.
pub fn thickness(theme: &Theme, style: RulerStyle, o: Orientation) -> f32 {
    let t = match o {
        Orientation::Horizontal => theme.sizes.ruler_across,
        Orientation::Vertical => theme.sizes.ruler_down,
    };
    match style.known() {
        RulerStyle::Vernier => t.vernier_px,
        RulerStyle::Compact => t.compact_px,
        _ => t.instrument_px,
    }
}

/// The width of a tick label in the theme's tick font, for [LabelFit].
pub fn tick_width<'a>(painter: &'a Painter, theme: &'a Theme) -> impl Fn(&str, bool) -> f64 + 'a {
    move |text: &str, bold: bool| {
        let font = if bold { theme.tick_bold_font() } else { theme.tick_font() };
        f64::from(painter.layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER).size().x)
    }
}

/// Paints `ruler` over `body`, whose length along the axis is the layout's.
///
/// `theme` is the design's: the painter sizes it to the layout's [RulerLayout::scale].
pub fn paint(painter: &Painter, body: Rect, theme: &Theme, ruler: &RulerLayout) {
    let theme = &theme.ruler_sized(ruler.scale);
    let c = &theme.colors;
    let pixels = PixelGrid { ppp: painter.pixels_per_point(), anchor: ruler.pan_anchor };
    let f = Frame { rect: body, o: ruler.orientation, k: ruler.scale as f32, pixels };
    let g = geometry(ruler.style, f.o, f.thick(), f.k);
    let hair = Stroke::new(theme.sizes.hairline_px, c.line);
    painter.rect_filled(body, 0.0, c.surface);
    if let Some(s) = ruler.selection {
        painter.rect_filled(f.rect(s.along0, s.along1, 0.0, f.thick()), 0.0, c.wash);
    }
    paint_ticks(painter, &f, theme, ruler, &g);
    if let Some(y) = g.spine {
        paint_spine(painter, &f, theme, ruler, y);
    }
    if let Some(y) = g.hairline {
        painter.line_segment([f.pt(0.0, y + 0.5), f.pt(f.len(), y + 0.5)], Stroke::new(theme.sizes.hairline_px, c.ink3));
    }
    paint_labels(painter, &f, theme, ruler, &g);
    paint_landmarks(painter, &f, theme, ruler, &g);
    if let (Some(along), Some((a, b))) = (ruler.reference_along, g.reference) {
        painter.line_segment([f.sharp(along, a), f.sharp(along, b)], Stroke::new(theme.sizes.selection_px, c.ink));
    }
    if let Some(s) = ruler.selection {
        let edge = Stroke::new(f.pixels.width(theme.sizes.hairline_px), c.accent);
        for along in [s.along0, s.along1] {
            let line = [f.sharp(along, 0.0), f.sharp(along, f.thick())];
            if s.looping {
                painter.line_segment(line, Stroke::new(f.pixels.width(theme.sizes.selection_px), c.accent));
            } else {
                painter.extend(Shape::dashed_line(&line, edge, 4.0, 2.0));
            }
        }
        if s.looping {
            painter.rect_filled(f.rect(s.along0, s.along1, 0.0, f.u(LOOP_BAR_PX)), 0.0, c.accent);
        }
    }
    for fold in &ruler.folds {
        paint_fold(painter, &f, theme, fold);
    }
    for s in &ruler.skips {
        pill(painter, &f, theme, skip_at(&f, s.along0, s.along1), &s.text, c.ink2, 1.0);
    }
    paint_cursor(painter, &f, theme, ruler, &g);
    if let Some(tag) = &ruler.pointer {
        paint_pointer(painter, &f, theme, tag);
    }
    let edge = match f.o {
        Orientation::Horizontal => [body.left_bottom() - vec2(0.0, 0.5), body.right_bottom() - vec2(0.0, 0.5)],
        Orientation::Vertical => [body.right_top() - vec2(0.5, 0.0), body.right_bottom() - vec2(0.5, 0.0)],
    };
    painter.line_segment(edge, hair);
}

/// The tick labels: wall times and offsets, faded by their alpha, an edge mark on a label held at the edge.
fn paint_labels(painter: &Painter, f: &Frame, theme: &Theme, ruler: &RulerLayout, g: &Geometry) {
    let c = &theme.colors;
    for l in &ruler.labels {
        let (across, right, font, colour) = match l.scale {
            Scale::Wall => (g.wall_label, false, bold_font(theme, l.bold), if l.bold { c.ink } else { c.ink2 }),
            Scale::Offset if ruler.style.known() == RulerStyle::Compact && f.o == Orientation::Vertical => {
                (g.offset_label, false, theme.tick_font(), c.ink3)
            }
            Scale::Offset => (g.offset_label, true, bold_font(theme, l.bold), c.ink3),
        };
        // vertical compact: two lines, the wall time over its offset
        let shift = match (ruler.style.known(), f.o, l.scale) {
            (RulerStyle::Compact, Orientation::Vertical, Scale::Wall) => -f64::from(f.u(6.0)),
            (RulerStyle::Compact, Orientation::Vertical, Scale::Offset) => f64::from(f.u(6.0)),
            _ => 0.0,
        };
        if l.alpha <= 0.0 {
            continue;
        }
        let colour = colour.gamma_multiply(l.alpha as f32);
        let r = painter.text(f.pt(l.along + shift, across), f.text_align(right), &l.text, font, colour);
        if l.edge {
            paint_edge_mark(painter, f, theme, r, l.alpha as f32);
        }
    }
}

fn bold_font(theme: &Theme, bold: bool) -> FontId {
    if bold { theme.tick_bold_font() } else { theme.tick_font() }
}

fn paint_ticks(painter: &Painter, f: &Frame, theme: &Theme, ruler: &RulerLayout, g: &Geometry) {
    let c = &theme.colors;
    for t in &ruler.ticks {
        let at = match t.scale {
            Scale::Wall => g.wall_comb,
            Scale::Offset => Some(g.offset_comb),
        };
        let Some(at) = at else { continue };
        let colour = if t.major { c.ink3 } else { c.ink4 }.gamma_multiply(t.alpha as f32);
        let end = at.base + at.dir * (t.len as f32 * f.k);
        painter.line_segment(
            [f.sharp(t.along, at.base), f.sharp(t.along, end)],
            Stroke::new(f.pixels.width(theme.sizes.hairline_px), colour),
        );
    }
}

/// The spine: hollow over idle, solid where there is data, accent over the selection.
fn paint_spine(painter: &Painter, f: &Frame, theme: &Theme, ruler: &RulerLayout, at: f32) {
    let c = &theme.colors;
    let spine = f.u(SPINE_PX);
    let whole = f.rect(0.0, f.len(), at + 0.5, at + spine - 0.5);
    painter.rect_filled(whole, 0.0, c.bg);
    painter.rect_stroke(whole, 0.0, Stroke::new(theme.sizes.hairline_px, c.ink4), StrokeKind::Inside);
    for s in &ruler.spine {
        let (colour, a, b) = match s.kind {
            SpineKind::Data => (c.ink4, at, at + spine),
            SpineKind::Selection => (c.accent, at - 1.0, at + spine + 1.0),
        };
        painter.rect_filled(f.rect(s.along0, s.along1, a, b), 0.0, colour);
    }
}

fn paint_landmarks(painter: &Painter, f: &Frame, theme: &Theme, ruler: &RulerLayout, g: &Geometry) {
    let c = &theme.colors;
    for m in &ruler.landmarks {
        let (font, colour) = match m.kind {
            LandmarkKind::Span => (theme.tick_bold_font(), c.ink),
            _ => (theme.tick_font(), c.ink2),
        };
        if m.alpha <= 0.0 {
            continue;
        }
        let fade = m.alpha as f32;
        let colour = colour.gamma_multiply(fade);
        let at = f.pt(m.along, g.offset_label);
        let galley = painter.layout_no_wrap(m.text.clone(), font, colour);
        let rect = f.text_align(true).anchor_size(at, galley.size());
        if m.kind == LandmarkKind::Span {
            painter.rect_filled(rect.expand2(vec2(3.0, 1.0)), 0.0, c.surface.gamma_multiply(fade));
        }
        if m.kind == LandmarkKind::Marker
            && let Some(top) = g.spine.map(|s| s + f.u(SPINE_PX))
        {
            let near_text = match f.o {
                Orientation::Horizontal => g.offset_label - f.u(6.0),
                Orientation::Vertical => g.offset_label - 1.0,
            };
            let leader = vec![f.sharp(m.at, top), f.sharp(m.at, top + 2.0), f.pt(m.along, near_text)];
            painter.add(Shape::line(leader, Stroke::new(theme.sizes.hairline_px, c.ink3.gamma_multiply(fade))));
        }
        painter.galley(rect.min, galley, colour);
    }
}

/// A fold's band, its torn edges and its pill, as opaque as the fold is closed.
fn paint_fold(painter: &Painter, f: &Frame, theme: &Theme, fold: &FoldMark) {
    let c = &theme.colors;
    let (along0, along1, fade) = (fold.along0, fold.along1, fold.alpha as f32);
    if fade <= 0.0 {
        return;
    }
    let band = f.rect(along0, along1, 0.0, f.thick());
    painter.rect_filled(band, 0.0, c.stripe.gamma_multiply(fade));
    // torn edges: a zigzag down each side of the band
    for edge in [along0 + 1.0, along1 - 3.0] {
        let n = (f.thick() / 6.0).floor().max(1.0) as usize;
        let pts: Vec<Pos2> = (0..=n)
            .map(|k| {
                let across = k as f32 * f.thick() / n as f32;
                f.pt(edge + if k % 2 == 0 { 0.0 } else { 2.5 }, across)
            })
            .collect();
        painter.add(Shape::line(pts, Stroke::new(theme.sizes.hairline_px, c.ink3.gamma_multiply(fade))));
    }
    pill(painter, f, theme, f.pt(f64::midpoint(along0, along1), f.thick() / 2.0), &fold.text, c.ink2, fade);
}

/// What a click on the ruler picks in place of putting the cursor (TL-50).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulerPick {
    /// A fold's band: the click opens the idle stretch.
    Open(TickSpan),
    /// A skip pill over an idle stretch in true time: the click moves the view past it.
    Skip(TickSpan),
}

/// Where a click on `ruler`, painted over `body`, picks something ([RulerPick]): each fold's band and each skip pill.
pub fn picks(painter: &Painter, body: Rect, theme: &Theme, ruler: &RulerLayout) -> Vec<(Rect, RulerPick)> {
    let theme = &theme.ruler_sized(ruler.scale);
    let pixels = PixelGrid { ppp: painter.pixels_per_point(), anchor: ruler.pan_anchor };
    let f = Frame { rect: body, o: ruler.orientation, k: ruler.scale as f32, pixels };
    let folds = ruler
        .folds
        .iter()
        .filter(|m| m.alpha > 0.0)
        .map(|m| (f.rect(m.along0, m.along1, 0.0, f.thick()), RulerPick::Open(m.span)));
    let skips = ruler.skips.iter().map(|s| {
        let galley = painter.layout_no_wrap(s.text.clone(), theme.tick_bold_font(), theme.colors.ink2);
        (pill_rect(&f, skip_at(&f, s.along0, s.along1), galley.size().x), RulerPick::Skip(s.span))
    });
    folds.chain(skips).collect()
}

/// Where the skip pill over the stretch from `along0` to `along1` centres.
fn skip_at(f: &Frame, along0: f64, along1: f64) -> Pos2 {
    let mid = f64::midpoint(along0, along1);
    match f.o {
        Orientation::Horizontal => f.pt(mid, f.u(3.0 + PILL_PX / 2.0)),
        Orientation::Vertical => f.pt(mid, f.thick() / 2.0),
    }
}

/// A pill's rect centred on `at` around a text `text_px` wide.
fn pill_rect(f: &Frame, at: Pos2, text_px: f32) -> Rect {
    Rect::from_center_size(at, vec2(text_px + 8.0, f.u(PILL_PX)))
}

/// A pill with `text`, centred on `at`, `fade` opaque.
fn pill(painter: &Painter, f: &Frame, theme: &Theme, at: Pos2, text: &str, colour: Color32, fade: f32) {
    let c = &theme.colors;
    let colour = colour.gamma_multiply(fade);
    let galley = painter.layout_no_wrap(text.to_owned(), theme.tick_bold_font(), colour);
    let rect = pill_rect(f, at, galley.size().x);
    let h = rect.height();
    painter.rect_filled(rect, h / 2.0, c.raised.gamma_multiply(fade));
    painter.rect_stroke(rect, h / 2.0, Stroke::new(theme.sizes.hairline_px, c.ink4.gamma_multiply(fade)), StrokeKind::Inside);
    painter.galley(rect.center() - galley.size() / 2.0, galley, colour);
}

/// Marks an edge label, which names the tick the window starts in rather than a tick on the ruler: a bracket on the
/// start edge spanning the label, and a leader from it to the label.
fn paint_edge_mark(painter: &Painter, f: &Frame, theme: &Theme, label: Rect, fade: f32) {
    let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink2.gamma_multiply(fade));
    let (a0, a1, across) = match f.o {
        Orientation::Horizontal => (label.top() - f.rect.top(), label.bottom() - f.rect.top(), label.center().y - f.rect.top()),
        Orientation::Vertical => (label.left() - f.rect.left(), label.right() - f.rect.left(), label.center().x - f.rect.left()),
    };
    let start = match f.o {
        Orientation::Horizontal => f64::from(label.left() - f.rect.left()),
        Orientation::Vertical => f64::from(label.top() - f.rect.top()),
    };
    painter.line_segment([f.sharp(0.0, a0), f.sharp(0.0, a1)], stroke);
    if start > 2.0 {
        painter.line_segment([f.pt(0.5, across), f.pt(start - 1.0, across)], stroke);
    }
}

/// The cursor: its line down to the spine (instrument) or across the ruler, and its flag.
fn paint_cursor(painter: &Painter, f: &Frame, theme: &Theme, ruler: &RulerLayout, g: &Geometry) {
    let c = &theme.colors;
    let Some(flag) = &ruler.cursor else { return };
    let galley = painter.layout_no_wrap(flag.text.clone(), theme.tick_bold_font(), c.on_accent);
    let mark = if flag.looping { f.u(FLAG_LOOP as f32) } else { 0.0 };
    let w = galley.size().x + f.u(10.0) + mark;
    let (rect, line_from) = match f.o {
        Orientation::Horizontal => {
            let half = f64::from(w) / 2.0;
            let mid = flag.along.clamp(half, (f.len() - half).max(half));
            let flag = f.u(FLAG_PX);
            (f.rect(mid - half, mid + half, 2.0, 2.0 + flag), 2.0 + flag)
        }
        Orientation::Vertical => {
            // one line per row of the flag's text
            let h = f64::from(f.u(FLAG_PX).max(galley.size().y + 4.0)) / 2.0;
            (f.rect(flag.along - h, flag.along + h, 2.0, 2.0 + w), 2.0 + w)
        }
    };
    painter.line_segment(
        [f.sharp(flag.along, line_from), f.sharp(flag.along, g.cursor_end)],
        Stroke::new(f.pixels.width(theme.sizes.hairline_px), c.accent),
    );
    painter.rect_filled(rect, 2.0, c.accent);
    // the loop mark at the flag's left, the text centred in the rest: the flag's wide side runs across the screen in
    // both orientations
    let (text_at, mark_at) = (rect.center() + vec2(mark / 2.0, 0.0), pos2(rect.left() + f.u(4.0) + mark / 2.0, rect.center().y));
    if flag.looping {
        loop_mark(painter, mark_at, f.u(LOOP_MARK_R_PX), Stroke::new(f.u(1.2), c.on_accent));
    }
    painter.galley(text_at - galley.size() / 2.0, galley, c.on_accent);
}

/// Paints a ghost pin over the ruler `ruler` in `body`, `along` points along time (TL-365): a hollow head at the start
/// edge and a dashed stem to the lanes, over whatever the ruler shows there.
pub(crate) fn paint_ghost(painter: &Painter, body: Rect, theme: &Theme, ruler: &RulerLayout, along: f64) {
    let theme = &theme.ruler_sized(ruler.scale);
    let c = &theme.colors;
    let pixels = PixelGrid { ppp: painter.pixels_per_point(), anchor: ruler.pan_anchor };
    let f = Frame { rect: body, o: ruler.orientation, k: ruler.scale as f32, pixels };
    let painter = painter.with_clip_rect(body.intersect(painter.clip_rect()));
    let r = f.u(GHOST_HEAD_R_PX);
    let head = f.u(GHOST_LINE_PX) + r;
    let stem = [f.sharp(along, head + r), f.sharp(along, f.thick())];
    let line = Stroke::new(f.pixels.width(theme.sizes.hairline_px), c.accent);
    painter.extend(egui::Shape::dashed_line(&stem, line, f.u(GHOST_DASH_PX.0), f.u(GHOST_DASH_PX.1)));
    painter.circle(f.sharp(along, head), r, c.surface, Stroke::new(f.u(GHOST_LINE_PX), c.accent));
}

/// The pointer's time (TL-350): its tag at the ruler's start edge with the distance from the cursor dimmer, the second
/// clock's under it, and the hover line from there to the lanes.
fn paint_pointer(painter: &Painter, f: &Frame, theme: &Theme, tag: &PointerTag) {
    let c = &theme.colors;
    let text = |text: &str, font: FontId, colour: Color32| painter.layout_no_wrap(text.to_owned(), font, colour);
    let time = text(&tag.text, theme.tick_bold_font(), c.bg);
    let dim = c.bg.gamma_multiply(BESIDE_FADE);
    let beside = tag.beside.as_ref().map(|b| text(b, theme.tick_font(), dim));
    let second = tag.second.as_ref().map(|s| (s, text(&s.text, theme.tick_font(), c.bg)));
    let pad = f.u(FLAG_PAD as f32);
    let (first_rect, second_rect) = match f.o {
        Orientation::Horizontal => {
            let (top, thick) = (2.0, f.u(FLAG_PX));
            let under = top + thick + 1.0;
            let below = |s: &ClockTag| f.rect(s.along0, s.along1, under, under + thick);
            (f.rect(tag.along0, tag.along1, top, top + thick), second.as_ref().map(|(s, _)| below(s)))
        }
        Orientation::Vertical => {
            let wide = time.size().x.max(beside.as_ref().map_or(0.0, |b| b.size().x)) + pad;
            let after = |(s, g): &(&ClockTag, std::sync::Arc<egui::Galley>)| f.rect(s.along0, s.along1, 2.0, 2.0 + g.size().x + pad);
            (f.rect(tag.along0, tag.along1, 2.0, 2.0 + wide), second.as_ref().map(after))
        }
    };
    let line = Stroke::new(f.pixels.width(theme.sizes.hover_line_px), c.hover_line);
    painter.line_segment([f.sharp(tag.along, 2.0), f.sharp(tag.along, f.thick())], line);
    painter.rect_filled(first_rect, 2.0, c.ink);
    let left = first_rect.left() + pad / 2.0;
    let (time_at, beside_at) = match f.o {
        Orientation::Horizontal => {
            let y = |height: f32| first_rect.center().y - height / 2.0;
            let after = left + time.size().x + f.u(BESIDE_GAP as f32);
            (pos2(left, y(time.size().y)), beside.as_ref().map(|b| pos2(after, y(b.size().y))))
        }
        Orientation::Vertical => {
            let height = time.size().y + beside.as_ref().map_or(0.0, |b| b.size().y);
            let top = first_rect.center().y - height / 2.0;
            (pos2(left, top), beside.as_ref().map(|_| pos2(left, top + time.size().y)))
        }
    };
    painter.galley(time_at, time, c.bg);
    if let Some((at, galley)) = beside_at.zip(beside) {
        painter.galley(at, galley, dim);
    }
    if let Some((rect, (_, galley))) = second_rect.zip(second) {
        painter.rect_filled(rect, 2.0, c.ink);
        painter.galley(rect.center() - galley.size() / 2.0, galley, c.bg);
    }
}

/// The loop mark (TL-212): a circle open at its top right, an arrow head at the open end, around `center`.
pub fn loop_mark(painter: &Painter, center: Pos2, r: f32, stroke: Stroke) {
    const STEPS: u16 = 16;
    let (from, to) = (-0.25 * core::f32::consts::PI, 1.5 * core::f32::consts::PI);
    let at = |a: f32| center + r * vec2(a.cos(), -a.sin());
    let points = (0..=STEPS).map(|i| at(from + (to - from) * f32::from(i) / f32::from(STEPS))).collect();
    painter.add(Shape::line(points, stroke));
    let tip = at(from);
    let head = r * 0.7;
    painter.line_segment([tip, tip + vec2(-head, -head * 0.2)], stroke);
    painter.line_segment([tip, tip + vec2(-head * 0.2, -head)], stroke);
}

/// The ruler's head cell, drawn alone: the clock, the prefix every wall label leaves out and what offsets count from;
/// no style switch, which only [show_head] draws, as it takes the clicks.
///
/// The texts it cut, for [cut::show].
pub fn paint_head(painter: &Painter, head: Rect, theme: &Theme, ruler: &RulerLayout, clock: &str) -> Vec<Cut> {
    head_cell(painter, head, theme, ruler, clock, Switch::None).0
}

/// The head cell's texts measured at the ruler's size, for a head `width` points wide: the room each text has and
/// where the switch goes. [head_cell] draws by it and [head_need] sizes the head by it, so the cut decision and the
/// painter take the same room and the same fonts.
struct HeadPlan {
    /// Design points to points at the ruler's size.
    k: f32,
    /// Room for a text across the whole cell, but for the clock's name.
    room: f32,
    /// The switch sits at the foot: the head is narrow, or the clock's name does not fit beside the switch.
    at_foot: bool,
    /// Room for the clock's name: beside the switch where it sits at the top.
    name_room: f32,
    /// The switch, from the head's top left corner; empty where it is not drawn.
    switch: Rect,
    /// The follow button; none where it is not drawn.
    follow: Option<follow::Placed>,
}

impl HeadPlan {
    /// The plan of a head of `size` for `clock` and the time `time` in `theme`, already sized to the ruler, with the
    /// switch `switch` draws.
    fn new(painter: &Painter, theme: &Theme, k: f32, size: egui::Vec2, (clock, time): (&str, &str), switch: Switch) -> Self {
        let whole = size.x - 2.0 * HEAD_PAD_PX;
        let mut plan = Self {
            k,
            room: whole,
            at_foot: false,
            name_room: whole,
            switch: Rect::ZERO,
            follow: None,
        };
        if matches!(switch, Switch::None) {
            return plan;
        }
        let styles = switch.size(painter, theme, k);
        let name = text_size(painter, clock, theme.tick_bold_font());
        let top = (plan.name_y() - styles.y / 2.0).max(1.0);
        let button = matches!(switch, Switch::Follow(_)).then(|| follow::size(painter, theme));
        let at_top = Rect::from_min_size(pos2(size.x - HEAD_PAD_PX - styles.x, top), styles);
        let at_top = button.map_or((at_top, None), |b| {
            let (styles, placed) = follow::under_or_after(at_top, b, size.y);
            (styles, Some(placed))
        });
        let beside = at_top.0.left() - SWITCH_GAP_PX - HEAD_PAD_PX;
        plan.at_foot = size.x < SWITCH_FOOT_BELOW_PX || name.x > beside;
        if plan.at_foot {
            let at_foot = Rect::from_min_size(pos2(HEAD_PAD_PX, size.y - styles.y - 2.0), styles);
            plan.switch = at_foot;
            if let Some(b) = button {
                let texts = plan.text_end(painter, theme, time);
                let (styles, placed) = follow::at_foot(at_foot, b, size, texts);
                (plan.switch, plan.follow) = (styles, Some(placed));
            }
        } else {
            (plan.switch, plan.follow) = at_top;
            plan.name_room = beside;
        }
        if let Some(f) = plan.follow.filter(|f| f.beside_texts) {
            let left = f.rect.left() - SWITCH_GAP_PX - HEAD_PAD_PX;
            plan.room = left;
            if f.rect.top() < plan.name_y() + name.y / 2.0 {
                plan.name_room = plan.name_room.min(left);
            }
        }
        plan
    }

    /// Where the clock's name and the head's time `time` end below the head's top.
    fn text_end(&self, painter: &Painter, theme: &Theme, time: &str) -> f32 {
        if time.is_empty() {
            return self.name_y() + text_size(painter, "0", theme.tick_bold_font()).y / 2.0;
        }
        let line = text_size(painter, "0", theme.label_bold_font()).y;
        self.prefix_y() - line / 2.0 + time_galley(painter, theme, time, self.room).size().y.max(line)
    }

    fn u(&self, x: f32) -> f32 {
        (x * self.k).round()
    }

    /// The name's line, from the head's top.
    fn name_y(&self) -> f32 {
        self.u(9.0)
    }

    /// The prefix's line, from the head's top.
    fn prefix_y(&self) -> f32 {
        self.name_y() + self.u(15.0)
    }
}

/// The time the ruler's head names.
///
/// It is the first wall label in full ([RulerLayout::prefix_full]), else the prefix the wall labels leave out. Zeros
/// ending its decimals are dropped, the value unchanged ("12:03:14.000 000" reads "12:03:14"), unless the labels show
/// only such decimals: then all of the first one's stay with the unit of the last ("12:03:14.750 094 500 ns").
pub fn head_time(ruler: &RulerLayout) -> String {
    match ruler.wall_unit {
        Some(unit) => format!("{}{THIN_SPACE}{unit}", ruler.prefix_full),
        None => short_time(ruler),
    }
}

/// [head_time] without a unit, the zeros ending its decimals dropped.
fn short_time(ruler: &RulerLayout) -> String {
    let t = if ruler.prefix_full.is_empty() {
        &ruler.prefix
    } else {
        &ruler.prefix_full
    };
    match t.rfind('.') {
        Some(dot) if t[dot + 1..].chars().all(|c| c.is_ascii_digit() || c == THIN_SPACE) => {
            let kept = t.trim_end_matches(['0', THIN_SPACE]);
            kept.strip_suffix('.').unwrap_or(kept).to_owned()
        }
        _ => t.clone(),
    }
}

/// The head's time laid out to its full text in `room` points: in the label font on one line where it fits, else the
/// tick font, else the tick font over lines broken after a space or before the decimal point ([time_lines]). Nothing
/// is cut.
fn time_galley(painter: &Painter, theme: &Theme, text: &str, room: f32) -> std::sync::Arc<egui::Galley> {
    for font in [theme.label_bold_font(), theme.tick_bold_font()] {
        let g = painter.layout_no_wrap(text.to_owned(), font, theme.colors.ink);
        if g.size().x <= room {
            return g;
        }
    }
    let font = theme.tick_bold_font();
    let fits = |t: &str| text_size(painter, t, font.clone()).x <= room;
    painter.layout(time_lines(text, &fits), font, theme.colors.ink, room.max(1.0))
}

/// `text` over lines, each as long as `fits` lets it: broken after a space or before a decimal point, a part that
/// fits nowhere on a line of its own. Without its line breaks the text is unchanged.
pub fn time_lines(text: &str, fits: &dyn Fn(&str) -> bool) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let mut start = 0;
    for (i, c) in text.char_indices() {
        if c == '.' && i > start {
            parts.push(&text[start..i]);
            start = i;
        } else if c == ' ' {
            parts.push(&text[start..=i]);
            start = i + 1;
        }
    }
    parts.push(&text[start..]);
    let mut out = String::new();
    let mut line = String::new();
    for p in parts.into_iter().filter(|p| !p.is_empty()) {
        let longer = format!("{line}{p}");
        if line.is_empty() || fits(longer.trim_end()) {
            line = longer;
        } else {
            out.push_str(&line);
            out.push('\n');
            line = p.to_owned();
        }
    }
    out.push_str(&line);
    out
}

/// `text`'s size in `font`, laid out as the painter lays it out.
fn text_size(painter: &Painter, text: &str, font: FontId) -> egui::Vec2 {
    painter.layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER).size()
}

/// What the head cell's switch holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Switch {
    /// Nothing: the head alone.
    None,
    /// The style switch.
    Styles,
    /// The style switch, and below it the follow button in this state.
    Follow(FollowButton),
}

impl Switch {
    /// The switch's size at ruler size `k`; zero where nothing is drawn.
    fn size(self, painter: &Painter, theme: &Theme, k: f32) -> egui::Vec2 {
        let control = self.control(theme, k, RulerStyle::Instrument, Pos2::ZERO);
        control.map_or(egui::Vec2::ZERO, |c| c.measure(painter))
    }

    /// The switch at ruler size `k` with `style` picked, each style by its picture, for a head at `head`: several
    /// heads may share one ui. None where nothing is drawn.
    fn control(self, theme: &Theme, k: f32, style: RulerStyle, head: Pos2) -> Option<Segments<RulerStyle>> {
        let styles = RulerStyle::ALL.map(|s| {
            let (drawn, tip) = match s {
                RulerStyle::Vernier => (picture::RULER_VERNIER, "Two scales facing each other: wall time and offset"),
                RulerStyle::Compact => (picture::RULER_COMPACT, "One compact scale: wall time over offsets"),
                _ => (picture::RULER_INSTRUMENT, "Instrument scale: wall time, offsets and landmarks"),
            };
            let name = format!("ruler style {}", s.letter());
            (s, Segment::picture(drawn, name, tip))
        });
        let control = Segments::new(("eventfull-ruler-switch", head.x.to_bits(), head.y.to_bits()))
            .choice(&style, styles)
            .size(SegmentSize::Small)
            .height((SWITCH_PX * k).round())
            .look(theme.segment_look());
        match self {
            Self::None => None,
            Self::Styles | Self::Follow(_) => Some(control),
        }
    }
}

/// The follow button's state, below the style switch in a window's ruler head (TL-140).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FollowButton {
    /// Follow is off.
    Off,
    /// Follow keeps the cursor at its place on screen.
    On,
    /// Follow is on, but a pan or drag of the person let go of the window.
    LetGo,
}

impl FollowButton {
    /// What the button's tooltip says in this state.
    fn tip(self) -> &'static str {
        match self {
            Self::Off => "Follow: keep the cursor at the handle's place as playback or live data moves",
            Self::On => "Following: the cursor stays at the handle's place. Click to stop",
            Self::LetGo => "A pan or drag let go of the view. Click to follow again",
        }
    }
}

/// What a frame of the ruler's head took: a new style, a click on the follow button.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeadClicks {
    /// The style switch picked another style, now in the `style` given.
    pub style: bool,
    /// The follow button was clicked.
    pub follow: bool,
}

/// The longest prefix the wall labels of `ruler`'s clock can leave out at any zoom: the first label in full past the
/// characters every label keeps, or the prefix shown where that is longer.
fn longest_prefix(painter: &Painter, theme: &Theme, ruler: &RulerLayout) -> String {
    let (own, _) = split_prefix(std::slice::from_ref(&ruler.prefix_full));
    let font = theme.label_bold_font();
    if text_size(painter, &own, font.clone()).x >= text_size(painter, &ruler.prefix, font).x {
        own
    } else {
        ruler.prefix.clone()
    }
}

/// The head cell's least extent along the ruler's axis.
///
/// In it the clock's name, the head's time on one line ([head_time]) and the longest prefix its labels can leave out
/// ([RulerLayout::prefix_full] past the characters every label keeps) show whole, with the style switch: its width with time across; its height, for a
/// head `across` points wide, with time down.
///
/// A text wider than a head of time down, whose width is the ruler's, is cut and shows in full on hover.
///
/// Past the head's time it does not change as the view pans or zooms: a head that only grows keeps still. `theme` is
/// the design's, as for [show_head].
pub fn head_need(painter: &Painter, theme: &Theme, ruler: &RulerLayout, clock: &str, across: f32) -> f32 {
    let theme = &theme.ruler_sized(ruler.scale);
    let k = ruler.scale as f32;
    let prefix = text_size(painter, &longest_prefix(painter, theme, ruler), theme.label_bold_font());
    match ruler.orientation {
        Orientation::Horizontal => {
            let name = text_size(painter, clock, theme.tick_bold_font()).x;
            let switch = Switch::Styles.size(painter, theme, k).x;
            let time = text_size(painter, &head_time(ruler), theme.tick_bold_font()).x;
            2.0 * HEAD_PAD_PX + (name + switch + SWITCH_GAP_PX).max(prefix.x).max(time)
        }
        Orientation::Vertical => {
            let time = head_time(ruler);
            // as high as it needs: only the foot switch's distance to the bottom counts
            let plan = HeadPlan::new(painter, theme, k, vec2(across, 0.0), (clock, &time), Switch::Styles);
            let text_end = plan.text_end(painter, theme, &time);
            if plan.at_foot {
                text_end - plan.switch.top() + 2.0
            } else {
                text_end
            }
            .ceil()
        }
    }
}

/// What the head says of the offsets, the longest text first: what they count from and the part their labels share,
/// "offset from cursor +8.750 s". The compact style, whose labels say it by themselves, names only a shared part.
fn offsets_line(ruler: &RulerLayout) -> Vec<String> {
    let from = match ruler.reference {
        Reference::Cursor => "cursor",
        Reference::WindowStart => "window start",
        Reference::Pinned => "reference",
        Reference::PlayStart => "play start",
    };
    match ruler.offset_shared.as_str() {
        "" if ruler.style.known() == RulerStyle::Compact => Vec::new(),
        "" => vec![format!("offset from {from}")],
        shared => vec![
            format!("offset from {from} {shared}"),
            format!("{from} {shared}"),
            shared.to_owned(),
        ],
    }
}

/// The head cell without its controls: its cut texts, and where the controls go.
fn head_cell(painter: &Painter, head: Rect, theme: &Theme, ruler: &RulerLayout, clock: &str, switch: Switch) -> (Vec<Cut>, HeadPlan) {
    let theme = &theme.ruler_sized(ruler.scale);
    let time = head_time(ruler);
    let plan = HeadPlan::new(painter, theme, ruler.scale as f32, head.size(), (clock, &time), switch);
    let (room, at_foot) = (plan.room, plan.at_foot);
    let u = |x: f32| plan.u(x);
    let c = &theme.colors;
    painter.rect_filled(head, 0.0, c.surface);
    let left = head.left() + HEAD_PAD_PX;
    let mut cuts = Vec::new();
    let mut y = head.top() + plan.name_y();
    let font = theme.tick_bold_font();
    let (name, cut) = cut::fit(painter, clock, &font, plan.name_room);
    let rect = painter.text(pos2(left, y), Align2::LEFT_CENTER, &name, font, c.ink2);
    if cut {
        cuts.push(Cut { rect, shown: name, full: clock.to_owned() });
    }
    y = head.top() + plan.prefix_y();
    // the switch at the foot takes the hover there: no text reaches under it
    let switch_top = head.top() + plan.switch.top();
    let foot = if at_foot { switch_top - 1.0 } else { head.bottom() };
    // the first wall label's time in full, never cut: smaller, then wrapped, where the cell is narrow
    let place = |time: &String| {
        let galley = time_galley(painter, theme, time, room);
        let line = text_size(painter, "0", theme.label_bold_font()).y;
        let at = pos2(left, y - line / 2.0);
        if at.y + galley.size().y <= foot {
            return Some((at, galley));
        }
        if !at_foot {
            return None;
        }
        // a short head: beside the switch at its foot, centred on it where it fits, else up to the name's line
        let beside = room - plan.switch.width() - SWITCH_GAP_PX;
        let galley = time_galley(painter, theme, time, beside);
        let h = galley.size().y;
        let top = (switch_top + (plan.switch.height() - h) / 2.0).min(head.bottom() - h);
        // more rows than its own breaks: a part is wider than the room and would break inside a number
        let whole = galley.rows.len() == galley.text().lines().count();
        let fits = whole && galley.size().x <= beside && top >= rect.bottom() - NAME_OVERLAP_PX;
        fits.then(|| (pos2(left + plan.switch.width() + SWITCH_GAP_PX, top), galley))
    };
    // a head without room for the unit keeps the time without it, then without the zeros ending it; without room for that
    // either it has none, as the wall labels name the date and time themselves
    let bare = ruler.wall_unit.map(|_| [ruler.prefix_full.clone(), short_time(ruler)]);
    let times = std::iter::once(time).chain(bare.into_iter().flatten());
    if let Some((at, galley)) = times.filter(|t| !t.is_empty()).find_map(|t| place(&t)) {
        painter.galley(at, galley, c.ink);
    }
    let galley = offsets_line(ruler).into_iter().find_map(|line| {
        let galley = painter.layout_no_wrap(line, theme.ui_font(), c.ink3);
        (galley.size().x <= room).then_some(galley)
    });
    if let Some(galley) = galley {
        let top = foot - 6.0 - galley.size().y;
        // over the switch at the foot only where it keeps below the prefix
        let clear = !at_foot || top >= y + u(8.0);
        if head.height() >= u(44.0) && clear {
            painter.galley(pos2(left, top), galley, c.ink3);
        }
    }
    let hair = Stroke::new(theme.sizes.hairline_px, c.line);
    painter.line_segment([head.right_top() - vec2(0.5, 0.0), head.right_bottom() - vec2(0.5, 0.0)], hair);
    painter.line_segment([head.left_bottom() - vec2(0.0, 0.5), head.right_bottom() - vec2(0.0, 0.5)], hair);
    (cuts, plan)
}

/// The head cell, live, painted with `painter`: the style switch sets `style` on a click, and each cut text shows
/// its full form on hover. Whether `style` changed.
pub fn show_head(ui: &Ui, painter: &Painter, head: Rect, theme: &Theme, ruler: &RulerLayout, clock: &str, style: &mut RulerStyle) -> bool {
    head_live(ui, (painter, head, theme), ruler, clock, style, Switch::Styles).style
}

/// [show_head] with the follow button below the style switch, drawn in state `follow` (TL-140): what was clicked.
pub fn show_head_follow(
    ui: &Ui,
    (painter, head, theme): (&Painter, Rect, &Theme),
    ruler: &RulerLayout,
    clock: &str,
    style: &mut RulerStyle,
    follow: FollowButton,
) -> HeadClicks {
    head_live(ui, (painter, head, theme), ruler, clock, style, Switch::Follow(follow))
}

/// The head cell with `switch`, live: what was clicked.
fn head_live(
    ui: &Ui,
    (painter, head, theme): (&Painter, Rect, &Theme),
    ruler: &RulerLayout,
    clock: &str,
    style: &mut RulerStyle,
    switch: Switch,
) -> HeadClicks {
    let (cuts, plan) = head_cell(painter, head, theme, ruler, clock, switch);
    // the cell itself, for assistive technology: what its texts sit in
    let id = ui.scope_id().with(("ruler-head", head.min.x.to_bits(), head.min.y.to_bits()));
    ui.ctx().accesskit_node_builder(id, |n| {
        n.set_role(egui::accesskit::Role::Group);
        n.set_label(HEAD_LABEL);
        n.set_bounds(egui::accesskit::Rect {
            x0: head.min.x.into(),
            y0: head.min.y.into(),
            x1: head.max.x.into(),
            y1: head.max.y.into(),
        });
    });
    cut::show(ui, &cuts);
    let control = switch.control(theme, ruler.scale as f32, ruler.style.known(), head.min);
    let mut clicks = HeadClicks::default();
    if let Some(s) = control.and_then(|c| c.show_at(ui, painter, head.min + plan.switch.min.to_vec2()).picked) {
        clicks.style = s != *style;
        *style = s;
    }
    if let (Switch::Follow(state), Some(placed)) = (switch, plan.follow) {
        clicks.follow = follow::show(ui, (painter, head.min, theme), placed, state);
    }
    clicks
}

/// Lays out and paints a ruler over `body` with its head cell `head`: the label fit in the theme's tick font.
pub fn layout_and_paint(
    painter: &Painter,
    body: Rect,
    o: Orientation,
    theme: &Theme,
    axis: &eventfull_view::TimeAxis,
    input: &eventfull_view::ruler::RulerInput,
) -> RulerLayout {
    let width = tick_width(painter, theme);
    let layout = eventfull_view::ruler::layout(axis, input, &LabelFit::new(o, &width));
    paint(painter, body, theme, &layout);
    layout
}

/// Paints a second clock's comb over `body`: ticks from the edge next to the host ruler, device seconds, jumps.
pub fn paint_clock_comb(painter: &Painter, body: Rect, o: Orientation, theme: &Theme, comb: &ClockComb) {
    let theme = &theme.ruler_sized(comb.scale);
    let c = &theme.colors;
    let pixels = PixelGrid { ppp: painter.pixels_per_point(), anchor: comb.pan_anchor };
    let f = Frame { rect: body, o, k: comb.scale as f32, pixels };
    painter.rect_filled(body, 0.0, c.surface);
    for t in &comb.ticks {
        let colour = if t.major { c.ink3 } else { c.ink4 }.gamma_multiply(t.alpha as f32);
        painter.line_segment(
            [f.sharp(t.along, 1.0), f.sharp(t.along, 1.0 + t.len as f32 * f.k)],
            Stroke::new(f.pixels.width(theme.sizes.hairline_px), colour),
        );
    }
    let label_at = match o {
        Orientation::Horizontal => f.thick() - f.u(8.0),
        Orientation::Vertical => f.u(14.0),
    };
    for l in comb.labels.iter().filter(|l| l.alpha > 0.0) {
        let colour = c.ink3.gamma_multiply(l.alpha as f32);
        painter.text(f.pt(l.along, label_at), f.text_align(true), &l.text, theme.tick_font(), colour);
    }
    for j in &comb.jumps {
        let line = [f.sharp(j.along, 0.0), f.sharp(j.along, f.thick())];
        painter.extend(Shape::dashed_line(&line, Stroke::new(f.pixels.width(theme.sizes.hairline_px), c.ink2), 2.0, 2.0));
        let galley = painter.layout_no_wrap(j.text.clone(), theme.tick_bold_font(), c.ink2);
        let w = galley.size().x + 8.0;
        let at = match o {
            Orientation::Horizontal => f.pt(j.along + 4.0 + f64::from(w) / 2.0, f.u(PILL_PX / 2.0 + 4.0)),
            Orientation::Vertical => f.pt(j.along + f64::from(f.u(PILL_PX)) / 2.0 + 3.0, f.thick() / 2.0),
        };
        pill(painter, &f, theme, at, &j.text, c.ink2, 1.0);
    }
    let edge = match o {
        Orientation::Horizontal => [body.left_bottom() - vec2(0.0, 0.5), body.right_bottom() - vec2(0.0, 0.5)],
        Orientation::Vertical => [body.right_top() - vec2(0.5, 0.0), body.right_bottom() - vec2(0.5, 0.0)],
    };
    painter.line_segment(edge, Stroke::new(theme.sizes.hairline_px, c.line));
}

/// A second clock's head cell: its name, and how it relates to the host.
///
/// The relation ("through map v3", "no map · own origin") is under the name, or at the end of its line in a head of
/// one line. The texts it cut, for [cut::show].
pub fn paint_clock_head(painter: &Painter, (head, o): (Rect, Orientation), theme: &Theme, name: &str, relation: &str) -> Vec<Cut> {
    let c = &theme.colors;
    painter.rect_filled(head, 0.0, c.surface);
    let grid = HeadGrid::new(head, o, 0, false);
    let font = theme.label_bold_font();
    let named = painter.layout_no_wrap(name.to_owned(), font.clone(), c.ink2).size().x;
    // the relation beside the name where the head has no second line, as far as the name leaves room
    let mut cuts = Vec::new();
    let mut extras = None;
    if grid.line(0).is_none() {
        let right = head.right() - RELATION_INSET_PX;
        let room = right - grid.name.x - named - 2.0 * RELATION_INSET_PX;
        if room >= RELATION_ROOM_MIN_PX {
            let font = theme.tick_font();
            let (shown, cut) = cut::fit(painter, relation, &font, room);
            let rect = painter.text(pos2(right, grid.icon.center().y), Align2::RIGHT_CENTER, &shown, font, c.ink3);
            if cut {
                cuts.push(Cut { rect, shown, full: relation.to_owned() });
            }
            extras = Some(ExtrasAt::First(rect.left()));
        }
    }
    let painted = head::paint(
        painter,
        theme,
        &LaneHead {
            font: Some(&font),
            facts: relation,
            extras,
            ..LaneHead::new(HeadIcon::Clock, name)
        },
        (head, o),
    );
    cuts.extend(painted.cut);
    cuts.extend(painted.cuts);
    let hair = Stroke::new(theme.sizes.hairline_px, c.line);
    painter.line_segment([head.right_top() - vec2(0.5, 0.0), head.right_bottom() - vec2(0.5, 0.0)], hair);
    painter.line_segment([head.left_bottom() - vec2(0.0, 0.5), head.right_bottom() - vec2(0.0, 0.5)], hair);
    cuts
}
