//! The selection's tools and chip in the readout bar, left of the width button (TL-207).
//!
//! Four buttons pick what a drag over the lanes draws ([SelectTool]): a time range, a rectangle, a lasso or a free
//! stroke; each names its key in its tooltip. While something is selected, a chip names it, and its × clears it.

use egui::{Align2, Color32, Painter, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use eventfull_view::shape::{SelectTool, ShapeKind};
use eventfull_view::{Selection, ViewState};

use crate::theme::Theme;

/// What the chip's clear button is named for assistive technology.
pub const CLEAR_LABEL: &str = "Clear selection";
/// What a tool button is named for assistive technology, before the tool's title.
pub const TOOL_LABEL: &str = "Select with";
/// A tool button's side.
const BUTTON_PX: f32 = 20.0;
/// Room between the parts and inside the chip.
const GAP_PX: f32 = 4.0;
/// The clear button's side.
const CLEAR_PX: f32 = 14.0;

/// Where the parts sit in the readout bar.
#[derive(Debug, Clone)]
pub(super) struct Placed {
    /// The tool buttons, in [SelectTool::ALL]'s order.
    tools: [Rect; 4],
    /// The chip and its clear button, while something is selected.
    chip: Option<(Rect, Rect)>,
    /// The chip's text.
    text: String,
}

impl Placed {
    /// Where the readout's fields must end: left of the chip, or of the tools.
    pub(super) fn left(&self) -> f32 {
        self.chip.map_or(self.tools[0].left(), |(c, _)| c.left())
    }
}

/// What the tools and the chip did this frame.
#[derive(Debug, Clone, Default)]
pub struct ToolsResponse {
    /// A tool button picked this tool.
    pub tool: Option<SelectTool>,
    /// The chip's clear button was clicked.
    pub cleared: bool,
    /// The chip's response, while it shows: a secondary click on it opens the selection's menu.
    pub chip: Option<egui::Response>,
}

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

/// Where the parts sit in `bar`, ending at `end` (the width button's left edge).
pub(super) fn place(painter: &Painter, theme: &Theme, bar: Rect, end: f32, view: &ViewState) -> Placed {
    let y = bar.center().y;
    let mut x = end - GAP_PX * 2.0;
    let mut tools = [Rect::NOTHING; 4];
    for r in tools.iter_mut().rev() {
        *r = Rect::from_center_size(pos2(x - BUTTON_PX / 2.0, y), vec2(BUTTON_PX, BUTTON_PX));
        x -= BUTTON_PX + 1.0;
    }
    let text = chip_text(view.selection()).unwrap_or_default();
    let chip = (!text.is_empty()).then(|| {
        let w = painter.layout_no_wrap(text.clone(), theme.label_font(), Color32::PLACEHOLDER).size().x;
        let right = tools[0].left() - GAP_PX * 2.0;
        let chip = Rect::from_min_max(pos2(right - w - GAP_PX * 3.0 - CLEAR_PX, y - BUTTON_PX / 2.0), pos2(right, y + BUTTON_PX / 2.0));
        let clear = Rect::from_center_size(pos2(chip.right() - GAP_PX - CLEAR_PX / 2.0, y), vec2(CLEAR_PX, CLEAR_PX));
        (chip, clear)
    });
    Placed { tools, chip, text }
}

/// Paints the parts `placed` and takes their clicks; `tool` is the tool in use.
pub(super) fn show(ui: &Ui, painter: &Painter, theme: &Theme, placed: &Placed, tool: SelectTool) -> ToolsResponse {
    let c = &theme.colors;
    let mut out = ToolsResponse::default();
    for (t, r) in SelectTool::ALL.iter().zip(placed.tools) {
        let resp = ui.interact(r, ui.id().with(("eventfull-select-tool", t.key_id())), Sense::click());
        let key = crate::input::key_label(ui.ctx(), t.key_id()).map(|k| format!(" ({k})")).unwrap_or_default();
        let resp = resp.on_hover_text(format!("{}{key}", t.title()));
        let on = *t == tool;
        resp.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, on, format!("{TOOL_LABEL} {}", t.title())));
        if resp.clicked() {
            out.tool = Some(*t);
        }
        let (fill, line, ink) = match (on, resp.hovered()) {
            (true, _) => (c.accent_wash, c.accent, c.accent),
            (false, true) => (c.raised, c.accent, c.ink),
            (false, false) => (c.raised, c.line, c.ink2),
        };
        painter.rect(r, 3.0, fill, Stroke::new(theme.sizes.hairline_px, line), egui::StrokeKind::Inside);
        icon(painter, *t, r.shrink(5.0), Stroke::new(1.2, ink));
    }
    if let Some((chip, clear)) = placed.chip {
        let resp = ui.interact(chip, ui.id().with("eventfull-selection-chip"), Sense::click());
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Label, true, format!("selected: {}", placed.text)));
        let line = if resp.hovered() { c.accent } else { c.line };
        painter.rect(chip, 3.0, c.accent_wash, Stroke::new(theme.sizes.hairline_px, line), egui::StrokeKind::Inside);
        painter.text(
            pos2(chip.left() + GAP_PX * 1.5, chip.center().y),
            Align2::LEFT_CENTER,
            &placed.text,
            theme.label_font(),
            c.ink,
        );
        let x = ui.interact(clear, ui.id().with("eventfull-selection-clear"), Sense::click());
        let x = x.on_hover_text(match crate::input::key_label(ui.ctx(), "select.clear") {
            Some(k) => format!("{CLEAR_LABEL} ({k})"),
            None => CLEAR_LABEL.to_owned(),
        });
        x.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, CLEAR_LABEL));
        let ink = if x.hovered() { c.ink } else { c.ink2 };
        let d = CLEAR_PX / 2.0 - 3.5;
        let m = clear.center();
        for (a, b) in [(vec2(-d, -d), vec2(d, d)), (vec2(-d, d), vec2(d, -d))] {
            painter.line_segment([m + a, m + b], Stroke::new(1.3, ink));
        }
        out.cleared = x.clicked();
        out.chip = Some(resp);
    }
    out
}

