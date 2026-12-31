//! A camera as the system lists it, and what it offers once asked.

use core::fmt;

use shrink_wrap::prelude::*;
pub use ww_usb_id::{UsbDevice, UsbId};

use crate::control::{Control, ControlOwned};
use crate::format::{Offer, OfferOwned};

/// A camera as the system lists it, without opening it.
///
/// Private data of the person: [Self::id], [Self::bus] and [Self::usb] may hold a serial number and where the camera is
/// plugged in, and [Self::name] may be one the person gave. An app that shares a recording asks first or leaves them
/// out.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Camera<'i> {
    /// The backend's id of the camera; the same after a restart and a new plug where the system allows it. May hold the
    /// camera's serial number.
    pub id: &'i str,
    /// Its name, as the system shows it.
    pub name: &'i str,
    /// The USB device, when it is one and the backend can read it: its ids, its serial when it has one, and the port.
    pub usb: Option<UsbDevice>,
    /// The driver serving it, where the backend can read it.
    pub driver: Option<Driver<'i>>,
    /// Where it is attached, as the system names it (`usb-0000:00:14.0-1`); empty when unknown. May tell PCs and
    /// cameras apart.
    pub bus: &'i str,
}

/// A camera's driver.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Driver<'i> {
    /// Its name (`uvcvideo`).
    pub name: &'i str,
    /// Its version; empty when unknown.
    pub version: &'i str,
}

/// A camera as listed, with what can be told about using it without opening it.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Listed<'i> {
    /// The camera.
    pub camera: Camera<'i>,
    /// Whether this user may open it.
    pub access: Access,
    /// The programs seen with it open. One of another user is not seen everywhere, so an empty list promises nothing.
    pub holders: RefVec<'i, Holder<'i>>,
}

/// Whether the system lets this program use a camera.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = u4)]
pub enum Access {
    /// It does.
    Allowed,
    /// It does not: a privacy setting, or the permissions of the device file on Linux.
    Denied,
    /// It asks the person when a camera is opened.
    Asks,
    /// The backend cannot tell without opening the camera.
    Unreadable,
}

/// A program with a camera open.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Holder<'i> {
    /// Its process.
    pub process: u32,
    /// Its name; empty when unknown.
    pub name: &'i str,
}

/// `firefox (process 4711)`.
impl fmt::Display for HolderOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let name = if self.name.is_empty() { "a program" } else { self.name.as_str() };
        write!(f, "{name} (process {})", self.process)
    }
}

/// What a camera offers: asking for it opens the camera, without starting it.
#[derive_shrink_wrap(borrowed, owned, derive(Debug, Clone, PartialEq, Eq))]
pub struct Probe<'i> {
    /// The camera.
    pub camera: Camera<'i>,
    /// The backend.
    pub backend: &'i str,
    /// Every size of every pixel format.
    pub offers: RefVec<'i, Offer<'i>>,
    /// Its controls.
    pub controls: RefVec<'i, Control<'i>>,
    /// What the driver answered that is left out, each with why: a size of 0, a list past its limit.
    pub left_out: RefVec<'i, &'i str>,
}
