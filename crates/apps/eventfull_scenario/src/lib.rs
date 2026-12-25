//! The frame of eventfull's scenarios: a story told in steps, run headless or step by step under a window.
//!
//! - [Scenario]: the steps of one story and the state between them; [ScenarioEntry] registers one with
//!   [inventory], [entries] lists them, [find] picks one by name.
//! - [StepCtx]: what a step records besides its time: metrics and checks.
//! - [run]: every step in order on this thread, timed, into a [ScenarioRun]; its [ScenarioRun::tables] are the
//!   report's tables.
//! - [Worker]: the same steps on a thread of their own, driven by commands, telling what happened by events; a
//!   window draws from those.
//!
//! A scenario draws everything from [Setup]'s seed, so a run repeats; checks compare against what the scenario
//! wrote, never against a time. Times are reported, never asserted.

mod ctx;
mod report;
mod run;
mod scenario;
mod worker;

pub use ctx::{Check, Metric, StepCtx};
pub use run::{Options, RunError, ScenarioRun, StepRun, run};
pub use scenario::{Scenario, ScenarioEntry, Setup, Size, SizeError, Stage, StepError, StepInfo, entries, find};
pub use worker::{Command, Event, Worker, WorkerError};
