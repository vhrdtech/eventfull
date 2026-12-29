//! What the figures of the Storage page are drawn with: marks in one mesh, a time scale with its axis, a legend, a
//! line that folds.

use egui::{
    Align2, Color32, CursorIcon, FontId, Mesh, Painter, Pos2, Rangef, Rect, Response, RichText, Role, Sense, Shape, Stroke, StrokeKind, Ui,
    Vec2, WidgetInfo, pos2, vec2,
};
use eventfull_time::{Clock, FloatSecs, Tick};
use eventfull_view::amount::Size;
use eventfull_view::inspect::contents::TimeSpan;
use eventfull_view::time_text::{clock_time, duration_on};
use ve_theme::shows_focus;

use crate::inspector::contents::draw::{self, AXIS_PX};
use crate::theme::Theme;

/// Left of a figure along time, for the names of its rows, in points.
pub(super) const LEFT_PX: f32 = 96.0;
/// A dash of an edge, and the hole after it.
const DASH_PX: f32 = 3.0;
/// The side of a legend's sign, and of the mark of a line that folds.
const SIGN_PX: f32 = 10.0;
/// A line at the pointer longer than this breaks: an error with a path in it.
const TIP_CHARS: usize = 90;
/// The digits of a size.
const SIZE_DIGITS: u8 = 3;

/// What every figure is drawn with.
#[derive(Clone, Copy)]
pub(super) struct Pen<'a> {
    pub(super) theme: &'a Theme,
    /// The track's colour.
    pub(super) colour: Color32,
    /// The clock the figures' ticks count on.
    pub(super) clock: Option<&'a Clock>,
    /// What one item of the track is called.
    pub(super) item: &'a str,
}

impl Pen<'_> {
    /// "1 sample", "2 samples", as the track calls what it holds.
    pub(super) fn items(&self, (from, end): (u64, u64)) -> String {
        counted(end.saturating_sub(from), self.item)
    }

    /// A tick as its clock writes it, as fine as `point`, the time one point of the figure covers; None writes it whole.
    pub(super) fn time(&self, tick: i64, point: Option<FloatSecs>) -> String {
        match self.clock {
            Some(c) => clock_time(c, Tick(tick), point).to_string(),
            None => format!("tick {tick}"),
        }
    }

    /// From one tick to another, and how long that is.
    pub(super) fn span(&self, (from, to): (i64, i64)) -> String {
        let long = i128::from(to) - i128::from(from);
        match self.clock {
            Some(c) if long > 0 => {
                let point = self.seconds(long as f64 / 1000.0);
                format!("{} to {}, {}", self.time(from, point), self.time(to, point), duration_on(c, long).brief())
            }
            None if long > 0 => format!("tick {from} to {to}"),
            _ => self.time(from, None),
        }
    }

    /// `ticks` in seconds.
    pub(super) fn seconds(&self, ticks: f64) -> Option<FloatSecs> {
        Some(FloatSecs::of(ticks / per_second(self.clock?)?))
    }
}

fn per_second(clock: &Clock) -> Option<f64> {
    let (num, den) = clock.ticks_per_second()?.parts();
    Some(num as f64 / den as f64)
}

/// `bytes` as a label writes them.
pub(super) fn size(bytes: u64) -> String {
    Size(bytes).label(SIZE_DIGITS).to_string()
}

/// "1 chunk", "2 chunks".
pub(super) fn counted(n: u64, one: &str) -> String {
    let s = if n == 1 { "" } else { "s" };
    format!("{} {one}{s}", eventfull_view::group_digits(n))
}

/// What the pointer does in a figure.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Pointed {
    /// The chunk under it, by its place in the file's list.
    pub(super) chunk: Option<usize>,
    /// The tick a click asks the cursor to go to.
    pub(super) cursor: Option<i64>,
}

impl Pointed {
    /// This, and what `other` has that this lacks.
    pub(super) fn or(self, other: Self) -> Self {
        Self {
            chunk: self.chunk.or(other.chunk),
            cursor: self.cursor.or(other.cursor),
        }
    }
}

/// Rectangles, edges and lines, the first two in one mesh.
#[derive(Debug, Default)]
pub(super) struct Marks {
    mesh: Mesh,
    over: Vec<Shape>,
}

impl Marks {
    pub(super) fn fill(&mut self, r: Rect, colour: Color32) {
        if r.is_positive() {
            self.mesh.add_colored_rect(r, colour);
        }
    }

    /// An edge `width` wide inside `r`.
    pub(super) fn edge(&mut self, r: Rect, width: f32, colour: Color32) {
        for side in sides(r, width) {
            self.fill(side, colour);
        }
    }

