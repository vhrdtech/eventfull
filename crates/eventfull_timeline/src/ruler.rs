//! The time ruler's painter (E2, frame 12 and v12): draws an [eventfull_view::ruler::RulerLayout] in its style,
//! with time across or down.
//!
//! The layout answers along the axis; this module places each part across the ruler by style and [Orientation], so
//! one painter serves both orientations. The head cell holds the clock, the prefix the labels leave out, what offsets
//! count from and the A B C style switch; in a window, the follow button after it (TL-140).

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType, pos2, vec2};
use eventfull_time::TickSpan;
use eventfull_view::Orientation;
use eventfull_view::ruler::{
    ClockComb, FLAG_LOOP, FoldMark, LabelFit, LandmarkKind, Reference, RulerLayout, RulerStyle, Scale, SpineKind, THIN_SPACE, split_prefix,
};

use crate::cut::{self, Cut};
use crate::frame::{Frame, PixelGrid};
use crate::head::{self, HeadGrid, HeadIcon, LaneHead};
use crate::theme::Theme;

/// The spine's thickness across the ruler, in points.
const SPINE_PX: f32 = 4.0;
/// The cursor flag's thickness, in points.
const FLAG_PX: f32 = 15.0;
/// A clock's relation keeps this far from its head's edge and from its name.
const RELATION_INSET_PX: f32 = 7.0;
/// The least room a clock's relation is worth beside its name.
const RELATION_ROOM_MIN_PX: f32 = 36.0;
/// One cell of the style switch, in points.
const SWITCH_CELL_PX: f32 = 12.0;
/// A head cell narrower than this keeps its style switch at its foot.
const SWITCH_FOOT_BELOW_PX: f32 = 120.0;
/// Room a head cell keeps between its edges and its texts, in points.
pub const HEAD_PAD_PX: f32 = 8.0;
/// What [show_head_follow] names the follow button for assistive technology.
pub const FOLLOW_LABEL: &str = "follow";
/// What [show_head] names the head cell for assistive technology.
pub const HEAD_LABEL: &str = "ruler head";
/// The gap between the style switch and the follow button, in points.
const FOLLOW_GAP_PX: f32 = 4.0;
/// A pill's height, in points.
const PILL_PX: f32 = 14.0;
/// The bar a looped selection draws along the ruler's start edge, in points across (TL-212).
const LOOP_BAR_PX: f32 = 3.0;
/// The loop mark's radius, in points.
const LOOP_MARK_R_PX: f32 = 3.5;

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
        painter.rect_filled(f.rect(s.along0, s.along1, 0.0, f.thick()), 0.0, c.accent_wash);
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
        let (font, colour) = match (m.kind, ruler.style.known()) {
            (LandmarkKind::Span, RulerStyle::Vernier) => (theme.tick_bold_font(), c.accent),
            (LandmarkKind::Span, _) => (theme.tick_bold_font(), c.ink),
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
    /// Room for a text across the whole cell.
    room: f32,
    /// The switch sits at the foot: the head is narrow, or the clock's name does not fit beside the switch.
    at_foot: bool,
    /// Room for the clock's name: beside the switch where it sits at the top.
    name_room: f32,
    /// The follow button follows the style switch.
    follow: bool,
}

impl HeadPlan {
    /// The plan of a head `width` wide for `clock` in `theme`, already sized to the ruler, with the switch `switch`
    /// draws.
    fn new(painter: &Painter, theme: &Theme, k: f32, width: f32, clock: &str, switch: Switch) -> Self {
        let follow = matches!(switch, Switch::Follow(_));
        let drawn = !matches!(switch, Switch::None);
        let room = width - 2.0 * HEAD_PAD_PX;
        let name = text_size(painter, clock, theme.tick_bold_font()).x;
        let beside = room - switch_len(k, follow) - 4.0;
        let at_foot = drawn && (width < SWITCH_FOOT_BELOW_PX || name > beside);
        let name_room = if at_foot || !drawn { room } else { beside };
        Self { k, room, at_foot, name_room, follow }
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

    /// The foot switch's top, from the head's bottom.
    fn switch_up(&self) -> f32 {
        self.u(17.0)
    }
}

/// The time the ruler's head names.
///
/// It is the first wall label in full ([RulerLayout::prefix_full]), else the prefix the wall labels leave out. Zeros
/// ending its decimals are dropped, the value unchanged ("12:03:14.000 000" reads "12:03:14").
pub fn head_time(ruler: &RulerLayout) -> String {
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

/// The switch's three cells and the gaps between them, along the head, at ruler size `k`; with the follow button
/// after them where `follow`.
fn switch_len(k: f32, follow: bool) -> f32 {
    let cell = (SWITCH_CELL_PX * k).round() + 1.0;
    if follow {
        4.0 * cell + (FOLLOW_GAP_PX * k).round()
    } else {
        3.0 * cell
    }
}

/// What the head cell's switch holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Switch {
    /// Nothing: the head alone.
    None,
    /// The A B C style switch.
    Styles,
    /// The style switch and the follow button in this state.
    Follow(FollowButton),
}

/// The follow button's state, after the A B C switch in a window's ruler head (TL-140).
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
            let time = text_size(painter, &head_time(ruler), theme.tick_bold_font()).x;
            2.0 * HEAD_PAD_PX + (name + switch_len(k, false) + 4.0).max(prefix.x).max(time)
        }
        Orientation::Vertical => {
            let plan = HeadPlan::new(painter, theme, k, across, clock, Switch::Styles);
            let name = text_size(painter, clock, theme.tick_bold_font()).y;
            let time = time_galley(painter, theme, &head_time(ruler), plan.room).size().y;
            let text_end = if head_time(ruler).is_empty() {
                plan.name_y() + name / 2.0
            } else {
                plan.prefix_y() - prefix.y / 2.0 + time.max(prefix.y)
            };
            if plan.at_foot {
                text_end + plan.switch_up() + 2.0
            } else {
                text_end
            }
            .ceil()
        }
    }
}