/// Draws the icon of `tool` in `r`.
fn icon(painter: &Painter, tool: SelectTool, r: Rect, stroke: Stroke) {
    let at = |x: f32, y: f32| pos2(r.left() + x * r.width(), r.top() + y * r.height());
    match tool {
        SelectTool::Range => {
            painter.line_segment([at(0.0, 0.0), at(0.0, 1.0)], stroke);
            painter.line_segment([at(1.0, 0.0), at(1.0, 1.0)], stroke);
            painter.line_segment([at(0.0, 0.5), at(1.0, 0.5)], stroke);
        }
        SelectTool::Rect => {
            let dash: Vec<Pos2> = vec![at(0.0, 0.15), at(1.0, 0.15), at(1.0, 0.85), at(0.0, 0.85), at(0.0, 0.15)];
            painter.extend(egui::Shape::dashed_line(&dash, stroke, 2.5, 1.5));
        }
        SelectTool::Lasso => {
            const LOOP: [(f32, f32); 8] = [
                (0.1, 0.35),
                (0.35, 0.05),
                (0.75, 0.05),
                (1.0, 0.35),
                (0.85, 0.7),
                (0.5, 0.75),
                (0.2, 0.7),
                (0.1, 0.35),
            ];
            painter.add(egui::Shape::line(LOOP.iter().map(|&(x, y)| at(x, y)).collect(), stroke));
            painter.line_segment([at(0.5, 0.75), at(0.65, 1.0)], stroke);
        }
        SelectTool::Stroke => {
            const WAVE: [(f32, f32); 6] = [(0.0, 0.8), (0.2, 0.3), (0.4, 0.2), (0.6, 0.8), (0.8, 0.7), (1.0, 0.2)];
            painter.add(egui::Shape::line(WAVE.iter().map(|&(x, y)| at(x, y)).collect(), stroke));
        }
    }
}
