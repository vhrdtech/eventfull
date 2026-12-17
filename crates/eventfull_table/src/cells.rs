//! The cells of an [EventRows]: the table's own texts, and where each row shown lies, for the hover.

use egui::{Label, Rangef, Ui};
use egui_tabular::{CellLevel, CellUi, RowCells, RowUid};

use crate::rows::EventRows;

/// Draws a row's cells as the table writes them: a start as a clock time, durations, numbers with their units.
#[derive(Debug, Default)]
pub(crate) struct EventCells {
    /// One cell's text, kept for its room.
    text: String,
    /// The rows drawn this frame and the height each covers, padding included.
    pub(crate) drawn: Vec<(RowUid, Rangef)>,
    /// The row of the event another view hovers, marked.
    pub(crate) linked: Option<RowUid>,
}

impl CellUi<EventRows> for EventCells {
    fn show_row(&mut self, model: &mut EventRows, row: RowUid, cells: &mut RowCells<'_>) {
        let Some(r) = EventRows::index(row) else { return };
        let mut span: Option<Rangef> = None;
        for &col in cells.columns() {
            let Some(column) = model.column_of(col) else { continue };
            model.table().cell(r, column, &mut self.text);
            let text = self.text.as_str();
            cells.cell(col, |ui: &mut Ui| {
                let pad = ui.spacing().item_spacing.y * 0.5;
                span.get_or_insert(ui.max_rect().y_range().expand(pad));
                ui.add(Label::new(text));
            });
            if self.linked == Some(row) {
                cells.level(col, CellLevel::Info);
            }
        }
        if let Some(y) = span {
            self.drawn.push((row, y));
        }
    }
}
