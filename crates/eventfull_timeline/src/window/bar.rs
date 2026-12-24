//! The readout bar's parts as pieces a host places in a bar of its own (TL-233).
//!
//! The window's bar holds the transport (TL-237) and the readout's fields at its left, and the selection's chip, the
//! tool buttons and the width button at its right. [BarParts] is their state of one frame, taken from the view;
//! [BarParts::transport_ui], [BarParts::readout_ui] and [BarParts::tools_ui] draw them into any [Ui], and the window
//! draws its own bar with the same three. What a click on a host's copy asks comes back as a [BarAsk] for
//! [Timeline::ask_bar](crate::widget::Timeline::ask_bar).

use egui::{Align2, Color32, Painter, Rect, Stroke, Ui, pos2};
use eventfull_time::TickSpan;
use eventfull_view::ViewState;
use eventfull_view::arrange::{RankedField, ReadoutField, fit_readout, ranked_readout};
use eventfull_view::shape::SelectTool;

use super::tools::{self, Chip, ToolButtons};
use super::transport::{TransportAsk, TransportBar};
use super::width::{WidthMenu, WidthPick};
use crate::theme::Theme;

/// Room before the first field.
const READOUT_PAD_PX: f32 = 12.0;
/// Room between two fields, and kept between the last field and the bar's end.
const READOUT_GAP_PX: f32 = 24.0;
/// Room between a field's label and its value.
const LABEL_GAP_PX: f32 = 6.0;

/// The readout bar's parts of one frame: the transport (TL-237), the readout's fields, the tool in use, the selection's
/// chip and the width button (TL-233).
#[derive(Debug, Clone, PartialEq)]
pub struct BarParts {
    /// The transport, where the bar shows it.
    transport: Option<TransportBar>,
    /// Every field, cut to a bar's length where drawn.
    fields: Vec<RankedField>,
    /// The tool buttons; none where the host draws them ([Self::without_tool_buttons]).
    tools: Option<ToolButtons>,
    /// The chip's text, while something is selected.
    chip: Option<String>,
    /// The width button and its menu.
    width: WidthMenu,
}

/// Where the parts at the bar's right end sit, from the right.
#[derive(Debug, Clone, Copy)]
struct Placed {
    width: Rect,
    /// The tool buttons, where the bar has them.
    tools: Option<Rect>,
    /// The chip, while something is selected.
    chip: Option<Rect>,
}

impl Placed {
    /// Where the readout's fields must end: left of the chip, else of the tools, else of the width button.
    fn left(&self) -> f32 {
        self.chip.or(self.tools).unwrap_or(self.width).left()
    }
}

/// What a click on the bar's parts asks of the timeline (TL-233).
#[derive(Debug, Clone, Copy, Default)]
pub struct BarAsk {
    /// A tool button picked this tool.
    pub tool: Option<SelectTool>,
    /// The chip's clear button was clicked.
    pub cleared: bool,
    /// A secondary click on the chip: open the selection's menu at the pointer.
    pub chip_menu: bool,
    /// The width menu picked Fit all or a width.
    pub width: Option<WidthPick>,
    /// The transport's part asked this of play (TL-237).
    pub transport: Option<TransportAsk>,
}

impl BarAsk {
    /// Whether it asks nothing.
    pub fn is_empty(&self) -> bool {
        self.tool.is_none() && !self.cleared && !self.chip_menu && self.width.is_none() && self.transport.is_none()
    }

    /// `self` with what `other` asks besides: the later ask wins a tool, a width or a transport ask.
    pub fn merge(&mut self, other: Self) {
        self.tool = other.tool.or(self.tool);
        self.cleared |= other.cleared;
        self.chip_menu |= other.chip_menu;
        self.width = other.width.or(self.width);
        self.transport = other.transport.or(self.transport);
    }
}

