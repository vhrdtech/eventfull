//! What the pages of the sections are built from: headings, quiet lines, tables.

use std::ops::Range;
use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{
    Align, Color32, CursorIcon, FontFamily, FontId, Galley, Id, Label, Layout, Rect, Response, Sense, Stroke, StrokeKind, Ui, UiBuilder,
    Vec2, WidgetInfo, WidgetType, pos2, vec2,
};
use ve_theme::shows_focus;

use crate::theme::{FAMILY_MONO, Theme};

/// Over a heading that is not the page's first, in points.
pub(crate) const HEADING_ABOVE_PX: f32 = 18.0;
/// Under a heading.
const HEADING_BELOW_PX: f32 = 6.0;
/// Between a heading and what it says beside it.
const BESIDE_PX: f32 = 10.0;
/// Over and under a quiet line.
const QUIET_PX: f32 = 8.0;
/// Between two columns of a table.
const COLUMN_GAP_PX: f32 = 18.0;
/// Over and under a row's text.
const ROW_PAD_PX: f32 = 4.0;
/// The least width of a table's column that wraps.
const WRAP_MIN_PX: f32 = 180.0;
/// How far a row is set in for each row it lies under, and the room of the mark that opens and closes one.
const INDENT_PX: f32 = 14.0;
/// The mark that opens and closes a row, across and down.
const MARK_PX: f32 = 7.0;

/// Between two halves of a page side by side.
const HALVES_GAP_PX: f32 = 26.0;
/// The share of a page's width its left half takes.
const LEFT_SHARE: f32 = 0.6;
/// A page with less room has its halves one under the other.
const HALVES_MIN_PX: f32 = 660.0;

/// A heading, and `beside` it, dimmer, what it is about.
pub(crate) fn heading(ui: &mut Ui, theme: &Theme, text: &str, beside: &str) {
    if ui.min_rect().height() > 0.0 {
        ui.add_space(HEADING_ABOVE_PX);
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = BESIDE_PX;
        ui.label(egui::RichText::new(text).font(theme.caption_font()).color(theme.colors.ink));
        if !beside.is_empty() {
            ui.label(egui::RichText::new(beside).font(theme.ui_font()).color(theme.colors.ink3));
        }
    });
    ui.add_space(HEADING_BELOW_PX);
}

/// A quiet line at a page's foot or in place of data that is not there, under a thin rule.
pub(crate) fn quiet(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.add_space(QUIET_PX);
    let at = ui.cursor().min;
    ui.painter()
        .hline(at.x..=at.x + ui.available_width(), at.y, Stroke::new(theme.sizes.hairline_px, theme.colors.line));
    ui.add_space(QUIET_PX);
    ui.label(egui::RichText::new(text).font(theme.ui_font()).color(theme.colors.ink3));
}

/// What went wrong, in red.
pub(crate) fn trouble(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(egui::RichText::new(text).font(theme.ui_font()).color(theme.colors.error));
}

/// A sentence of a page.
pub(crate) fn say(ui: &mut Ui, theme: &Theme, text: &str) {
    ui.label(egui::RichText::new(text).font(theme.ui_font()).color(theme.colors.ink2));
}

/// Draws `left` and `right`, each from its heading on, side by side, one under the other in a narrow page.
pub(crate) fn halves(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let room = ui.available_width() - HALVES_GAP_PX;
    if room < HALVES_MIN_PX {
        left(ui);
        right(ui);
        return;
    }
    // each half is a page of its own to its first heading, which so leaves no space above it
    if ui.min_rect().height() > 0.0 {
        ui.add_space(HEADING_ABOVE_PX);
    }
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = HALVES_GAP_PX;
        half(ui, room * LEFT_SHARE, left);
        half(ui, room * (1.0 - LEFT_SHARE), right);
    });
}

/// Draws one half of a page, `wide` points.
fn half(ui: &mut Ui, wide: f32, draw: impl FnOnce(&mut Ui)) {
    ui.allocate_ui_with_layout(vec2(wide, 0.0), Layout::top_down(Align::Min), |ui| {
        ui.set_width(wide);
        draw(ui);
    });
}

/// How a piece of a cell's text looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Look {
    /// A name or a number of the data.
    Name,
    /// A name or a number beside another.
    Dim,
    /// Words.
    Words,
    /// Words beside others.
    Quiet,
    /// A number that leads to an entry.
    Link(u32),
}

impl Look {
    fn font(self, theme: &Theme) -> FontId {
        match self {
            Self::Name | Self::Dim | Self::Link(_) => FontId::new(theme.sizes.text_ui_px, FontFamily::Name(FAMILY_MONO.into())),
            Self::Words | Self::Quiet => theme.ui_font(),
        }
    }