    /// The same, dashed.
    pub(super) fn dashed(&mut self, r: Rect, width: f32, colour: Color32) {
        for side in sides(r, width) {
            let down = side.height() > side.width();
            let long = if down { side.height() } else { side.width() };
            let mut at = 0.0;
            while at < long {
                let end = (at + DASH_PX).min(long);
                let dash = if down {
                    Rect::from_min_max(pos2(side.min.x, side.min.y + at), pos2(side.max.x, side.min.y + end))
                } else {
                    Rect::from_min_max(pos2(side.min.x + at, side.min.y), pos2(side.min.x + end, side.max.y))
                };
                self.fill(dash, colour);
                at += 2.0 * DASH_PX;
            }
        }
    }

    /// A line from the lower left to the upper right, over the mesh.
    pub(super) fn slash(&mut self, r: Rect, width: f32, colour: Color32) {
        self.over.push(Shape::line_segment([r.left_bottom(), r.right_top()], Stroke::new(width, colour)));
    }

    /// Both diagonals.
    pub(super) fn cross(&mut self, r: Rect, width: f32, colour: Color32) {
        self.slash(r, width, colour);
        self.over.push(Shape::line_segment([r.left_top(), r.right_bottom()], Stroke::new(width, colour)));
    }

    pub(super) fn paint(self, painter: &Painter) {
        if !self.mesh.is_empty() {
            painter.add(Shape::mesh(self.mesh));
        }
        painter.extend(self.over);
    }
}

fn sides(r: Rect, width: f32) -> [Rect; 4] {
    let across = vec2(r.width(), width);
    let down = vec2(width, r.height());
    [
        Rect::from_min_size(r.min, across),
        Rect::from_min_size(pos2(r.min.x, r.max.y - width), across),
        Rect::from_min_size(r.min, down),
        Rect::from_min_size(pos2(r.max.x - width, r.min.y), down),
    ]
}

/// Where the ticks of a figure lie across it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct TimeScale {
    from: i64,
    to: i64,
    left: f32,
    right: f32,
}

impl TimeScale {
    /// `from` to `to` over the points `left` to `right`; a single tick is given a tick's width.
    pub(super) fn new((from, to): (i64, i64), (left, right): (f32, f32)) -> Self {
        Self {
            from,
            to: to.max(from.saturating_add(1)),
            left,
            right: right.max(left + 1.0),
        }
    }

    fn ticks(&self) -> f64 {
        (i128::from(self.to) - i128::from(self.from)).max(1) as f64
    }

    pub(super) fn x(&self, tick: i64) -> f32 {
        let part = (i128::from(tick) - i128::from(self.from)) as f64 / self.ticks();
        self.left + (part.clamp(0.0, 1.0) * f64::from(self.right - self.left)) as f32
    }

    pub(super) fn tick(&self, x: f32) -> i64 {
        let part = f64::from((x - self.left) / (self.right - self.left)).clamp(0.0, 1.0);
        let at = i128::from(self.from) + (part * self.ticks()) as i128;
        i64::try_from(at).unwrap_or(self.to).min(self.to)
    }

    fn ticks_per_px(&self) -> f64 {
        self.ticks() / f64::from(self.right - self.left)
    }

    /// The time one point covers.
    pub(super) fn point(&self, pen: &Pen<'_>) -> Option<FloatSecs> {
        pen.seconds(self.ticks_per_px())
    }

    /// Draws the axis of `time` under a figure, at the cursor of `ui`; a figure on no clock has a bare line.
    pub(super) fn axis(&self, ui: &mut Ui, pen: &Pen<'_>, time: Option<&TimeSpan>) {
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), AXIS_PX));
        if !ui.is_rect_visible(rect) {
            return;
        }
        let x = Rangef::new(self.left, self.right);
        match time {
            Some(time) => draw::time_axis(ui.painter(), pen.theme, (x, rect.min.y), time),
            None => draw::axis(ui.painter(), pen.theme, (x, rect.min.y), &[], None),
        }
    }
}

/// A legend's sign.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Sign {
    /// Filled.
    Fill(Color32),
    /// An edge around a fill.
    Edge(Color32, Color32),
    /// A dashed edge around a fill.
    Dashed(Color32, Color32),
    /// A dashed edge with a line through it.
    Slash(Color32),
    /// An edge with a cross, around a fill.
    Cross(Color32, Color32),
}

