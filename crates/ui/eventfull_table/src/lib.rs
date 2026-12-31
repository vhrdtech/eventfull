//! The instance table (AX-1): one row per event of an events track, its start, duration, gap and fields as columns,
//! beside the timeline and linked to it through a [ViewContext].
//!
//! The rows come from [EventTable] (`eventfull_view::table`), any events track through its decoder. egui_tabular's
//! [TableView] draws them: it lays out the rows in view alone, so a table of 100 000 events scrolls as one of ten.
//!
//! | Input | Does |
//! |---|---|
//! | Click on a column's sort control | sorts by it, then the other way, then in time order again |
//! | Click on a row | selects its event and puts the cursor at its start |
//! | Double-click on a row | zooms the window to its span, an instant centred at the current zoom |
//! | Pointer over a row | shares its event as the hover and its start as the skim: the timeline draws a line there |
//!
//! From the context it selects and scrolls to an event selected elsewhere, and marks the row another view hovers. A host whose tool
//! draws over its whole window asks [EventTableView::under_path] for the rows and columns a path touches (TBL-7).

mod cells;
mod export;
mod path;
mod rows;

use std::sync::Arc;

use egui::{Response, Ui};
use egui_tabular::{SortKey, TableEvent, TableView, TableViewConfig, TableViewOptions};
use eventfull_core::ItemRef;
use eventfull_view::table::{EventTable, ROWS_MAX, zoom_window};
use eventfull_view::{Hover, Selection, Shared, ViewContext, ViewLink, Window};

use crate::cells::EventCells;
use crate::rows::EventRows;

pub use crate::path::{PATH_ROWS_MAX, PathRow, TablePath};

/// What one frame of the table did.
#[derive(Debug, Clone)]
pub struct EventTableResponse {
    /// The table's response; None while it has no table.
    pub response: Option<Response>,
    /// The event a click selected this frame.
    pub clicked: Option<ItemRef>,
    /// The window a double-click zoomed to this frame.
    pub zoomed: Option<Window>,
    /// The event of the row under the pointer.
    pub hovered: Option<ItemRef>,
    /// Whether the user changed the sort this frame.
    pub sorted: bool,
}

/// The instance table: keep it between frames.
pub struct EventTableView {
    link: ViewLink,
    /// The state of the context as last taken in.
    shared: Shared,
    rows: Option<EventRows>,
    view: TableView,
    config: TableViewConfig,
    cells: EventCells,
    /// Counts the tables set, each a new revision of the model.
    tables: u64,
    /// Whether the view has drawn the table set, so its rows and columns are of it.
    drawn: bool,
    /// The selected event last given to the view, so a selection made elsewhere selects and scrolls once.
    shown: Option<ItemRef>,
    /// The event this view last gave the context as hovered.
    hovered: Option<ItemRef>,
}

impl std::fmt::Debug for EventTableView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EventTableView")
            .field("rows", &self.rows)
            .field("sort", &self.config.sort)
            .field("shown", &self.shown)
            .field("hovered", &self.hovered)
            .finish_non_exhaustive()
    }
}

impl EventTableView {
    /// A table linked to `ctx`, with no rows yet.
    pub fn new(ctx: &ViewContext) -> Self {
        let options = TableViewOptions {
            id_salt: egui::Id::unique("eventfull-table"),
            tool_column: false,
            read_only: true,
            // each cell writes its unit, prefixed to its value
            header_types: false,
            ..TableViewOptions::default()
        };
        let config = TableViewConfig {
            // every row one line high: 100 000 rows are laid out by count, not measured
            use_heterogeneous_row_heights: false,
            ..TableViewConfig::default()
        };
        Self {
            link: ViewLink::new(ctx),
            shared: ctx.get().1,
            rows: None,
            view: TableView::new(options),
            config,
            cells: EventCells::default(),
            tables: 0,
            drawn: false,
            shown: None,
            hovered: None,
        }
    }

    /// Shows `table`, or none; its rows start in time order.
    pub fn set_table(&mut self, table: Option<EventTable>) {
        self.tables += 1;
        self.drawn = false;
        self.rows = table.map(|t| EventRows::new(t, self.tables));
        self.config.sort.clear();
        self.shown = None;
        self.cells.drawn.clear();
    }

    /// The table shown.
    pub fn table(&self) -> Option<&EventTable> {
        self.rows.as_ref().map(EventRows::table)
    }

    /// The sort keys, the first one the primary key; empty for time order.
    pub fn sort(&self) -> &[SortKey] {
        &self.config.sort
    }

    /// The table's rows in the order shown, as of the last frame.
    pub fn order(&self) -> Vec<usize> {
        self.view.visible_rows().iter().filter_map(|&r| EventRows::index(r)).collect()
    }

    /// The state of the context as this view last took it in.
    pub fn shared(&self) -> &Shared {
        &self.shared
    }

