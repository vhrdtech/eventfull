//! Cards: what a tooltip and an info window show, drawn one way (TL-144).
//!
//! A title with its mark, a line under it, then rows of name and value in groups under headings: names dimmed, values
//! in mono with their units dimmer, a colour swatch beside a category's value and a bar beside a size.
//!
//! [Card] draws a card's parts into a `Ui`. [items] is the tooltip over an event lane's items, [values] over a series
//! lane, [summary] over a lane's name, [sheet] the info window's body (TL-143).

use egui::{Color32, Grid, Id, Label, RichText, Sense, Stroke, StrokeKind, TextWrapMode, Ui, vec2};
use eventfull_store::ItemTimes;
use eventfull_time::{Clock, FloatSecs, Tick};
use eventfull_view::card::{Mark, Row};
use eventfull_view::decode::Tooltip;
use eventfull_view::events::Checked;
use eventfull_view::sheet::Sheet;
use eventfull_view::time_text::clock_time;

use crate::theme::{CATEGORIES, Theme};

/// Above a group's heading, in points.
const GROUP_GAP_PX: f32 = 6.0;
/// Between a row's name and its value, in points.
const COLUMN_GAP_PX: f32 = 12.0;
/// The least width of a row's name, so the values of a card's groups line up, in points.
const NAME_COLUMN_PX: f32 = 72.0;
/// Between a value's swatch or bar, the value and its unit, in points.
const VALUE_GAP_PX: f32 = 4.0;
/// A category's swatch: its side, in points.
const SWATCH_PX: f32 = 9.0;
/// A size bar: its length and thickness, in points.
const BAR_PX: (f32, f32) = (36.0, 6.0);
/// The corner of a swatch or a bar, in points.
const GLYPH_CORNER_PX: f32 = 2.0;

/// A card being drawn into a `Ui`, part by part, in `theme`'s fonts and colours.
pub struct Card<'u> {
    ui: &'u mut Ui,
    theme: &'u Theme,
    /// The card's own id: cards side by side in one `Ui` keep their grids apart.
    id: Id,
    /// Row grids drawn so far: each gets its own id.
    grids: usize,
}

impl<'u> Card<'u> {
    /// A card drawn into `ui`.
    pub fn new(ui: &'u mut Ui, theme: &'u Theme) -> Self {
        let id = ui.next_auto_id().with("eventfull-card");
        Self { ui, theme, id, grids: 0 }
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
        let theme = self.theme;
        let mut rows = rows.into_iter().peekable();
        while let Some(first) = rows.peek().copied() {
            if let Some(h) = first.heading {
                self.heading(h);
            }
            self.grids += 1;
            let row_gap_px = self.ui.spacing().item_spacing.y / 2.0;
            Grid::new(self.id.with(self.grids))
                .num_columns(2)
                .min_col_width(NAME_COLUMN_PX)
                .spacing([COLUMN_GAP_PX, row_gap_px])
                .show(self.ui, |ui| {
                    let mut starts = true;
                    while let Some(r) = rows.next_if(|r| starts || r.heading.is_none()) {
                        starts = false;
                        row(ui, theme, &r);
                        ui.end_row();
                    }
                });
        }
    }
}

/// One row: its name dimmed, then its mark, its value and its unit.
fn row(ui: &mut Ui, theme: &Theme, r: &Row<'_>) {
    ui.label(RichText::new(r.name).font(theme.ui_font()).color(theme.colors.ink3));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = VALUE_GAP_PX;
        glyph(ui, theme, r.mark);
        let ink = match r.mark {
            Mark::Category(n) => category(theme, n).0,
            Mark::None | Mark::Bar { .. } => theme.colors.ink,
        };
        ui.label(RichText::new(r.value).font(theme.label_font()).color(ink));
        if !r.unit.is_empty() {
            ui.label(RichText::new(r.unit).font(theme.label_font()).color(theme.colors.ink3));
        }
    });
}

/// The stroke and fill colours of category `n`.
fn category(theme: &Theme, n: u8) -> (Color32, Color32) {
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

/// Draws `sheet`: its title and line where they are not empty, then its groups.
pub fn sheet(ui: &mut Ui, theme: &Theme, sheet: &Sheet) {
    let mut card = Card::new(ui, theme);
    if !sheet.title.is_empty() {
        card.title(&sheet.title, Mark::None, "");
    }
    if !sheet.line.is_empty() {
        card.line(&sheet.line);
    }
    card.rows(sheet.rows());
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
/// A lone item's title, time and decoded groups; a group's count, how far it was read, then a row per item listed, its
/// time and its title, and how many it holds before and after them.
pub fn items(ui: &mut Ui, theme: &Theme, card: &ItemsCard<'_>) {
    let mut c = Card::new(ui, theme);
    match card.items {
        [it] if card.count == 1 => item(&mut c, card, it),
        listed => {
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
        }
    }
}

/// The line for a group's items not listed: `before` the listed ones and `after` them.
// spirit-level: allow(ui-more-count) expires=2027-06-30 a hover tooltip cannot be opened, and the layout reads at most TOOLTIP_ITEMS_MAX items per hover
fn rest_text(before: u64, after: u64) -> String {
    match (before, after) {
        (0, n) => format!("and {n} more after"),
        (n, 0) => format!("and {n} more before"),
        (b, a) => format!("and {b} more before, {a} after"),
    }
}

/// A lone item's card: its title and number, where it shows, where it decodes and its flags, then its decoder's groups.
fn item(c: &mut Card<'_>, card: &ItemsCard<'_>, it: &ItemTimes) {
    let (name, mark) = title(card.tooltip, it.ordinal);
    c.title(&name, mark, &format!("#{}", it.ordinal));
    let from = shown_at(card, 0, it);
    c.line(&span(card, from, from.saturating_add(it.end.saturating_sub(it.start))));
    let decoded = (from != it.start).then(|| span(card, it.start, it.end));
    let flags = (it.flags != 0).then(|| format!("{:#x}", it.flags));
    let own = [("decoded", decoded), ("flags", flags)];
    c.rows(
        own.iter()
            .filter_map(|(name, v)| v.as_deref().map(|value| Row { heading: None, name, value, unit: "", mark: Mark::None })),
    );
    for d in card.tooltip.items().filter(|d| d.ordinal() == it.ordinal) {
        c.rows(d.rows());
    }
}

/// What a group's card says of how far it was read: none once every chunk under it was checked.
fn read_note(checked: Checked, unread: u32) -> Option<String> {
    match (checked, unread) {
        (Checked::Read, _) => None,
        (Checked::Unchecked, 1) => Some("unchecked: counted from 1 chunk no read has checked".to_owned()),
        (Checked::Unchecked, n) => Some(format!("unchecked: counted from {n} chunks no read has checked")),
        (Checked::FlagsUnread, _) => Some("flags unread: known from the chunk index alone".to_owned()),
    }
}

/// The title item `ordinal`'s decoder gave, else its first row's value, else `item`.
fn title(tooltip: &Tooltip, ordinal: u64) -> (String, Mark) {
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
