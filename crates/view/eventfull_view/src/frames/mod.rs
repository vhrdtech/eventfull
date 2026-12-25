//! Video frames from the host (TL-38): the [FrameSource] seam, a frame's [Picture] as YUV planes, the
//! [PictureLane] of frames at zoom and the [FrameView] at the cursor.
//!
//! eventfull decodes nothing. The host indexes its video (a [FrameIndex]: one [FrameRef] per frame, ordinal,
//! presentation span, keyframe flag) and hands decoded pictures when asked, at full size for the frame view and at a
//! lane's height for the picture lane. A picture not decoded yet answers `None`, and so does a frame the index has
//! not read: the host decodes or reads it on its own thread and asks egui for a repaint, and the next frame finds it.
//!
//! The frames' ticks count the source's clock. A source on another clock than the view's, a video's media clock beside a
//! host's sensors, is placed through a map from its clock to the view's ([PictureLaneInput::map]), a route of the
//! store's clock graph; the frame view takes the cursor on the source's clock, through the route back.

mod lane;
mod view;
mod zoom;

use std::sync::Arc;
use std::task::Poll;

use eventfull_picture::{FrameIndex, FrameRef, Picture};
use eventfull_time::{ClockKey, Tick};

pub(crate) use lane::along_of;
pub use lane::{PictureLane, PictureLaneInput, PictureTile, TILE_ALONG_MIN, TILES_MAX};
pub use view::{FrameView, Shown};
pub use zoom::{PICTURE_ZOOM_MAX, PictureZoom};

/// How large a picture is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PictureSize {
    /// The frame's own size: the frame view.
    Full,
    /// About this many pixels high, the width by the frame's aspect: a picture lane's tiles.
    Thumb {
        /// Pixels high.
        height_px: u32,
    },
}

/// A frame's picture at full size, or a stand-in for it ([FrameSource::full_picture]).
#[derive(Debug, Clone)]
pub struct FullPicture {
    /// The picture.
    pub picture: Arc<Picture>,
    /// Whether it stands in for the frame until the frame's own picture is decoded.
    pub stand_in: bool,
}

/// A video as the host has it: its frame index and its pictures (TL-38). The host implements it; eventfull decodes
/// nothing.
///
/// Frames are in presentation order, their spans not overlapping, ticks on [FrameSource::clock]. The picture lane and
/// the frame view ask the index only its `poll_` calls and its keys, which answer from memory: an index that reads its
/// frames from a file reads them off the UI's thread and the host repaints when it has (TL-130).
pub trait FrameSource: Send + Sync {
    /// The clock the frames' ticks count.
    fn clock(&self) -> ClockKey;
    /// The frame index; it may grow while a video is still being read.
    fn index(&self) -> &dyn FrameIndex;
    /// The frames' size in pixels, width then height: it gives tiles their aspect.
    fn size(&self) -> [u32; 2];
    /// Frame `ordinal`'s picture at `size`; none while it is not decoded (the host repaints when it is) or for an
    /// ordinal past the index.
    fn picture(&self, ordinal: u64, size: PictureSize) -> Option<Arc<Picture>>;

    /// Frame `ordinal`'s picture at full size, as [FrameSource::picture] gives it, and whether it only stands in for
    /// the frame: a preview at a lower resolution or of a frame before it, which the frame's own picture replaces once
    /// decoded. The frame view asks again while it shows a stand-in. A source without previews has none.
    fn full_picture(&self, ordinal: u64) -> Option<FullPicture> {
        self.picture(ordinal, PictureSize::Full).map(|picture| FullPicture { picture, stand_in: false })
    }

    /// The frame shown at `t`, from memory: the last one starting at or before it, while its span lasts; pending while
    /// the index reads it.
    fn poll_frame_at(&self, t: Tick) -> Poll<Option<FrameRef>> {
        let index = self.index();
        let o = match index.poll_ordinal_at(t) {
            Poll::Ready(Some(o)) => o,
            Poll::Ready(None) => return Poll::Ready(None),
            Poll::Pending => return Poll::Pending,
        };
        index
            .poll_frame(o)
            .map(|f| f.filter(|f| f.span.start() <= t && (t < f.span.end() || f.span.is_instant())))
    }
}

/// Why frames could not be laid out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FramesError {
    /// The source's frames count another clock than the lane's input names, or than the axis' with no map.
    Clock {
        /// The clock the input names, or the axis' clock.
        view: ClockKey,
        /// The source's clock.
        source: ClockKey,
    },
    /// The map runs from another clock than the frames', or to another than the axis'.
    Map {
        /// The axis' clock.
        view: ClockKey,
        /// The map's source clock.
        from: ClockKey,
        /// The map's target clock.
        to: ClockKey,
    },
    /// The source's frame size has a side of 0.
    NoSize,
    /// The window's ends are past the clock's ticks.
    Overflow,
}

impl core::fmt::Display for FramesError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Clock { view, source } => {
                write!(f, "the frames count clock {:x} and the view clock {:x}, with no map between them", source.0, view.0)
            }
            Self::Map { view, from, to } => {
                write!(
                    f,
                    "a map from clock {:x} to clock {:x} does not place frames on the view clock {:x}",
                    from.0, to.0, view.0
                )
            }
            Self::NoSize => f.write_str("the frame source gives a size of 0"),
            Self::Overflow => f.write_str("the window lies past the clock's ticks"),
        }
    }
}

impl std::error::Error for FramesError {}
