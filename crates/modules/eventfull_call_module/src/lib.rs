//! The author's kit for calls of a module from a menu of the app (MOD-31).
//!
//! An author writes each call as one async function. It takes what the person clicked and a [Desk], which reports, and gives one
//! sentence or an error. [Module] serves the contract with such calls, inside an app or in a program of its own. The app cancels a
//! call by dropping it: its function stops at the `.await` where it is.
//!
//! ```
//! use eventfull_call_module::api::{CallInfoOwned, CalledOwned, ClickedOwned};
//! use eventfull_call_module::module_api::{Effect, EntryOwned, PlaceOwned, RunsOwned};
//! use eventfull_call_module::{Answer, Desk, Module, done, unfit};
//!
//! async fn count(called: CalledOwned, _desk: Desk) -> Answer {
//!     match called.clicked {
//!         ClickedOwned::Table { columns, .. } => done(format!("The table has {} columns.", columns.len())),
//!         _ => unfit("Only a table has columns."),
//!     }
//! }
//!
//! let module = Module::new("org.example.columns", "Columns", "1.0.0", "MIT")
//!     .call(CallInfoOwned { name: "count".into(), settings: vec![] }, count)
//!     .entry(EntryOwned {
//!         id: "count".into(),
//!         label: "Count the columns".into(),
//!         help: "Says how many columns the table has.".into(),
//!         places: vec![PlaceOwned::Table { columns: vec![] }],
//!         group: 0,
//!         runs: RunsOwned::Call { name: "count".into(), effect: Effect::Read },
//!     });
//! assert_eq!(module.shape().unwrap().entries.len(), 1);
//! ```
#![forbid(unsafe_code)]

mod desk;
mod module;

/// The contract's types.
pub use eventfull_call_api as api;
/// Those of what a module says about itself.
pub use eventfull_module_api as module_api;
/// Those of time: the clock and the spans of a selection.
pub use eventfull_time as time;

use eventfull_call_api::{CallDoneOwned, CallFaultOwned, CalledOwned};

pub use desk::Desk;
pub use eventfull_module_kit::{Group, Refused, value};
pub use module::{Level, Module, ModuleFault};

/// What a call answers.
pub type Answer = Result<CallDoneOwned, CallFaultOwned>;

/// The answer of a call that did what it should. `said` is a sentence for the person, empty where there is nothing to say.
///
/// # Errors
///
/// None: it is an [Answer].
pub fn done(said: impl Into<String>) -> Answer {
    Ok(CallDoneOwned { said: said.into() })
}

/// The answer of a call that did nothing, as it can't be done with what was clicked or with these settings. `why` is a sentence.
///
/// # Errors
///
/// Always.
pub fn unfit(why: impl Into<String>) -> Answer {
    Err(CallFaultOwned::Unfit { why: why.into() })
}

/// The error of a call that failed by `cause`, such as an error of a library. A part may be done.
pub fn failed(cause: impl core::fmt::Display) -> CallFaultOwned {
    CallFaultOwned::Failed { why: cause.to_string() }
}

/// The settings group `G` of `called`, checked. The call names the group in its `settings`.
///
/// # Errors
///
/// [Unfit](CallFaultOwned::Unfit): the call does not name the group, the bytes are no such group, or a field can't be used.
pub fn settings<G: Group>(called: &CalledOwned) -> Result<G, CallFaultOwned> {
    eventfull_module_kit::read::<G>(&called.settings).map_err(|refused| {
        let Refused { group: _, field, reason } = refused;
        let why = if field.is_empty() { reason } else { format!("{field}: {reason}") };
        CallFaultOwned::Unfit { why }
    })
}
