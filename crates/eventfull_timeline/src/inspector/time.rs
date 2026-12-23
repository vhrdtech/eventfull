//! The section Time (TL-346): what each layer of a track covers with its holes, the clock it counts, and that clock's
//! maps to the others.

use std::sync::Arc;

use egui::{Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType, pos2, vec2};
use eventfull_time::{Tick, TickSpan};
use eventfull_view::holes::HoleKind;
use eventfull_view::inspect::made_from::run_short;
use eventfull_view::inspect::section::Section;
use eventfull_view::inspect::time::{HoleRow, MapFacts, Strip, StripMark, TimeFacts};
use ve_theme::shows_focus;

use super::parts;
use super::read::{Reader, Reading};
use super::section::{InspectorAsk, InspectorSection, SectionCx, Stamp};
use super::table::{Cell, Row, halves, say, table};
use crate::cut::{self, Cut};
use crate::holes::look;
use crate::theme::Theme;
use crate::unrecorded::hatch;

/// The width of the strips' names, in points.
const NAMES_PX: f32 = 170.0;
/// A strip's height, and the room under it.
const STRIP_PX: (f32, f32) = (22.0, 8.0);
/// A strip's data, from its top and bottom.
const DATA_INSET_PX: f32 = 5.0;
/// The least width of a mark.
const MARK_MIN_PX: f32 = 1.0;
/// Half the width a hole narrower than it answers the pointer over.
const HOLE_REACH_PX: f32 = 3.0;
/// The length of an axis' ticks.
const TICK_PX: f32 = 4.0;
/// Between two texts under an axis.
const TICK_GAP_PX: f32 = 12.0;
/// A sample of a hole's look beside its name.
const SAMPLE_PX: egui::Vec2 = vec2(18.0, 12.0);
/// A hatch's line.
const HATCH_LINE_PX: f32 = 0.8;
/// Between the parts of the line that names the looks.
const LEGEND_GAP_PX: f32 = 8.0;
/// Where nothing is known.
const DASH: &str = "–";

/// The section, and what it has read.
#[derive(Debug, Default)]
pub(super) struct TimeSection {
    time: Reader<Stamp, TimeFacts>,
}

impl InspectorSection for TimeSection {
    fn section(&self) -> Section {
        Section::Time
    }

    fn fact(&self, _cx: &SectionCx<'_>) -> Option<String> {
        self.time.reading().ready().map(TimeFacts::fact)
    }

    fn ui(&mut self, ui: &mut Ui, cx: &SectionCx<'_>) -> Option<InspectorAsk> {
        let theme = cx.theme;
        let (store, tracks, lane) = (Arc::clone(cx.store), Arc::clone(cx.tracks), cx.lane);
        let time = self.time.get(ui.ctx(), cx.stamp(ui.ctx()), move || {
            let read = || TimeFacts::read(&store, &store.timeline()?, (&tracks, lane));
            read().map_err(|e| e.to_string())
        });
        let time = match time {
            Reading::Ready(time) => time,
            Reading::Waiting => {
                parts::heading(ui, theme, "What it covers", "");
                say(ui, theme, "Reading the layers…", theme.colors.ink3);
                return None;
            }
            Reading::Failed(why) => {
                parts::heading(ui, theme, "What it covers", "");
                say(ui, theme, &format!("The layers could not be read: {why}"), theme.colors.error);
                return None;
            }
        };
        let beside = if time.length.is_empty() { time.covers.clone() } else { format!("{}, {}", time.covers, time.length) };
        parts::heading(ui, theme, "What it covers", &beside);
        let mut to = strips_ui(ui, cx, time);
        for strip in &time.strips {
            if let Some(trouble) = &strip.trouble {
                say(ui, theme, &format!("{}: {trouble}", strip.name()), theme.colors.error);
            }
        }
        legend_ui(ui, theme, time);
        to = to.or(holes_ui(ui, theme, &time.holes));
        halves(ui, |ui| maps_ui(ui, theme, time), |ui| clock_ui(ui, theme, time));
        parts::quiet(ui, theme, &time.foot());
        to.map(|tick| InspectorAsk::At(time.clock.key, tick))
    }
}

/// Where the ticks of a span lie from left to right.
#[derive(Clone, Copy)]
struct Along {
    span: TickSpan,
    left: f32,
    right: f32,
}