    fn ink(self, theme: &Theme) -> Color32 {
        match self {
            Self::Name => theme.colors.ink,
            Self::Words => theme.colors.ink2,
            Self::Dim | Self::Quiet | Self::Link(_) => theme.colors.ink3,
        }
    }
}

/// A cell's text in pieces.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Cell(Vec<(String, Look)>);

impl Cell {
    /// `text`, looking as `look`.
    pub(crate) fn new(text: impl Into<String>, look: Look) -> Self {
        Self::default().and(text, look)
    }

    /// With `text` after it.
    pub(crate) fn and(mut self, text: impl Into<String>, look: Look) -> Self {
        self.0.push((text.into(), look));
        self
    }

    /// Its text without its looks.
    pub(crate) fn text(&self) -> String {
        self.0.iter().map(|(t, _)| t.as_str()).collect()
    }

    fn laid(&self, ui: &Ui, theme: &Theme, room: f32) -> Arc<Galley> {
        let mut job = LayoutJob::default();
        job.wrap.max_width = room;
        for (text, look) in &self.0 {
            job.append(text, 0.0, TextFormat::simple(look.font(theme), look.ink(theme)));
        }
        ui.painter().layout_job(job)
    }

    /// Its links, each with the characters it takes.
    fn links(&self) -> impl Iterator<Item = (u32, Range<usize>)> + '_ {
        self.0
            .iter()
            .scan(0, |at, (text, look)| {
                let from = *at;
                *at += text.chars().count();
                Some((*look, from..*at))
            })
            .filter_map(|(look, chars)| match look {
                Look::Link(to) => Some((to, chars)),
                _ => None,
            })
    }
}

/// What a click on a row's first cell does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum RowRole {
    /// Nothing.
    #[default]
    Plain,
    /// Opens or closes the rows under it.
    Fold {
        /// Whether they show.
        open: bool,
    },
    /// Picks it.
    Pick {
        /// Whether it is the one picked.
        picked: bool,
    },
}

/// A row of a [`Table`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Row {
    /// Its cells, one per column.
    pub(crate) cells: Vec<Cell>,
    /// How many rows it lies under.
    pub(crate) depth: u16,
    /// What a click on its first cell does.
    pub(crate) role: RowRole,
}

impl Row {
    /// A row that is only read.
    pub(crate) fn plain(cells: impl IntoIterator<Item = Cell>) -> Self {
        Self { cells: cells.into_iter().collect(), ..Self::default() }
    }
}

/// What was clicked in a [`Table`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TableClick {
    /// The first cell of a row that opens, closes or picks.
    Row(usize),
    /// A number that leads to an entry.
    Link(u32),
}

/// The widths and heights of a table's cells, and what they were measured for.
#[derive(Debug, Clone, PartialEq)]
struct Measured {
    /// The room, the points of a pixel and the text's size.
    key: [f32; 3],
    widths: Vec<f32>,
    heights: Vec<f32>,
}

/// A table of texts, a thin rule under each row. Its rows are measured once; a frame lays out those in sight alone.
#[derive(Debug, Default)]
pub(crate) struct Table {
    /// Over each column; empty for none.
    titles: Vec<&'static str>,
    /// The column that takes the room the others leave, its text broken over lines.
    wraps: Option<usize>,
    rows: Vec<Row>,
    /// The size of a cell of the last column, where the caller draws that one itself.
    drawn: Option<Vec2>,
    measured: Option<Measured>,
}

impl Table {
    /// `rows` under `titles`; the column `wraps`, where there is one, takes the room the others leave.
    pub(crate) fn new(titles: impl IntoIterator<Item = &'static str>, wraps: Option<usize>, rows: Vec<Row>) -> Self {
        Self {
            titles: titles.into_iter().collect(),
            wraps,
            rows,
            drawn: None,
            measured: None,
        }
    }

    /// With its last column left to the caller of [`Self::show_with`]: no row has a cell for it, and each is high
    /// enough for one of `size`.
    pub(crate) fn with_drawn(mut self, size: Vec2) -> Self {
        self.drawn = Some(size);
        self
    }

    /// Its rows.
    pub(crate) fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Draws it, and gives what was clicked. `salt` tells it from the other tables of its page.
    pub(crate) fn show(&mut self, ui: &mut Ui, theme: &Theme, salt: &'static str) -> Option<TableClick> {
        self.show_with(ui, theme, salt, |_, _, _| {})
    }

