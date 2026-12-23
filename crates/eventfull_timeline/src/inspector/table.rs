//! Tables of a page: rows of short texts under hairlines, one column of them wrapping into the room the others leave.

use egui::{Align, Color32, FontId, Label, Layout, Rect, RichText, Sense, Stroke, Ui, UiBuilder, WidgetInfo, WidgetType, pos2, vec2};
use ve_theme::shows_focus;

use crate::theme::Theme;

/// Over and under a row's texts, in points.
const ROW_PAD_PX: f32 = 6.0;
/// Between two columns.
const COLUMN_GAP_PX: f32 = 16.0;
/// The share of a table's width a column that does not grow takes at most: a longer text of it wraps.
const COLUMN_SHARE_MAX: f32 = 0.4;
/// The least width of the column that grows.
const GROW_MIN_PX: f32 = 80.0;
/// Between two halves of a page side by side.
const HALVES_GAP_PX: f32 = 26.0;
/// The share of a page's width its left half takes.
const LEFT_SHARE: f32 = 0.6;
/// A page narrower than this has its halves one under the other.
const HALVES_MIN_PX: f32 = 680.0;

/// A text of a table.
#[derive(Debug, Clone)]
pub(super) struct Cell {
    text: String,
    font: FontId,
    ink: Color32,
    right: bool,
}

impl Cell {
    /// A value or a name of the data.
    pub(super) fn value(theme: &Theme, text: impl Into<String>) -> Self {
        Self { text: text.into(), font: theme.label_font(), ink: theme.colors.ink, right: false }
    }

    /// A sentence or a label of the page.
    pub(super) fn say(theme: &Theme, text: impl Into<String>) -> Self {
        Self { text: text.into(), font: theme.ui_font(), ink: theme.colors.ink2, right: false }
    }

    /// A unit beside its value.
    pub(super) fn unit(theme: &Theme, text: impl Into<String>) -> Self {
        Self { ink: theme.colors.ink3, ..Self::value(theme, text) }
    }

    /// The same at the right edge of its column.
    pub(super) fn right(self) -> Self {
        Self { right: true, ..self }
    }

    /// The same in `ink`.
    pub(super) fn ink(self, ink: Color32) -> Self {
        Self { ink, ..self }
    }
}

/// A row of a table.
#[derive(Debug, Clone)]
pub(super) struct Row {
    cells: Vec<Cell>,
    /// What a click on it does; None for a row that takes none.
    click: Option<String>,
}

impl Row {
    /// A row of `cells`, one for each column.
    pub(super) fn new(cells: impl IntoIterator<Item = Cell>) -> Self {
        Self { cells: cells.into_iter().collect(), click: None }
    }

    /// The same, answering a click; `does` says what one does.
    pub(super) fn click(self, does: impl Into<String>) -> Self {
        Self { click: Some(does.into()), ..self }
    }
}

/// Draws `rows` as wide as `ui`, column `grow` taking the room the others leave, under the names `head` unless that is
/// empty. Gives the row clicked.
pub(super) fn table(ui: &mut Ui, theme: &Theme, head: &[&str], rows: &[Row], grow: usize) -> Option<usize> {
    let width = ui.available_width();
    let dim = |t: &&str| Cell::say(theme, *t).ink(theme.colors.ink3);
    let head = (!head.is_empty()).then(|| Row::new(head.iter().map(dim)));
    let columns = columns(ui, head.iter().chain(rows), (width, grow));
    ui.spacing_mut().item_spacing.y = 0.0;
    if let Some(head) = &head {
        row_ui(ui, theme, (head, 0), &columns);
    }
    let mut clicked = None;
    for (at, row) in rows.iter().enumerate() {
        if row_ui(ui, theme, (row, at), &columns) {
            clicked = Some(at);
        }
    }
    clicked
}