impl Along {
    /// The ticks of the span as a number, at least one.
    #[expect(clippy::cast_precision_loss, reason = "a place on the screen")]
    fn ticks(self) -> f64 {
        (i128::from(self.span.end().0) - i128::from(self.span.start().0)).max(1) as f64
    }

    #[expect(clippy::cast_precision_loss, clippy::cast_possible_truncation, reason = "a place on the screen")]
    fn x(self, t: Tick) -> f32 {
        let part = (i128::from(t.0) - i128::from(self.span.start().0)) as f64 / self.ticks();
        self.left + (part * f64::from(self.right - self.left)) as f32
    }

    /// The tick at `x`, within the span.
    #[expect(clippy::cast_possible_truncation, reason = "a share of the span's ticks, which fit")]
    fn tick(self, x: f32) -> Tick {
        let part = f64::from((x - self.left) / (self.right - self.left).max(1.0)).clamp(0.0, 1.0);
        let past = (part * self.ticks()).round() as i128;
        let at = (i128::from(self.span.start().0) + past).min(i128::from(self.span.end().0));
        Tick(i64::try_from(at).unwrap_or(self.span.end().0))
    }

    /// `mark` between `top` and `bottom`, at least [MARK_MIN_PX] wide.
    fn rect(self, mark: TickSpan, (top, bottom): (f32, f32)) -> Rect {
        let left = self.x(mark.start());
        Rect::from_min_max(pos2(left, top), pos2(self.x(mark.end()).max(left + MARK_MIN_PX), bottom))
    }
}

/// Draws a strip per layer, the newest on top, over one axis. Gives the tick a click asks for.
fn strips_ui(ui: &mut Ui, cx: &SectionCx<'_>, time: &TimeFacts) -> Option<Tick> {
    let theme = cx.theme;
    let Some(span) = time.span else {
        say(ui, theme, "No layer holds anything yet.", theme.colors.ink2);
        return None;
    };
    let mut to = None;
    let mut cuts = Vec::new();
    for (at, strip) in time.strips.iter().enumerate() {
        let (_, r) = ui.allocate_space(vec2(ui.available_width(), STRIP_PX.0));
        ui.add_space(STRIP_PX.1);
        let along = Along { span, left: r.min.x + NAMES_PX, right: r.max.x };
        name_ui(ui, theme, strip, r.with_max_x(along.left), &mut cuts);
        to = to.or(strip_ui(ui, cx, (strip, at), (along, r.with_min_x(along.left))));
    }
    cut::show(ui, &cuts);
    axis_ui(ui, theme, span, &time.axis);
    to
}

/// Writes a strip's name in `r`.
fn name_ui(ui: &Ui, theme: &Theme, strip: &Strip, r: Rect, cuts: &mut Vec<Cut>) {
    let full = if strip.live { format!("{}, being written", strip.name()) } else { strip.name() };
    let ink = if strip.trouble.is_some() { theme.colors.error } else { theme.colors.ink2 };
    let (shown, was_cut) = cut::fit(ui.painter(), &full, &theme.label_font(), r.width() - LEGEND_GAP_PX);
    let rect = ui
        .painter()
        .text(r.left_center(), egui::Align2::LEFT_CENTER, &shown, theme.label_font(), ink);
    if was_cut {
        cuts.push(Cut { rect, shown, full });
    }
}

