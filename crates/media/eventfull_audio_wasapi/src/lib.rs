//! WASAPI capture, exclusive and shared, behind eventfull's audio input contract (Windows only; empty elsewhere).
//!
//! `WasapiInput` lists every capture endpoint with its device's USB ids and driver, probes an endpoint by asking the
//! device format by format in exclusive mode (it never opens the device to probe), and reads its state: endpoint volume
//! per channel, mute, sessions and the privacy consent. A `WasapiStream` runs event-driven exclusive capture on its own
//! thread under MMCSS "Pro Audio", into `eventfull_audio_in`'s bounded ring: no allocation in the loop, every buffer
//! flag kept, device positions checked for gaps. Volume and mute changes and a device going away arrive as events.
//!
//! Nothing is converted: a stream runs at a format the device takes exactly as asked, or does not open, and the
//! refusal names every format the device takes.
//!
//! A shared stream runs beside other programs at the audio engine's mix format, event-driven too, with the engine's
//! period. The engine may have resampled its samples and applied effects.

#[cfg_attr(all(not(windows), not(test)), expect(dead_code, reason = "the Windows modules use it"))]
mod candidates;
#[cfg_attr(all(not(windows), not(test)), expect(dead_code, reason = "the Windows modules use it"))]
mod channels;
#[cfg_attr(all(not(windows), not(test)), expect(dead_code, reason = "the Windows modules use it"))]
mod codes;
#[cfg_attr(all(not(windows), not(test)), expect(dead_code, reason = "the Windows modules use it"))]
mod devnode;
#[cfg_attr(all(not(windows), not(test)), expect(dead_code, reason = "the Windows modules use it"))]
mod fx;
#[cfg_attr(all(not(windows), not(test)), expect(dead_code, reason = "the Windows modules use it"))]
mod session;
#[cfg(windows)]
mod win;

#[cfg(windows)]
pub use win::{WasapiInput, WasapiStream};

/// The backend's name in probes and streams.
pub const BACKEND: &str = "wasapi exclusive";

/// The backend's name in shared streams.
#[cfg_attr(not(windows), expect(dead_code, reason = "the Windows modules use it"))]
pub(crate) const BACKEND_SHARED: &str = "wasapi shared";

/// What shares an endpoint between programs, as people know it: Windows gives it no name of its own to ask for.
#[cfg_attr(not(windows), expect(dead_code, reason = "the Windows modules use it"))]
pub(crate) const ENGINE: &str = "Windows audio engine";
