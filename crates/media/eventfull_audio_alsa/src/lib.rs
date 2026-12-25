//! ALSA `hw:` capture behind eventfull's audio input contract (Linux only; empty elsewhere).
//!
//! `AlsaInput` lists every capture device of every card with its USB ids and kernel driver, probes a device by asking
//! the hardware format by format (the device is opened, never started), and reads its state: the card's capture gain
//! and mute, the programs with the card's devices open, the device reservation's holder and whether this user may
//! open the device. An `AlsaStream` captures on its own thread from the mapped buffer into `eventfull_audio_in`'s
//! bounded ring: no allocation in the loop, `CLOCK_MONOTONIC` times, xruns as discontinuities with the frames lost.
//!
//! Nothing is converted: no `plug` layer, only the formats the hardware takes as the contract carries them. A stream
//! takes the card from a desktop sound server through the device reservation (`org.freedesktop.ReserveDevice1`) and
//! gives it back when it closes; a holder that does not let go is named in the refusal.
//!
//! Shared use goes through the desktop's sound server instead (`eventfull_pulse`): a stream of the source whose card
//! and device numbers are the endpoint's, at the server's rate, beside other programs. Its samples may be resampled and
//! have the server's gain, and its times are estimates from the server's latency. Without a sound server an endpoint
//! offers exclusive use alone.

#[cfg_attr(not(target_os = "linux"), expect(dead_code, reason = "the Linux modules use it"))]
mod file;
#[cfg_attr(not(target_os = "linux"), expect(dead_code, reason = "the Linux modules use it"))]
mod id;
#[cfg(target_os = "linux")]
mod linux;
#[cfg_attr(not(target_os = "linux"), expect(dead_code, reason = "the Linux modules use it"))]
mod procfs;
#[cfg_attr(not(target_os = "linux"), expect(dead_code, reason = "the Linux modules use it"))]
mod sysfs;
#[cfg_attr(not(target_os = "linux"), expect(dead_code, reason = "the Linux modules use it"))]
mod uevent;

#[cfg(target_os = "linux")]
pub use linux::{AlsaInput, AlsaStream};

/// The backend's name.
pub const BACKEND: &str = "alsa hw";

/// The backend and its mode for a stream read in place from the mapped buffer.
#[cfg_attr(not(target_os = "linux"), expect(dead_code, reason = "the Linux modules use it"))]
pub(crate) const BACKEND_MMAP: &str = "alsa hw mmap";

/// The backend and its mode for a stream copied out by `snd_pcm_readi`, on a card without mmap.
#[cfg_attr(not(target_os = "linux"), expect(dead_code, reason = "the Linux modules use it"))]
pub(crate) const BACKEND_READ: &str = "alsa hw read";

/// The backend of a shared stream, through the desktop's sound server.
#[cfg_attr(not(target_os = "linux"), expect(dead_code, reason = "the Linux modules use it"))]
pub(crate) const BACKEND_SHARED: &str = "sound server shared";
