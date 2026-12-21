//! The readout bar's parts in a host's bar (TL-233): the timeline hides its own bar, gives its parts each frame and
//! takes what a click on the host's copy asked.

use eventfull_time::TickSpan;
use eventfull_view::shape::SelectTool;
use eventfull_view::{ViewState, WindowError};

use super::Timeline;
use crate::window::WindowResponse;
use crate::window::bar::{BarAsk, BarParts};
use crate::window::transport::TransportBar;

/// The readout bar's parts as a host shows them.
#[derive(Debug, Default)]
pub(super) struct HostBar {
    /// The window's own bar is hidden: a host shows its parts.
    hidden: bool,
    /// The parts as of the last frame.
    parts: Option<BarParts>,
    /// What the host's copy asked since the last frame.
    ask: BarAsk,
}

impl Timeline {
    /// Shows or hides the window's own readout bar from the next frame on (TL-233); shown by default.
    ///
    /// A host that shows the bar's parts in a bar of its own hides it: the lanes take its room, the host draws
    /// [Self::bar_parts] with [BarParts::transport_ui], [BarParts::readout_ui] and [BarParts::tools_ui] and hands what
    /// they ask to [Self::ask_bar].
    pub fn set_own_bar(&mut self, shown: bool) {
        self.bar.hidden = !shown;
    }

    /// Whether the window shows its own readout bar (TL-233).
    pub fn own_bar(&self) -> bool {
        !self.bar.hidden
    }

    /// The readout bar's parts as of the last frame shown; none before the first (TL-233). While the window's own bar
    /// is hidden, a frame that changes them asks for another, so a host's bar drawn before the timeline catches up.
    pub fn bar_parts(&self) -> Option<&BarParts> {
        self.bar.parts.as_ref()
    }

    /// Takes what a click on a host's copy of the bar's parts asked (TL-233): done in the next frame shown, which
    /// it asks `ctx` for.
    pub fn ask_bar(&mut self, ctx: &egui::Context, ask: BarAsk) {
        if !ask.is_empty() {
            self.bar.ask.merge(ask);
            ctx.request_repaint();
        }
    }
}

impl HostBar {
    /// The bar's thickness for the window: `px`, or none while hidden.
    pub(super) fn thickness(&self, px: f32) -> f32 {
        if self.hidden { 0.0 } else { px }
    }

    /// Adds what the host asked to what the window's own bar asked in `w`, a width or Fit all applied to `view`, Fit
    /// all fitting `all`.
    ///
    /// # Errors
    ///
    /// A width the view refuses.
    pub(super) fn take(&mut self, w: &mut WindowResponse, (view, all): (&mut ViewState, Option<TickSpan>)) -> Result<(), WindowError> {
        w.tools.merge(core::mem::take(&mut self.ask));
        match w.tools.width.take() {
            Some(p) => p.apply(view, all),
            None => Ok(()),
        }
    }

    /// Keeps the parts of `view` with `tool` in use, Fit all fitting `all` and `transport` at the left; a change while
    /// hidden asks `ui` for another frame.
    pub(super) fn publish(
        &mut self,
        ui: &egui::Ui,
        (view, all): (&ViewState, Option<TickSpan>),
        tool: SelectTool,
        transport: Option<TransportBar>,
    ) {
        let parts = BarParts::of(view, &[], tool).with_all(all).with_transport(transport);
        if self.hidden && self.parts.as_ref() != Some(&parts) {
            ui.ctx().request_repaint();
        }
        self.parts = Some(parts);
    }
}