/// The head cell: its cut texts, and the switch's cells where `switch` draws it.
fn head_cell(
    painter: &Painter,
    head: Rect,
    theme: &Theme,
    ruler: &RulerLayout,
    clock: &str,
    switch: Switch,
) -> (Vec<Cut>, Option<SwitchCells>) {
    let theme = &theme.ruler_sized(ruler.scale);
    let plan = HeadPlan::new(painter, theme, ruler.scale as f32, head.width(), clock, switch);
    let (k, room, at_foot) = (plan.k, plan.room, plan.at_foot);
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
    let switch_top = head.bottom() - plan.switch_up();
    let foot = if at_foot { switch_top - 2.0 } else { head.bottom() };
    let time = head_time(ruler);
    if !time.is_empty() {
        // the first wall label's time in full, never cut: smaller, then wrapped, where the cell is narrow; dropped only
        // where it would reach the switch, as the wall labels name the date and time themselves
        let galley = time_galley(painter, theme, &time, room);
        let line = text_size(painter, "0", theme.label_bold_font()).y;
        let at = pos2(left, y - line / 2.0);
        if at.y + galley.size().y <= foot {
            painter.galley(at, galley, c.ink);
        } else if at_foot {
            // a short head: beside the switch at its foot, where the room is
            let beside = room - switch_len(k, plan.follow) - 4.0;
            let galley = time_galley(painter, theme, &time, beside);
            let cell = (SWITCH_CELL_PX * k).round();
            let mid = switch_top + cell / 2.0;
            if galley.size().x <= beside && mid + galley.size().y / 2.0 <= head.bottom() {
                painter.galley(pos2(left + switch_len(k, plan.follow) + 4.0, mid - galley.size().y / 2.0), galley, c.ink);
            }
        }
    }
    if ruler.style.known() != RulerStyle::Compact {
        let what = match ruler.reference {
            Reference::Cursor => "offset from cursor",
            Reference::WindowStart => "offset from window start",
            Reference::Pinned => "offset from reference",
            Reference::PlayStart => "offset from play start",
        };
        let galley = painter.layout_no_wrap(what.to_owned(), theme.ui_font(), c.ink3);
        let top = foot - 6.0 - galley.size().y;
        // over the switch at the foot only where it keeps below the prefix
        let clear = !at_foot || top >= y + u(8.0);
        if galley.size().x <= room && head.height() >= u(44.0) && clear {
            painter.galley(pos2(left, top), galley, c.ink3);
        }
    }
    let cells = (switch != Switch::None).then(|| {
        let cells = switch_cells(head, k, plan.follow);
        let cells = if at_foot {
            let first = cells.styles[0].0;
            cells.translated(vec2(left - first.left(), switch_top - first.top()))
        } else {
            cells
        };
        for (rect, style) in cells.styles {
            let on = style == ruler.style.known();
            if on {
                painter.rect_filled(rect, 2.0, c.ink);
            } else {
                painter.rect_filled(rect, 2.0, c.bg);
                painter.rect_stroke(rect, 2.0, Stroke::new(theme.sizes.hairline_px, c.line), StrokeKind::Inside);
            }
            let ink = if on { c.bg } else { c.ink3 };
            painter.text(rect.center(), Align2::CENTER_CENTER, style.letter(), theme.tick_bold_font(), ink);
        }
        if let (Switch::Follow(state), Some(rect)) = (switch, cells.follow) {
            follow_cell(painter, theme, rect, state);
        }
        cells
    });
    let hair = Stroke::new(theme.sizes.hairline_px, c.line);
    painter.line_segment([head.right_top() - vec2(0.5, 0.0), head.right_bottom() - vec2(0.5, 0.0)], hair);
    painter.line_segment([head.left_bottom() - vec2(0.0, 0.5), head.right_bottom() - vec2(0.0, 0.5)], hair);
    (cuts, cells)
}

