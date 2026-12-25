//! Still pictures for eventfull, pure Rust (TL-108): PNG and JPEG decoded to a [eventfull_picture::Picture], a still or a folder of
//! stills read as a video ([Stills], an implementation of [eventfull_picture::VideoRead]), and [encode_jpeg] for a picture in memory.
//!
//! No native code, so it builds for `wasm32-unknown-unknown` too. `image` is taken with `png` and `jpeg` only
//! (zune-jpeg decodes; `image` encodes itself). A decoded still is RGB, RGBA or gray, never YUV: the GPU converts
//! nothing for them, see `eventfull_gpu::GpuPictures`.

mod decode;
mod encode;
mod shape;
mod stills;

pub use decode::{ImageError, decode_picture};
pub use encode::{JPEG_QUALITY_MAX, JPEG_QUALITY_MIN, encode_jpeg};
pub use stills::{Stills, StillsError};
