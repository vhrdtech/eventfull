//! A system no capture backend serves: [NoBackend] lists nothing and says why, as [Missing].

use core::fmt;
use std::time::Duration;

use exact_units::Index;
use exact_units::units::Channel;
use shrink_wrap::prelude::*;

use crate::endpoint::{EndpointOwned, Gain, ProbeOwned, StateOwned};
use crate::format::Format;
use crate::refusal::RefusalOwned;
use crate::source::{AudioInput, CaptureStream};
use crate::stream::{Captured, Period, StreamInfoOwned};
use crate::watch::{Tell, Watching};

/// Why no backend serves the sound cards of the system a program runs on.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum Missing<'i> {
    /// No backend for the operating system is built yet.
    NotBuilt {
        /// The operating system: `Linux`.
        system: &'i str,
        /// The sound interfaces of the system a backend would capture through: `ALSA or PipeWire`.
        through: &'i str,
    },
    /// The program runs in a web browser, which gives a page no sound card to open: no exclusive capture, no
    /// device format, no hardware controls.
    Browser,
}

impl MissingOwned {
    /// Why no backend serves the sound cards of the system this build runs on; `None` where one does
    /// (`eventfull_audio_wasapi` on Windows).
    pub fn here() -> Option<Self> {
        if cfg!(target_arch = "wasm32") {
            Some(Self::Browser)
        } else if cfg!(windows) {
            None
        } else if cfg!(target_os = "linux") {
            Some(Self::not_built("Linux", "ALSA or PipeWire"))
        } else if cfg!(target_os = "macos") {
            Some(Self::not_built("macOS", "Core Audio"))
        } else {
            Some(Self::not_built(std::env::consts::OS, "its sound interface"))
        }
    }

    fn not_built(system: &str, through: &str) -> Self {
        Self::NotBuilt { system: system.to_owned(), through: through.to_owned() }
    }
}

impl fmt::Display for MissingOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotBuilt { system, through } => write!(f, "no capture backend for {system} through {through} is built yet"),
            Self::Browser => write!(f, "a web browser gives a page no sound card; the native program lists them"),
            Self::Unknown(_) => write!(f, "a reason of a newer wire revision than this build knows"),
        }
    }
}

/// The backend of a system no backend serves: it lists no endpoint, and every call is refused with
/// [RefusalOwned::NoBackend], which says why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoBackend {
    why: MissingOwned,
}

impl NoBackend {
    /// The backend that refuses for `why`.
    pub fn new(why: MissingOwned) -> Self {
        Self { why }
    }

    /// The backend of the system this build runs on, where none serves it; `None` where one does.
    pub fn here() -> Option<Self> {
        MissingOwned::here().map(Self::new)
    }

    /// Why no backend serves the system.
    pub fn why(&self) -> &MissingOwned {
        &self.why
    }

    fn refusal(&self) -> RefusalOwned {
        RefusalOwned::NoBackend { why: self.why.clone() }
    }
}

impl AudioInput for NoBackend {
    type Stream = NoStream;

    fn backend(&self) -> &'static str {
        "none"
    }

    fn endpoints(&self) -> Result<Vec<EndpointOwned>, RefusalOwned> {
        Err(self.refusal())
    }

    fn probe(&self, _id: &str) -> Result<ProbeOwned, RefusalOwned> {
        Err(self.refusal())
    }

    fn state(&self, _id: &str) -> Result<StateOwned, RefusalOwned> {
        Err(self.refusal())
    }

    fn open(&self, _id: &str, _format: Format, _period: Period) -> Result<NoStream, RefusalOwned> {
        Err(self.refusal())
    }

    fn set_gain(&self, _id: &str, _gain: Gain, _channel: Option<Index<Channel, u16>>) -> Result<(), RefusalOwned> {
        Err(self.refusal())
    }

    fn set_mute(&self, _id: &str, _mute: bool) -> Result<(), RefusalOwned> {
        Err(self.refusal())
    }

    fn watch(&self, _id: &str, tell: Tell) -> Result<Watching, RefusalOwned> {
        drop(tell);
        Err(self.refusal())
    }
}

/// The stream of [NoBackend], which never opens one.
#[derive(Debug)]
pub enum NoStream {}

impl CaptureStream for NoStream {
    fn info(&self) -> &StreamInfoOwned {
        match *self {}
    }

    fn start(&mut self) -> Result<(), RefusalOwned> {
        match *self {}
    }

    fn stop(&mut self) -> Result<(), RefusalOwned> {
        match *self {}
    }

    fn next(&mut self, _wait: Duration) -> Result<Option<Captured<'_>>, RefusalOwned> {
        match *self {}
    }
}