    /// Draws it as [`Self::show`] does; `draw` draws the cell of row `i` in the column of [`Self::with_drawn`], where it
    /// is in sight, with an id of its own.
    pub(crate) fn show_with(
        &mut self,
        ui: &mut Ui,
        theme: &Theme,
        salt: &'static str,
        mut draw: impl FnMut(&Ui, usize, (Rect, Id)),
    ) -> Option<TableClick> {
        let measured = self.measure(ui, theme);
        let titles: Vec<Cell> = self.titles.iter().map(|t| Cell::new(*t, Look::Quiet)).collect();
        let id = ui.id().with(salt);
        let mut click = None;
        if self.titles.iter().any(|t| !t.is_empty()) {
            let row = Row::plain(titles);
            let height = row_height(ui, theme, &row, &measured.widths);
            row_ui(ui, theme, (&row, id.with("titles")), (&measured.widths, height));
        }
        for (i, (row, height)) in self.rows.iter().zip(&measured.heights).enumerate() {
            let at = ui.cursor().min;
            click = match row_ui(ui, theme, (row, id.with(i)), (&measured.widths, *height)) {
                Some(RowClick::Name) => Some(TableClick::Row(i)),
                Some(RowClick::Link(to)) => Some(TableClick::Link(to)),
                None => click,
            };
            if let Some(size) = self.drawn
                && let Some((_, before)) = measured.widths.split_last()
            {
                let left = at.x + before.iter().map(|w| w + COLUMN_GAP_PX).sum::<f32>();
                let cell = Rect::from_min_size(pos2(left, at.y + ROW_PAD_PX), size);
                if ui.is_rect_visible(cell) {
                    draw(ui, i, (cell, id.with((i, "drawn"))));
                }
            }
        }
        self.measured = Some(measured);
        click
    }

    /// The table's sizes in the room `ui` has, measured again only where that or the text's size changed.
    fn measure(&mut self, ui: &Ui, theme: &Theme) -> Measured {
        let key = [ui.available_width(), ui.pixels_per_point(), theme.sizes.text_ui_px];
        if let Some(m) = self.measured.take_if(|m| m.key == key) {
            return m;
        }
        let mut widths: Vec<f32> = self
            .titles
            .iter()
            .map(|t| Cell::new(*t, Look::Quiet).laid(ui, theme, f32::INFINITY).size().x)
            .collect();
        for row in &self.rows {
            for (i, (cell, width)) in row.cells.iter().zip(&mut widths).enumerate() {
                let set_in = if i == 0 { set_in(row) } else { 0.0 };
                *width = width.max(cell.laid(ui, theme, f32::INFINITY).size().x + set_in);
            }
        }
        if let (Some(size), Some(width)) = (self.drawn, widths.last_mut()) {
            *width = width.max(size.x);
        }
        if let Some(w) = self.wraps {
            let fixed: f32 = widths.iter().enumerate().filter(|(i, _)| *i != w).map(|(_, w)| w + COLUMN_GAP_PX).sum();
            if let Some(width) = widths.get_mut(w) {
                *width = width.min((key[0] - fixed).max(WRAP_MIN_PX));
            }
        }
        let least = self.drawn.map_or(0.0, |size| size.y + 2.0 * ROW_PAD_PX);
        let heights = self.rows.iter().map(|row| row_height(ui, theme, row, &widths).max(least)).collect();
        Measured { key, widths, heights }
    }
}

/// How far `row`'s first text is set in: under the rows it lies in, and past its mark.
fn set_in(row: &Row) -> f32 {
    let mark = if matches!(row.role, RowRole::Fold { .. }) { INDENT_PX } else { 0.0 };
    f32::from(row.depth) * INDENT_PX + mark
}

fn row_height(ui: &Ui, theme: &Theme, row: &Row, widths: &[f32]) -> f32 {
    let line = ui.painter().layout_no_wrap("0".to_owned(), theme.ui_font(), theme.colors.ink).size().y;
    let tallest = row
        .cells
        .iter()
        .zip(widths)
        .map(|(cell, width)| cell.laid(ui, theme, room_of(*width)).size().y)
        .fold(line, f32::max);
    (tallest + 2.0 * ROW_PAD_PX).round()
}

/// The room a cell is laid out in: its column's, and a hair more, for a text as wide as the column.
fn room_of(width: f32) -> f32 {
    width + 0.5
}

enum RowClick {
    Name,
    Link(u32),
}

