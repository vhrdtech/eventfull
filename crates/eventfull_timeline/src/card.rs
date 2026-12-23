//! Cards: what a tooltip and a host's rows in an info window show, drawn one way (TL-144).
//!
//! A title with its mark, a line under it, then rows of name and value in groups under headings: names dimmed, numbers
//! in mono aligned on their decimal mark, units in a column of their own, a colour swatch before a category's name and
//! a bar after a size.
//!
//! [Card] draws a card's parts into a `Ui`. [quick] draws a card at a glance, [no_data] the one over a stretch without
//! data, both in the one order of lines (TL-55). [items] is the tooltip over an event lane's items, [values] over a
//! series lane, [summary] over a lane's name.

use std::sync::Arc;

use egui::text::{LayoutJob, TextWrapping};
use egui::{Color32, FontId, Frame, Galley, Label, Margin, Rect, RichText, Sense, Stroke, StrokeKind, TextWrapMode, Ui, pos2, vec2};
use eventfull_store::ItemTimes;
use eventfull_time::{Clock, FloatSecs, Tick, TickSpan};
use eventfull_view::card::{CARD_TEXT_LINES_MAX, CardClock, CardLine, Distance, Foot, KeyValue, Mark, QuickCard, Row, Tone, WhenText};
use eventfull_view::decode::Tooltip;
use eventfull_view::events::Checked;
use eventfull_view::no_data::{Lead, NoDataCard};
use eventfull_view::status::StateKind;
use eventfull_view::time_text::clock_time;

use crate::cut::{fit, fit_middle};
use crate::head::{HeadState, LIGHT_PX};
use crate::theme::{CATEGORIES, Theme};

/// Above a group's heading, in points.
const GROUP_GAP_PX: f32 = 6.0;
/// Between a row's name and its value, in points.
const COLUMN_GAP_PX: f32 = 10.0;
/// The least width of a row's name in an info window, so the values of its groups line up, in points.
const NAME_COLUMN_PX: f32 = 72.0;
/// Between a mark and its name, a value, its unit and its bar, in points.
const VALUE_GAP_PX: f32 = 4.0;
/// A category's swatch: its side, in points.
const SWATCH_PX: f32 = 9.0;
/// A size bar: its length and thickness, in points.
pub(crate) const BAR_PX: (f32, f32) = (60.0, 6.0);
/// The corner of a swatch or a bar, in points.
const GLYPH_CORNER_PX: f32 = 2.0;
/// A quick card's width at most, its frame included, in points.
pub const QUICK_WIDTH_PX_MAX: f32 = 320.0;
/// The room between a card's frame and its lines, in points.
const MARGIN: Margin = Margin { left: 9, right: 9, top: 6, bottom: 7 };
/// The width a quick card's text wraps at, in points.
const TEXT_WIDTH_PX: f32 = 270.0;
/// Between a line's left and right parts, and between two distances, in points.
const PARTS_GAP_PX: f32 = 14.0;
/// Above and under a foot's hairline, in points.
const FOOT_GAP_PX: f32 = 4.0;
/// Beside a foot's key in its box, in points.
const KEY_MARGIN: Margin = Margin { left: 3, right: 3, top: 0, bottom: 0 };
/// The widget key that pins a card (TL-352).
pub(crate) const PIN_KEY: &str = "card.pin";
/// What a foot says its key does where the card has no more to name.
const PINS: &str = "pin";
/// Between two lines of a quick card, in points.
const LINE_GAP_PX: f32 = 2.0;

/// The frame of a card over the lanes: raised, with a thin edge.
pub fn frame(theme: &Theme) -> Frame {
    let c = &theme.colors;
    Frame::new()
        .fill(c.raised)
        .stroke(Stroke::new(theme.sizes.hairline_px, c.ink4))
        .corner_radius(theme.sizes.corner_px)
        .inner_margin(MARGIN)
}

