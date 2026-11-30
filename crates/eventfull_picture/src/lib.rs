//! Pictures for eventfull: a decoded [Picture] in checked [Plane]s, its [PixelFormat] and [YuvColour], and a
//! video's frame index ([FrameRef], [FixedRate]).
//!
//! The picture contract of eventfull's decoders: a crate that shows or decodes pictures takes this one, without the
//! store or the view. no_std with alloc; builds for `wasm32-unknown-unknown`.

#![no_std]

extern crate alloc;

mod index;
mod picture;

pub use index::{FixedRate, FrameRef};
pub use picture::{Matrix, PICTURE_SIDE_MAX, Picture, PictureError, PixelFormat, Plane, Range, YuvColour};
