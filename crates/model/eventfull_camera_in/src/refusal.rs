//! Why a camera could not be listed, asked or opened, in types an app can put into words of its own.

use core::fmt;

use shrink_wrap::prelude::*;

use crate::camera::{Holder, HolderOwned};
use crate::format::{Ask, Format, Offer, OfferOwned};

/// Why a camera backend refused a call.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq), ww_repr = u4)]
pub enum Refusal<'i> {
    /// No camera has the id.
    NoSuchCamera {
        /// The id asked.
        id: &'i str,
    },
    /// The camera went away: unplugged, or its driver removed.
    Gone,
    /// Another program uses the camera.
    Busy {
        /// The programs seen with it open; empty when none could be seen.
        holders: RefVec<'i, Holder<'i>>,
    },
    /// The system denies this program the camera: a privacy setting, or the permissions of the device file on Linux.
    Denied,
    /// The camera does not take the format as asked.
    FormatRefused {
        /// The format asked.
        asked: Ask,
        /// What the driver would set in its place; `None` where it says nothing.
        nearest: Option<Format>,
        /// What the camera offers.
        offers: RefVec<'i, Offer<'i>>,
    },
    /// The bus has no room for the camera's frames beside what else it carries: another port, a smaller size or a lower
    /// rate may help.
    NoBandwidth,
    /// The device is there and is no camera this backend can read.
    NotACamera {
        /// What it lacks.
        why: &'i str,
    },
    /// The camera has no such control, or the control does not take the setting.
    ControlRefused {
        /// The driver's number of the control.
        id: u32,
        /// What does not fit.
        why: &'i str,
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
    /// The driver answered something that cannot be: a buffer it was not given, a length past the buffer.
    BadReply {
        /// The call.
        call: &'i str,
        /// What is wrong with the answer.
        what: &'i str,
    },
    /// A call of the backend failed in a way none of the above names.
    Failed {
        /// The call.
        call: &'i str,
        /// The system's code.
        code: i32,
        /// The system's text for it.
        text: &'i str,
    },
}

impl fmt::Display for RefusalOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchCamera { id } => write!(f, "no camera has the id {id}"),
            Self::Gone => write!(f, "the camera went away"),
            Self::Busy { holders } => {
                write!(f, "another program uses the camera")?;
                for (i, holder) in holders.iter().enumerate() {
                    write!(f, "{}{holder}", if i == 0 { ": " } else { ", " })?;
                }
                Ok(())
            }
            Self::Denied => write!(f, "the system denies this program the camera: a privacy setting or the device's permissions"),
            Self::FormatRefused { asked, nearest, offers } => {
                write!(f, "the camera does not take {asked}")?;
                if let Some(nearest) = nearest {
                    write!(f, "; its driver would set {nearest}")?;
                }
                write!(f, "; it offers {} sizes and formats", offers.len())
            }
            Self::NoBandwidth => write!(
                f,
                "the bus has no room for the camera's frames: plug it into another port, or take a smaller size or a lower rate"
            ),
            Self::NotACamera { why } => write!(f, "the device is no camera that can be read: {why}"),
            Self::ControlRefused { id, why } => write!(f, "control {id:#010x}: {why}"),
            Self::WrongState { what } => write!(f, "{what}"),
            Self::Unsupported { what } => write!(f, "not supported here: {what}"),
            Self::BadReply { call, what } => write!(f, "the driver's answer to {call} cannot be: {what}"),
            Self::Failed { call, code, text } => write!(f, "{call} failed: {text} ({code})"),
            Self::Unknown(_) => write!(f, "a refusal of a newer wire revision than this build knows"),
        }
    }
}

impl core::error::Error for RefusalOwned {}
