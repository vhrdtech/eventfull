//! The selection's tools and chip in the readout bar, left of the width button (TL-207).
//!
//! One choice picks what a drag over the lanes draws ([SelectTool]): a time range, a rectangle, a lasso or a free
//! stroke; each says on hover what a drag draws, and its key. While something is selected, a chip names it, and its × clears it.
//! What their clicks ask comes back as a [BarAsk](super::bar::BarAsk).
//!
//! [ToolButtons] are the same buttons on their own, for a host with one set of them for a whole window: it draws them
//! without any timeline, gives the tool picked to each timeline it shows, and turns the timelines' own off (TL-365).

use egui::{Painter, Ui};
use eventfull_view::shape::{SelectTool, ShapeKind};
use eventfull_view::{Selection, group_digits};
use ve_theme::segments::{Segment, Segments, picture};

use crate::theme::Theme;

/// What the chip's clear button is named for assistive technology.
pub const CLEAR_LABEL: &str = "Clear selection";
/// What a tool button is named for assistive technology, before the tool's title.
pub const TOOL_LABEL: &str = "Select with";
/// A long text of the chip: it keeps this room, so a count that grows or another shape moves nothing beside it.
const CHIP_ROOM: &str = "Rectangle, 88\u{2009}888 items";

/// The chip's text for `s`: what it is and how much it holds, "Rectangle, 1 200 items"; none when nothing is selected.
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
    let count = group_digits(u64::try_from(n).unwrap_or(u64::MAX));
    let items = (n > 0).then(|| format!("{count} item{}", if n == 1 { "" } else { "s" }));
    Some(match (what, items) {
        (Some(w), Some(i)) => format!("{w}, {i}"),
        (Some(w), None) => w.to_owned(),
        (None, Some(i)) => i,
        (None, None) => "Selection".to_owned(),
    })
}

/// The tool buttons as a piece of their own, drawn with a timeline or without any (TL-365).
///
/// A host that has one set of them keeps the tool itself: it gives the one picked to each of its timelines
/// ([Timeline::set_select_tool](crate::widget::Timeline::set_select_tool)) and turns their own off
/// ([Timeline::set_own_tools](crate::widget::Timeline::set_own_tools)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolButtons {
    tool: SelectTool,
    /// Why the time range is off.
    range_off: Option<String>,
}

impl ToolButtons {
    /// The buttons with `tool` picked, every one of them on.
    pub fn new(tool: SelectTool) -> Self {
        Self { tool, range_off: None }
    }

    /// Turns the time range off while `why` is some: what stops it and what would turn it on, shown on hover, such as
    /// no timeline in the window.
    #[must_use]
    pub fn range_off_because(mut self, why: Option<String>) -> Self {
        self.range_off = why;
        self
    }

    /// The width [Self::show] takes at `theme`.
    pub fn width(&self, painter: &Painter, theme: &Theme) -> f32 {
        self.segments(painter.ctx(), theme, 0.0).measure(painter).x
    }

    /// Paints the buttons from the left of `ui`'s room, as high as it; the tool a click picked this frame.
    pub fn show(&self, ui: &Ui, theme: &Theme) -> Option<SelectTool> {
        let room = ui.max_rect();
        self.segments(ui.ctx(), theme, room.height()).show_at(ui, ui.painter(), room.min).picked
    }

    /// The buttons for a bar `height` high.
    pub(super) fn segments(&self, ctx: &egui::Context, theme: &Theme, height: f32) -> Segments<SelectTool> {
        tools(ctx, theme, height, self)
    }
}

/// The choice of the tool for a bar `height` high.
fn tools(ctx: &egui::Context, theme: &Theme, height: f32, buttons: &ToolButtons) -> Segments<SelectTool> {
    let items = SelectTool::ALL.map(|t| {
        let (drawn, does) = match t {
            SelectTool::Range => (picture::RANGE, "A drag over the lanes selects a stretch of time."),
            SelectTool::Rect => (picture::RECT, "A drag selects what a rectangle covers."),
            SelectTool::Lasso => (picture::LASSO, "A drag selects what its outline holds."),
            SelectTool::Stroke => (picture::WAVE, "A drag selects what its line touches."),
        };
        let name = format!("{TOOL_LABEL} {}", t.title());
        let key = crate::input::key_label(ctx, t.key_id()).unwrap_or_default();
        let off = buttons.range_off.as_deref().filter(|_| t == SelectTool::Range);
        (t, Segment::picture(drawn, name, does).key(key).off_because(off))
    });
    Segments::new("eventfull-select-tool")
        .choice(&buttons.tool, items)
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
    let clear = Segment::picture(picture::CROSS, CLEAR_LABEL, "Lets go of what is selected; the data stays.")
        .key(crate::input::key_label(ctx, "select.clear").unwrap_or_default());
    let name = Segment::text(text, "A right click opens the selection's menu.")
        .named(format!("selected: {text}"))
        .holding(CHIP_ROOM);
    Segments::new("eventfull-selection-chip")
        .label(Chip::Name, name)
        .actions([(Chip::Clear, clear)])
        .in_bar(height)
        .left_line()
        .look(theme.segment_look())
}
