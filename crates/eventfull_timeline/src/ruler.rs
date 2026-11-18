//! The time ruler's painter (E2, frame 12 and v12): draws an [eventfull_view::ruler::RulerLayout] in its style,
//! with time across or down.
//!
//! The layout answers along the axis; this module places each part across the ruler by style and [Orientation], so
//! one painter serves both orientations. The head cell holds the clock, the prefix the labels leave out, what offsets
//! count from and the A B C style switch.

use egui::{Align2, Color32, FontId, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use eventfull_view::Orientation;
use eventfull_view::ruler::{ClockComb, FoldMark, LabelFit, LandmarkKind, Reference, RulerLayout, RulerStyle, Scale, SpineKind};

use crate::theme::Theme;

/// The spine's thickness across the ruler, in points.
const SPINE_PX: f32 = 4.0;
/// The cursor flag's thickness, in points.
const FLAG_PX: f32 = 15.0;
/// One cell of the style switch, in points.
const SWITCH_CELL_PX: f32 = 12.0;
/// A head cell narrower than this keeps its style switch at its foot.
const SWITCH_FOOT_BELOW_PX: f32 = 120.0;
/// A pill's height, in points.
const PILL_PX: f32 = 14.0;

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

/// Turns along and across into screen points inside `rect`.
#[derive(Clone, Copy)]
struct Frame {
    rect: Rect,
    o: Orientation,
    /// The ruler's size, [RulerLayout::scale].
    k: f32,
}

impl Frame {
    /// `x` design points across at the ruler's size, rounded to a whole point.
    fn u(&self, x: f32) -> f32 {
        (x * self.k).round()
    }

    fn pt(&self, along: f64, across: f32) -> Pos2 {
        let along = along as f32;
        match self.o {
            Orientation::Horizontal => pos2(self.rect.left() + along, self.rect.top() + across),
            Orientation::Vertical => pos2(self.rect.left() + across, self.rect.top() + along),
        }
    }

    /// A pixel-sharp point for a 1 point line at `along`.
    fn sharp(&self, along: f64, across: f32) -> Pos2 {
        self.pt(along.round() + 0.5, across)
    }

    fn rect(&self, along0: f64, along1: f64, across0: f32, across1: f32) -> Rect {
        Rect::from_two_pos(self.pt(along0, across0), self.pt(along1, across1))
    }

    fn thick(&self) -> f32 {
        match self.o {
            Orientation::Horizontal => self.rect.height(),
            Orientation::Vertical => self.rect.width(),
        }
    }

    fn len(&self) -> f64 {
        f64::from(match self.o {
            Orientation::Horizontal => self.rect.width(),
            Orientation::Vertical => self.rect.height(),
        })
    }

    /// Text anchored at along and across: centred horizontally; right- or left-aligned against the comb vertically.
    fn text_align(&self, right_of_comb: bool) -> Align2 {
        match (self.o, right_of_comb) {
            (Orientation::Horizontal, _) => Align2::CENTER_CENTER,
            (Orientation::Vertical, false) => Align2::RIGHT_CENTER,
            (Orientation::Vertical, true) => Align2::LEFT_CENTER,
        }
    }
}

/// Paints `ruler` over `body`, whose length along the axis is the layout's.
///
/// `theme` is the design's: the painter sizes it to the layout's [RulerLayout::scale].
pub fn paint(painter: &Painter, body: Rect, theme: &Theme, ruler: &RulerLayout) {
    let theme = &theme.ruler_sized(ruler.scale);
    let c = &theme.colors;
    let f = Frame { rect: body, o: ruler.orientation, k: ruler.scale as f32 };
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
            paint_edge_mark(painter, &f, theme, r, l.alpha as f32);
        }
    }
    paint_landmarks(painter, &f, theme, ruler, &g);
    if let (Some(along), Some((a, b))) = (ruler.reference_along, g.reference) {
        painter.line_segment([f.sharp(along, a), f.sharp(along, b)], Stroke::new(theme.sizes.selection_px, c.ink));
    }
    if let Some(s) = ruler.selection {
        for along in [s.along0, s.along1] {
            let line = [f.sharp(along, 0.0), f.sharp(along, f.thick())];
            painter.extend(Shape::dashed_line(&line, Stroke::new(theme.sizes.hairline_px, c.accent), 4.0, 2.0));
        }
    }
    for fold in &ruler.folds {
        paint_fold(painter, &f, theme, fold);
    }
    for s in &ruler.skips {
        let mid = (s.along0 + s.along1) / 2.0;
        let at = match f.o {
            Orientation::Horizontal => f.pt(mid, f.u(3.0 + PILL_PX / 2.0)),
            Orientation::Vertical => f.pt(mid, f.thick() / 2.0),
        };
        pill(painter, &f, theme, at, &s.text, c.ink2, 1.0);
    }
    paint_cursor(painter, &f, theme, ruler, &g);
    let edge = match f.o {
        Orientation::Horizontal => [body.left_bottom() - vec2(0.0, 0.5), body.right_bottom() - vec2(0.0, 0.5)],
        Orientation::Vertical => [body.right_top() - vec2(0.5, 0.0), body.right_bottom() - vec2(0.5, 0.0)],
    };
    painter.line_segment(edge, hair);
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
        painter.line_segment([f.sharp(t.along, at.base), f.sharp(t.along, end)], Stroke::new(theme.sizes.hairline_px, colour));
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
    pill(painter, f, theme, f.pt((along0 + along1) / 2.0, f.thick() / 2.0), &fold.text, c.ink2, fade);
}

