//! What a thread wakes when it has something to show: the window its timeline is drawn in now, which may be another
//! than when the thread began (TL-362).

use std::fmt;
use std::sync::Arc;

use egui::mutex::Mutex;
use egui::{Context, ViewportId};

/// The window to draw again, shared by what is on its way and the timeline that waits for it.
#[derive(Clone, Default)]
pub(crate) struct Waker(Arc<Mutex<Option<(Context, ViewportId)>>>);

impl Waker {
    /// Wakes the window `ctx` draws, from the next [Self::wake] on.
    pub(crate) fn aim(&self, ctx: &Context) {
        let window = ctx.viewport_id();
        let mut at = self.0.lock();
        if !at.as_ref().is_some_and(|(c, v)| c == ctx && *v == window) {
            *at = Some((ctx.clone(), window));
        }
    }

    /// Asks the window aimed at last for a repaint; nothing before the first.
    pub(crate) fn wake(&self) {
        // egui's own lock is taken with this one let go
        let at = self.0.lock().clone();
        if let Some((ctx, window)) = at {
            ctx.request_repaint_of(window);
        }
    }
}

impl fmt::Debug for Waker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let window = self.0.lock().as_ref().map(|(_, v)| *v);
        f.debug_struct("Waker").field("window", &window).finish_non_exhaustive()
    }
}