/// The widest line of a quick card.
fn quick_room(theme: &Theme) -> f32 {
    QUICK_WIDTH_PX_MAX - MARGIN.sum().x - 2.0 * theme.sizes.hairline_px
}

/// A card being drawn into a `Ui`, part by part, in `theme`'s fonts and colours.
pub struct Card<'u> {
    ui: &'u mut Ui,
    theme: &'u Theme,
}

impl<'u> Card<'u> {
    /// A card drawn into `ui`.
    pub fn new(ui: &'u mut Ui, theme: &'u Theme) -> Self {
        Self { ui, theme }
    }

    /// The title: `mark` before it, `aside` dimmed after it (an item's number).
    pub fn title(&mut self, title: &str, mark: Mark, aside: &str) {
        let theme = self.theme;
        self.ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = VALUE_GAP_PX;
            glyph(ui, theme, mark);
            ui.label(RichText::new(title).font(theme.caption_font()).color(theme.colors.ink));
            if !aside.is_empty() {
                ui.label(RichText::new(aside).font(theme.label_font()).color(theme.colors.ink3));
            }
        });
    }

    /// A line under the title: a track's kind, an item's time.
    pub fn line(&mut self, text: &str) {
        let text = RichText::new(text).font(self.theme.label_font()).color(self.theme.colors.ink2);
        self.ui.add(Label::new(text).wrap_mode(TextWrapMode::Extend));
    }

    /// A group's heading, set apart from what is above.
    pub fn heading(&mut self, name: &str) {
        self.ui.add_space(GROUP_GAP_PX);
        self.ui.label(RichText::new(name).font(self.theme.heading_font()).color(self.theme.colors.ink2));
    }

    /// Body text: a note, a value of its own.
    pub fn text(&mut self, text: &str) {
        self.ui.label(RichText::new(text).font(self.theme.ui_font()).color(self.theme.colors.ink));
    }

    /// A last dim line: how many more items there are.
    pub fn note(&mut self, text: &str) {
        self.ui.label(RichText::new(text).font(self.theme.ui_font()).color(self.theme.colors.ink3));
    }

    /// A line between the parts of a card about different items.
    pub fn rule(&mut self) {
        self.ui.separator();
    }

    /// Draws `rows` in aligned columns, a new group under its heading at each row that has one.
    pub fn rows<'r>(&mut self, rows: impl IntoIterator<Item = Row<'r>>) {
        let rows: Vec<Row<'r>> = rows.into_iter().collect();
        for group in rows.chunk_by(|_, next| next.heading.is_none()) {
            if let Some(h) = group.first().and_then(|r| r.heading) {
                self.heading(h);
            }
            self.ui.scope(|ui| {
                ui.spacing_mut().item_spacing.y /= 2.0;
                columns(ui, self.theme, group, (NAME_COLUMN_PX, f32::INFINITY));
            });
        }
    }
}

/// Where the columns of a group of rows start, from its left edge, in points.
struct Columns {
    /// The values.
    value: f32,
    /// The decimal marks of its numbers.
    mark: f32,
    /// The units of its numbers.
    unit: f32,
}

/// The width of `text` in `font`.
fn width(ui: &Ui, text: &str, font: &FontId) -> f32 {
    ui.painter().layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER).size().x
}

/// The value of a number split at its decimal mark: its whole part, then the mark and its decimals; None for a text.
pub(crate) fn number<'r>(r: &Row<'r>) -> Option<(&'r str, &'r str)> {
    r.value.split_at_checked(r.decimal_mark()?)
}

