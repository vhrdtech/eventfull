//! The endpoints of sources without a card: the server alone has them, so they offer shared use alone.

use eventfull_audio_in::{
    ClockOwned, Consent, Controls, EffectsOwned, EndpointOwned, ModesOwned, Periods, Presence, ProbeOwned, RefusalOwned, StateOwned,
};
use eventfull_pulse::message::Source;
use exact_units::Count;

use super::stream::{PERIOD_DEFAULT, PERIOD_MIN};
use super::{SOURCE_ID, Served, levels, served};
use crate::BACKEND_SHARED;
use crate::linux::input::Settings;

impl Served {
    /// Every input the server has without a card.
    pub(crate) fn endpoints(&self) -> impl Iterator<Item = EndpointOwned> {
        self.cardless().map(|source| self.describe(source))
    }

    fn describe(&self, source: &Source) -> EndpointOwned {
        EndpointOwned {
            id: format!("{SOURCE_ID}{}", source.name),
            name: source.description.clone(),
            device: source.description.clone(),
            usb: None,
            driver: None,
            presence: Presence::Active,
            default: false,
            remote: None,
            modes: Some(ModesOwned { exclusive: false, shared: Some(self.shares(source)) }),
        }
    }
}

/// Runs `read` over the source `name` as the server has it now.
fn with<T>(settings: &Settings, name: &str, read: impl FnOnce(&Served, &Source) -> T) -> Result<T, RefusalOwned> {
    let served = served(settings);
    let found = served
        .as_ref()
        .and_then(|served| Some((served, served.cardless().find(|source| source.name == name)?)));
    let (served, source) = found.ok_or_else(|| RefusalOwned::NoSuchEndpoint { id: format!("{SOURCE_ID}{name}") })?;
    Ok(read(served, source))
}

/// What the source `name` offers: one format, the server's, and no exclusive one.
pub(crate) fn probe(settings: &Settings, name: &str) -> Result<ProbeOwned, RefusalOwned> {
    with(settings, name, |served, source| {
        let endpoint = served.describe(source);
        ProbeOwned {
            backend: BACKEND_SHARED.to_owned(),
            formats: Vec::new(),
            asked: Count::new(0),
            declared: Vec::new(),
            device_format: None,
            mix_format: endpoint.shared().map(|shared| shared.format),
            periods: Periods { default: PERIOD_DEFAULT, min: PERIOD_MIN },
            channel_names: Vec::new(),
            controls: Controls { volume: None, mute: false },
            effects: EffectsOwned { properties: Vec::new(), off: None },
            same_device: Vec::new(),
            clock: ClockOwned::Unreadable { why: "a sound server tells no clock of a source".to_owned() },
            quirks: Vec::new(),
            left_out: Vec::new(),
            endpoint,
        }
    })
}

/// The state of the source `name` now.
pub(crate) fn state(settings: &Settings, name: &str) -> Result<StateOwned, RefusalOwned> {
    with(settings, name, |served, source| StateOwned {
        presence: Presence::Active,
        volume: None,
        mute: None,
        sessions: Vec::new(),
        same_device: Vec::new(),
        consent: Consent::Allowed,
        reserved: None,
        open: None,
        clients: served.recorders_of(source),
        engine: Some(levels(source)),
    })
}
