//! The settings on the hardware that no driver reports, as the person set them: gain knobs, the input kind, phantom
//! power and pads. A recording keeps them with its [Source](crate::Source).

use core::fmt;

use shrink_wrap::prelude::*;

use crate::endpoint::Gain;
use crate::format::CHANNELS_MAX;

/// Longest note of one channel's setup, in bytes.
pub const CHANNEL_NOTE_MAX: usize = 256;

/// How the person set up each channel's input on the hardware; one entry per channel, from the first.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Default))]
pub struct Setup<'i> {
    /// The channels' setups, in channel order; a channel past the end was not described.
    pub channels: RefVec<'i, ChannelSetup<'i>>,
}

/// How the person set up one channel's input; a field left `None` was not given.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Default))]
pub struct ChannelSetup<'i> {
    /// What the input is set to take.
    pub input: InputKind,
    /// The gain knob's setting, where the person knows it in decibels.
    pub gain: Option<Gain>,
    /// Whether +48 V phantom power is on.
    pub phantom: Option<bool>,
    /// Whether a pad is in.
    pub pad: Option<bool>,
    /// What else the person noted: a knob's position, the sensor wired to the channel.
    pub note: &'i str,
}

/// What an input is set to take.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default), ww_repr = u4)]
pub enum InputKind {
    /// Not given.
    #[default]
    NotGiven,
    /// A microphone.
    Mic,
    /// A line level signal.
    Line,
    /// An instrument: a high-impedance input.
    Instrument,
}

/// Why a [Setup] cannot be kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupError {
    /// More channels than a format can have.
    Channels(usize),
    /// A channel's note longer than [CHANNEL_NOTE_MAX] bytes.
    Note {
        /// The channel, from 0.
        channel: usize,
        /// Its note's length in bytes.
        len: usize,
    },
    /// A gain that is not a finite number.
    Gain {
        /// The channel, from 0.
        channel: usize,
    },
}

impl fmt::Display for SetupError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Channels(n) => write!(f, "{n} channels described; a format has at most {CHANNELS_MAX}"),
            Self::Note { channel, len } => {
                write!(f, "the note of channel {} is {len} bytes long; at most {CHANNEL_NOTE_MAX}", channel + 1)
            }
            Self::Gain { channel } => write!(f, "the gain of channel {} is not a number", channel + 1),
        }
    }
}

impl core::error::Error for SetupError {}

impl SetupOwned {
    /// Checks that it can be kept with a recording.
    ///
    /// # Errors
    ///
    /// [SetupError] names the first thing that cannot.
    pub fn check(&self) -> Result<(), SetupError> {
        if self.channels.len() > usize::from(CHANNELS_MAX) {
            return Err(SetupError::Channels(self.channels.len()));
        }
        for (channel, setup) in self.channels.iter().enumerate() {
            if setup.note.len() > CHANNEL_NOTE_MAX {
                return Err(SetupError::Note { channel, len: setup.note.len() });
            }
            if setup.gain.is_some_and(|gain| !gain.get().is_finite()) {
                return Err(SetupError::Gain { channel });
            }
        }
        Ok(())
    }
}

/// `mic`, `line`, `instrument` or `not given`.
impl fmt::Display for InputKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotGiven => "not given",
            Self::Mic => "mic",
            Self::Line => "line",
            Self::Instrument => "instrument",
            Self::Unknown(_) => "an input kind of a newer wire revision",
        })
    }
}

/// `line, gain 12 dB, +48 V off, pad in: sensor A`, leaving out what was not given.
impl fmt::Display for ChannelSetupOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.input)?;
        if let Some(gain) = self.gain {
            write!(f, ", gain {} dB", gain.get())?;
        }
        if let Some(phantom) = self.phantom {
            write!(f, ", +48 V {}", if phantom { "on" } else { "off" })?;
        }
        if let Some(pad) = self.pad {
            write!(f, ", pad {}", if pad { "in" } else { "out" })?;
        }
        if !self.note.is_empty() {
            write!(f, ": {}", self.note)?;
        }
        Ok(())
    }
}
