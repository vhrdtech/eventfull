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
//! A pipeline with [PipelineInfo::source] is a live source: it has no inputs, and its items come as they happen, such as
//! packets of a network card. What needs rights is opened by the app and handed over in `opened`, never by the module. The
//! person grants each kind of it, the value of a setting says what exactly, and the app shows both at the start.
//!
//! What the types cannot say:
//!
//! - **One program runs one job.** A second `start` is refused with [PipelineError::Busy].
//! - **The same input, settings and version give the same output,** bit for bit, however the items are cut into batches.
//!   So a pipeline takes no time of day, no random numbers and no order of threads into account. A source has no input: each
//!   run of it is another one, and is never made again from its settings.
//! - **An output has a clock of its inputs,** that of a source one of [Plan::clocks]. Its items come in order of their start.
//! - **`describe` and `check` open nothing,** no device, no file and no network. A source begins with `start` and the feed,
//!   which the person asked for.
//! - **A source never waits for its reader.** What cannot be kept is lost, counted in [Status::lost] and told as a gap.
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
mod opened;
mod request;

use core::time::Duration;

use eventfull_module_api::{Contract, GroupValue, SafeStop};
use ww_api::prelude::*;

pub use answer::{At, Lost, OpenOptions, PipelineError, Plan, Planned, Script, Spot, Status, Switched};
#[cfg(feature = "std")]
pub use answer::{OpenOptionsOwned, PipelineErrorOwned, PlanOwned, PlannedOwned, ScriptOwned, StatusOwned};
pub use info::{Gives, InputPort, Opens, OutputPort, PipelineInfo, Pipelines, SamplesTaken, SourceInfo, Takes};
#[cfg(feature = "std")]
pub use info::{
    GivesOwned, InputPortOwned, OpensOwned, OutputPortOwned, PipelineInfoOwned, PipelinesOwned, SamplesTakenOwned, SourceInfoOwned,
    TakesOwned,
};
pub use limits::{
    CLOCKS_MAX, FIELD_MAX, NOTES_MAX, OPEN_OPTIONS_MAX, OPENED_BYTES_MAX, OPENS_MAX, PORTS_MAX, TAKES_MAX, TRACKS_IN_MAX, TRACKS_OUT_MAX,
};
#[cfg(feature = "local")]
pub use local::{PipelineModule, PipelineModuleDyn};
#[cfg(feature = "std")]
pub use messages::{Breach, What};
pub use opened::{Opened, OpenedPart};
#[cfg(feature = "std")]
pub use opened::{OpenedOwned, OpenedPartOwned};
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
    /// What the app opened for a source, once the job has started. The app sends nothing before the person granted it and
    /// started the source.
    #[credit]
    #[effect(edit)]
    sink!(opened: OpenedPart<'i>);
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
