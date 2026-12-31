//! A module's shape: who it is, what it serves, its settings.

use shrink_wrap::prelude::*;
#[cfg(feature = "std")]
use ww_version::FullVersionOwned;
use ww_version::{FullVersion, WireVersion};

use crate::entry::Entry;
#[cfg(feature = "std")]
use crate::entry::EntryOwned;
use crate::needs::Needs;
#[cfg(feature = "std")]
use crate::needs::NeedsOwned;

/// What a module says about itself. [Shape::read] checks one that came from a file or a program.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Shape<'i> {
    /// The module's id, unique, as a reverse domain: `tech.vhrd.mf4`.
    pub module: &'i str,
    /// Its name in a window. A dialog shows the module's id beside it: letters of other scripts can look alike.
    pub label: &'i str,
    /// Its version, only shown.
    pub version: &'i str,
    /// Its licence, as an SPDX expression where one fits.
    pub licence: &'i str,
    /// The contracts it serves, each once.
    pub serves: RefVec<'i, Served<'i>>,
    /// The groups of settings it takes, each once.
    pub groups: RefVec<'i, SettingsGroup<'i>>,
    /// What it needs from the PC.
    pub needs: Needs<'i>,
    /// The entries it offers in the app's menus, at most [MENU_ENTRIES_MAX](crate::MENU_ENTRIES_MAX). An older module names none, and
    /// an older app skips them.
    #[default = Default::default()]
    pub entries: RefVec<'i, Entry<'i>>,
}

/// A contract a module serves.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Served<'i> {
    /// The crate of the contract and its version. The version is only shown.
    pub contract: FullVersion<'i>,
    /// The contract's wire version. A host refuses another line.
    pub wire: WireVersion,
    /// The contract's own description of the module as the bytes of a type of that contract: an exporter's formats, a
    /// pipeline's inputs and outputs. The contract's host reads and checks them, so they are known without a start.
    pub about: RefVec<'i, u8>,
}

/// A group of settings: one struct with an id.
///
/// The id of a module's own group is the module's id, or starts with it and a dot, see [is_own_group](crate::is_own_group).
/// So the text kept for a group still tells its module when that module is not installed. Any other id is a group modules
/// share, such as `eventfull.text`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct SettingsGroup<'i> {
    /// The group's id, in the form of a module's id.
    pub id: &'i str,
    /// Its name in a window.
    pub label: &'i str,
    /// The wire_weaver model of the struct: names, types, units, bounds and documentation. The form is built from it,
    /// and text becomes the struct's bytes with it.
    pub model: RefVec<'i, u8>,
    /// The struct's bytes with the module's defaults.
    pub initial: RefVec<'i, u8>,
}

/// The settings in force of one group, as a contract hands them to a module in a request.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct GroupValue<'i> {
    /// The group's id.
    pub group: &'i str,
    /// The struct's bytes, complete.
    pub value: RefVec<'i, u8>,
}
