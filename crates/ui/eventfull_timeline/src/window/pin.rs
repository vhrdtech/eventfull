//! The ghost pin at a time, and a click that picks one (TL-365): a host asks for a time, such as a comment's, shows it as
//! a pin on the ruler and across the lanes, and takes the next click on either as the time.

use egui::{CursorIcon, PointerButton, Pos2, Ui};
use eventfull_time::{Moment, Tick};
use eventfull_view::{ViewState, WindowError};

use super::{WindowInput, select};

/// The ghost pin of a window, and whether the next click picks a time (TL-365).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimePin {
    /// Where the ghost pin stands on the view's clock; none shows none.
    pub at: Option<Tick>,
    /// Whether the next click on the lanes or the ruler picks a time, moving neither the cursor nor the selection.
    pub picking: bool,
}

impl TimePin {
    /// Points along the lanes of the ghost pin, while its time is on screen.
    pub(super) fn along(self, view: &ViewState, input: &WindowInput) -> Option<f64> {
        let s = input.axis.offset_of(view.clock(), self.at?)?;
        input.axis.along_at(s)
    }
}

/// The time under a primary click on `over`, the lanes and the ruler, or where a drag on them was let go; the pointer
/// shows a crosshair over them.
///
/// # Errors
///
/// A place the view's clock does not reach.
pub(super) fn picked(
    ui: &Ui,
    origin: Pos2,
    view: &ViewState,
    input: &WindowInput,
    over: [&egui::Response; 2],
) -> Result<Option<Moment>, WindowError> {
    if over.iter().any(|r| r.hovered()) {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
    let released = |r: &&egui::Response| r.clicked() || r.drag_stopped_by(PointerButton::Primary);
    let at = over.into_iter().find(released).and_then(egui::Response::interact_pointer_pos);
    at.map(|p| select::moment_at(origin, view, input, p)).transpose()
}
