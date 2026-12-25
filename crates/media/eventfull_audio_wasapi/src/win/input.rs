//! [WasapiInput]: the backend's [AudioInput].

use eventfull_audio_in::{AudioInput, EndpointOwned, Format, Gain, Period, ProbeOwned, RefusalOwned, StateOwned, Tell, Watching};
use exact_units::Index;
use exact_units::units::Channel;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;

use super::capture::WasapiStream;
use super::com::{com, win_refused};
use super::{device, probe, session, state, volume, watch};
use crate::BACKEND;

/// WASAPI as an [AudioInput]: holds nothing, so each call sees the devices as they are then.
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
        let remote = session::remote();
        device::captures()?
            .iter()
            .map(|d| device::describe(d, default.as_deref(), remote).map(|described| described.endpoint))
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

    fn open_shared(&self, id: &str, _period: Period) -> Result<WasapiStream, RefusalOwned> {
        WasapiStream::open_shared(id)
    }

    fn set_gain(&self, id: &str, gain: Gain, channel: Option<Index<Channel, u16>>) -> Result<(), RefusalOwned> {
        let endpoint_volume = endpoint_volume(id)?;
        let range = volume::controls(&endpoint_volume)
            .volume
            .ok_or_else(|| RefusalOwned::Unsupported { what: "the endpoint has no gain stage".to_owned() })?;
        range.check(gain, channel)?;
        volume::set_gain(&endpoint_volume, gain, channel.map(|channel| u32::from(channel.get())))
            .map_err(|error| win_refused("SetVolumeLevel", &error))
    }

    fn set_mute(&self, id: &str, mute: bool) -> Result<(), RefusalOwned> {
        volume::set_mute(&endpoint_volume(id)?, mute).map_err(|error| win_refused("SetMute", &error))
    }

    fn watch(&self, id: &str, tell: Tell) -> Result<Watching, RefusalOwned> {
        watch::watch(id, tell)
    }
}

/// The volume interface of capture endpoint `id`; an exclusive stream of it may run, Windows changes its gain then.
fn endpoint_volume(id: &str) -> Result<IAudioEndpointVolume, RefusalOwned> {
    com()?;
    let device = device::find(id)?;
    volume::endpoint_volume(device.as_immdevice()).map_err(|error| win_refused("Activate", &error))
}
