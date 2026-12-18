//! Sound files in pure Rust: WAV and FLAC read through symphonia, and any sound resampled to the shape a player
//! wants.
//!
//! [SoundFile] opens a file and reads its sound at the file's own rate and channels, as a
//! [SoundRead](eventfull_sound::SoundRead) and as raw blocks of its samples. [Reshape] wraps any `SoundRead` that
//! reads at its own shape and reads it at any rate and channel count, through a band-limited sinc resampler. A
//! player takes `Reshape<SoundFile>`.
//!
//! Neither needs native code, so the crate builds for wasm32; opening a file by its path is native only.

mod error;
mod file;
mod reshape;

pub use error::SymphoniaError;
pub use file::{Encoding, FileDetails, FileSample, FileSpan, SoundFile, TAG_BYTES_MAX, TAGS_MAX};
pub use reshape::{Reshape, ReshapeError, Reshaped};

/// Ticks in a second, as an `i128` for exact products of ticks and rates.
const TICKS_PER_SECOND: i128 = eventfull_sound::TICKS_PER_SECOND as i128;

/// `a / b` rounded up, for a positive `b`.
const fn div_ceil(a: i128, b: i128) -> i128 {
    -(-a).div_euclid(b)
}
