//! The backend on Windows: COM through wasapi, and the calls wasapi does not wrap.

#[expect(unsafe_code, reason = "wasapi has no safe interface for MMCSS or the endpoint volume callback")]
mod capture;
#[expect(unsafe_code, reason = "wasapi has no interface for the performance counter")]
mod clock;
#[expect(unsafe_code, reason = "wasapi has no safe interface for an endpoint's property store")]
mod com;
#[expect(
    unsafe_code,
    reason = "wasapi lists active endpoints only and has no interface to the configuration manager"
)]
mod device;
#[expect(unsafe_code, reason = "the FX properties are read from the registry, which wasapi does not wrap")]
mod fx;
mod input;
mod probe;
#[expect(unsafe_code, reason = "GetSystemMetrics has no safe wrapper")]
mod session;
#[expect(unsafe_code, reason = "the consent setting is read from the registry, which wasapi does not wrap")]
mod state;
#[expect(unsafe_code, reason = "wasapi has no safe interface for IAudioEndpointVolume")]
#[expect(clippy::ref_as_ptr, reason = "the code windows_core::implement generates for the volume callback")]
mod volume;
#[expect(unsafe_code, reason = "wasapi has no interface for the endpoint and session notifications")]
#[expect(
    clippy::ref_as_ptr,
    reason = "the code windows_core::implement generates for the notification clients"
)]
mod watch;

pub use capture::WasapiStream;
pub use input::WasapiInput;
