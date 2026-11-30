//! Sound out for eventfull's player through cpal: ALSA on Linux (PipeWire through its ALSA plugin), WASAPI on
//! Windows, CoreAudio on a Mac.
//!
//! [CpalOut] implements [eventfull_player::AudioOut]:
//!
//! - Its shape is the device's own rate and channels, so the player's sound is resampled once, to them.
//! - The play position: each callback's buffer and the device's playback timestamp give the sound heard by a time,
//!   smoothed against a period's jitter and never going back.
//! - A device that disappears, changes or stops asking for samples reports an [eventfull_player::AudioFault]; the
//!   player then runs on the wall clock and shows the message. Starting waits at most [START_WAIT_MAX].

mod device;
mod position;

pub use device::{CpalOut, DeviceChoice, OpenError, START_WAIT_MAX, output_devices};
pub use position::STALL_MAX_S;