impl BarParts {
    /// The parts of `view` with the host's fields `extra` after its own ("in view", "selected"), `tool` in use. Fit
    /// all is off until [Self::with_all] gives the data's span.
    pub fn of(view: &ViewState, extra: &[ReadoutField], tool: SelectTool) -> Self {
        Self {
            transport: None,
            fields: ranked_readout(view, extra),
            tools: Some(ToolButtons::new(tool)),
            chip: tools::chip_text(view.selection()),
            width: WidthMenu::of(view, None),
        }
    }

    /// The parts with Fit all in the width menu fitting `all`, the data's whole span; none turns it off.
    #[must_use]
    pub fn with_all(mut self, all: Option<TickSpan>) -> Self {
        self.width.all = all;
        self
    }

    /// The parts without the tool buttons, the chip and the width button kept: for a host that draws one set of
    /// [ToolButtons] for its whole window (TL-365).
    #[must_use]
    pub fn without_tool_buttons(mut self) -> Self {
        self.tools = None;
        self
    }

    /// The parts with `transport` at the bar's left (TL-237), or none there.
    #[must_use]
    pub fn with_transport(mut self, transport: Option<TransportBar>) -> Self {
        self.transport = transport;
        self
    }

    /// The transport's part, where the bar shows it (TL-237).
    pub fn transport(&self) -> Option<&TransportBar> {
        self.transport.as_ref()
    }

    /// The width [Self::transport_ui] takes at `theme`; 0 without a transport.
    pub fn transport_width(&self, painter: &Painter, theme: &Theme) -> f32 {
        self.transport.as_ref().map_or(0.0, |t| t.width(painter, theme))
    }

    /// Paints the transport's buttons and the playhead's place from the left of `ui`'s room and takes their clicks
    /// (TL-237).
    pub fn transport_ui(&self, ui: &mut Ui, theme: &Theme) -> BarAsk {
        let painter = ui.painter().clone();
        let r = ui.max_rect();
        let transport = self.transport.as_ref().and_then(|t| t.show(ui, &painter, theme, r).1);
        BarAsk { transport, ..BarAsk::default() }
    }

    /// The readout's fields, all of them, in their order on the bar.
    pub fn fields(&self) -> impl Iterator<Item = &ReadoutField> {
        self.fields.iter().map(|f| &f.field)
    }

    /// The width [Self::readout_ui] needs to show every field, at `theme`.
    pub fn readout_width(&self, painter: &Painter, theme: &Theme) -> f32 {
        let width = field_width(painter, theme);
        let fields: f32 = self.fields.iter().map(|f| width(&f.field) + READOUT_GAP_PX).sum();
        READOUT_PAD_PX + fields
    }

    /// The width [Self::tools_ui] takes: the chip while something is selected, the tool buttons where it has them and
    /// the width button, at `theme`.
    pub fn tools_width(&self, painter: &Painter, theme: &Theme) -> f32 {
        -self.place_tools(painter, theme, Rect::ZERO).left()
    }

    /// Paints the readout's fields from the left of `ui`'s room, cut by rank to fit it.
    pub fn readout_ui(&self, ui: &mut Ui, theme: &Theme) {
        let r = ui.max_rect();
        self.paint_readout(ui.painter(), theme, r, (r.left(), r.right()));
    }

    /// Paints the chip, the tool buttons where it has them and the width button at the right end of `ui`'s room, as
    /// high as it, and takes their clicks.
    pub fn tools_ui(&self, ui: &mut Ui, theme: &Theme) -> BarAsk {
        let painter = ui.painter().clone();
        let placed = self.place_tools(&painter, theme, ui.max_rect());
        self.show_tools(ui, &painter, theme, &placed)
    }

    /// Where the chip, the tools and the width button sit at the right end of `bar`, each as high as it.
    fn place_tools(&self, painter: &Painter, theme: &Theme, bar: Rect) -> Placed {
        let (ctx, height) = (painter.ctx(), bar.height());
        let mut right = bar.right();
        let mut take = |size: egui::Vec2| {
            let r = Rect::from_min_max(pos2(right - size.x, bar.top()), pos2(right, bar.bottom()));
            right = r.left();
            r
        };
        Placed {
            width: take(self.width.button(theme, height, false).measure(painter)),
            tools: self.tools.as_ref().map(|t| take(t.segments(ctx, theme, height).measure(painter))),
            chip: self.chip.as_deref().map(|t| take(tools::chip(ctx, theme, height, t).measure(painter))),
        }
    }

