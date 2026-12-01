//! The frame view at the cursor: the frame the cursor is on, its picture at full size, held while the next one decodes.

use std::sync::Arc;

use eventfull_time::Tick;

use super::{FrameRef, FrameSource, Picture, PictureSize};

/// What the frame view shows.
#[derive(Debug, Clone)]
pub struct Shown {
    /// The frame whose picture is shown.
    pub frame: FrameRef,
    /// Its picture at full size.
    pub picture: Arc<Picture>,
    /// Whether it is the cursor's frame; false while the cursor's frame decodes and an earlier one is held.
    pub current: bool,
}

/// The frame view at the cursor (TL-38).
///
/// Keep it between frames: it holds the last picture shown while the cursor's frame decodes, so playing ahead of the
/// decoder shows the latest frame there is, never a blank.
#[derive(Debug, Clone, Default)]
pub struct FrameView {
    shown: Option<Shown>,
    waiting: Option<FrameRef>,
}

impl FrameView {
    /// A view showing nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Follows `cursor` in `source`: the cursor's frame when its picture is there, else the last one shown, held.
    /// Nothing without a cursor or off the frames (before the first, in a gap, after the last).
    pub fn update(&mut self, source: &dyn FrameSource, cursor: Option<Tick>) -> Option<&Shown> {
        self.waiting = None;
        let Some(frame) = cursor.and_then(|t| source.frame_at(t)) else {
            self.shown = None;
            return None;
        };
        if self.shown.as_ref().is_some_and(|s| s.current && s.frame == frame) {
            return self.shown.as_ref();
        }
        if let Some(picture) = source.picture(frame.ordinal, PictureSize::Full) {
            self.shown = Some(Shown { frame, picture, current: true });
        } else {
            self.waiting = Some(frame);
            if let Some(s) = self.shown.as_mut() {
                s.current = false;
            }
        }
        self.shown.as_ref()
    }

    /// What it shows, as the last update left it.
    pub fn shown(&self) -> Option<&Shown> {
        self.shown.as_ref()
    }

    /// The cursor's frame while its picture is being decoded.
    pub fn waiting(&self) -> Option<FrameRef> {
        self.waiting
    }
}
