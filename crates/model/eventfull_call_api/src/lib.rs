#![doc = include_str!("../README.md")]
#![cfg_attr(not(feature = "std"), no_std)]

#[cfg(feature = "std")]
mod answer;
mod called;
#[cfg(feature = "std")]
mod check;
mod info;
mod limits;

use core::time::Duration;

use eventfull_module_api::Contract;
use ww_api::prelude::*;

pub use called::{CallDone, CallFault, Called, Clicked};
#[cfg(feature = "std")]
pub use called::{CallDoneOwned, CallFaultOwned, CalledOwned, ClickedOwned};
#[cfg(feature = "std")]
pub use check::CalledFault;
pub use info::{CallInfo, Calls, CallsError};
#[cfg(feature = "std")]
pub use info::{CallInfoOwned, CallsOwned};
pub use limits::{ANSWER_TEXT_MAX, CALLED_MAX, CALLS_MAX, SPANS_MAX};
#[cfg(feature = "local")]
pub use local::{CallModule, CallModuleDyn};

/// The wire version of the types, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// How a host treats a module that is called: 10 s without a report, no safe stop, no devices.
pub const CONTRACT: Contract = Contract::new(eventfull_module_api::CALL_CONTRACT, VERSION, Duration::from_secs(10));

/// Does what a menu entry says.
#[ww_api_root]
pub trait CallModuleApi {
    /// What the module says about itself. Its calls are in there too, see [Calls::of].
    ww_impl!(module: eventfull_module_api::ModuleApi);
    /// Does one act. It may report meanwhile, by the module's `progress`. A host sends it once, whatever comes of it.
    ///
    /// One method carries every effect, so it has the strictest. What a call does is said by its menu entry.
    #[effect(destructive)]
    fn call(call: Called<'i>) -> Result<CallDone<'i>, CallFault<'i>>;
}

/// `CallModule`, the contract as an async trait, and `CallModuleDyn` for trait objects.
#[cfg(feature = "local")]
mod local {
    wire_weaver::ww_codegen!(crate::CallModuleApi, local_trait = "CallModule");
}
