//! Pictures for eventfull: a decoded [Picture] in checked [Plane]s, its [PixelFormat] and [YuvColour], a video's
//! frame index ([FrameRef], [KeyRef], [FrameIndex]: [FixedRate], [FrameList]) and the reading contract of video decoders ([VideoRead]).
//!
//! The picture contract of eventfull's decoders: a crate that shows or decodes pictures takes this one, without the
//! store or the view. A decoder implements [VideoRead]; a player or a detector reads through it. no_std with
//! alloc; builds for `wasm32-unknown-unknown`.

#![no_std]

extern crate alloc;

mod index;
mod picture;
mod read;

pub use index::{FixedRate, FrameIndex, FrameList, FrameListError, FrameRef, IndexedFrame, KeyRef};
pub use picture::{Matrix, PICTURE_SIDE_MAX, Picture, PictureError, PixelFormat, Plane, Range, YuvColour};
pub use read::{FrameRate, FrameShape, HwDecode, Step, VideoFrame, VideoInfo, VideoRead};

/// Ticks a second of a source's media clock: a tick is a nanosecond, tick 0 the earliest start of its streams.
pub const TICKS_PER_SECOND: i64 = 1_000_000_000;
