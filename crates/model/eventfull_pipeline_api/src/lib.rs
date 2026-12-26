//! The contract of eventfull's pipeline modules: how tracks become other tracks.
//!
//! A pipeline takes items or samples of one or more tracks, recorded or live, and gives tracks: a decoder, a receiver, a
//! level detector. The same trait serves a pipeline built into the app and one in a program of its own.
//!
//! One job, from the host's side:
//!
//! 1. `check` says whether the tracks and settings fit, and which tracks come out. Nothing is started.
//! 2. `start` makes the work ready, and the feed is attached: items go in and come out over it.
//! 3. `status` tells how it goes. `switch` turns an optional output on or off.
//! 4. The end of the input is the end of the feed, at an exact item. `stop` ends the work at the next batch.
//!
//! What the types cannot say:
//!
//! - **One program runs one job.** A second `start` is refused with [PipelineError::Busy].
//! - **The same input, settings and version give the same output,** bit for bit, however the items are cut into batches.
//!   So a pipeline takes no time of day, no random numbers and no order of threads into account.
//! - **An output has a clock of its inputs.** Its items come in order of their start.
//! - **A pipeline never draws.** How its items are shown is data, a [Look](eventfull_look::Look).
//! - **The limits** are constants of this crate, and both sides check them.
//!
//! Feature `std` adds the owned types and the checks. Feature `local` adds `PipelineModule`, the contract as an async trait.
#![cfg_attr(not(feature = "std"), no_std)]

mod answer;
mod check;
mod info;
mod limits;
#[cfg(feature = "std")]
mod messages;
mod request;

use core::time::Duration;

use eventfull_module_api::{Contract, GroupValue, SafeStop};
use ww_api::prelude::*;

pub use answer::{At, PipelineError, Plan, Planned, Script, Spot, Status, Switched};
#[cfg(feature = "std")]
pub use answer::{PipelineErrorOwned, PlanOwned, PlannedOwned, ScriptOwned, StatusOwned};
pub use info::{Bundle, Gives, InputPort, OutputPort, PipelineInfo, Pipelines, SamplesTaken, Takes};
#[cfg(feature = "std")]
pub use info::{
    BundleOwned, GivesOwned, InputPortOwned, OutputPortOwned, PipelineInfoOwned, PipelinesOwned, SamplesTakenOwned, TakesOwned,
};
pub use limits::{BUNDLES_BYTES_MAX, BUNDLES_MAX, FIELD_MAX, NOTES_MAX, PORTS_MAX, TAKES_MAX, TRACKS_IN_MAX, TRACKS_OUT_MAX};
#[cfg(feature = "local")]
pub use local::{PipelineModule, PipelineModuleDyn};
#[cfg(feature = "std")]
pub use messages::{Breach, What};
pub use request::{Offered, Request};
#[cfg(feature = "std")]
pub use request::{OfferedOwned, RequestOwned};

/// The wire version of the contract, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// How a host treats a pipeline module: 10 s per call, `stop` within 5 s before it is ended, devices allowed, and the
/// credit that a block feed needs.
pub const CONTRACT: Contract = Contract::new("eventfull_pipeline_api", VERSION, Duration::from_secs(10))
    .with_stop(SafeStop { call: "stop", answer_max: Duration::from_secs(5) })
    .with_devices()
    .with_credit(eventfull_feed_api::INPUT_CREDIT);

/// How often a module tells its [Status] at most.
pub const STATUS_EVERY_MIN: Duration = Duration::from_millis(100);
/// How often a module tells its [Status] at least while a batch is at work, so silence shows a hang.
pub const STATUS_EVERY_MAX: Duration = Duration::from_secs(1);

/// Makes tracks of tracks.
#[ww_api_root]
pub trait PipelineModuleApi {
    /// What the module says about itself. Its pipelines are in there too, see [Pipelines::of].
    ww_impl!(module: eventfull_module_api::ModuleApi);
    /// The items on their way in and out, once a job has started.
    ww_impl!(feed: eventfull_feed_api::FeedApi);
    /// One pipeline whose ports follow from its settings, such as a script, as it is with these.
    #[effect(read)]
    fn describe(pipeline: &'i str, settings: RefVec<'i, GroupValue<'i>>) -> Result<Pipelines<'i>, PipelineError<'i>>;
    /// Whether the pipeline can work on these tracks with these settings, and what comes out. Starts nothing.
    #[effect(read)]
    fn check(request: Request<'i>) -> Result<Plan<'i>, PipelineError<'i>>;
    /// Makes a job ready. Checks the request again; the plan is the same. The feed is attached next.
    #[effect(edit)]
    fn start(request: Request<'i>) -> Result<Plan<'i>, PipelineError<'i>>;
    /// Turns an optional output on or off.
    #[effect(edit)]
    fn switch(output: u16, on: bool) -> Result<Switched, PipelineError<'i>>;
    /// How the job goes: its status now, then each change, at most every [STATUS_EVERY_MIN] and, while a batch is at work,
    /// at least every [STATUS_EVERY_MAX].
    stream!(status: Status<'i>);
    /// Ends the job at the next batch, or within a long one that asks. What was put out is kept. Without a job it does nothing.
    #[effect(edit)]
    fn stop();
}

/// `PipelineModule`, the contract as an async trait, and `PipelineModuleDyn` for trait objects.
#[cfg(feature = "local")]
mod local {
    wire_weaver::ww_codegen!(crate::PipelineModuleApi, local_trait = "PipelineModule");
}