/// Draws one group's `rows`: names, numbers aligned on their decimal mark with their units in a column, texts from the
/// values' left edge. The names take `name_min` points at least; a text longer than fits in `room` is cut in its middle.
fn columns(ui: &mut Ui, theme: &Theme, rows: &[Row<'_>], (name_min, room): (f32, f32)) {
    let (name_font, value_font) = (theme.ui_font(), theme.label_font());
    let swatch = |r: &Row<'_>| match r.mark {
        Mark::Category(_) => SWATCH_PX + VALUE_GAP_PX,
        Mark::None | Mark::Bar { .. } => 0.0,
    };
    let names = rows.iter().map(|r| swatch(r) + width(ui, r.name, &name_font)).fold(name_min, f32::max);
    let parts = || rows.iter().filter_map(number);
    let whole = parts().map(|(w, _)| width(ui, w, &value_font)).fold(0.0, f32::max);
    let decimals = parts().map(|(_, d)| width(ui, d, &value_font)).fold(0.0, f32::max);
    let value = names + COLUMN_GAP_PX;
    let at = Columns {
        value,
        mark: value + whole,
        unit: value + whole + decimals + VALUE_GAP_PX,
    };
    for r in rows {
        row(ui, theme, r, (&at, room));
    }
}

/// One row: its name dimmed, its value, its unit, its bar.
fn row(ui: &mut Ui, theme: &Theme, r: &Row<'_>, (at, room): (&Columns, f32)) {
    let c = &theme.colors;
    let font = theme.label_font();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let left = ui.cursor().min.x;
        let go_to = |ui: &mut Ui, x: f32| ui.add_space((left + x - ui.cursor().min.x).max(0.0));
        let mut ink = c.ink;
        if let Mark::Category(n) = r.mark {
            glyph(ui, theme, r.mark);
            ui.add_space(VALUE_GAP_PX);
            ink = category(theme, n).0;
        }
        ui.label(RichText::new(r.name).font(theme.ui_font()).color(c.ink3));
        if let Some((whole, _)) = number(r) {
            go_to(ui, at.mark - width(ui, whole, &font));
            ui.label(RichText::new(r.value).font(font.clone()).color(ink));
            go_to(ui, at.unit);
        } else {
            go_to(ui, at.value);
            let unit = if r.unit.is_empty() {
                0.0
            } else {
                VALUE_GAP_PX + width(ui, r.unit, &font)
            };
            let text = fit_middle(ui.painter(), r.value, &font, room - at.value - unit);
            ui.label(RichText::new(text).font(font.clone()).color(ink));
            if !r.unit.is_empty() {
                ui.add_space(VALUE_GAP_PX);
            }
        }
        if !r.unit.is_empty() {
            ui.label(RichText::new(r.unit).font(font).color(c.ink3));
        }
        if matches!(r.mark, Mark::Bar { .. }) {
            ui.add_space(2.0 * VALUE_GAP_PX);
            glyph(ui, theme, r.mark);
        }
    });
}

/// A quick card being drawn: what stands at its right edge waits until its lines have set its width.
struct Quick<'u> {
    ui: &'u mut Ui,
    theme: &'u Theme,
    /// The texts at the right, each with the line it stands on.
    right: Vec<(Arc<Galley>, Rect)>,
    /// Where the foot's hairline runs.
    hairline: Option<f32>,
}