/// Where the head cell's switch draws: the A B C cells, and the follow button's after them.
#[derive(Clone, Copy)]
struct SwitchCells {
    styles: [(Rect, RulerStyle); 3],
    follow: Option<Rect>,
}

impl SwitchCells {
    fn translated(self, d: egui::Vec2) -> Self {
        Self {
            styles: self.styles.map(|(r, s)| (r.translate(d), s)),
            follow: self.follow.map(|r| r.translate(d)),
        }
    }
}

/// The A B C cells at the head cell's top right, at ruler size `k`, and the follow button after them where `follow`.
fn switch_cells(head: Rect, k: f32, follow: bool) -> SwitchCells {
    let cell = (SWITCH_CELL_PX * k).round();
    let x0 = head.right() - HEAD_PAD_PX - switch_len(k, follow);
    let styles = RulerStyle::ALL.map(|s| {
        let n = match s {
            RulerStyle::Vernier => 1.0,
            RulerStyle::Compact => 2.0,
            _ => 0.0,
        };
        let min = pos2(x0 + n * (cell + 1.0), head.top() + 5.0);
        (Rect::from_min_size(min, vec2(cell, cell)), s)
    });
    let follow = follow.then(|| {
        let min = pos2(x0 + 3.0 * (cell + 1.0) + (FOLLOW_GAP_PX * k).round(), head.top() + 5.0);
        Rect::from_min_size(min, vec2(cell, cell))
    });
    SwitchCells { styles, follow }
}

/// The follow button in `rect`: the handle's triangle over a line, filled while following, in the accent where a
/// pan let go.
fn follow_cell(painter: &Painter, theme: &Theme, rect: Rect, state: FollowButton) {
    let c = &theme.colors;
    let (fill, edge, ink) = match state {
        FollowButton::On => (c.ink, c.ink, c.bg),
        FollowButton::Off => (c.bg, c.line, c.ink3),
        FollowButton::LetGo => (c.bg, c.accent, c.accent),
    };
    painter.rect_filled(rect, 2.0, fill);
    painter.rect_stroke(rect, 2.0, Stroke::new(theme.sizes.hairline_px, edge), StrokeKind::Inside);
    let r = rect.shrink(rect.width() * 0.2);
    let tip = pos2(r.center().x, r.top() + r.height() * 0.6);
    let triangle = vec![r.left_top(), r.right_top(), tip];
    painter.add(Shape::convex_polygon(triangle, ink, Stroke::NONE));
    painter.line_segment([pos2(tip.x, tip.y), pos2(tip.x, r.bottom())], Stroke::new(theme.sizes.hairline_px, ink));
}

/// The head cell, live, painted with `painter`: the A B C switch sets `style` on a click, and each cut text shows
/// its full form on hover. Whether `style` changed.
pub fn show_head(ui: &Ui, painter: &Painter, head: Rect, theme: &Theme, ruler: &RulerLayout, clock: &str, style: &mut RulerStyle) -> bool {
    head_live(ui, (painter, head, theme), ruler, clock, style, Switch::Styles).style
}

/// [show_head] with the follow button after the A B C switch, drawn in state `follow` (TL-140): what was clicked.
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
    let (cuts, cells) = head_cell(painter, head, theme, ruler, clock, switch);
    // the cell itself, for assistive technology: what its texts sit in
    let id = ui.id().with(("ruler-head", head.min.x.to_bits(), head.min.y.to_bits()));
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
    let picked = cells.iter().flat_map(|c| c.styles).find_map(|(rect, s)| {
        let id = ui.id().with(("ruler-style", s.letter(), head.min.x.to_bits(), head.min.y.to_bits()));
        let r = ui.interact(rect, id, Sense::click());
        r.widget_info(|| {
            WidgetInfo::selected(WidgetType::RadioButton, true, s == ruler.style.known(), format!("ruler style {}", s.letter()))
        });
        r.clicked().then_some(s)
    });
    let follow = match (switch, cells.and_then(|c| c.follow)) {
        (Switch::Follow(state), Some(rect)) => {
            let id = ui.id().with(("ruler-follow", head.min.x.to_bits(), head.min.y.to_bits()));
            let r = ui.interact(rect, id, Sense::click()).on_hover_text(state.tip());
            r.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, state == FollowButton::On, FOLLOW_LABEL));
            r.clicked()
        }
        _ => false,
    };
    let style = match picked {
        Some(s) if s != *style => {
            *style = s;
            true
        }
        _ => false,
    };
    HeadClicks { style, follow }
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
            extras = Some(rect.left());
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
