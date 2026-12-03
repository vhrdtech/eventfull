//! A [Sheet] drawn into a `Ui`: its title, the line under it, then each group's heading and its rows, names dimmed in
//! one column, values in the next (TL-143).

use egui::{Grid, RichText, Ui};
use eventfull_view::sheet::Sheet;

use crate::theme::Theme;

/// Between a group's last row and the next heading, in points.
pub(crate) const GROUP_GAP_PX: f32 = 6.0;
/// Between a row's name and its value, in points.
const COLUMN_GAP_PX: f32 = 12.0;

/// Draws `sheet` into `ui`, the widget's texts in `theme`'s fonts and colours; an empty title or line is left out.
pub fn show(ui: &mut Ui, theme: &Theme, sheet: &Sheet) {
    if !sheet.title.is_empty() {
        ui.label(RichText::new(&sheet.title).font(theme.caption_font()).color(theme.colors.ink));
    }
    if !sheet.line.is_empty() {
        ui.label(RichText::new(&sheet.line).font(theme.ui_font()).color(theme.colors.ink2));
    }
    for (at, group) in sheet.groups.iter().enumerate() {
        ui.add_space(GROUP_GAP_PX);
        ui.label(RichText::new(&group.name).font(theme.label_bold_font()).color(theme.colors.ink2));
        Grid::new(("eventfull-sheet-group", at))
            .num_columns(2)
            .spacing([COLUMN_GAP_PX, ui.spacing().item_spacing.y / 2.0])
            .show(ui, |ui| {
                for (name, value) in &group.rows {
                    ui.label(RichText::new(name).font(theme.tick_font()).color(theme.colors.ink3));
                    ui.label(RichText::new(value).font(theme.tick_font()).color(theme.colors.ink));
                    ui.end_row();
                }
            });
    }
}
