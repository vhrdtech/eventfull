//! The menu entries a module offers: where each stands and what it runs.

use shrink_wrap::prelude::*;
use ww_version::WireVersion;

/// An entry of a menu of the app.
///
/// The app draws it, decides whether it is there, and asks the person where that is needed. A place that this version does
/// not know is left out, and the entry stays at the others. With no place left, or with an unknown run, the entry is off.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Entry<'i> {
    /// Its id, unique in the module, in the form of one part of a module's id: `smooth`.
    pub id: &'i str,
    /// Its name in the menu.
    pub label: &'i str,
    /// What it does, as a sentence, at most [HELP_MAX](crate::HELP_MAX).
    pub help: &'i str,
    /// Where it stands, 1 to [PLACES_MAX](crate::PLACES_MAX) places. In one menu it is there once, whatever number of them fit.
    pub places: RefVec<'i, Place<'i>>,
    /// Entries of one module with the same number are together in a menu, the lower number first, with a line between two
    /// groups.
    pub group: u8,
    /// What it does when it is chosen.
    pub runs: Runs<'i>,
}

/// A place where an entry stands. A kind added later reads as `Newer` in an older app.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32, future_version = Newer)]
pub enum Place<'i> {
    /// The app's menu of modules.
    Modules,
    /// The menu of a lane whose track fits.
    Lane {
        /// The tracks, any one of them, at most [FITS_MAX](crate::FITS_MAX). None: every track.
        fits: RefVec<'i, Fits<'i>>,
    },
    /// The menu of what is selected in a lane whose track fits.
    Selection {
        /// The tracks, as those of a lane.
        fits: RefVec<'i, Fits<'i>>,
    },
    /// The menu of a table.
    Table {
        /// The columns the table must have, all of them, at most [ENTRY_COLUMNS_MAX](crate::ENTRY_COLUMNS_MAX). None:
        /// every table.
        columns: RefVec<'i, Column<'i>>,
    },
    /// The menu of a connected device.
    Device {
        /// The crate of the API the device serves.
        api: &'i str,
        /// The wire version of that API. A device on another line does not fit.
        wire: WireVersion,
    },
}

/// A kind of track. A kind added later reads as `Newer` in an older app, and no track fits it.
///
/// It is a hint for the menu alone. Whether a work takes a track is decided by the check of its contract, such as a
/// pipeline's.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32, future_version = Newer)]
pub enum Fits<'i> {
    /// Events.
    Events {
        /// The types of their items, any one of them, at most [FIT_TYPES_MAX](crate::FIT_TYPES_MAX). None: any type.
        types: RefVec<'i, ItemType<'i>>,
    },
    /// Samples of a series.
    Series {
        /// Their elements, any one of them, at most [FIT_TYPES_MAX](crate::FIT_TYPES_MAX). None: any element.
        elements: RefVec<'i, Element>,
    },
}

/// The type of a track's items, by its name: no definition comes with it.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ItemType<'i> {
    /// The crate that defines it.
    pub crate_id: &'i str,
    /// Its modules from the crate's root and its name, `::` between them: `can::Frame`.
    pub path: &'i str,
    /// The wire version of the crate. A type on another line does not fit.
    pub wire: WireVersion,
}

/// What a sample is: the elements of a tape, in its order. One added later reads as `Newer` in an older app.
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Debug, Clone, Copy, PartialEq, Eq, Hash),
    ww_repr = unib32,
    future_version = Newer
)]
pub enum Element {
    /// 8 bits, signed.
    I8,
    /// 16 bits, signed.
    I16,
    /// 32 bits, signed.
    I32,
    /// 64 bits, signed.
    I64,
    /// 8 bits, unsigned.
    U8,
    /// 16 bits, unsigned.
    U16,
    /// 32 bits, unsigned.
    U32,
    /// 64 bits, unsigned.
    U64,
    /// Floating point, 32 bits.
    F32,
    /// Floating point, 64 bits.
    F64,
    /// Two numbers of 16 bits, signed, I first.
    ComplexI16,
    /// Two numbers in floating point of 32 bits, I first.
    ComplexF32,
    /// One bit.
    Bool,
}

/// A column a table must have, written as the contracts of tables write one.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Column<'i> {
    /// Its name: `load current`.
    pub name: &'i str,
    /// The unit of its numbers as a person writes it, `mA`. Empty for a column without one.
    pub unit: &'i str,
}

/// What an entry does. A kind added later reads as `Newer` in an older app.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32, future_version = Newer)]
pub enum Runs<'i> {
    /// Opens a panel of the module.
    Panel {
        /// The panel's id, in the form of an entry's.
        id: &'i str,
    },
    /// Starts a work of a contract, with what was clicked as its input.
    Work {
        /// The crate of the contract, one that the module serves.
        contract: &'i str,
        /// Which step, reader, export or pipeline: its id in what the module says about itself for that contract.
        name: &'i str,
    },
    /// Asks the app for a command of its own. The app says which commands a module may name.
    Host {
        /// The command: one or more parts in the form of an entry's id, dots between them.
        command: &'i str,
        /// What the command takes, at most [ARGUMENTS_MAX](crate::ARGUMENTS_MAX) bytes. The app reads them as bytes of a stranger.
        arguments: RefVec<'i, u8>,
        /// Whether the command also takes what was clicked.
        takes_clicked: bool,
    },
    /// Calls the module, by the contract [CALL_CONTRACT](crate::CALL_CONTRACT) that it then serves.
    Call {
        /// The name of the call, in the form of an entry's id.
        name: &'i str,
        /// What the module says the call does.
        effect: Effect,
    },
}

/// What a call does, from the mildest to the strictest.
///
/// It is the module's own word, and nobody checks it. So a host never permits anything because of it: it can make a host ask
/// more, not less. One added later reads as `Newer` in an older app and counts as the strictest, see [Self::known].
#[derive_shrink_wrap(
    borrowed,
    owned(feature = "std"),
    derive(Debug, Clone, Copy, PartialEq, Eq, Hash),
    ww_repr = unib32,
    future_version = Newer
)]
pub enum Effect {
    /// Changes nothing.
    Read,
    /// Changes something that can be changed back.
    Edit,
    /// Sends something out of the PC.
    Outbound,
    /// Changes something that can't be brought back.
    Destructive,
}

impl Effect {
    /// The effect to act on: one this version does not know is [Destructive](Self::Destructive).
    #[must_use]
    pub const fn known(self) -> Self {
        match self {
            Self::Newer(_) => Self::Destructive,
            known => known,
        }
    }
}