impl Quick<'_> {
    /// Draws what `add` draws, at least as wide as `ui` is now and [QUICK_WIDTH_PX_MAX] at most.
    fn show(ui: &mut Ui, theme: &Theme, add: impl FnOnce(&mut Quick<'_>)) {
        let edge = ui.min_rect().right();
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, LINE_GAP_PX);
            let mut card = Quick { ui, theme, right: Vec::new(), hairline: None };
            add(&mut card);
            let Quick { ui, right, hairline, .. } = card;
            let lines = ui.min_rect();
            let edge = edge.max(lines.right());
            for (text, line) in right {
                let at = Rect::from_min_max(pos2(edge - text.size().x, line.top()), pos2(edge, line.bottom()));
                ui.put(at, Label::new(text).wrap_mode(TextWrapMode::Extend));
            }
            if let Some(y) = hairline {
                let edge_stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.line);
                ui.painter().hline(lines.left()..=edge, y, edge_stroke);
            }
        });
    }

    /// A line of what `left` draws with `right`, a text, its font and ink, at the card's right edge. `left` is given the
    /// room it has.
    fn parts(&mut self, right: Option<(String, FontId, Color32)>, left: impl FnOnce(&mut Ui, &Theme, f32)) {
        let theme = self.theme;
        let right = right.map(|(text, font, ink)| self.ui.painter().layout_no_wrap(text, font, ink));
        let taken = right.as_ref().map_or(0.0, |g| PARTS_GAP_PX + g.size().x);
        let line = self.ui.horizontal(|ui| {
            left(ui, theme, quick_room(theme) - taken);
            ui.add_space(taken);
        });
        self.right.extend(right.map(|g| (g, line.response.rect)));
    }

    /// The title after what `lead` draws, its key value at the right.
    fn title(&mut self, title: &str, key: Option<(String, Tone)>, lead: impl FnOnce(&mut Ui, &Theme)) {
        let c = &self.theme.colors;
        let font = FontId {
            size: self.theme.sizes.text_ui_px,
            ..self.theme.label_bold_font()
        };
        let key = key.map(|(text, tone)| {
            let ink = match tone {
                Tone::Plain => c.ink,
                Tone::Warn => c.warn,
                Tone::Error => c.error,
            };
            (text, font, ink)
        });
        self.parts(key, |ui, theme, room| {
            let left = ui.cursor().min.x;
            lead(ui, theme);
            let room = room - (ui.cursor().min.x - left);
            let (text, _) = fit(ui.painter(), title, &theme.caption_font(), room);
            ui.label(RichText::new(text).font(theme.caption_font()).color(theme.colors.ink));
        });
    }

    /// The time, how long it lasts at the right.
    fn time(&mut self, t: WhenText) {
        let (font, ink) = (self.theme.label_font(), self.theme.colors.ink2);
        self.parts(t.lasts.map(|l| (l.to_string(), font.clone(), ink)), |ui, _, _| {
            ui.label(RichText::new(t.when).font(font.clone()).color(ink));
        });
    }

    /// The distances, each with what it is measured from.
    fn distances(&mut self, all: [Option<Distance<'_>>; 2]) {
        let c = &self.theme.colors;
        let words = small_font(self.theme);
        self.parts(None, |ui, theme, room| {
            let end = ui.cursor().min.x + room;
            for (i, d) in all.into_iter().flatten().enumerate() {
                if i > 0 {
                    ui.add_space(PARTS_GAP_PX);
                }
                ui.label(RichText::new(d.length.to_string()).font(theme.label_font()).color(c.ink2));
                ui.add_space(VALUE_GAP_PX);
                let from = if d.side.is_empty() {
                    d.from.to_owned()
                } else {
                    format!("{} {}", d.side, d.from)
                };
                let (from, _) = fit(ui.painter(), &from, &words, end - ui.cursor().min.x);
                ui.label(RichText::new(from).font(words.clone()).color(c.ink3));
            }
        });
    }

    /// `text` wrapped to `lines_max` lines at most.
    fn text(&mut self, text: &str, lines_max: usize) {
        let mut job = LayoutJob::simple(text.to_owned(), self.theme.ui_font(), self.theme.colors.ink2, TEXT_WIDTH_PX);
        job.wrap = TextWrapping {
            max_width: TEXT_WIDTH_PX,
            max_rows: lines_max.max(1),
            ..TextWrapping::default()
        };
        let galley = self.ui.painter().layout_job(job);
        self.ui.add(Label::new(galley));
    }

    /// The fields.
    fn fields(&mut self, rows: &[Row<'_>]) {
        if !rows.is_empty() {
            self.ui.add_space(LINE_GAP_PX);
            columns(self.ui, self.theme, rows, (0.0, quick_room(self.theme)));
        }
    }

    /// The foot under a hairline: its key in a box, then what that shows.
    fn foot(&mut self, foot: Foot<'_>) {
        self.ui.add_space(FOOT_GAP_PX);
        self.hairline = Some(self.ui.cursor().min.y);
        self.ui.add_space(FOOT_GAP_PX);
        self.parts(None, |ui, theme, room| {
            let c = &theme.colors;
            let end = ui.cursor().min.x + room;
            if let Some(key) = foot.key {
                boxed_key(ui, theme, key);
                ui.add_space(VALUE_GAP_PX);
            }
            let font = small_font(theme);
            let (shows, _) = fit(ui.painter(), foot.shows, &font, end - ui.cursor().min.x);
            ui.label(RichText::new(shows).font(font).color(c.ink3));
        });
    }
}

/// `key` in its box, as a card's foot names it.
fn boxed_key(ui: &mut Ui, theme: &Theme, key: &str) {
    let c = &theme.colors;
    Frame::new()
        .stroke(Stroke::new(theme.sizes.hairline_px, c.ink4))
        .corner_radius(theme.sizes.corner_px)
        .inner_margin(KEY_MARGIN)
        .show(ui, |ui| ui.label(RichText::new(key).font(theme.tick_font()).color(c.ink2)));
}

/// Small words beside numbers: sans at a label's size.
pub(crate) fn small_font(theme: &Theme) -> FontId {
    FontId { size: theme.sizes.text_label_px, ..theme.ui_font() }
}

/// `value` with its `unit` after it.
fn with_unit(value: &str, unit: &str) -> String {
    if unit.is_empty() {
        value.to_owned()
    } else {
        format!("{value} {unit}")
    }
}

/// Draws `card`, its ticks on `on`'s clock: title, time, distances, text or fields, foot, [QUICK_WIDTH_PX_MAX] wide at
/// most (TL-55).
pub fn quick(ui: &mut Ui, theme: &Theme, card: &QuickCard<'_>, on: CardClock<'_>) {
    Quick::show(ui, theme, |c| {
        let fields: Vec<Row<'_>> = card.lines().filter_map(|l| if let CardLine::Field(r) = l { Some(r) } else { None }).collect();
        let mut fields = Some(fields);
        for line in card.lines() {
            match line {
                CardLine::Title(mark, title, key) => {
                    let key = key.map(|KeyValue { value, unit, tone }| (with_unit(value, unit), tone));
                    c.title(title, key, |ui, theme| {
                        glyph(ui, theme, mark);
                        if mark != Mark::None {
                            ui.add_space(VALUE_GAP_PX);
                        }
                    });
                }
                CardLine::Time(t) => c.time(on.item(t)),
                CardLine::Distance { start, cursor, last } => c.distances(on.distances(start, cursor, last)),
                CardLine::Text(text) => c.text(text, CARD_TEXT_LINES_MAX),
                // the first draws them all: they share their columns
                CardLine::Field(_) => c.fields(&fields.take().unwrap_or_default()),
                CardLine::Foot(foot) => c.foot(foot),
            }
        }
    });
}

/// Draws the card over a stretch without data, its ticks on `on`'s clock: its light and state, the time, what is near,
/// the reason, its rows (TL-325). `lane` is the colour of a lane's own sign.
pub fn no_data(ui: &mut Ui, theme: &Theme, card: &NoDataCard<'_>, (on, lane): (CardClock<'_>, Color32)) {
    Quick::show(ui, theme, |c| {
        let key = card.key.as_ref().map(|k| (with_unit(&k.value, &k.unit), Tone::Plain));
        c.title(card.title, key, |ui, theme| lead(ui, theme, card.lead, lane));
        if let Some(t) = card.time {
            c.time(on.stretch(t));
            if card.around.0.is_some() || card.around.1.is_some() {
                c.distances(on.neighbours(t.start(), card.around));
            }
        }
        c.text(&card.text, card.text_lines_max());
        let rows: Vec<Row<'_>> = card
            .rows
            .iter()
            .map(|r| Row {
                heading: None,
                name: r.name,
                value: &r.value,
                unit: &r.unit,
                mark: Mark::None,
            })
            .collect();
        c.fields(&rows);
    });
}

