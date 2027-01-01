//! A timeline taken to another window (TL-362): a window with a thread and an egui context of its own.

use egui::Context;

use super::Timeline;

impl Timeline {
    /// Says the timeline is drawn in the windows of `ctx` from now on, after its host took it to another egui context,
    /// as to a window on another thread. Call it before the first frame there.
    ///
    /// What belongs to the old context is made again: the textures, the measured glyphs, the laid-out lanes. The view,
    /// the selection, the folds, the undo steps, the pinned cards and the open info and inspector windows stay, and so
    /// does a read or a count on its way. The card under the pointer and a drag not ended are let go.
    ///
    /// The host brings the rest of the new context itself: the fonts
    /// ([install_fonts](crate::theme::install_fonts)), the wheel's presets ([input](crate::input)), and a surface
    /// provider made for its renderer.
    pub fn moved(&mut self, ctx: &Context) {
        self.list_layout.moved(ctx);
        self.still = false;
        self.kept.clear();
        self.info.moved();
        self.inspector.moved();
        // the new context counts its time from its own start
        self.popup = super::hover::HoverPopup::default();
        self.playhead_popup = super::hover::HoverPopup::default();
        self.things = super::thing::ThingPopup::default();
        self.hidden.moved();
        self.pinned.moved(ctx);
        self.heads.moved();
        ctx.request_repaint();
    }
}
