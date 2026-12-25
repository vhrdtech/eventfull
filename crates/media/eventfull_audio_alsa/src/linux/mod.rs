//! The backend on Linux: libasound through the `alsa` crate, the session bus through zbus, `/proc` and sysfs read
//! directly.

mod capture;
mod card;
mod clock;
mod formats;
mod input;
mod mixer;
mod probe;
mod reserve;
mod shared;
mod state;
mod watch;

pub use capture::AlsaStream;
pub use input::AlsaInput;
