//! A time picked on the timeline for the host (TL-365): the ghost pin it shows, and the click that picks the time.

use egui::Ui;
use eventfull_time::Tick;

use super::Timeline;

impl Timeline {
    /// Shows a ghost pin at `at` on the view's clock from the next frame on (TL-365), on the ruler and as a dashed line
    /// across the lanes: a time the host is about to use, such as a comment's. None shows none.
    pub fn set_ghost_pin(&mut self, at: Option<Tick>) {
        self.pin.at = at;
    }

    /// Where the ghost pin stands; none without one (TL-365).
    pub fn ghost_pin(&self) -> Option<Tick> {
        self.pin.at
    }

    /// Makes the next click on the ruler or a lane pick a time, or stops that (TL-365).
    ///
    /// [`TimelineResponse::time_picked`] reports the time, which ends it; the click moves neither the cursor nor the
    /// selection. Escape ends it with none. The pin stays where the host set it.
    ///
    /// [`TimelineResponse::time_picked`]: super::TimelineResponse::time_picked
    pub fn pick_time(&mut self, on: bool) {
        self.pin.picking = on;
    }

    /// Whether the next click on the ruler or a lane picks a time (TL-365).
    pub fn is_picking_time(&self) -> bool {
        self.pin.picking
    }

    /// The Escape that ends a pick, none while a text edit has the keys; whether it did.
    pub(super) fn pick_escape(&mut self, ui: &Ui) -> bool {
        let ends = self.pin.picking && ui.ctx().memory(|m| m.focused().is_none()) && crate::input::pressed(ui, "select.clear");
        if ends {
            self.pin.picking = false;
        }
        ends
    }
}