/// A pill with `text`, centred on `at`, `fade` opaque.
fn pill(painter: &Painter, f: &Frame, theme: &Theme, at: Pos2, text: &str, colour: Color32, fade: f32) {
    let c = &theme.colors;
    let colour = colour.gamma_multiply(fade);
    let galley = painter.layout_no_wrap(text.to_owned(), theme.tick_bold_font(), colour);
    let h = f.u(PILL_PX);
    let rect = Rect::from_center_size(at, vec2(galley.size().x + 8.0, h));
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
    let w = galley.size().x + f.u(10.0);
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
        Stroke::new(theme.sizes.hairline_px, c.accent),
    );
    painter.rect_filled(rect, 2.0, c.accent);
    painter.galley(rect.center() - galley.size() / 2.0, galley, c.on_accent);
}

/// The ruler's head cell: the clock, the prefix every wall label leaves out, what offsets count from, and the
/// A B C switch. Returns the switch cells.
pub fn paint_head(painter: &Painter, head: Rect, theme: &Theme, ruler: &RulerLayout, clock: &str) -> [(Rect, RulerStyle); 3] {
    let theme = &theme.ruler_sized(ruler.scale);
    let k = ruler.scale as f32;
    let u = |x: f32| (x * k).round();
    let c = &theme.colors;
    painter.rect_filled(head, 0.0, c.surface);
    let room = head.width() - 16.0;
    let left = head.left() + 8.0;
    let cells = switch_cells(head, k);
    // a narrow head keeps its switch at the foot and the clock's name on its own
    let at_foot = head.width() < SWITCH_FOOT_BELOW_PX;
    let name_room = if at_foot {
        room
    } else {
        room - 3.0 * (u(SWITCH_CELL_PX) + 1.0) - 4.0
    };
    let mut y = head.top() + u(9.0);
    let name = elided(painter, clock, theme.tick_bold_font(), name_room);
    painter.text(pos2(left, y), Align2::LEFT_CENTER, name, theme.tick_bold_font(), c.ink2);
    y += u(15.0);
    if !ruler.prefix.is_empty() {
        let pre = format!("{}…", ruler.prefix);
        let galley = painter.layout_no_wrap(pre, theme.label_bold_font(), c.ink);
        if galley.size().x <= room {
            painter.galley(pos2(left, y - galley.size().y / 2.0), galley, c.ink);
        }
    }
    let cells = if at_foot {
        cells.map(|(r, s)| (r.translate(vec2(left - cells[0].0.left(), head.bottom() - u(17.0) - r.top())), s))
    } else {
        cells
    };
    if ruler.style.known() != RulerStyle::Compact {
        let what = match ruler.reference {
            Reference::Cursor => "offset from cursor",
            Reference::WindowStart => "offset from window start",
            Reference::Pinned => "offset from reference",
        };
        let galley = painter.layout_no_wrap(what.to_owned(), theme.ui_font(), c.ink3);
        if galley.size().x <= room && head.height() >= u(44.0) {
            painter.galley(pos2(left, head.bottom() - 6.0 - galley.size().y), galley, c.ink3);
        }
    }
    for (rect, style) in cells {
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
    let hair = Stroke::new(theme.sizes.hairline_px, c.line);
    painter.line_segment([head.right_top() - vec2(0.5, 0.0), head.right_bottom() - vec2(0.5, 0.0)], hair);
    painter.line_segment([head.left_bottom() - vec2(0.0, 0.5), head.right_bottom() - vec2(0.0, 0.5)], hair);
    cells
}

/// `text` cut with an ellipsis to fit `room` points.
fn elided(painter: &Painter, text: &str, font: FontId, room: f32) -> String {
    let fits = |t: &str| painter.layout_no_wrap(t.to_owned(), font.clone(), Color32::PLACEHOLDER).size().x <= room;
    if fits(text) {
        return text.to_owned();
    }
    let chars: Vec<char> = text.chars().collect();
    (1..chars.len())
        .rev()
        .map(|n| format!("{}…", chars.iter().take(n).collect::<String>()))
        .find(|t| fits(t))
        .unwrap_or_default()
}

/// The A B C cells at the head cell's top right, at ruler size `k`.
fn switch_cells(head: Rect, k: f32) -> [(Rect, RulerStyle); 3] {
    let cell = (SWITCH_CELL_PX * k).round();
    RulerStyle::ALL.map(|s| {
        let n = match s {
            RulerStyle::Vernier => 1.0,
            RulerStyle::Compact => 2.0,
            _ => 0.0,
        };
        let min = pos2(head.right() - 8.0 - 3.0 * (cell + 1.0) + n * (cell + 1.0), head.top() + 5.0);
        (Rect::from_min_size(min, vec2(cell, cell)), s)
    })
}

/// The head cell, live: a click on a switch cell answers the style picked.
pub fn show_head(ui: &Ui, head: Rect, theme: &Theme, ruler: &RulerLayout, clock: &str) -> Option<RulerStyle> {
    let cells = paint_head(ui.painter(), head, theme, ruler, clock);
    cells.into_iter().find_map(|(rect, style)| {
        let id = ui.id().with(("ruler-style", style.letter()));
        ui.interact(rect, id, Sense::click()).clicked().then_some(style)
    })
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
    let f = Frame { rect: body, o, k: comb.scale as f32 };
    painter.rect_filled(body, 0.0, c.surface);
    for t in &comb.ticks {
        let colour = if t.major { c.ink3 } else { c.ink4 }.gamma_multiply(t.alpha as f32);
        painter.line_segment(
            [f.sharp(t.along, 1.0), f.sharp(t.along, 1.0 + t.len as f32 * f.k)],
            Stroke::new(theme.sizes.hairline_px, colour),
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
        painter.extend(Shape::dashed_line(&line, Stroke::new(theme.sizes.hairline_px, c.ink2), 2.0, 2.0));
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

/// A second clock's head cell: its name, and how it relates to the host ("through map v3", "no map · own origin").
pub fn paint_clock_head(painter: &Painter, head: Rect, theme: &Theme, name: &str, relation: &str) {
    let c = &theme.colors;
    painter.rect_filled(head, 0.0, c.surface);
    let left = head.left() + 8.0;
    painter.text(pos2(left, head.top() + 8.0), Align2::LEFT_CENTER, name, theme.tick_bold_font(), c.ink2);
    let galley = painter.layout_no_wrap(relation.to_owned(), theme.ui_font(), c.ink3);
    if galley.size().x <= head.width() - 16.0 && head.height() >= 24.0 {
        painter.galley(pos2(left, head.top() + 14.0), galley, c.ink3);
    }
    let hair = Stroke::new(theme.sizes.hairline_px, c.line);
    painter.line_segment([head.right_top() - vec2(0.5, 0.0), head.right_bottom() - vec2(0.5, 0.0)], hair);
    painter.line_segment([head.left_bottom() - vec2(0.0, 0.5), head.right_bottom() - vec2(0.0, 0.5)], hair);
}
