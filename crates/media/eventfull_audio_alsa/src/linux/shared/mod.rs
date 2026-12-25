//! Shared use of a card through the desktop's sound server: which of its sources is an endpoint, what it does to the
//! samples, who else records through it, and a stream of it.
//!
//! The server is read, never set: its gain and mute are told, not changed. Each call connects anew, so a server that
//! started or went away meanwhile is seen as it is then.

mod cardless;
mod stream;
#[cfg(test)]
mod tests;

use std::fmt;
use std::sync::Arc;

use eventfull_audio_in::{Container, EngineLevels, Format, Gain, RefusalOwned, SessionOwned, SessionState, SharedOwned};
use eventfull_pulse::message::{Recorder, Server, Source};
use eventfull_pulse::{Address, Client, Cookie, Error};

use super::card::{self, Found};
use super::input::Settings;
use crate::procfs::Proc;

pub(crate) use cardless::{probe, state};
pub(crate) use stream::open;

/// What the id of a source without a card starts with; the source's name follows.
const SOURCE_ID: &str = "pulse:";

/// What a shared stream records: a card's capture device, or a source the server has without a card.
#[derive(Debug, Clone)]
pub(crate) enum Target {
    /// The source of this capture device.
    Card(Found),
    /// The source of this name.
    Source(String),
}

/// The name of the source `id` stands for; `None` for the id of a card's device.
pub(crate) fn source_name(id: &str) -> Option<&str> {
    id.strip_prefix(SOURCE_ID)
}

impl Target {
    /// What `id` stands for.
    fn find(proc: &Proc, id: &str) -> Result<Self, RefusalOwned> {
        match source_name(id) {
            Some(name) => Ok(Self::Source(name.to_owned())),
            None => card::find(proc, id).map(Self::Card),
        }
    }
}

/// Connects to the sound server under a program's name; `None` where no server runs for this user.
type Connect = dyn Fn(&str) -> Result<Option<Client>, Error> + Send + Sync;

/// The way to the desktop's sound server.
#[derive(Clone)]
pub(crate) struct Desktop(Arc<Connect>);

impl fmt::Debug for Desktop {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Desktop")
    }
}

impl Desktop {
    /// The server of this user's desktop, as the environment names it.
    pub(crate) fn system() -> Self {
        Self::new(|application| {
            let environment = |name: &str| std::env::var_os(name);
            let Some(address) = Address::find(environment) else {
                return Ok(None);
            };
            // A socket that is not there is a desktop without a sound server, not a fault.
            if !address.path().exists() {
                return Ok(None);
            }
            Client::connect(&address, &Cookie::find(environment), application).map(Some)
        })
    }

    /// The server `connect` reaches.
    pub(crate) fn new(connect: impl Fn(&str) -> Result<Option<Client>, Error> + Send + Sync + 'static) -> Self {
        Self(Arc::new(connect))
    }

    fn connect(&self, application: &str) -> Result<Option<Client>, Error> {
        (self.0)(application)
    }
}

/// The sound server as read once: itself, its sources and the programs that record from them.
#[derive(Debug)]
pub(crate) struct Served {
    server: Server,
    sources: Vec<Source>,
    recorders: Vec<Recorder>,
}

/// Reads the sound server; `None` where there is none or it does not answer, which leaves exclusive use alone.
pub(crate) fn served(settings: &Settings) -> Option<Served> {
    let mut client = settings.desktop.connect(&settings.asker.application).ok()??;
    Served::read(&mut client).ok()
}

impl Served {
    fn read(client: &mut Client) -> Result<Self, Error> {
        Ok(Self {
            server: client.server()?,
            sources: client.sources()?,
            recorders: client.recorders()?,
        })
    }

    /// The source that is `found`: by the card and device numbers in its properties, never by its name. The monitor of
    /// what the same device plays has the same numbers and is no input.
    ///
    /// A card may have several sources on one device (a headset's microphone and the built-in one): the server's
    /// default goes first, then one somebody records from, then the first.
    fn source(&self, found: &Found) -> Option<&Source> {
        self.sources.iter().filter(|source| is_input_of(source, found)).min_by_key(|source| {
            let default = self.server.default_source.as_deref() == Some(source.name.as_str());
            let used = self.recorders.iter().any(|recorder| recorder.source == Some(source.index) && !recorder.paused);
            (!default, !used, source.index)
        })
    }