    /// Paints the parts at `placed` and takes their clicks.
    fn show_tools(&self, ui: &Ui, painter: &Painter, theme: &Theme, placed: &Placed) -> BarAsk {
        let height = placed.width.height();
        let mut ask = BarAsk {
            width: self.width.show(ui, painter, theme, placed.width),
            ..BarAsk::default()
        };
        if let (Some(tools), Some(r)) = (&self.tools, placed.tools) {
            ask.tool = tools.segments(ui.ctx(), theme, height).show_at(ui, painter, r.min).picked;
        }
        if let (Some(text), Some(r)) = (&self.chip, placed.chip) {
            let chip = tools::chip(ui.ctx(), theme, height, text).show_at(ui, painter, r.min);
            ask.cleared = chip.picked == Some(Chip::Clear);
            ask.chip_menu = chip.segment(&Chip::Name).is_some_and(egui::Response::secondary_clicked);
        }
        ask
    }

    /// Paints the fields in `bar` from `start` on, cut to end before `end`.
    pub(super) fn paint_readout(&self, painter: &Painter, theme: &Theme, bar: Rect, (start, end): (f32, f32)) {
        let c = &theme.colors;
        let width = field_width(painter, theme);
        let room = end - start - READOUT_PAD_PX - READOUT_GAP_PX;
        let mut x = start + READOUT_PAD_PX;
        for f in &fit_readout(&self.fields, room, &width, READOUT_GAP_PX) {
            let l = painter.text(pos2(x, bar.center().y), Align2::LEFT_CENTER, &f.label, theme.ui_font(), c.ink3);
            let v = painter.text(
                pos2(l.right() + LABEL_GAP_PX, bar.center().y),
                Align2::LEFT_CENTER,
                &f.value,
                theme.label_font(),
                c.ink2,
            );
            x = v.right() + READOUT_GAP_PX;
        }
    }
}

/// Measures a field at `theme`: its label, the gap and its value.
fn field_width<'a>(painter: &'a Painter, theme: &'a Theme) -> impl Fn(&ReadoutField) -> f32 + 'a {
    let w = |text: &str, font: egui::FontId| painter.layout_no_wrap(text.to_owned(), font, Color32::PLACEHOLDER).size().x;
    move |f: &ReadoutField| w(&f.label, theme.ui_font()) + LABEL_GAP_PX + w(&f.value, theme.label_font())
}

/// The window's own bar in `bar`: its ground, the transport, the fields, the tools and the width button; what its
/// clicks asked, a width or Fit all picked applied to `view` already, Fit all fitting `all`.
///
/// # Errors
///
/// A width the view refuses.
pub(super) fn show(
    ui: &Ui,
    painter: &Painter,
    theme: &Theme,
    (bar, parts): (Rect, &BarParts),
    (view, all): (&mut ViewState, Option<TickSpan>),
) -> Result<BarAsk, eventfull_view::WindowError> {
    let c = &theme.colors;
    painter.rect_filled(bar, 0.0, c.surface);
    painter.line_segment(
        [pos2(bar.left(), bar.top() + 0.5), pos2(bar.right(), bar.top() + 0.5)],
        Stroke::new(theme.sizes.hairline_px, c.line),
    );
    let under = bar.with_min_y(bar.top() + 1.0);
    let placed = parts.place_tools(painter, theme, under);
    let (start, transport) = match &parts.transport {
        Some(t) => t.show(ui, painter, theme, under.with_max_x(placed.left())),
        None => (bar.left(), None),
    };
    parts.paint_readout(painter, theme, bar, (start, placed.left()));
    let mut ask = parts.show_tools(ui, painter, theme, &placed);
    if let Some(w) = ask.width.take() {
        w.apply(view, all)?;
    }
    ask.transport = transport;
    Ok(ask)
}
