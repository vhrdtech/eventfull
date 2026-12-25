//! How a stream uses a device: alone ([Mode::Exclusive]) or together with other programs through the system's sound
//! engine ([Mode::Shared]), and which of the two an endpoint offers.

use core::fmt;

use shrink_wrap::prelude::*;

use crate::endpoint::EndpointOwned;
use crate::format::Format;

/// How a stream uses its device.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum Mode {
    /// The stream has the device for itself and gets its samples exactly as the device delivers them.
    #[default]
    Exclusive,
    /// The system's sound engine has the device and hands its samples to every program that asks: it may resample them
    /// and apply gain, so they are not exact. The device stays free for the other programs.
    Shared,
}

/// `exclusive` or `shared`.
impl fmt::Display for Mode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Exclusive => "exclusive",
            Self::Shared => "shared",
            Self::Unknown(_) => "a mode of a newer wire revision",
        })
    }
}

/// The modes an endpoint offers.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Modes<'i> {
    /// Whether a stream can have the device for itself.
    pub exclusive: bool,
    /// Shared use, where the system's sound engine offers the endpoint now.
    pub shared: Option<Shared<'i>>,
}

/// An endpoint as the system's sound engine shares it.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Shared<'i> {
    /// The engine, as it names itself (`PulseAudio (on PipeWire 1.4.2)`, `Windows audio engine`).
    pub engine: &'i str,
    /// The one format a shared stream runs at: the rate and channels the engine runs the endpoint at.
    pub format: Format,
    /// Whether opening the endpoint changes how its device works for every program: a Bluetooth headset leaves its
    /// music profile. Such an endpoint is never opened unasked.
    pub switches_profile: bool,
}

impl EndpointOwned {
    /// Whether the endpoint offers `mode`. One recorded before endpoints told their modes offers exclusive use alone.
    pub fn offers(&self, mode: Mode) -> bool {
        match (&self.modes, mode) {
            (Some(modes), Mode::Exclusive) => modes.exclusive,
            (Some(modes), Mode::Shared) => modes.shared.is_some(),
            (None, mode) => mode == Mode::Exclusive,
            (Some(_), Mode::Unknown(_)) => false,
        }
    }

    /// The endpoint as the system shares it; `None` where it does not.
    pub fn shared(&self) -> Option<&SharedOwned> {
        self.modes.as_ref().and_then(|modes| modes.shared.as_ref())
    }

    /// Whether a program may listen to the endpoint without being asked to: the system shares it, and opening it
    /// changes nothing for other programs.
    pub fn quiet_to_open(&self) -> bool {
        self.shared().is_some_and(|shared| !shared.switches_profile)
    }
}