/// What stands before a no-data card's title.
fn lead(ui: &mut Ui, theme: &Theme, lead: Lead, lane: Color32) {
    let light = match lead {
        Lead::State(StateKind::Failed) => Some(HeadState::Failed),
        Lead::State(StateKind::Computing) => Some(HeadState::Computing(None)),
        Lead::Computing { percent } => Some(HeadState::Computing(percent.map(|p| f32::from(p) / 100.0))),
        Lead::State(StateKind::Live) => Some(HeadState::Live),
        Lead::State(StateKind::Stale) => Some(HeadState::Stale),
        Lead::State(StateKind::Unsaved) => Some(HeadState::Unsaved),
        Lead::NoData => Some(HeadState::NoData),
        Lead::Lost | Lead::Missing => Some(HeadState::Missing),
        Lead::State(StateKind::Done) | Lead::Lane | Lead::Clock => None,
    };
    let (rect, _) = ui.allocate_exact_size(vec2(SWATCH_PX, SWATCH_PX), Sense::hover());
    ui.add_space(VALUE_GAP_PX);
    let (painter, centre) = (ui.painter(), rect.center());
    match light {
        Some(light) => light.paint(painter, theme, centre, LIGHT_PX),
        None if lead == Lead::Clock => {
            let r = SWATCH_PX / 2.0;
            let stroke = Stroke::new(theme.sizes.hairline_px, theme.colors.ink2);
            painter.circle_stroke(centre, r - stroke.width / 2.0, stroke);
            painter.line_segment([centre, centre - vec2(0.0, r * 0.6)], stroke);
            painter.line_segment([centre, centre + vec2(r * 0.5, 0.0)], stroke);
        }
        None => {
            painter.rect_filled(rect, GLYPH_CORNER_PX, lane);
        }
    }
}

