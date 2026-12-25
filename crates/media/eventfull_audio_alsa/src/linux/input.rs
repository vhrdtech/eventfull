//! [AlsaInput]: the backend's [AudioInput].

use eventfull_audio_in::{AudioInput, EndpointOwned, Format, Gain, Period, ProbeOwned, RefusalOwned, StateOwned, Tell, Watching};
use exact_units::Index;
use exact_units::units::Channel;

use super::capture::AlsaStream;
use super::reserve::{Asker, PRIORITY_DEFAULT};
use super::shared::{self, Desktop, Served};
use super::{card, mixer, probe, state, watch};
use crate::procfs::Proc;
use crate::sysfs::Sys;

/// The name a stream gives the device reservation's holder unless set: the program's.
const APPLICATION_DEFAULT: &str = "eventfull";

/// What every call reads the system through, and what a stream says of itself to the reservation's holder.
#[derive(Debug, Clone)]
pub(crate) struct Settings {
    pub(crate) proc: Proc,
    pub(crate) sys: Sys,
    pub(crate) asker: Asker,
    pub(crate) desktop: Desktop,
}

/// ALSA's `hw:` devices, and the inputs a sound server has without a card, as an [AudioInput]: holds nothing, so each call sees the cards as they are then.
///
/// A stream takes the card's device reservation from a desktop sound server and gives it back when it closes.
#[derive(Debug, Clone)]
pub struct AlsaInput {
    pub(super) settings: Settings,
}

impl Default for AlsaInput {
    fn default() -> Self {
        Self::new()
    }
}

impl AlsaInput {
    /// The backend, asking the reservation's holder as the running program at the highest priority.
    pub fn new() -> Self {
        let application = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.file_name().and_then(|name| name.to_str()).map(str::to_owned))
            .unwrap_or_else(|| APPLICATION_DEFAULT.to_owned());
        Self {
            settings: Settings {
                proc: Proc::system(),
                sys: Sys::system(),
                asker: Asker { application, priority: PRIORITY_DEFAULT },
                desktop: Desktop::system(),
            },
        }
    }

    /// The backend naming itself `application` to the reservation's holder.
    #[must_use]
    pub fn with_application(mut self, application: &str) -> Self {
        application.clone_into(&mut self.settings.asker.application);
        self
    }

    /// The backend asking the reservation's holder at `priority`: a holder lets go to a higher one if it wants to.
    #[must_use]
    pub const fn with_priority(mut self, priority: i32) -> Self {
        self.settings.asker.priority = priority;
        self
    }
}

impl AudioInput for AlsaInput {
    type Stream = AlsaStream;

    fn backend(&self) -> &'static str {
        crate::BACKEND
    }

    fn endpoints(&self) -> Result<Vec<EndpointOwned>, RefusalOwned> {
        let Settings { proc, sys, .. } = &self.settings;
        let found = card::captures(proc);
        let served = shared::served(&self.settings);
        let cards = found.iter().map(|found| card::describe(proc, sys, found, served.as_ref()));
        Ok(cards.chain(served.iter().flat_map(Served::endpoints)).collect())
    }

    fn probe(&self, id: &str) -> Result<ProbeOwned, RefusalOwned> {
        match shared::source_name(id) {
            Some(name) => shared::probe(&self.settings, name),
            None => probe::probe(&self.settings, id),
        }
    }

    fn state(&self, id: &str) -> Result<StateOwned, RefusalOwned> {
        match shared::source_name(id) {
            Some(name) => shared::state(&self.settings, name),
            None => state::state(&self.settings, id),
        }
    }

    fn open(&self, id: &str, format: Format, period: Period) -> Result<AlsaStream, RefusalOwned> {
        only_cards(id, "exclusive use")?;
        AlsaStream::open(&self.settings, id, format, period)
    }

    fn open_shared(&self, id: &str, period: Period) -> Result<AlsaStream, RefusalOwned> {
        shared::open(&self.settings, id, period)
    }

    fn set_gain(&self, id: &str, gain: Gain, channel: Option<Index<Channel, u16>>) -> Result<(), RefusalOwned> {
        only_cards(id, "setting its gain")?;
        let found = card::find(&self.settings.proc, id)?;
        mixer::set_gain(found.card.index, found.device, gain, channel)
    }

    fn set_mute(&self, id: &str, mute: bool) -> Result<(), RefusalOwned> {
        only_cards(id, "muting it")?;
        let found = card::find(&self.settings.proc, id)?;
        mixer::set_mute(found.card.index, found.device, mute)
    }

    fn watch(&self, id: &str, tell: Tell) -> Result<Watching, RefusalOwned> {
        only_cards(id, "watching it")?;
        watch::watch(&self.settings.proc, id, tell)
    }
}

/// Refuses `what` for an input the sound server has without a card.
fn only_cards(id: &str, what: &str) -> Result<(), RefusalOwned> {
    match shared::source_name(id) {
        Some(_) => Err(RefusalOwned::Unsupported {
            what: format!("{what}: the input is the sound server's, not a card's"),
        }),
        None => Ok(()),
    }
}