/// Draws the layer `at` in `r`: its data in the track's colour, its holes each by its look. Gives the tick a click asks
/// for: a hole's start, else the one under the pointer.
fn strip_ui(ui: &Ui, cx: &SectionCx<'_>, (strip, at): (&Strip, usize), (along, r): (Along, Rect)) -> Option<Tick> {
    let theme = cx.theme;
    let c = &theme.colors;
    let painter = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    painter.rect_filled(r, 0.0, c.surface);
    if let Some(reach) = strip.reach {
        painter.rect_filled(along.rect(reach, (r.min.y, r.max.y)), 0.0, c.stripe);
    }
    for mark in &strip.marks {
        match mark.hole {
            None => {
                let data = along.rect(mark.span, (r.min.y + DATA_INSET_PX, r.max.y - DATA_INSET_PX));
                painter.rect_filled(data, 0.0, cx.colour);
            }
            Some(kind) => hole_ui(&painter, theme, kind, along.rect(mark.span, (r.min.y, r.max.y))),
        }
    }
    let response = ui.interact(r, ui.id().with(("inspector-strip", at)), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, format!("{}: {}", strip.name(), strip.covers)));
    if shows_focus(&response) {
        painter.rect_stroke(r, 0.0, Stroke::new(theme.sizes.hairline_px, c.ink2), StrokeKind::Inside);
    }
    let start = strip.reach.map(TickSpan::start);
    let Some(pointer) = response.interact_pointer_pos().or(response.hover_pos()) else {
        return start.filter(|_| response.clicked());
    };
    let near = |m: &&StripMark| {
        let hole = along.rect(m.span, (r.min.y, r.max.y)).expand2(vec2(HOLE_REACH_PX, 0.0));
        m.hole.is_some() && hole.x_range().contains(pointer.x)
    };
    let hole = strip.marks.iter().rev().find(near);
    let clicked = response.clicked();
    response.on_hover_text(match hole.and_then(|m| m.hole.map(|kind| (kind, m.count))) {
        Some((kind, 1)) => format!("{}\nClick: the cursor goes to its start.", kind.title()),
        Some((kind, n)) => format!("{}, {n} times\nClick: the cursor goes to the first.", kind.title()),
        None => format!("{}: {}\nClick: the cursor goes there.", strip.name(), strip.covers),
    });
    clicked.then(|| hole.map_or_else(|| along.tick(pointer.x), |m| m.span.start()))
}

/// Draws a hole of `kind` over `r`, as a lane does.
fn hole_ui(painter: &egui::Painter, theme: &Theme, kind: HoleKind, r: Rect) {
    let look = look(&theme.colors, kind);
    painter.rect_filled(r, 0.0, theme.colors.bg);
    painter.rect_filled(r, 0.0, look.fill);
    if let Some((lean, ink)) = look.hatch {
        hatch(&painter.with_clip_rect(r.intersect(painter.clip_rect())), r, lean, Stroke::new(HATCH_LINE_PX, ink));
    }
    if let Some(ink) = look.edges {
        let line = Stroke::new(theme.sizes.hairline_px, ink);
        painter.vline(r.min.x, r.y_range(), line);
        painter.vline(r.max.x, r.y_range(), line);
    }
}

/// Draws the axis under the strips: a short line at each mark, and its text where the one before leaves room.
fn axis_ui(ui: &mut Ui, theme: &Theme, span: TickSpan, axis: &[(Tick, String)]) {
    let (_, r) = ui.allocate_space(vec2(ui.available_width(), TICK_PX + 2.0 * theme.sizes.text_tick_px));
    let along = Along { span, left: r.min.x + NAMES_PX, right: r.max.x };
    let line = Stroke::new(theme.sizes.hairline_px, theme.colors.ink4);
    ui.painter().hline(along.left..=along.right, r.min.y, line);
    let mut free = f32::NEG_INFINITY;
    for (at, text) in axis {
        let x = along.x(*at);
        ui.painter().vline(x, r.min.y..=r.min.y + TICK_PX, line);
        let galley = ui.painter().layout_no_wrap(text.clone(), theme.tick_font(), theme.colors.ink3);
        let wide = galley.size().x;
        let left = (x - wide / 2.0).clamp(along.left, (along.right - wide).max(along.left));
        if left >= free {
            free = left + wide + TICK_GAP_PX;
            ui.painter().galley(pos2(left, r.min.y + TICK_PX + 1.0), galley, theme.colors.ink3);
        }
    }
}

/// Names each kind of hole there is by its look, with how many and how long.
fn legend_ui(ui: &mut Ui, theme: &Theme, time: &TimeFacts) {
    if time.span.is_some() && time.counts.is_empty() && time.bare.is_none() {
        say(ui, theme, "No gaps.", theme.colors.ink2);
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = LEGEND_GAP_PX;
        for count in &time.counts {
            let (r, _) = ui.allocate_exact_size(SAMPLE_PX, Sense::hover());
            hole_ui(&ui.painter().with_clip_rect(r.expand(1.0)), theme, count.kind, r);
            let text = format!("{}: {}, {}", count.kind.title(), count.count, count.length);
            ui.label(egui::RichText::new(text).font(theme.ui_font()).color(theme.colors.ink2));
            ui.add_space(LEGEND_GAP_PX);
        }
    });
    if let Some(bare) = &time.bare {
        say(ui, theme, bare, theme.colors.ink2);
    }
}

