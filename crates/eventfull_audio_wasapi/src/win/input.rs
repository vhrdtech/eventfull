//! [WasapiInput]: the backend's [AudioInput].

use eventfull_audio_in::{AudioInput, EndpointOwned, Format, Period, ProbeOwned, RefusalOwned, StateOwned};

use super::capture::WasapiStream;
use super::com::com;
use super::{device, probe, state};
use crate::BACKEND;

/// WASAPI in exclusive mode as an [AudioInput]: holds nothing, so each call sees the devices as they are then.
#[derive(Debug, Clone, Copy, Default)]
pub struct WasapiInput;

impl WasapiInput {
    /// The backend.
    pub const fn new() -> Self {
        Self
    }
}

impl AudioInput for WasapiInput {
    type Stream = WasapiStream;

    fn backend(&self) -> &'static str {
        BACKEND
    }

    fn endpoints(&self) -> Result<Vec<EndpointOwned>, RefusalOwned> {
        com()?;
        let default = device::default_id();
        device::captures()?
            .iter()
            .map(|d| device::describe(d, default.as_deref()).map(|described| described.endpoint))
            .collect()
    }

    fn probe(&self, id: &str) -> Result<ProbeOwned, RefusalOwned> {
        com()?;
        probe::probe(id)
    }

    fn state(&self, id: &str) -> Result<StateOwned, RefusalOwned> {
        com()?;
        state::state(id)
    }

    fn open(&self, id: &str, format: Format, period: Period) -> Result<WasapiStream, RefusalOwned> {
        WasapiStream::open(id, format, period)
    }
}