/// The stroke and fill colours of category `n`.
pub(crate) fn category(theme: &Theme, n: u8) -> (Color32, Color32) {
    let at = usize::from(n) % CATEGORIES;
    let c = &theme.colors;
    (c.cat.get(at).copied().unwrap_or(c.ink), c.cat_bg.get(at).copied().unwrap_or(c.surface))
}

/// The swatch or bar `mark` draws; nothing for none.
fn glyph(ui: &mut Ui, theme: &Theme, mark: Mark) {
    let hairline = theme.sizes.hairline_px;
    match mark {
        Mark::None => {}
        Mark::Category(n) => {
            let (ink, _) = category(theme, n);
            let (rect, _) = ui.allocate_exact_size(vec2(SWATCH_PX, SWATCH_PX), Sense::hover());
            ui.painter().rect_filled(rect, GLYPH_CORNER_PX, ink);
        }
        Mark::Bar { fill_permille } => {
            let (rect, _) = ui.allocate_exact_size(vec2(BAR_PX.0, BAR_PX.1), Sense::hover());
            let c = &theme.colors;
            ui.painter().rect_filled(rect, GLYPH_CORNER_PX, c.stripe);
            let mut filled = rect;
            filled.set_width(rect.width() * f32::from(fill_permille.min(1000)) / 1000.0);
            ui.painter().rect_filled(filled, GLYPH_CORNER_PX, c.ink3);
            ui.painter().rect_stroke(rect, GLYPH_CORNER_PX, Stroke::new(hairline, c.line), StrokeKind::Inside);
        }
    }
}

/// The compact card over a lane's name: the track's name, its kind and item type, where its items come from
/// (CORE-200), the host's note's summary.
pub fn summary(ui: &mut Ui, theme: &Theme, name: &str, (kind, origin, note): (Option<&str>, Option<&str>, Option<&str>)) {
    let mut card = Card::new(ui, theme);
    card.title(name, Mark::None, "");
    if let Some(kind) = kind {
        card.line(kind);
    }
    if let Some(origin) = origin {
        card.text(origin);
    }
    if let Some(note) = note.filter(|n| !n.is_empty()) {
        card.text(note);
    }
}