/// Draws one row at the cursor, where it is in sight, and moves past it.
fn row_ui(ui: &mut Ui, theme: &Theme, (row, id): (&Row, Id), (widths, height): (&[f32], f32)) -> Option<RowClick> {
    let c = &theme.colors;
    let min = ui.cursor().min;
    let whole = widths.iter().map(|w| w + COLUMN_GAP_PX).sum::<f32>() - COLUMN_GAP_PX;
    let rect = Rect::from_min_size(min, vec2(whole.max(ui.available_width()), height));
    ui.advance_cursor_after_rect(rect);
    if !ui.is_rect_visible(rect) {
        return None;
    }
    let mut click = None;
    let first = widths.first().map_or(rect, |w| rect.with_max_x(min.x + w + COLUMN_GAP_PX / 2.0));
    if row.role != RowRole::Plain && name_ui(ui, theme, (row, id), (first, rect)) {
        click = Some(RowClick::Name);
    }
    let mut x = min.x;
    for (i, (cell, width)) in row.cells.iter().zip(widths).enumerate() {
        let galley = cell.laid(ui, theme, room_of(*width));
        let at = pos2(x + if i == 0 { set_in(row) } else { 0.0 }, min.y + ROW_PAD_PX);
        x += width + COLUMN_GAP_PX;
        if galley.is_empty() {
            continue;
        }
        let links: Vec<_> = cell.links().flat_map(|(to, chars)| char_rects(&galley, chars).map(move |r| (to, r))).collect();
        if i == 0 && row.role != RowRole::Plain {
            ui.painter().galley(at, Arc::clone(&galley), c.ink);
        } else {
            text_at(ui, Rect::from_min_size(at, galley.size()), galley);
        }
        for (n, (to, r)) in links.into_iter().enumerate() {
            let r = r.translate(at.to_vec2());
            let resp = ui.interact(r, id.with((i, n)), Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Link, true, format!("entry {to}")));
            let line = if resp.hovered() || shows_focus(&resp) { c.ink } else { c.ink4 };
            ui.painter().hline(r.x_range(), r.max.y, Stroke::new(theme.sizes.hairline_px, line));
            if resp.clicked() {
                click = Some(RowClick::Link(to));
            }
        }
    }
    ui.painter().hline(rect.x_range(), rect.max.y, Stroke::new(theme.sizes.hairline_px, c.grid));
    click
}

/// Senses the first cell of `row` in `first`, and draws under its text what it does. Whether it was clicked.
fn name_ui(ui: &mut Ui, theme: &Theme, (row, id): (&Row, Id), (first, whole): (Rect, Rect)) -> bool {
    let c = &theme.colors;
    let resp = ui.interact(first, id, Sense::click());
    let name = || row.cells.first().map(Cell::text).unwrap_or_default();
    match row.role {
        RowRole::Plain => {}
        RowRole::Fold { open } => {
            resp.widget_info(|| WidgetInfo::selected(WidgetType::CollapsingHeader, true, open, name()));
            let x = first.min.x + f32::from(row.depth) * INDENT_PX;
            let line = ui.painter().layout_no_wrap("0".to_owned(), theme.ui_font(), c.ink3).size().y;
            let mark = Rect::from_center_size(pos2(x + MARK_PX / 2.0, first.min.y + ROW_PAD_PX + line / 2.0), Vec2::splat(MARK_PX));
            let corners = if open {
                vec![mark.left_top(), mark.right_top(), mark.center_bottom()]
            } else {
                vec![mark.left_top(), mark.right_center(), mark.left_bottom()]
            };
            let ink = if resp.hovered() { c.ink } else { c.ink3 };
            ui.painter().add(egui::Shape::convex_polygon(corners, ink, Stroke::NONE));
        }
        RowRole::Pick { picked } => {
            resp.widget_info(|| WidgetInfo::selected(WidgetType::SelectableLabel, true, picked, name()));
            if picked {
                ui.painter().rect_filled(whole, 0.0, c.raised);
            } else if resp.hovered() {
                ui.painter().rect_filled(whole, 0.0, c.stripe);
            }
        }
    }
    if shows_focus(&resp) {
        let ring = Stroke::new(theme.sizes.hairline_px, c.ink2);
        ui.painter().rect_stroke(first, 0.0, ring, StrokeKind::Inside);
    }
    resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
}

/// Where the characters `chars` of `galley` lie, a rectangle per line they are on.
fn char_rects(galley: &Galley, chars: Range<usize>) -> impl Iterator<Item = Rect> + '_ {
    let mut at = 0;
    galley.rows.iter().filter_map(move |row| {
        let from = at;
        at += row.glyphs.len() + usize::from(row.ends_with_newline);
        let mine = row.glyphs.iter().enumerate().filter(|(i, _)| chars.contains(&(from + i)));
        mine.map(|(_, g)| g.logical_rect().translate(row.pos.to_vec2())).reduce(Rect::union)
    })
}

/// `galley` as a label at `rect`, which a person can select and an assistive tool reads.
fn text_at(ui: &mut Ui, rect: Rect, galley: Arc<Galley>) -> Response {
    let place = UiBuilder::new().max_rect(rect).layout(Layout::top_down(Align::Min));
    ui.new_child(place).add(Label::new(galley))
}
