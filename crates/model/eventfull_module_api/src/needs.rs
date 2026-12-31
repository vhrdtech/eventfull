//! What a module needs from the PC it runs on.

use exact_units::prefix::One;
use exact_units::units::{Byte, Item};
use exact_units::{Count, Fixed};
use shrink_wrap::prelude::*;
use ww_usb_id::UsbId;

/// What a module needs. The default is nothing, so the module is confined in full.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Default))]
pub struct Needs<'i> {
    /// The threads it runs at once. `None`: the host's default.
    pub threads: Option<Count<Item, u16>>,
    /// What it asks the person for. Each is off until the person grants it, a required one too. Each kind
    /// but the devices is there once at most, and so is each opener.
    pub permissions: RefVec<'i, Permission<'i>>,
}

/// Something a module asks the person for.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Permission<'i> {
    /// What it asks for.
    pub kind: PermissionKind<'i>,
    /// Whether the module can't work without it. Then it is not started before the person grants it.
    pub required: bool,
    /// What the module does with it, as a sentence the person reads before granting it.
    pub reason: &'i str,
}

/// What a module can ask for.
///
/// A kind added later reads as `Newer` in an older app, which refuses the shape and says that the app is too old.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32, future_version = Newer)]
pub enum PermissionKind<'i> {
    /// More memory than the host gives by itself: the most it uses. The host sets it as a limit of the system.
    Memory(Fixed<Byte, One, u64>),
    /// Writing files while it works: the most bytes at once, all files together. They go when it ends. Without it a module
    /// writes no file at all.
    TemporaryFiles(Fixed<Byte, One, u64>),
    /// Computing on the GPU.
    Gpu,
    /// Network connections it opens: to the internet, to the devices of the local network and to the programs of this PC. It
    /// can't be connected to.
    Network,
    /// One device. Refused where the contract has no use for devices. No contract gives any yet.
    Device(Device<'i>),
    /// What the app opens for the module and hands over as bytes, such as a capture of a network card. The module never opens
    /// it itself. It holds the id of the app's opener, in the form of a module's id: `scopewright.network-capture`.
    ///
    /// The app says what such an opener can see. It never takes that text from the module. An app without this opener says so.
    Opener(&'i str),
}

/// What the person granted of what a module asked for.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Default))]
pub struct Granted<'i> {
    /// Each kind as the shape asked for it.
    pub permissions: RefVec<'i, PermissionKind<'i>>,
}

/// A device a module opens.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Device<'i> {
    /// How it is reached.
    pub kind: DeviceKind,
    /// Its name for the person: `ADALM-Pluto radio`.
    pub label: &'i str,
}

/// How a device is reached. A kind added later reads as `Newer`, see [PermissionKind].
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Debug, Clone, Copy, PartialEq, Eq, Hash),
    ww_repr = unib32,
    future_version = Newer
)]
pub enum DeviceKind {
    /// A USB device of this vendor and product.
    Usb(UsbId),
    /// A serial port the person picks.
    Serial,
    /// A camera the person picks.
    Camera,
    /// A sound input the person picks.
    SoundIn,
    /// A sound output the person picks.
    SoundOut,
}
