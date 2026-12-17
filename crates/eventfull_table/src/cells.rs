//! The cells of an [EventRows]: the table's own texts.

use egui::Label;
use egui_tabular::{CellUi, RowCells, RowUid};

use crate::rows::EventRows;

/// Draws a row's cells as the table writes them: a start as a clock time, durations, numbers with their units.
#[derive(Debug, Default)]
pub(crate) struct EventCells {
    /// One cell's text, kept for its room.
    text: String,
}

impl CellUi<EventRows> for EventCells {
    fn show_row(&mut self, model: &mut EventRows, row: RowUid, cells: &mut RowCells<'_>) {
        let Some(r) = EventRows::index(row) else { return };
        for &col in cells.columns() {
            let Some(column) = model.column_of(col) else { continue };
            model.table().cell(r, column, &mut self.text);
            let text = self.text.as_str();
            cells.cell(col, |ui| ui.add(Label::new(text)));
        }
    }
}
