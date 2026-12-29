//! The contract of eventfull's step modules: how a table becomes a better one.
//!
//! A step takes one or more tables and settings, and gives tables, bands, marks, figures and notes: a baseline taken away,
//! a fit of bands. The same trait serves a step built into the app and one in a program of its own. A step is for tables. Recorded
//! tracks have a contract of their own.
//!
//! One run, from the host's side:
//!
//! 1. `check` says whether the step can work on these tables, and which tables come out. Nothing is started.
//! 2. `begin` gives a [JobId].
//! 3. `write` takes one [Block] at a time, table after table. `Next::Block` asks for the next one, `Next::Take` for calls
//!    of `take` first.
//! 4. `finish` after the last block, then `take` until `Next::Done`.
//!
//! `cancel` stops it at any point. Any error ends it. `JobCheck` follows a run on either side and names what is not due.
//!
//! What the types cannot say:
//!
//! - **A module never draws.** Each output column has a [Relation] to the input, and the app draws by it.
//! - **The table that went in is never changed.** What replaces a column stands in a result of its own.
//! - **The same input, settings and version give the same result,** bit for bit, on every PC and however the rows are cut
//!   into blocks. So a step takes no time, no random numbers and no order of threads into account.
//!   [MadeBy](eventfull_table_api::MadeBy) names the three.
//! - **Numbers come in as `F64`,** as the rows of a dataset are read. A missing one is NaN.
//! - **Each call answers in a short step.** Long work gives `Next::Take` with how much is done, so that `cancel` arrives.
//! - **The limits** are constants of this crate and of `eventfull_table_api`, and both sides check them.
//!
//! Feature `std` adds the owned types and the checks. Feature `local` adds `StepModule`, the contract as an async trait.
#![cfg_attr(not(feature = "std"), no_std)]

mod answer;
mod check;
mod info;
mod limits;
#[cfg(feature = "std")]
mod messages;
mod request;
#[cfg(feature = "std")]
mod turns;

use core::time::Duration;

use eventfull_module_api::Contract;
use eventfull_table_api::{Block, JobError, JobId};
pub use eventfull_table_api::{INPUTS_MAX, Input, InputColumn, InputInfo, KindNeeded, NEEDS_MAX, Need, RoleNeeded};
#[cfg(feature = "std")]
pub use eventfull_table_api::{InputColumnOwned, InputInfoOwned, InputOwned, NeedOwned};
use ww_api::prelude::*;

pub use answer::{BandPair, Figure, Findings, Limit, Next, Output, OutputColumn, Plan, Relation, Rows, Step};
#[cfg(feature = "std")]
pub use answer::{FigureOwned, FindingsOwned, LimitOwned, NextOwned, OutputColumnOwned, OutputOwned, PlanOwned, StepOwned};
pub use info::{Drawn, DrawnAs, StepInfo, Steps};
#[cfg(feature = "std")]
pub use info::{DrawnOwned, StepInfoOwned, StepsOwned};
pub use limits::{BAND_PAIRS_MAX, BANDS_MAX, DRAWN_SETTINGS_MAX, FIELD_MAX, FIGURES_MAX, LIMITS_MAX, MARKS_MAX};
#[cfg(feature = "local")]
pub use local::{StepModule, StepModuleDyn};
pub use request::Request;
#[cfg(feature = "std")]
pub use request::RequestOwned;
#[cfg(feature = "std")]
pub use turns::JobCheck;

/// The wire version of the contract, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// How a host treats a step module: 10 s per call, no safe stop, no devices.
pub const CONTRACT: Contract = Contract::new("eventfull_step_api", VERSION, Duration::from_secs(10));

/// Works on tables.
#[ww_api_root]
pub trait StepModuleApi {
    /// What the module says about itself. Its steps are in there too, see [Steps::of].
    ww_impl!(module: eventfull_module_api::ModuleApi);
    /// Whether the step can work on these tables with these settings, and what comes out. Starts nothing.
    #[effect(read)]
    fn check(request: Request<'i>) -> Result<Plan<'i>, JobError<'i>>;
    /// Starts a run. Checks the request again; the plan is the same.
    #[effect(edit)]
    fn begin(request: Request<'i>) -> Result<JobId, JobError<'i>>;
    /// Takes the next block. The host sends one at a time.
    #[effect(edit)]
    fn write(job: JobId, block: Block<'i>) -> Result<Step<'i>, JobError<'i>>;
    /// No block follows.
    #[effect(edit)]
    fn finish(job: JobId) -> Result<Step<'i>, JobError<'i>>;
    /// Lets the module go on, after `Next::Take`.
    #[effect(edit)]
    fn take(job: JobId) -> Result<Step<'i>, JobError<'i>>;
    /// Drops a run at any point. A run that is not there is no error.
    #[effect(edit)]
    fn cancel(job: JobId);
}

/// `StepModule`, the contract as an async trait, and `StepModuleDyn` for trait objects.
#[cfg(feature = "local")]
mod local {
    wire_weaver::ww_codegen!(crate::StepModuleApi, local_trait = "StepModule");
}