/// Draws the table of the holes; a click on one gives its start.
fn holes_ui(ui: &mut Ui, theme: &Theme, holes: &[HoleRow]) -> Option<Tick> {
    if holes.is_empty() {
        return None;
    }
    parts::heading(ui, theme, "Gaps", "");
    let row = |h: &HoleRow| {
        let length = if h.length.is_empty() { DASH } else { &h.length };
        let title = Cell::say(theme, h.kind.title());
        let title = if h.kind == HoleKind::Damaged { title.ink(theme.colors.error) } else { title };
        let (at, length) = (Cell::value(theme, &h.at), Cell::value(theme, length).right());
        Row::new([title, at, length, Cell::value(theme, run_short(h.run)), Cell::say(theme, &h.why)]).click("The cursor goes to its start")
    };
    let rows: Vec<Row> = holes.iter().map(row).collect();
    let clicked = table(ui, theme, &["kind", "where", "length", "run", "why"], &rows, 4)?;
    holes.get(clicked).map(|h| h.start)
}

/// Draws the maps of the clock to the others.
fn maps_ui(ui: &mut Ui, theme: &Theme, time: &TimeFacts) {
    parts::heading(ui, theme, "Its clock against others", "");
    let row = |m: &MapFacts| {
        let says = match &m.unmapped {
            Some(unmapped) => format!("{}. {unmapped}", m.source),
            None => m.source.clone(),
        };
        let start = m.start_at.clone().unwrap_or_else(|| DASH.to_owned());
        Row::new([
            Cell::value(theme, &m.to),
            Cell::value(theme, start),
            Cell::value(theme, &m.error).right(),
            Cell::value(theme, &m.drift).right(),
            Cell::say(theme, says),
        ])
    };
    let rows: Vec<Row> = time.maps.iter().map(row).collect();
    if !rows.is_empty() {
        table(ui, theme, &["clock", "at the start here", "error", "drift", "says"], &rows, 4);
    } else if time.maps_left.is_empty() {
        say(ui, theme, "The project has no other clock.", theme.colors.ink2);
    }
    if !time.maps_left.is_empty() {
        say(ui, theme, &time.maps_left, theme.colors.ink2);
    }
    for trouble in &time.trouble {
        say(ui, theme, trouble, theme.colors.error);
    }
}

/// Draws what the clock is.
fn clock_ui(ui: &mut Ui, theme: &Theme, time: &TimeFacts) {
    parts::heading(ui, theme, "The clock it counts", "");
    let pair = |name: &str, value: &str| Row::new([Cell::say(theme, name), Cell::value(theme, value)]);
    let clock = &time.clock;
    let mut rows = vec![
        pair("Name", &clock.name),
        Row::new([Cell::say(theme, "Its zero"), Cell::say(theme, clock.origin).ink(theme.colors.ink)]),
        pair("Rate", &clock.rate),
        pair("A tick", &clock.tick),
    ];
    if let Some(resolution) = &clock.resolution {
        rows.push(pair("Tells apart", resolution));
    }
    table(ui, theme, &[], &rows, 1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_place_on_a_strip_gives_its_tick_back_over_the_whole_of_time() {
        let span = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("ordered");
        let all = Along { span, left: 0.0, right: 100.0 };
        assert_eq!((all.tick(-5.0), all.tick(105.0)), (Tick(i64::MIN), Tick(i64::MAX)));
        assert_eq!(all.x(Tick(0)), 50.0);
        let some = Along { span: TickSpan::new(Tick(100), Tick(300)).expect("ordered"), left: 10.0, right: 20.0 };
        assert_eq!(some.tick(15.0), Tick(200));
        assert_eq!(some.x(Tick(200)), 15.0);
        let hole = some.rect(TickSpan::new(Tick(150), Tick(150)).expect("ordered"), (0.0, 1.0));
        assert_eq!(hole.width(), MARK_MIN_PX, "a hole of no length still shows");
    }
}