    /// Shows the table in the room `ui` has and takes this frame's input.
    pub fn show(&mut self, ui: &mut Ui) -> EventTableResponse {
        if let Some(s) = self.link.take() {
            self.shared = s;
        }
        let mut out = EventTableResponse {
            response: None,
            clicked: None,
            zoomed: None,
            hovered: None,
            sorted: false,
        };
        let Some(mut rows) = self.rows.take() else {
            ui.weak("No events track: the host has not chosen one");
            self.hover(ui, None);
            return out;
        };
        self.follow(&rows);
        self.cells.drawn.clear();
        let style = Arc::clone(ui.style());
        compact(ui);
        summary(ui, rows.table());
        let linked = self
            .shared
            .hover
            .filter(|h| h.by != Some(self.link.id()))
            .and_then(|h| rows.table().index_of(&h.item))
            .map(EventRows::uid);
        self.view.set_linked_hover(linked);
        let shown = self.view.show(ui, &mut rows, &mut self.cells, &mut self.config);
        ui.set_style(style);
        for event in shown.events {
            self.take(&rows, &event, &mut out);
        }
        out.hovered = shown.hovered_row.and_then(EventRows::index).and_then(|r| rows.table().row(r)).map(|r| r.item);
        out.response = Some(shown.response);
        self.drawn = true;
        self.rows = Some(rows);
        self.hover(ui, out.hovered);
        out
    }

    /// Selects and scrolls to an event selected elsewhere, once.
    fn follow(&mut self, rows: &EventRows) {
        let selected = self.shared.selection.items().first().copied();
        if selected == self.shown {
            return;
        }
        self.shown = selected;
        match selected.and_then(|item| rows.table().index_of(&item)) {
            Some(r) => self.view.select_row(EventRows::uid(r)),
            None => self.view.clear_selection(),
        }
    }

    /// Acts on what the view reports: a click selects, a double-click zooms.
    fn take(&mut self, rows: &EventRows, event: &TableEvent, out: &mut EventTableResponse) {
        let table = rows.table();
        match *event {
            TableEvent::RowClicked { row: rid, .. } => {
                let Some(row) = EventRows::index(rid).and_then(|r| table.row(r)) else {
                    return;
                };
                let (item, start) = (row.item, row.span.start());
                self.link.push(|s| {
                    s.selection = Selection::item(item);
                    s.cursor = Some(start);
                });
                self.shared.selection = Selection::item(item);
                self.shared.cursor = Some(start);
                self.shown = Some(item);
                // the event is selected, not the cell clicked
                self.view.select_row(rid);
                out.clicked = Some(item);
            }
            TableEvent::RowDoubleClicked { row, .. } => {
                let Some(row) = EventRows::index(row).and_then(|r| table.row(r)) else {
                    return;
                };
                out.zoomed = zoom_window(table.clock(), row.span, self.shared.window);
                if let Some(w) = out.zoomed {
                    self.link.push(|s| s.window = Some(w));
                    self.shared.window = Some(w);
                }
            }
            TableEvent::SortChanged => out.sorted = true,
            _ => {}
        }
    }

    /// Gives the context the hovered event and its start as the skim, None as the pointer leaves the rows; a change
    /// asks for another frame, so a view drawn before this one shows it.
    fn hover(&mut self, ui: &Ui, item: Option<ItemRef>) {
        if item == self.hovered {
            return;
        }
        self.hovered = item;
        let start = item.and_then(|i| {
            let t = self.table()?;
            t.row(t.index_of(&i)?).map(|r| r.span.start())
        });
        self.shared.hover = self.link.set_hover(item).map(|item| Hover { item, by: Some(self.link.id()) });
        self.shared.skim = self.link.set_skim(start);
        // spirit-level: allow(egui-repaint-every-frame) only when the hover changed, returned above otherwise
        ui.ctx().request_repaint();
    }
}

/// Rows 3 points apart, as in the timeline's lists, where the app leaves egui's own spacing.
fn compact(ui: &mut Ui) {
    const ROW_GAP_PX: f32 = 3.0;
    let (own, egui) = (ui.spacing(), egui::style::Spacing::default());
    if own.item_spacing == egui.item_spacing && own.button_padding == egui.button_padding {
        ui.spacing_mut().item_spacing.y = ROW_GAP_PX;
    }
}

/// The count of rows above the table, and what it leaves out: events past [ROWS_MAX], fields past the most columns, late
/// items that are not joined.
fn summary(ui: &mut Ui, table: &EventTable) {
    let rows = table.len();
    let events = table.events();
    let label = table.label();
    let shown = if events > rows as u64 {
        format!("{rows} of {events} events of {label}: the table holds the first {ROWS_MAX}")
    } else {
        format!("{rows} events of {label}")
    };
    let mut text = match table.fields_dropped() {
        0 => shown,
        n => format!("{shown}; {n} fields past the most columns left out"),
    };
    if let Some(left) = table.late_left() {
        text = format!("{text}; {left}");
    }
    ui.weak(text);
}
