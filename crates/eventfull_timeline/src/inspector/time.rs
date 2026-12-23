//! The section Time (TL-346): what each layer of a track covers with its holes, the clock it counts, and that clock's
//! maps to the others.

use std::sync::Arc;

use egui::{Rect, Sense, Stroke, StrokeKind, Ui, WidgetInfo, WidgetType, pos2, vec2};
use eventfull_time::{Tick, TickSpan};
use eventfull_view::group_digits;
use eventfull_view::holes::HoleKind;
use eventfull_view::inspect::made_from::run_short;
use eventfull_view::inspect::section::Section;
use eventfull_view::inspect::time::{HoleCount, HoleRow, MapFacts, Strip, StripMark, TimeFacts};
use ve_theme::shows_focus;

use super::parts::{self, Cell, Look, Row, RowRole, Table, TableClick};
use super::read::{Reader, Reading};
use super::section::{InspectorAsk, InspectorSection, SectionCx, Stamp};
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
    read: Reader<Stamp, Arc<TimeFacts>>,
    page: Option<Page>,
}

/// The tables over what was read.
#[derive(Debug)]
struct Page {
    of: Arc<TimeFacts>,
    holes: Table,
    maps: Table,
    clock: Table,
}

impl InspectorSection for TimeSection {
    fn section(&self) -> Section {
        Section::Time
    }

    fn fact(&self, _cx: &SectionCx<'_>) -> Option<String> {
        self.read.reading().ready().map(|time| time.fact())
    }

    fn is_reading(&self) -> bool {
        self.read.is_reading()
    }

    fn ui(&mut self, ui: &mut Ui, cx: &SectionCx<'_>) -> Option<InspectorAsk> {
        const TITLE: &str = "What it covers";
        let theme = cx.theme;
        let (store, tracks, lane) = (Arc::clone(cx.store), Arc::clone(cx.tracks), cx.lane);
        let read = self.read.get(ui.ctx(), cx.stamp(ui.ctx()), move || {
            let read = || TimeFacts::read(&store, (&tracks, lane));
            read().map(Arc::new).map_err(|e| e.to_string())
        });
        let time = match read {
            Reading::Ready(time) => time,
            Reading::Waiting => {
                parts::heading(ui, theme, TITLE, "");
                parts::quiet(ui, theme, "Reading the layers of the track.");
                return None;
            }
            Reading::Failed(why) => {
                parts::heading(ui, theme, TITLE, "");
                parts::trouble(ui, theme, &format!("The layers could not be read: {why}"));
                return None;
            }
        };
        if self.page.as_ref().is_none_or(|p| !Arc::ptr_eq(&p.of, time)) {
            self.page = Some(Page::new(time));
        }
        let page = self.page.as_mut()?;
        let beside = if time.length.is_empty() {
            time.covers.clone()
        } else {
            format!("{}, {}", time.covers, time.length)
        };
        parts::heading(ui, theme, TITLE, &beside);
        let mut to = strips_ui(ui, cx, time);
        for strip in &time.strips {
            if let Some(trouble) = &strip.trouble {
                parts::trouble(ui, theme, &format!("{}: {trouble}", strip.name()));
            }
        }
        legend_ui(ui, theme, time);
        if !time.holes.is_empty() {
            parts::heading(ui, theme, "Gaps", "");
            if let Some(TableClick::Row(at)) = page.holes.show(ui, theme, "time-holes") {
                to = time.holes.get(at).and_then(|h| h.start);
            }
        }
        let Page { maps, clock, .. } = page;
        parts::halves(
            ui,
            |ui| maps_ui(ui, theme, time, maps),
            |ui| {
                parts::heading(ui, theme, "The clock it counts", "");
                clock.show(ui, theme, "time-clock");
            },
        );
        parts::quiet(ui, theme, &time.foot());
        to.map(|tick| InspectorAsk::Cursor { clock: time.clock.key, tick })
    }
}

