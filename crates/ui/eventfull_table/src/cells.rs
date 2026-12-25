//! The cells of an [EventRows]: the table's own texts.

use egui::{Align, Label, Rect, RichText};
use egui_tabular::{CellUi, RowCells, RowUid};

use eventfull_view::table::Column;

use crate::rows::EventRows;

/// A cell as the last frame drew it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct DrawnCell {
    pub(crate) row: usize,
    pub(crate) column: Column,
    /// The part of the cell on screen, its padding included.
    pub(crate) rect: Rect,
}

/// Draws a row's cells as the table writes them: a start as a clock time, durations, numbers with their units.
#[derive(Debug, Default)]
pub(crate) struct EventCells {
    /// One cell's text, kept for its room.
    text: String,
    /// The cells of the last frame, those in view alone.
    pub(crate) drawn: Vec<DrawnCell>,
}

impl CellUi<EventRows> for EventCells {
    fn show_row(&mut self, model: &mut EventRows, row: RowUid, cells: &mut RowCells<'_>) {
        let Some(r) = EventRows::index(row) else { return };
        for &col in cells.columns() {
            let Some(column) = model.column_of(col) else { continue };
            model.table().cell(r, column, &mut self.text);
            let text = RichText::new(self.text.as_str());
            let numeric = model.numeric(col);
            let drawn = &mut self.drawn;
            cells.cell(col, |ui| {
                // every row one line high: the cell's clip is its whole box, held to the table's view
                drawn.push(DrawnCell { row: r, column, rect: ui.clip_rect() });
                if numeric {
                    // laid out from the left: a text aligned to the right loses the spaces that line up its decimal mark
                    ui.add(Label::new(text.monospace()).halign(Align::LEFT));
                } else {
                    ui.add(Label::new(text));
                }
            });
        }
    }
}