/// The card over a series lane (TL-131): the time at the pointer, then each channel's value there.
pub fn values<'v>(ui: &mut Ui, theme: &Theme, time: &str, values: impl Iterator<Item = &'v str>) {
    let mut card = Card::new(ui, theme);
    card.title(time, Mark::None, "");
    for v in values {
        card.text(v);
    }
}

/// What [items] draws: the items under the pointer, read.
#[derive(Debug, Clone, Copy)]
pub struct ItemsCard<'a> {
    /// The clock their ticks count.
    pub clock: &'a Clock,
    /// The cursor on that clock, which a lone item's distance is measured from.
    pub cursor: Option<Tick>,
    /// The time a point of the screen covers, which sets how finely their times read; none writes them exactly.
    pub point: Option<FloatSecs>,
    /// How many items are under the pointer: a lone item, or a group's.
    pub count: u64,
    /// How many of them come before the first one listed.
    pub before: u64,
    /// Those of them listed, read: a group's nearest the pointer.
    pub items: &'a [ItemTimes],
    /// Where each shows when that is not its start (TL-142); empty when none moves.
    pub shown: &'a [Option<Tick>],
    /// Their decoded rows.
    pub tooltip: &'a Tooltip,
    /// How far the mark under the pointer was read when it was laid out.
    pub checked: Checked,
    /// Chunks of its items no read had checked then.
    pub unread: u32,
}

/// The card of the items under the pointer.
///
/// A lone item's [quick] card; a group's count, how far it was read, then a row per item listed, its
/// time and its title, and how many it holds before and after them. The foot of both names the key that pins the card
/// (TL-352), where one is bound.
pub fn items(ui: &mut Ui, theme: &Theme, card: &ItemsCard<'_>) {
    match card.items {
        [it] if card.count == 1 => item(ui, theme, card, it),
        listed => {
            let mut c = Card::new(ui, theme);
            c.title(&format!("{} items", card.count), Mark::None, "");
            if let (Some(first), Some(last)) = (listed.first(), listed.last()) {
                c.line(&span(card, shown_at(card, 0, first), shown_at(card, listed.len() - 1, last)));
            }
            if let Some(read) = read_note(card.checked, card.unread) {
                c.note(&read);
            }
            let times: Vec<String> = listed.iter().enumerate().map(|(i, it)| tick_text(card, shown_at(card, i, it))).collect();
            let titles: Vec<(String, Mark)> = listed.iter().map(|it| title(card.tooltip, it.ordinal)).collect();
            c.rows(
                times
                    .iter()
                    .zip(&titles)
                    .map(|(t, (title, mark))| Row { heading: None, name: t, value: title, unit: "", mark: *mark }),
            );
            let more = card.count.saturating_sub(listed.len() as u64);
            if more > 0 {
                c.note(&rest_text(card.before.min(more), more.saturating_sub(card.before)));
            }
            if let Some(key) = crate::input::key_label(ui.ctx(), PIN_KEY) {
                ui.add_space(FOOT_GAP_PX);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = VALUE_GAP_PX;
                    boxed_key(ui, theme, &key);
                    ui.label(RichText::new(PINS).font(small_font(theme)).color(theme.colors.ink3));
                });
            }
        }
    }
}

/// The line for a group's items not listed: `before` the listed ones and `after` them.
// spirit-level: allow(ui-more-count) expires=2027-06-30 a hover tooltip cannot be opened, and the layout reads at most TOOLTIP_ITEMS_MAX items per hover
pub(crate) fn rest_text(before: u64, after: u64) -> String {
    match (before, after) {
        (0, n) => format!("and {n} more after"),
        (n, 0) => format!("and {n} more before"),
        (b, a) => format!("and {b} more before, {a} after"),
    }
}

