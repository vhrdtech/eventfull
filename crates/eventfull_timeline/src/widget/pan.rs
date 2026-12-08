//! The followed pan of the last frames (TL-197): while follow scrolls the data ([FollowStyle::Scroll]), a series lane
//! leaves its dots out once a frame moves them more than half their spacing
//! ([SeriesLane::hide_dots_under_pan](eventfull_view::series::SeriesLane::hide_dots_under_pan)).
//!
//! A frame's pan varies with the frames' times and with what the host steps; the largest of the last [FRAMES] counts,
//! so a frame that moved nothing between two that moved far does not bring the dots back for a frame.

use eventfull_view::{FollowStyle, ViewState, Window};

/// Frames whose pans count: the dots come back this many frames after the view stops.
pub(super) const FRAMES: usize = 8;

/// The window of the last frame and the pans of the last [FRAMES].
#[derive(Debug, Default)]
pub(super) struct PanWatch {
    /// The window the last frame drew.
    last: Option<Window>,
    /// The points each of the last frames moved the window by, in turn.
    recent: [f64; FRAMES],
    /// Where the next pan goes in [Self::recent].
    at: usize,
}

impl PanWatch {
    /// Takes in this frame's window, `along_px` points long, and gives the most points a followed pan moved it in one
    /// of the last [FRAMES] frames: 0 while follow does not scroll it in `style`, is off or let go.
    pub(super) fn frame(&mut self, view: &ViewState, style: FollowStyle, along_px: f64) -> f64 {
        let t = view.transport();
        let w = view.window();
        if !(style.hides_fast_dots() && t.is_following() && !t.is_detached()) {
            *self = Self { last: Some(w), ..Self::default() };
            return 0.0;
        }
        // a zoom or another anchor moves the window by no pan
        let moved = match self.last {
            Some(l) if l.anchor() == w.anchor() && l.span_s() == w.span_s() && along_px > 0.0 => {
                (w.start_s() - l.start_s()).abs() / w.span_s() * along_px
            }
            _ => 0.0,
        };
        if let Some(slot) = self.recent.get_mut(self.at) {
            *slot = moved;
        }
        self.at = (self.at + 1) % FRAMES;
        self.last = Some(w);
        self.recent.iter().copied().fold(0.0, f64::max)
    }
}
