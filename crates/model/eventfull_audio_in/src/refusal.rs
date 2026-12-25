//! Why a source refused a call, with what it would take instead.

use core::fmt;

use exact_units::units::Channel;
use exact_units::{Count, Index, Nanos};
use shrink_wrap::prelude::*;

use crate::endpoint::{Gain, Holder, HolderOwned, SameDevice, SameDeviceOwned, Session, SessionOwned};
use crate::format::Format;
use crate::missing::{Missing, MissingOwned};

/// Why a source refused a call; a refused format names every format the device takes, so nothing is converted.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq), ww_repr = u4)]
pub enum Refusal<'i> {
    /// The device does not take the format as asked.
    FormatRefused {
        /// The format asked.
        asked: Format,
        /// Every format the device takes, as a probe found them.
        accepted: RefVec<'i, Format>,
        /// Other endpoints of the same device held at another rate than the one asked, which can be why.
        held: RefVec<'i, SameDevice<'i>>,
    },
    /// The format cannot describe any stream.
    InvalidFormat {
        /// What is wrong with it.
        why: &'i str,
    },
    /// No endpoint has the id.
    NoSuchEndpoint {
        /// The id asked.
        id: &'i str,
    },
    /// The endpoint went away: unplugged, disabled or its driver removed.
    EndpointGone,
    /// Another program holds the device in exclusive mode.
    InUse,
    /// The person turned exclusive mode off for the endpoint.
    ExclusiveNotAllowed,
    /// The system denies this program the device: the privacy setting on Windows, the device node's permissions on Linux.
    ConsentDenied,
    /// The device does not take the period.
    PeriodRefused {
        /// The period asked.
        asked: Nanos<u64>,
        /// The shortest it takes.
        min: Nanos<u64>,
    },
    /// The call does not fit the stream's state (start after stop, a read after the end).
    WrongState {
        /// What does not fit.
        what: &'i str,
    },
    /// The backend cannot do this here.
    Unsupported {
        /// What.
        what: &'i str,
    },
    /// A call of the backend failed in a way none of the above names.
    Backend {
        /// The call.
        call: &'i str,
        /// The backend's code (an HRESULT on Windows).
        code: i32,
        /// The backend's text for it.
        text: &'i str,
    },
    /// The gain asked lies outside the device's gain stage.
    #[since = "w2.1"]
    GainOutOfRange {
        /// The gain asked.
        asked: Gain,
        /// The lowest the stage takes.
        min: Gain,
        /// The highest the stage takes.
        max: Gain,
    },
    /// The device has no gain of its own for that channel.
    #[since = "w2.1"]
    NoSuchChannel {
        /// The channel asked, from 0.
        channel: Index<Channel, u16>,
        /// Channels with a gain of their own.
        channels: Count<Channel, u16>,
    },
    /// No backend serves the sound cards of this system: nothing is listed, probed or opened.
    #[since = "w2.3"]
    NoBackend {
        /// Why, and what would serve them.
        why: Missing<'i>,
    },
    /// Other programs hold the device and did not let go: the reservation's holder refused or did not answer, or
    /// programs have the device open outside any reservation.
    #[since = "w2.4"]
    Held {
        /// The reservation's holder that did not let go; `None` when nobody held the reservation.
        reserved: Option<Holder<'i>>,
        /// The programs with the device open.
        sessions: RefVec<'i, Session<'i>>,
    },
}

impl fmt::Display for RefusalOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FormatRefused { asked, accepted, held } => format_refused(f, asked, accepted, held),
            Self::InvalidFormat { why } => write!(f, "the format cannot describe a stream: {why}"),
            Self::NoSuchEndpoint { id } => write!(f, "no capture endpoint has the id {id}"),
            Self::EndpointGone => write!(f, "the endpoint went away"),
            Self::InUse => write!(f, "another program holds the device in exclusive mode"),
            Self::ExclusiveNotAllowed => write!(f, "exclusive mode is turned off for the endpoint in the sound settings"),
            Self::ConsentDenied => write!(f, "the system denies this program the device: a privacy setting or the device's permissions"),
            Self::PeriodRefused { asked, min } => {
                write!(f, "the device does not take a period of {} ns; its shortest is {} ns", asked.get(), min.get())
            }
            Self::WrongState { what } => write!(f, "{what}"),
            Self::Unsupported { what } => write!(f, "not supported here: {what}"),
            Self::Backend { call, code, text } => write!(f, "{call} failed: {text} ({code:#010x})"),
            Self::GainOutOfRange { asked, min, max } => {
                write!(f, "the device takes a gain from {} dB to {} dB, not {} dB", min.get(), max.get(), asked.get())
            }
            Self::NoSuchChannel { channel, channels } => {
                write!(
                    f,
                    "the device has a gain for {} channels; channel {} is not one",
                    channels.get(),
                    channel.get().saturating_add(1)
                )
            }
            Self::NoBackend { why } => write!(f, "no sound backend here: {why}"),
            Self::Held { reserved, sessions } => held(f, reserved.as_ref(), sessions),
            Self::Unknown(_) => write!(f, "a refusal of a newer wire revision than this build knows"),
        }
    }
}

fn format_refused(f: &mut fmt::Formatter<'_>, asked: &Format, accepted: &[Format], held: &[SameDeviceOwned]) -> fmt::Result {
    write!(f, "the device does not take {asked}; it takes ")?;
    if accepted.is_empty() {
        write!(f, "no format a probe found")?;
    }
    for (i, format) in accepted.iter().enumerate() {
        if i > 0 {
            write!(f, ", ")?;
        }
        write!(f, "{format}")?;
    }
    held.iter()
        .try_for_each(|other| write!(f, "; {other}, so other rates may be refused until it stops"))
}

fn held(f: &mut fmt::Formatter<'_>, reserved: Option<&HolderOwned>, sessions: &[SessionOwned]) -> fmt::Result {
    write!(f, "the device is held")?;
    if let Some(holder) = reserved {
        write!(f, " by {holder}, which did not let go of its reservation")?;
    }
    for (i, session) in sessions.iter().enumerate() {
        let name = if session.name.is_empty() {
            "a program"
        } else {
            session.name.as_str()
        };
        let lead = match (i, reserved.is_some()) {
            (0, true) => "; open by ",
            (0, false) => " open by ",
            _ => ", ",
        };
        write!(f, "{lead}{name} (process {})", session.process)?;
    }
    Ok(())
}

impl core::error::Error for RefusalOwned {}