/// A lone item's card at a glance: where it shows, how far it is from the cursor and from the last of its kind, and its
/// main fields; its foot names what it has more.
fn item(ui: &mut Ui, theme: &Theme, card: &ItemsCard<'_>, it: &ItemTimes) {
    let decoded = card.tooltip.items().find(|d| d.ordinal() == it.ordinal);
    let start = shown_at(card, 0, it);
    let end = start.saturating_add(it.end.saturating_sub(it.start)).max(start);
    let own = [(start != it.start, "decode time"), (it.flags != 0, "flags")];
    let more: Vec<&str> = own
        .iter()
        .filter_map(|(has, name)| has.then_some(*name))
        .chain(decoded.iter().flat_map(|d| d.left_out().map(|r| r.name)))
        .collect();
    let key = crate::input::key_label(ui.ctx(), PIN_KEY);
    let shows = if more.is_empty() {
        PINS.to_owned()
    } else {
        format!("also {}", more.join(", "))
    };
    let given = decoded.map_or(QuickCard { title: "item", ..QuickCard::default() }, |d| d.quick());
    let says = QuickCard {
        time: TickSpan::new(Tick(start), Tick(end)),
        cursor: card.cursor,
        foot: (key.is_some() || !more.is_empty()).then_some(Foot { key: key.as_deref(), shows: &shows }),
        ..given
    };
    quick(ui, theme, &says, CardClock { clock: card.clock, point: card.point });
}

/// What a group's card says of how far it was read: none once every chunk under it was checked.
pub(crate) fn read_note(checked: Checked, unread: u32) -> Option<String> {
    match (checked, unread) {
        (Checked::Read, _) => None,
        (Checked::Unchecked, 1) => Some("unchecked: counted from 1 chunk no read has checked".to_owned()),
        (Checked::Unchecked, n) => Some(format!("unchecked: counted from {n} chunks no read has checked")),
        (Checked::FlagsUnread, _) => Some("flags unread: known from the chunk index alone".to_owned()),
    }
}

/// The title item `ordinal`'s decoder gave, else its first row's value, else `item`.
pub(crate) fn title(tooltip: &Tooltip, ordinal: u64) -> (String, Mark) {
    let d = tooltip.items().find(|d| d.ordinal() == ordinal);
    let given = d.and_then(|d| d.title()).map(|(t, m)| (t.to_owned(), m));
    given
        .or_else(|| d.and_then(|d| d.rows().next()).map(|r| (r.value.to_owned(), r.mark)))
        .unwrap_or_else(|| ("item".to_owned(), Mark::None))
}

/// The tick the `i`th item listed shows at: its presentation tick where it moves, else its start.
fn shown_at(card: &ItemsCard<'_>, i: usize, it: &ItemTimes) -> i64 {
    card.shown.get(i).copied().flatten().map_or(it.start, |s| s.0)
}

/// Ticks `start` to `end` as clock times, one time for an instant.
fn span(card: &ItemsCard<'_>, start: i64, end: i64) -> String {
    if end == start {
        tick_text(card, start)
    } else {
        format!("{} .. {}", tick_text(card, start), tick_text(card, end))
    }
}

/// Tick `t` of the card's clock as a clock time.
fn tick_text(card: &ItemsCard<'_>, t: i64) -> String {
    clock_time(card.clock, Tick(t), card.point).to_string()
}

#[cfg(test)]
mod tests {
    use eventfull_view::events::Checked;

    use super::read_note;

    /// A group's card says how far it was read, and nothing once every chunk under it was checked.
    #[test]
    fn a_group_card_says_how_far_it_was_read() {
        assert_eq!(read_note(Checked::Read, 0), None);
        assert_eq!(
            read_note(Checked::Unchecked, 1).as_deref(),
            Some("unchecked: counted from 1 chunk no read has checked")
        );
        assert_eq!(
            read_note(Checked::Unchecked, 3).as_deref(),
            Some("unchecked: counted from 3 chunks no read has checked")
        );
        assert_eq!(
            read_note(Checked::FlagsUnread, 1).as_deref(),
            Some("flags unread: known from the chunk index alone")
        );
    }
}
