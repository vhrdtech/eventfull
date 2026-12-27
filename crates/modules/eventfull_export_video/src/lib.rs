//! Films of eventfull: frames and sound as an MP4 file with H.264 and AAC, in pure Rust.
//!
//! - [Encoder] writes a film while its frames come. The file grows in fragments of a second, so a crash costs the last
//!   second alone; at the end it becomes an ordinary MP4 that every player reads.
//! - [repair] makes an ordinary MP4 of a file that a crash cut off.
//! - [Movie] reads single frames of a film back, at any time.
//! - [copy_with_mix] copies a film with its first sound alone, without coding anything again.
//!
//! The colours are BT.709 in the limited range, which the file says. Nothing here draws, opens a window or needs a GPU.

mod boxes;
mod colour;
mod copy;
mod encoder;
mod error;
mod h264;
mod hybrid;
mod movie;
mod repair;
mod sound;

pub use copy::copy_with_mix;
pub use encoder::{Encoder, FilmSettings, Filmed, SIDE_MIN, STILL_MAX};
pub use error::VideoError;
pub use h264::{PIXELS_MAX, SIDE_MAX};
pub use hybrid::FRAMES_MAX;
pub use movie::{Movie, MovieFrame};
pub use repair::{Repaired, repair};
pub use sound::{SOUND_AHEAD_MAX, SOUND_CHANNELS, SOUND_RATE, Sound, Sounds};
