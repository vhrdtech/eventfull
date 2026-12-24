//! What a module needs from the PC it runs on.

use exact_units::prefix::One;
use exact_units::units::{Byte, Item};
use exact_units::{Count, Fixed};
use shrink_wrap::prelude::*;
use ww_usb_id::UsbId;

/// What a module needs. The default is nothing, so the module is confined in full.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Default))]
pub struct Needs<'i> {
    /// The most memory it uses. The host sets it as a limit of the system, never above the host's own ceiling. `None`:
    /// the host's default.
    pub memory: Option<Fixed<Byte, One, u64>>,
    /// The threads it runs at once. `None`: the host's default.
    pub threads: Option<Count<Item, u16>>,
    /// Whether it computes on the GPU.
    pub gpu: bool,
    /// Whether it opens network connections.
    pub network: bool,
    /// The devices it opens, each allowed by the person. Refused where the contract has no use for devices.
    pub devices: RefVec<'i, Device<'i>>,
}

/// A device a module opens.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Device<'i> {
    /// How it is reached.
    pub kind: DeviceKind,
    /// Its name for the person: `ADALM-Pluto radio`.
    pub label: &'i str,
    /// What the module does with it, as a sentence the person reads before allowing it.
    pub reason: &'i str,
}

/// How a device is reached.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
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
