//! Pipelines that are wrong, for the checks that must find it (MOD-19, MOD-22).
//!
//! - [module] is a module that breaks the contract: one pipeline for each [Lie], served by [run]. The kit checks what an
//!   author does, so it answers and sends by its own hand.
//! - [careless()] is a module of the kit whose authors made a mistake that the contract cannot see.

mod careless;
mod feed;
mod level;

pub use careless::careless;

use std::process::ExitCode;

use eventfull_module_api::GroupValueOwned;
use eventfull_pipeline::{Info, Look, Make, Module, Planning, Port, Result, Tracks, Work, failed};
use ww_tape::Ratio64;

use crate::{Number, Seen};

eventfull_module::serve! {
    contract: eventfull_pipeline_api :: PipelineModuleApi,
    terms: eventfull_pipeline_api::CONTRACT,
    local: "eventfull_pipeline_api::PipelineModule",
    id: eventfull_pipeline_api::PIPELINE_MODULE_API_FULL_GID,
    wire: eventfull_pipeline_api::PIPELINE_MODULE_API_WIRE_VERSION,
    module: crate::hostile::level::Service,
}

/// The output of items.
const SEEN: Port = Port(0);
/// The output of samples.
const LEVEL: Port = Port(1);
/// Ticks between two samples of [LEVEL].
const PERIOD: u64 = 10;

/// What a pipeline of [module] does wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Lie {
    /// Nothing: what the others send is right but for their lie.
    None,
    /// It starts with a plan whose first track is of another type than its description says.
    PlanUnlikeInfo,
    /// It starts with another plan than it gave when it was asked before.
    AnotherPlan,
    /// It sends a track that it did not plan.
    TrackNotPlanned,
    /// Its samples go on within a period of those before.
    OffTheGrid,
    /// It sends a small block that unpacks to more than 64 MiB.
    TooLarge,
    /// It takes the job and never sends anything.
    Silent,
    /// It ends every track, and closes the feed without saying that nothing follows.
    NoFinish,
    /// Its status tells of a track that nobody gave it.
    StatusOfUnknown,
}

impl Lie {
    /// Every one of them.
    pub const ALL: [Self; 9] = [
        Self::None,
        Self::PlanUnlikeInfo,
        Self::AnotherPlan,
        Self::TrackNotPlanned,
        Self::OffTheGrid,
        Self::TooLarge,
        Self::Silent,
        Self::NoFinish,
        Self::StatusOfUnknown,
    ];

    /// The id of the pipeline that does it.
    pub const fn id(self) -> &'static str {
        match self {
            Self::None => "honest",
            Self::PlanUnlikeInfo => "plan_unlike_info",
            Self::AnotherPlan => "another_plan",
            Self::TrackNotPlanned => "track_not_planned",
            Self::OffTheGrid => "off_the_grid",
            Self::TooLarge => "too_large",
            Self::Silent => "silent",
            Self::NoFinish => "no_finish",
            Self::StatusOfUnknown => "status_of_unknown",
        }
    }

    /// The one that the pipeline `id` does.
    fn of(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|lie| lie.id() == id)
    }
}

/// The description and the plan of a pipeline of [module]. Both are right: [level] and [feed] lie.
struct Posing(Lie);

impl Make for Posing {
    fn info(&self) -> Info {
        Info::new(self.0.id(), self.0.id(), "Breaks the contract in one way.")
            .takes::<Number>("numbers", "Numbers")
            .tracks(1, 1)
            .gives::<Seen>("seen", "Seen", Look::line("{value} of {from}"))
            .gives_samples("level", "Level")
    }

    fn plan(&self, _settings: &[GroupValueOwned], _tracks: &Tracks, plan: &mut Planning) -> Result<()> {
        let period = Ratio64::new(PERIOD, 1).ok_or_else(|| failed("a period of no ticks"))?;
        plan.samples::<f32>(LEVEL, 1, period, None)
    }

    fn start(&self, _settings: &[GroupValueOwned], _tracks: &Tracks) -> Result<Box<dyn Work>> {
        Err(failed(
            "The hostile module sends what is written down for it, and runs nowhere but in its own program.",
        ))
    }
}

/// The module that breaks the contract. It describes and plans its pipelines, and only [run] runs them.
pub fn module() -> Module {
    let module = Module::new("org.example.hostile", "Hostile", "1.0.0", "MIT");
    Lie::ALL.into_iter().fold(module, |module, lie| module.made(Posing(lie)))
}

/// The `main` of the program that breaks the contract.
pub fn run() -> ExitCode {
    let module = module();
    match module.shape() {
        Ok(shape) => served::run(level::Service::new(module), &shape),
        Err(_) => ExitCode::FAILURE,
    }
}
