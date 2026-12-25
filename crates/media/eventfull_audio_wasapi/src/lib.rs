//! WASAPI exclusive capture behind eventfull's audio input contract (Windows only; empty elsewhere).
//!
//! `WasapiInput` lists every capture endpoint with its device's USB ids and driver, probes an endpoint by asking the
//! device format by format in exclusive mode (it never opens the device to probe), and reads its state: endpoint volume
//! per channel, mute, sessions and the privacy consent. A `WasapiStream` runs event-driven exclusive capture on its own
//! thread under MMCSS "Pro Audio", into `eventfull_audio_in`'s bounded ring: no allocation in the loop, every buffer
//! flag kept, device positions checked for gaps. Volume and mute changes and a device going away arrive as events.
//!
//! Nothing is converted: a stream runs at a format the device takes exactly as asked, or does not open, and the
//! refusal names every format the device takes.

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
