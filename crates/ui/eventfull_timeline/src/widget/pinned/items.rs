//! The items of a pinned group (TL-352): a list of all of them that scrolls, read a page at a time as they come into view.

use std::collections::BTreeMap;

use core::ops::Range;

use egui::{Align2, CursorIcon, Rect, Role, ScrollArea, Sense, Ui, WidgetInfo, pos2, vec2};
use eventfull_time::{Clock, Tick, TickSpan};
use eventfull_view::card::Mark;
use eventfull_view::decode::TOOLTIP_ITEMS_MAX;
use eventfull_view::time_text::clock_time;

use super::{SWATCH_CORNER_PX, SWATCH_PX, TEXT_GAP_PX, TITLE_GAP_PX, swatch, text_width};
use crate::card;
use crate::cut::fit;
use crate::theme::Theme;
use crate::widget::hovered::Hovered;

/// Items read at once.
const PAGE_ITEMS: u64 = TOOLTIP_ITEMS_MAX as u64;
/// Items a group's text lists at most, the rest counted.
pub(super) const COPIED_ITEMS_MAX: u64 = 10_000;
/// What stands for an item that does not read.
const UNREADABLE: &str = "not readable";

/// Reads the items of a range of ordinals, one page at most.
pub(super) type Read<'a> = &'a mut dyn FnMut(Range<u64>) -> Hovered;

/// An item as its row says it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Line {
    pub(super) ordinal: u64,
    /// The ticks it shows over.
    pub(super) span: TickSpan,
    time: String,
    pub(super) title: String,
    mark: Mark,
}

/// The items of a group, those in view read.
#[derive(Debug, Clone)]
pub(super) struct ItemList {
    ordinals: Range<u64>,
    /// The pages in view, by their number.
    pages: BTreeMap<u64, Vec<Line>>,
    /// The item to open at, in the middle of the list; none once it was drawn.
    open_at: Option<u64>,
    /// The widest row read so far, in points.
    wide: f32,
}

impl ItemList {
    /// The items `ordinals`, opened at item `near`.
    pub(super) fn new(ordinals: Range<u64>, near: u64) -> Self {
        let near = near.saturating_sub(ordinals.start);
        Self { ordinals, pages: BTreeMap::new(), open_at: Some(near), wide: 0.0 }
    }

    /// Takes `ordinals` for its items, whose numbers moved: they are read again.
    pub(super) fn number_again(&mut self, ordinals: Range<u64>) {
        self.ordinals = ordinals;
        self.pages.clear();
    }

    fn count(&self) -> u64 {
        self.ordinals.end.saturating_sub(self.ordinals.start)
    }

    /// The width its rows need, in points: the first page read before the card is drawn once.
    pub(super) fn width(&mut self, ui: &Ui, theme: &Theme, clock: &Clock, read: Read<'_>) -> f32 {
        if let Some(row) = self.open_at {
            self.load(ui, theme, (row..row.saturating_add(1), clock), read);
        }
        self.wide + bar_room(ui)
    }

    /// Reads the pages of `rows` not read yet, and lets the others go.
    fn load(&mut self, ui: &Ui, theme: &Theme, (rows, clock): (Range<u64>, &Clock), read: Read<'_>) {
        let pages = rows.start / PAGE_ITEMS..rows.end.div_ceil(PAGE_ITEMS);
        self.pages.retain(|page, _| pages.contains(page));
        for page in pages {
            if self.pages.contains_key(&page) {
                continue;
            }
            let lines = page_lines(&self.page(page), clock, read);
            let wide = lines.iter().map(|l| width_of(ui, theme, l)).fold(self.wide, f32::max);
            if wide > self.wide {
                self.wide = wide;
                ui.ctx().request_repaint();
            }
            // a page that did not read is asked for again
            if !lines.is_empty() {
                self.pages.insert(page, lines);
            }
        }
    }

    /// The ordinals of page `page`.
    fn page(&self, page: u64) -> Range<u64> {
        let from = self.ordinals.start.saturating_add(page.saturating_mul(PAGE_ITEMS));
        from..from.saturating_add(PAGE_ITEMS).min(self.ordinals.end)
    }

    fn line(&self, row: u64) -> Option<&Line> {
        let ordinal = self.ordinals.start.saturating_add(row);
        self.pages.get(&(row / PAGE_ITEMS))?.iter().find(|l| l.ordinal == ordinal)
    }