impl Page {
    fn new(time: &Arc<TimeFacts>) -> Self {
        let name = |text: &str| Cell::new(text, Look::Name);
        let words = |text: &str| Cell::new(text, Look::Words);
        let or_dash = |text: &str| name(if text.is_empty() { DASH } else { text });
        let hole = |h: &HoleRow| Row {
            role: match h.start {
                Some(_) => RowRole::Pick { picked: false },
                None => RowRole::Plain,
            },
            ..Row::plain([
                words(h.kind.title()),
                name(&h.at),
                or_dash(&h.length),
                name(&run_short(h.run)),
                words(&h.why),
            ])
        };
        let map = |m: &MapFacts| {
            let says = match &m.unmapped {
                Some(unmapped) => format!("{}. {unmapped}", m.source),
                None => m.source.clone(),
            };
            let start = or_dash(m.start_at.as_deref().unwrap_or_default());
            Row::plain([name(&m.to), start, name(&m.error), name(&m.drift), words(&says)])
        };
        let c = &time.clock;
        let pair = |what: &str, value: Cell| Row::plain([words(what), value]);
        let mut clock = vec![
            pair("Name", name(&c.name)),
            pair("Its zero", words(c.origin)),
            pair("Rate", name(&c.rate)),
            pair("A tick", name(&c.tick)),
        ];
        clock.extend(c.resolution.as_deref().map(|r| pair("Tells apart", name(r))));
        Self {
            of: Arc::clone(time),
            holes: Table::new(["kind", "where", "length", "run", "why"], Some(4), time.holes.iter().map(hole).collect()),
            maps: Table::new(
                ["clock", "at the start here", "error", "drift", "says"],
                Some(4),
                time.maps.iter().map(map).collect(),
            ),
            clock: Table::new(["", ""], Some(1), clock),
        }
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
        parts::say(ui, theme, "No layer holds anything yet.");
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
    let full = if strip.live {
        format!("{}, being written", strip.name())
    } else {
        strip.name()
    };
    let ink = if strip.trouble.is_some() {
        theme.colors.error
    } else {
        theme.colors.ink2
    };
    let (shown, was_cut) = cut::fit(ui.painter(), &full, &theme.label_font(), r.width() - LEGEND_GAP_PX);
    let rect = ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, &shown, theme.label_font(), ink);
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
        Some((kind, n)) => {
            format!("{}, {} times\nClick: the cursor goes to the first.", kind.title(), group_digits(n as u64))
        }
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
        parts::say(ui, theme, "No gaps.");
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = LEGEND_GAP_PX;
        for count in &time.counts {
            let (r, _) = ui.allocate_exact_size(SAMPLE_PX, Sense::hover());
            hole_ui(&ui.painter().with_clip_rect(r.expand(1.0)), theme, count.kind, r);
            ui.label(egui::RichText::new(count_text(count)).font(theme.ui_font()).color(theme.colors.ink2));
            ui.add_space(LEGEND_GAP_PX);
        }
    });
    if let Some(bare) = &time.bare {
        parts::say(ui, theme, bare);
    }
}

/// How many holes of a kind there are and how long they take: `Gap: 1 100, 3 s`.
fn count_text(count: &HoleCount) -> String {
    let many = format!("{}: {}", count.kind.title(), group_digits(count.count as u64));
    if count.length.is_empty() {
        many
    } else {
        format!("{many}, {}", count.length)
    }
}

/// Draws the maps of the clock to the others.
fn maps_ui(ui: &mut Ui, theme: &Theme, time: &TimeFacts, table: &mut Table) {
    parts::heading(ui, theme, "Its clock against others", "");
    if !time.maps.is_empty() {
        table.show(ui, theme, "time-maps");
    }
    if !time.maps_left.is_empty() {
        parts::say(ui, theme, &time.maps_left);
    }
    for trouble in &time.trouble {
        parts::trouble(ui, theme, trouble);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_count_of_holes_has_its_digits_grouped_and_its_length_where_known() {
        let mut count = HoleCount { kind: HoleKind::Gap, count: 1_100, length: "3 s".to_owned() };
        let title = HoleKind::Gap.title();
        assert_eq!(count_text(&count), format!("{title}: {}, 3 s", group_digits(1_100)));
        count.length.clear();
        assert_eq!(count_text(&count), format!("{title}: {}", group_digits(1_100)), "no comma after it");
    }

    #[test]
    fn a_place_on_a_strip_gives_its_tick_back_over_the_whole_of_time() {
        let span = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("ordered");
        let all = Along { span, left: 0.0, right: 100.0 };
        assert_eq!((all.tick(-5.0), all.tick(105.0)), (Tick(i64::MIN), Tick(i64::MAX)));
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(near(all.x(Tick(0)), 50.0), "{}", all.x(Tick(0)));
        let some = Along {
            span: TickSpan::new(Tick(100), Tick(300)).expect("ordered"),
            left: 10.0,
            right: 20.0,
        };
        assert_eq!(some.tick(15.0), Tick(200));
        assert!(near(some.x(Tick(200)), 15.0), "{}", some.x(Tick(200)));
        let hole = some.rect(TickSpan::new(Tick(150), Tick(150)).expect("ordered"), (0.0, 1.0));
        assert!(near(hole.width(), MARK_MIN_PX), "a hole of no length still shows");
    }
}