impl Sign {
    /// Draws it over `r`; its lines through it only where `through`, as a narrow one has no room for them.
    pub(super) fn paint(self, marks: &mut Marks, r: Rect, (width, through): (f32, bool)) {
        match self {
            Self::Fill(fill) => marks.fill(r, fill),
            Self::Edge(edge, fill) => {
                marks.fill(r, fill);
                marks.edge(r, width, edge);
            }
            Self::Dashed(edge, fill) => {
                marks.fill(r, fill);
                marks.dashed(r, width, edge);
            }
            Self::Slash(edge) => {
                marks.dashed(r, width, edge);
                if through {
                    marks.slash(r, width, edge);
                }
            }
            Self::Cross(edge, fill) => {
                marks.fill(r, fill);
                marks.edge(r, width, edge);
                if through {
                    marks.cross(r, width, edge);
                }
            }
        }
    }
}

/// The signs of a figure, each with its word, under it.
pub(super) fn legend(ui: &mut Ui, theme: &Theme, signs: impl IntoIterator<Item = (Sign, String)>) {
    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
        for (sign, word) in signs {
            let (_, r) = ui.allocate_space(Vec2::splat(SIGN_PX));
            let mut marks = Marks::default();
            sign.paint(&mut marks, r, (theme.sizes.hairline_px, true));
            marks.paint(ui.painter());
            ui.label(RichText::new(word).font(theme.ui_font()).color(theme.colors.ink3));
            ui.add_space(8.0);
        }
    });
}

/// A line that opens and closes what is under it; whether it was clicked.
pub(super) fn fold(ui: &mut Ui, theme: &Theme, open: bool, text: &str) -> bool {
    let c = &theme.colors;
    let galley = ui.painter().layout_no_wrap(text.to_owned(), theme.ui_font(), c.ink2);
    let (rect, resp) = ui.allocate_exact_size(vec2(SIGN_PX + 6.0 + galley.size().x, galley.size().y + 6.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::DisclosureTriangle, true, open, text));
    let ink = if resp.hovered() { c.ink } else { c.ink3 };
    let mark = Rect::from_center_size(pos2(rect.min.x + SIGN_PX / 2.0, rect.center().y), Vec2::splat(7.0));
    let corners = if open {
        vec![mark.left_top(), mark.right_top(), mark.center_bottom()]
    } else {
        vec![mark.left_top(), mark.right_center(), mark.left_bottom()]
    };
    ui.painter().add(Shape::convex_polygon(corners, ink, Stroke::NONE));
    ui.painter().galley(pos2(rect.min.x + SIGN_PX + 6.0, rect.min.y + 3.0), galley, c.ink2);
    if shows_focus(&resp) {
        ui.painter()
            .rect_stroke(rect, 0.0, Stroke::new(theme.sizes.hairline_px, c.ink2), StrokeKind::Inside);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Shows `lines` at the pointer over a figure, the first one its name.
pub(super) fn tip(resp: Response, theme: &Theme, lines: &[String]) {
    resp.on_hover_ui_at_pointer(|ui| {
        crate::theme::compact(ui);
        for (i, line) in lines.iter().enumerate() {
            let text = RichText::new(line);
            let text = if i == 0 {
                text.font(theme.caption_font()).color(theme.colors.ink)
            } else {
                text.font(theme.ui_font()).color(theme.colors.ink2)
            };
            let label = egui::Label::new(text);
            let long = line.chars().count() > TIP_CHARS;
            ui.add(if long { label.wrap() } else { label.extend() });
        }
    });
}

/// `text` at `at`, cut where it is wider than `room`.
pub(super) fn text(painter: &Painter, (at, align): (Pos2, Align2), text: &str, (font, ink): (FontId, Color32), room: f32) {
    let (text, _) = crate::cut::fit(painter, text, &font, room);
    painter.text(at, align, text, font, ink);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scale_goes_both_ways_and_stops_at_its_ends() {
        let s = TimeScale::new((1_000, 3_000), (100.0, 300.0));
        assert_eq!((s.x(1_000), s.x(2_000), s.x(3_000)), (100.0, 200.0, 300.0));
        assert_eq!((s.x(0), s.x(9_000)), (100.0, 300.0));
        assert_eq!((s.tick(200.0), s.tick(0.0), s.tick(900.0)), (2_000, 1_000, 3_000));
        let one = TimeScale::new((i64::MAX, i64::MAX), (0.0, 10.0));
        assert_eq!(one.tick(5.0), i64::MAX, "the last tick of all has a place too");
        let all = TimeScale::new((i64::MIN, i64::MAX), (0.0, 10.0));
        assert!((all.x(0) - 5.0).abs() < 0.01);
    }
}