/// Where each column of `rows` starts and how wide it is, in a table `width` wide whose column `grow` takes the rest.
fn columns<'r>(ui: &Ui, rows: impl Iterator<Item = &'r Row>, (width, grow): (f32, usize)) -> Vec<(f32, f32)> {
    let mut wide: Vec<f32> = Vec::new();
    for row in rows {
        for (at, cell) in row.cells.iter().enumerate() {
            let own = ui.painter().layout_no_wrap(cell.text.clone(), cell.font.clone(), cell.ink).size().x.ceil();
            match wide.get_mut(at) {
                Some(w) => *w = w.max(own),
                None => wide.push(own),
            }
        }
    }
    let others = |(at, w): (usize, &f32)| if at == grow { 0.0 } else { w.min(width * COLUMN_SHARE_MAX) + COLUMN_GAP_PX };
    let taken: f32 = wide.iter().enumerate().map(others).sum();
    let mut x = 0.0;
    let place = |(at, own): (usize, &f32)| {
        let w = if at == grow { (width - taken).max(GROW_MIN_PX) } else { own.min(width * COLUMN_SHARE_MAX) };
        let from = x;
        x += w + COLUMN_GAP_PX;
        (from, w)
    };
    wide.iter().enumerate().map(place).collect()
}

/// Draws the row `at` and the hairline under it; whether it was clicked.
fn row_ui(ui: &mut Ui, theme: &Theme, (row, at): (&Row, usize), columns: &[(f32, f32)]) -> bool {
    let height = |(cell, (_, w)): (&Cell, &(f32, f32))| {
        ui.painter().layout(cell.text.clone(), cell.font.clone(), cell.ink, *w).size().y
    };
    let tall = row.cells.iter().zip(columns).map(height).fold(theme.sizes.text_ui_px, f32::max);
    let all = columns.last().map_or(0.0, |(x, w)| x + w).max(ui.available_width());
    let sense = if row.click.is_some() { Sense::click() } else { Sense::hover() };
    let (_, r) = ui.allocate_space(vec2(all, tall + 2.0 * ROW_PAD_PX));
    let response = ui.interact(r, ui.id().with(("inspector-row", ui.next_auto_id(), at)), sense);
    if row.click.is_some() {
        let words: Vec<&str> = row.cells.iter().map(|c| c.text.as_str()).filter(|t| !t.is_empty()).collect();
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, words.join(", ")));
        if response.hovered() {
            ui.painter().rect_filled(r, 0.0, theme.colors.stripe);
        }
        if shows_focus(&response) {
            let ring = Stroke::new(theme.sizes.hairline_px, theme.colors.ink2);
            ui.painter().rect_stroke(r, 0.0, ring, egui::StrokeKind::Inside);
        }
    }
    for (cell, (x, w)) in row.cells.iter().zip(columns).filter(|(c, _)| !c.text.is_empty()) {
        let place = Rect::from_min_size(pos2(r.min.x + x, r.min.y + ROW_PAD_PX), vec2(*w, tall));
        let lay = if cell.right { Layout::right_to_left(Align::Center) } else { Layout::left_to_right(Align::Center) };
        let mut ui = ui.new_child(UiBuilder::new().max_rect(place).layout(lay));
        let text = RichText::new(&cell.text).font(cell.font.clone()).color(cell.ink);
        // a text one can mark would take the click from its row
        ui.add(Label::new(text).wrap().selectable(row.click.is_none()));
    }
    ui.painter()
        .hline(r.x_range(), r.max.y, Stroke::new(theme.sizes.hairline_px, theme.colors.line));
    let clicked = response.clicked();
    if let Some(does) = &row.click {
        response.on_hover_text(does);
    }
    clicked
}

/// Draws `left` and `right` side by side, one under the other in a narrow page.
pub(super) fn halves(ui: &mut Ui, left: impl FnOnce(&mut Ui), right: impl FnOnce(&mut Ui)) {
    let width = ui.available_width();
    if width < HALVES_MIN_PX {
        left(ui);
        right(ui);
        return;
    }
    let room = width - HALVES_GAP_PX;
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

/// A sentence of a page, in `ink`.
pub(super) fn say(ui: &mut Ui, theme: &Theme, text: &str, ink: Color32) {
    ui.add(Label::new(RichText::new(text).font(theme.ui_font()).color(ink)).wrap());
}
