//! Frames shared without a copy: a new reference to the same buffers, for a sink on another thread.
//!
//! ffmpeg-next's `Clone` of a frame copies its pixels; FFmpeg's `av_frame_ref` takes another reference to the same
//! counted buffers instead, and FFmpeg reuses a buffer only once every reference to it is gone.

use ffmpeg_next::ffi::av_frame_ref;
use ffmpeg_next::frame;

use crate::error::{FfmpegError, ff};

/// Another reference to the picture of `frame`, with its timestamps and properties; its pixels are not copied.
pub(crate) fn video(frame: &frame::Video) -> Result<frame::Video, FfmpegError> {
    let mut out = frame::Video::empty();
    // SAFETY: `out` is a newly allocated, empty frame, as av_frame_ref needs its destination; `frame` is only read.
    // A frame without counted buffers is copied into new ones.
    let r = unsafe { av_frame_ref(out.as_mut_ptr(), frame.as_ptr()) };
    if r < 0 {
        return Err(ff("share a frame")(ffmpeg_next::Error::from(r)));
    }
    Ok(out)
}

/// Another reference to the samples of `frame`, with its timestamps and properties; its samples are not copied.
pub(crate) fn sound(frame: &frame::Audio) -> Result<frame::Audio, FfmpegError> {
    let mut out = frame::Audio::empty();
    // SAFETY: as in `video`: an empty destination, a source only read.
    let r = unsafe { av_frame_ref(out.as_mut_ptr(), frame.as_ptr()) };
    if r < 0 {
        return Err(ff("share the sound")(ffmpeg_next::Error::from(r)));
    }
    Ok(out)
}
