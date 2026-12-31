//! What a module of eventfull says about itself, and what a contract asks of the host that runs it.
//!
//! A module is a separate program that serves one or more contracts: an export format, a decoder, a machine. Finding,
//! trusting, starting and ending one is the same for every kind, and needs only what is here:
//!
//! - A [Shape] names the module, the contracts it [serves](Served), its [groups of settings](SettingsGroup), its
//!   [needs](Needs) and the [menu entries](Entry) it offers. It is read from the file beside the program
//!   ([SHAPE_FILE_SUFFIX]), before anything is started.
//! - [Shape::read] takes bytes nobody vouches for. It gives a shape only when every length, count, id and text is
//!   within the limits of this crate, else a [ShapeError] that names what is wrong.
//! - [ModuleApi] is mounted in the API root of every contract. A started module must give the same shape again.
//!   Feature `local` adds its async trait, which the local trait of a contract hands out.
//! - A [Contract] is the host's side: time limits, a safe stop, whether devices may be used. It never crosses the wire.
//!
//! ```
//! use eventfull_module_api::{NeedsOwned, Shape, ShapeOwned};
//! use shrink_wrap::SerializeShrinkWrapOwned;
//!
//! let shape = ShapeOwned {
//!     module: "tech.vhrd.levels".into(),
//!     label: "Level changes".into(),
//!     version: "1.0.0".into(),
//!     licence: "MIT".into(),
//!     serves: vec![],
//!     groups: vec![],
//!     needs: NeedsOwned::default(),
//!     entries: vec![],
//! };
//! let bytes = shape.to_ww_bytes_owned().unwrap();
//! // no contract served: nothing an app could use it for
//! assert_eq!(Shape::read(&bytes).unwrap_err().to_string(), "the module serves no contract");
//! ```
#![cfg_attr(not(feature = "std"), no_std)]

mod check;
mod check_entry;
mod contract;
mod entry;
mod error;
mod limits;
mod needs;
mod report;
mod shape;

use ww_api::prelude::*;

#[cfg(feature = "std")]
pub use check::one_line;
pub use check::{is_id, is_own_group, misleads};
pub use contract::{CALL_CONTRACT, Contract, SafeStop, Unfit};
pub use entry::{Column, Effect, Element, Entry, Fits, ItemType, Place, Runs};
#[cfg(feature = "std")]
pub use entry::{ColumnOwned, EntryOwned, FitsOwned, ItemTypeOwned, PlaceOwned, RunsOwned};
pub use error::{Part, ShapeError};
pub use limits::{
    ABOUT_MAX, ARGUMENTS_MAX, ENTRY_COLUMNS_MAX, FIT_TYPES_MAX, FITS_MAX, GROUPS_MAX, HELP_MAX, ID_MAX, INITIAL_MAX, LABEL_MAX,
    LICENCE_MAX, MENU_ENTRIES_MAX, MESSAGE_MAX, MODEL_MAX, NAME_MAX, PERMISSIONS_MAX, PLACES_MAX, REASON_MAX, REPORT_MAX, SERVES_MAX,
    SHAPE_MAX, VERSION_MAX,
};
#[cfg(feature = "local")]
pub use local::{Module, ModuleDyn};
pub use needs::{Device, DeviceKind, Granted, Needs, Permission, PermissionKind};
#[cfg(feature = "std")]
pub use needs::{DeviceOwned, GrantedOwned, NeedsOwned, PermissionKindOwned, PermissionOwned};
pub use report::Report;
#[cfg(feature = "std")]
pub use report::ReportOwned;
pub use shape::{GroupValue, Served, SettingsGroup, Shape};
#[cfg(feature = "std")]
pub use shape::{GroupValueOwned, ServedOwned, SettingsGroupOwned, ShapeOwned};

/// The wire version of the types, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// What the shape file's name has after the whole name of its program: `mf4` has `mf4.shape`, `mf4.exe` has
/// `mf4.exe.shape`. The file holds the wire bytes of a [Shape] and nothing else.
pub const SHAPE_FILE_SUFFIX: &str = ".shape";

/// What every module answers, whatever contract it serves. A contract mounts it in its API root, by
/// `ww_impl!(module: eventfull_module_api::ModuleApi)`.
#[ww_trait(local = "Module")]
pub trait ModuleApi {
    /// The module's shape, the same as the file beside its program holds. A host refuses a module that answers with
    /// another.
    #[effect(read)]
    fn shape() -> Shape<'i>;

    /// Tells the module what the person granted. The host calls it once, after
    /// [shape](Self::shape) and before anything of the contract, so the module can do without the rest.
    #[effect(edit)]
    fn granted(granted: Granted<'i>);

    /// What the module does during a long call. The host opens it before the call and gives the call more time with
    /// each report.
    stream!(progress: Report<'i>);

    /// Answers once no long work runs any more, at once where none does. The host asks it after it cancelled a long call: a
    /// module that does not give up its work in time is ended.
    #[effect(read)]
    fn settled();
}

/// `Module`, the level as an async trait, and `ModuleDyn` for trait objects.
#[cfg(feature = "local")]
mod local {
    wire_weaver::ww_codegen!(crate::ModuleApi, local_trait = "Module");
}
