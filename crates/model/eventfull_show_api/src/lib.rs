//! The contract for showing the items of a track in eventfull: a batch of items with their type goes in, what a lane and
//! its cards show of each comes out.
//!
//! One contract serves every form of a decoder: one built into the app, a script, a program of its own in any language.
//!
//! What the types cannot say:
//!
//! - **One call per batch.** The app gathers the items it wants to draw and asks for them together, at most [ITEMS_MAX].
//! - **The answer hangs on the items alone:** no time, no random numbers, nothing kept from an earlier call. The app keeps
//!   answers and asks for like items once.
//! - **Drawing never waits.** Until an answer is there, and after a failure, the app shows the items' plain fields.
//! - **An answer is not trusted.** It goes through `ShownBatchOwned::cleaned` or `SummaryOwned::cleaned` first.
//! - **Colours are names** of the theme's own ones, see [Colour].
//!
//! Feature `std` adds the owned types and the cleaning. Feature `local` adds `ShowModule`, the contract as an async trait.
#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(feature = "std")]
mod clean;
mod limits;
mod shown;

use core::time::Duration;

pub use eventfull_look::Severity;
use eventfull_module_api::Contract;
use ww_api::prelude::*;

#[cfg(feature = "std")]
pub use clean::{ShownFault, reason};
pub use limits::{BATCH_BYTES_MAX, DETAILS_MAX, ITEM_BYTES_MAX, ITEMS_MAX, REASON_MAX, ROW_NAME_MAX, SUMMARY_ROWS_MAX, TEXT_MAX, UNIT_MAX};
#[cfg(feature = "local")]
pub use local::{ShowModule, ShowModuleDyn};
pub use shown::{Batch, BatchItem, Colour, DetailRow, GroupBatch, ShowError, ShownBatch, ShownItem, ShownValue, Summary};
#[cfg(feature = "std")]
pub use shown::{
    BatchItemOwned, BatchOwned, DetailRowOwned, GroupBatchOwned, ShowErrorOwned, ShownBatchOwned, ShownItemOwned, ShownValueOwned,
    SummaryOwned,
};

/// The wire version of the contract, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// How a host treats a module that shows items: 2 s per call, no safe stop, no devices.
pub const CONTRACT: Contract = Contract::new("eventfull_show_api", VERSION, Duration::from_secs(2));

/// Shows items.
#[ww_api_root]
pub trait ShowModuleApi {
    /// What the module says about itself.
    ww_impl!(module: eventfull_module_api::ModuleApi);
    /// Gives the bundle that defines types of items to come, once before the first batch that names it by its hash.
    #[effect(edit)]
    fn describe(bundle: RefVec<'i, u8>) -> Result<(), ShowError<'i>>;
    /// How the items of a batch are shown, one answer for each.
    #[effect(read)]
    fn show(batch: Batch<'i>) -> Result<ShownBatch<'i>, ShowError<'i>>;
    /// What the card of a group says of its items together.
    #[effect(read)]
    fn summary(group: GroupBatch<'i>) -> Result<Summary<'i>, ShowError<'i>>;
}

/// `ShowModule`, the contract as an async trait, and `ShowModuleDyn` for trait objects.
#[cfg(feature = "local")]
mod local {
    wire_weaver::ww_codegen!(crate::ShowModuleApi, local_trait = "ShowModule");
}
