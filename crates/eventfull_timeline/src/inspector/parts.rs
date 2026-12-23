//! What the pages of the sections are built from: headings and quiet lines.

use egui::{Stroke, Ui};

use crate::theme::Theme;

/// Over a heading that is not the page's first, in points.
const HEADING_ABOVE_PX: f32 = 18.0;
/// Under a heading.
const HEADING_BELOW_PX: f32 = 6.0;
/// Between a heading and what it says beside it.
const BESIDE_PX: f32 = 10.0;
/// Over and under a quiet line.
const QUIET_PX: f32 = 8.0;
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
