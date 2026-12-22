//! The selection's tools and chip in the readout bar, left of the width button (TL-207).
//!
//! One choice picks what a drag over the lanes draws ([SelectTool]): a time range, a rectangle, a lasso or a free
//! stroke; each names its key in its tooltip. While something is selected, a chip names it, and its × clears it.
//! What their clicks ask comes back as a [BarAsk](super::bar::BarAsk).

use eventfull_view::Selection;
use eventfull_view::shape::{SelectTool, ShapeKind};
use ve_theme::segments::{Segment, Segments, picture};

use crate::theme::Theme;

/// What the chip's clear button is named for assistive technology.
pub const CLEAR_LABEL: &str = "Clear selection";
/// What a tool button is named for assistive technology, before the tool's title.
pub const TOOL_LABEL: &str = "Select with";

/// The chip's text for `s`: what it is and how much it holds, "Rectangle, 12 items"; none when nothing is selected.
pub fn chip_text(s: &Selection) -> Option<String> {
    if s.is_empty() {
        return None;
    }
    let what = match s.shape().map(eventfull_view::shape::Shape::kind) {
        Some(ShapeKind::Rect) => Some("Rectangle"),
        Some(ShapeKind::Lasso) => Some("Lasso"),
        Some(ShapeKind::Stroke) => Some("Stroke"),
        None if s.range().is_some() => Some("Range"),
        None => None,
    };
    let n = s.items().len();
    let items = (n > 0).then(|| format!("{n} item{}", if n == 1 { "" } else { "s" }));
    Some(match (what, items) {
        (Some(w), Some(i)) => format!("{w}, {i}"),
        (Some(w), None) => w.to_owned(),
        (None, Some(i)) => i,
        (None, None) => "Selection".to_owned(),
    })
}

/// The choice of the tool, `tool` picked, for a bar `height` high.
pub(super) fn tools(ctx: &egui::Context, theme: &Theme, height: f32, tool: SelectTool) -> Segments<SelectTool> {
    let items = SelectTool::ALL.map(|t| {
        let drawn = match t {
            SelectTool::Range => picture::RANGE,
            SelectTool::Rect => picture::RECT,
            SelectTool::Lasso => picture::LASSO,
            SelectTool::Stroke => picture::WAVE,
        };
        let key = crate::input::key_label(ctx, t.key_id()).map(|k| format!(" ({k})")).unwrap_or_default();
        let name = format!("{TOOL_LABEL} {}", t.title());
        (t, Segment::picture(drawn, name, format!("{}{key}", t.title())))
    });
    Segments::new("eventfull-select-tool")
        .choice(&tool, items)
        .in_bar(height)
        .left_line()
        .look(theme.segment_look())
}

/// A part of the selection's chip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Chip {
    /// What is selected; a secondary click opens the selection's menu.
    Name,
    /// Clears the selection.
    Clear,
}

/// The chip saying `text`, what is selected, for a bar `height` high.
pub(super) fn chip(ctx: &egui::Context, theme: &Theme, height: f32, text: &str) -> Segments<Chip> {
    let clear = match crate::input::key_label(ctx, "select.clear") {
        Some(k) => format!("{CLEAR_LABEL} ({k})"),
        None => CLEAR_LABEL.to_owned(),
    };
    let name = Segment::text(text, "What is selected; a secondary click opens its menu").named(format!("selected: {text}"));
    Segments::new("eventfull-selection-chip")
        .label(Chip::Name, name)
        .actions([(Chip::Clear, Segment::picture(picture::CROSS, CLEAR_LABEL, clear))])
        .in_bar(height)
        .left_line()
        .look(theme.segment_look())
}