    /// The source `target` stands for; `None` when the server does not have it now.
    fn of(&self, target: &Target) -> Option<&Source> {
        match target {
            Target::Card(found) => self.source(found),
            Target::Source(name) => self.cardless().find(|source| source.name == *name),
        }
    }

    /// The inputs that are no card's: what a filter makes of a microphone, a Bluetooth headset.
    fn cardless(&self) -> impl Iterator<Item = &Source> {
        self.sources.iter().filter(|source| !is_monitor(source) && card_of(source).is_none())
    }

    /// How the server shares `found`; `None` when it does not have it now.
    pub(crate) fn offer(&self, found: &Found) -> Option<SharedOwned> {
        self.source(found).map(|source| self.shares(source))
    }

    fn shares(&self, source: &Source) -> SharedOwned {
        SharedOwned {
            engine: self.server.title(),
            format: format(source),
            switches_profile: switches_profile(source),
        }
    }

    /// The programs that record from `found` through the server.
    pub(crate) fn clients(&self, found: &Found) -> Vec<SessionOwned> {
        self.source(found).map(|source| self.recorders_of(source)).unwrap_or_default()
    }

    /// Whether a filter of the server itself records from `found`: a program may listen behind it.
    pub(crate) fn filters(&self, found: &Found) -> bool {
        let of_source = |recorder: &&Recorder| self.source(found).is_some_and(|source| recorder.source == Some(source.index));
        self.recorders
            .iter()
            .filter(of_source)
            .any(|recorder| !recorder.paused && recorder.program().is_empty())
    }

    /// The programs that record from `source`. The server's own filters, which have no name, are none.
    fn recorders_of(&self, source: &Source) -> Vec<SessionOwned> {
        let of_source = self
            .recorders
            .iter()
            .filter(|recorder| recorder.source == Some(source.index) && !recorder.program().is_empty());
        let session = |recorder: &Recorder| SessionOwned {
            process: recorder.process().unwrap_or(0),
            name: recorder.program().to_owned(),
            state: if recorder.paused {
                SessionState::Inactive
            } else {
                SessionState::Active
            },
        };
        of_source.map(session).collect()
    }

    /// What the server does to the samples of `found`.
    pub(crate) fn levels(&self, found: &Found) -> Option<EngineLevels> {
        self.source(found).map(levels)
    }
}

fn is_input_of(source: &Source, found: &Found) -> bool {
    let device = source.properties.number("alsa.device").or_else(|| source.properties.number("api.alsa.pcm.device"));
    !is_monitor(source) && card_of(source) == Some(found.card.index) && device == Some(found.device)
}

/// The number of the card `source` is on.
fn card_of(source: &Source) -> Option<u32> {
    source.properties.number("alsa.card").or_else(|| source.properties.number("api.alsa.pcm.card"))
}

/// Whether `source` gives what a sink plays.
fn is_monitor(source: &Source) -> bool {
    source.monitor_of.is_some()
        || source.properties.get("device.class") == Some("monitor")
        || source.properties.get("api.alsa.pcm.stream") == Some("playback")
}

/// Whether opening `source` changes how its device works: a Bluetooth headset leaves its music profile.
fn switches_profile(source: &Source) -> bool {
    let properties = &source.properties;
    properties.get("device.bus") == Some("bluetooth") || properties.get("device.api").is_some_and(|api| api.starts_with("bluez"))
}

/// The one format of a shared stream of `source`: 32-bit float at its rate and channels.
fn format(source: &Source) -> Format {
    Format::float(source.spec.rate, u16::from(source.spec.channels), Container::bounded(32))
}

fn levels(source: &Source) -> EngineLevels {
    EngineLevels { gain: gain(source.gain_db()), mute: source.mute }
}

fn gain(db: f32) -> Gain {
    Gain::try_new(db).expect("a volume's gain is a finite number")
}

/// A server's `error` as a refusal.
fn refusal(error: &Error) -> RefusalOwned {
    match error {
        Error::Closed => RefusalOwned::EndpointGone,
        Error::Refused { .. } if error.is_denied() => RefusalOwned::ConsentDenied,
        Error::Refused { .. } if error.is_gone() => RefusalOwned::EndpointGone,
        _ => RefusalOwned::Backend {
            call: "shared use through the sound server".to_owned(),
            code: code(error),
            text: error.to_string(),
        },
    }
}

fn code(error: &Error) -> i32 {
    match error {
        Error::Io { source, .. } => source.raw_os_error().unwrap_or(0),
        Error::Refused { code, .. } => i32::try_from(*code).unwrap_or(i32::MAX),
        _ => 0,
    }
}
