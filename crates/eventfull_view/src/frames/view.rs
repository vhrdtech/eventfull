//! The frame view at the cursor: the frame the cursor is on, its picture at full size, held while the next one decodes.

use std::sync::Arc;
use std::task::Poll;

use eventfull_time::Tick;

use super::{FrameRef, FrameSource, Picture, PictureZoom};

/// What the frame view shows.
#[derive(Debug, Clone)]
pub struct Shown {
    /// The frame whose picture is shown.
    pub frame: FrameRef,
    /// Its picture at full size.
    pub picture: Arc<Picture>,
    /// Whether it is the cursor's frame; false while the cursor's frame decodes and an earlier one is held.
    pub current: bool,
    /// Whether the picture only stands in for the frame ([FrameSource::full_picture]): the view asks again each
    /// update until the frame's own picture replaces it.
    pub stand_in: bool,
}

/// The frame view at the cursor (TL-38).
///
/// Keep it between frames: it holds the last picture shown while the cursor's frame decodes, so playing ahead of the
/// decoder shows the latest frame there is, never a blank.
#[derive(Debug, Clone, Default)]
pub struct FrameView {
    shown: Option<Shown>,
    waiting: Option<FrameRef>,
    reading: bool,
    zoom: PictureZoom,
}

impl FrameView {
    /// A view showing nothing yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Follows `cursor` in `source`: the cursor's frame when its picture is there, else the last one shown, held.
    /// Nothing without a cursor or off the frames (before the first, in a gap, after the last). It asks the index only
    /// what it holds in memory: while the cursor's frame is read, the last one shown is held too.
    pub fn update(&mut self, source: &dyn FrameSource, cursor: Option<Tick>) -> Option<&Shown> {
        self.waiting = None;
        self.reading = false;
        let found = cursor.map_or(Poll::Ready(None), |t| source.poll_frame_at(t));
        let frame = match found {
            Poll::Ready(Some(f)) => f,
            Poll::Ready(None) => {
                self.shown = None;
                return None;
            }
            Poll::Pending => {
                self.reading = true;
                if let Some(s) = self.shown.as_mut() {
                    s.current = false;
                }
                return self.shown.as_ref();
            }
        };
        if self.shown.as_ref().is_some_and(|s| s.current && !s.stand_in && s.frame == frame) {
            return self.shown.as_ref();
        }
        if let Some(full) = source.full_picture(frame.ordinal) {
            let same = self
                .shown
                .as_ref()
                .is_some_and(|s| s.current && s.frame == frame && s.stand_in == full.stand_in && Arc::ptr_eq(&s.picture, &full.picture));
            if !same {
                self.shown = Some(Shown {
                    frame,
                    picture: full.picture,
                    current: true,
                    stand_in: full.stand_in,
                });
            }
        } else {
            self.waiting = Some(frame);
            // a stand-in for this frame stays the cursor's while the frame's own picture decodes
            if let Some(s) = self.shown.as_mut().filter(|s| !(s.stand_in && s.frame == frame)) {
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

    /// Where the picture sits: it stays through other frames and times without one (TL-168).
    pub fn zoom(&self) -> &PictureZoom {
        &self.zoom
    }

    /// [Self::zoom], to zoom, pan and fit it.
    pub fn zoom_mut(&mut self) -> &mut PictureZoom {
        &mut self.zoom
    }

    /// Whether the index is reading the cursor's frame: which one it is is not known yet.
    pub fn reading(&self) -> bool {
        self.reading
    }
}