    /// Draws the rows in view, `width` wide in `height` at most, the one of item `sought` lit, ticks on `clock`; the item
    /// clicked.
    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        ((width, height), sought, clock): ((f32, f32), Option<u64>, &Clock),
        read: Read<'_>,
    ) -> Option<Line> {
        let line_px = ui.text_style_height(&egui::TextStyle::Body);
        let step = f64::from(line_px + ui.spacing().item_spacing.y);
        // rows are placed in f64: a list of millions is longer than f32 tells points apart
        let total = self.count() as f64 * step;
        let mut area = ScrollArea::vertical().max_height(height);
        if let Some(row) = self.open_at {
            let middle = (row as f64).mul_add(step, f64::from(line_px - height) / 2.0);
            area = area.vertical_scroll_offset(middle.min(total - f64::from(height)).max(0.0) as f32);
        }
        let drawn = area.show_viewport(ui, |ui, view| {
            ui.set_width(width);
            ui.set_height(total as f32);
            let (left, top) = (ui.max_rect().left(), ui.max_rect().top() + view.min.y);
            let first = (f64::from(view.min.y.max(0.0)) / step) as u64;
            let end = ((f64::from(view.max.y.max(0.0)) / step).ceil() as u64).min(self.count());
            self.load(ui, theme, (first.min(end)..end, clock), read);
            let mut picked = None;
            for row in first..end {
                let y = top + (row as f64).mul_add(step, -f64::from(view.min.y)) as f32;
                let rect = Rect::from_min_size(pos2(left, y), vec2(width - bar_room(ui), line_px));
                let ordinal = self.ordinals.start.saturating_add(row);
                if draw(ui, theme, (rect, ordinal), (self.line(row), sought == Some(ordinal))) {
                    picked = self.line(row).cloned();
                }
            }
            picked
        });
        if !ui.is_sizing_pass() {
            self.open_at = None;
        }
        drawn.inner
    }

    /// The items as text, a line each, [COPIED_ITEMS_MAX] at most and the rest counted.
    pub(super) fn text(&self, clock: &Clock, read: Read<'_>) -> Vec<String> {
        let copied = self.count().min(COPIED_ITEMS_MAX);
        let mut out = Vec::new();
        for page in 0..copied.div_ceil(PAGE_ITEMS) {
            let mut lines = page_lines(&self.page(page), clock, read).into_iter().peekable();
            for ordinal in self.page(page).take_while(|o| o - self.ordinals.start < copied) {
                let line = lines.next_if(|l| l.ordinal == ordinal);
                out.push(line.map_or_else(|| UNREADABLE.to_owned(), |l| format!("{}\t{}", l.time, l.title)));
            }
        }
        if self.count() > copied {
            out.push(card::rest_text(0, self.count() - copied));
        }
        out
    }
}

/// The items `ordinals` as their rows say them; one that does not read is left out.
fn page_lines(ordinals: &Range<u64>, clock: &Clock, read: Read<'_>) -> Vec<Line> {
    let page = read(ordinals.clone());
    let shown = page.shown.iter().copied().chain(core::iter::repeat(None));
    let line = |(it, shown): (&eventfull_store::ItemTimes, Option<Tick>)| {
        let (title, mark) = card::title(&page.tooltip, it.ordinal);
        let span = super::span_of(it, shown)?;
        let time = clock_time(clock, span.start(), None).to_string();
        Some(Line { ordinal: it.ordinal, span, time, title, mark })
    };
    page.items.iter().zip(shown).filter_map(line).collect()
}

/// The room beside the rows for the scroll bar, in points.
fn bar_room(ui: &Ui) -> f32 {
    ui.spacing().scroll.bar_width + TEXT_GAP_PX
}

/// The width of a row.
fn width_of(ui: &Ui, theme: &Theme, l: &Line) -> f32 {
    let font = theme.label_font();
    text_width(ui, &l.time, &font) + TITLE_GAP_PX + SWATCH_PX + TEXT_GAP_PX + text_width(ui, &l.title, &font)
}

/// Draws item `ordinal` at `rect`, `sought` while the card's line leads to it; whether it was clicked.
fn draw(ui: &Ui, theme: &Theme, (rect, ordinal): (Rect, u64), (line, sought): (Option<&Line>, bool)) -> bool {
    let c = &theme.colors;
    let font = theme.label_font();
    let Some(l) = line else {
        ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, UNREADABLE, font, c.ink3);
        return false;
    };
    let r = ui
        .interact(rect, ui.scope_id().with(("item", ordinal)), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    let says = format!("{} {}", l.time, l.title);
    r.widget_info(|| WidgetInfo::selected(Role::Button, true, sought, &says));
    if r.hovered() || sought {
        ui.painter().rect_filled(rect, SWATCH_CORNER_PX, c.stripe);
    }
    ui.painter().text(rect.left_center(), Align2::LEFT_CENTER, &l.time, font.clone(), c.ink2);
    let x = rect.min.x + text_width(ui, &l.time, &font) + TITLE_GAP_PX;
    let mut ink = c.ink;
    if let Mark::Category(n) = l.mark {
        ink = card::category(theme, n).0;
        swatch(ui, pos2(x, rect.center().y), ink);
    }
    let x = x + SWATCH_PX + TEXT_GAP_PX;
    let (text, _) = fit(ui.painter(), &l.title, &font, rect.max.x - x);
    ui.painter().text(pos2(x, rect.center().y), Align2::LEFT_CENTER, text, font, ink);
    r.clicked()
}
