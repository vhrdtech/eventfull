//! The author's kit for pipeline modules of eventfull (MOD-18).
//!
//! An author implements [Pipeline] for one type and puts it into a [Module]. An app links the module, or
//! `eventfull_pipeline_program` serves it as a program of its own: the same code gives the same result, bit for bit.
//!
//! - Items of several inputs come in order of time, in batches of at most [EVENTS_MAX] items or [SAMPLES_MAX] samples. The
//!   result must not depend on where a batch ends.
//! - A [Source] has no inputs: its items come from outside, once.
//! - Times are ticks of the clock of the track they belong to.
//! - A bank of digital signals comes as [Signals], each of them a [SignalRead](eventfull_signal::SignalRead).
//! - What is missing in an input is told by [Pipeline::gap], in its place.
//! - An output is complete up to where the inputs are, unless [Outputs::hold] says that an earlier item is still to come.
#![forbid(unsafe_code)]

mod control;
mod engine;
mod info;
mod input;
mod module;
mod no_settings;
mod outputs;
mod pipeline;
mod plan;
mod signals;
mod signals_out;
mod source;
mod tracks;
mod windows;

pub use control::{Control, Now};
pub use engine::{Engine, EngineError, HELD_MAX, Step};
pub use eventfull_look::{LookOwned as Look, Severity};
/// What a module says about itself.
pub use eventfull_module_api as module_api;
pub use eventfull_module_kit::{Group, Item, ItemType, Refused, When, items};
pub use eventfull_pipeline_api::{PipelineErrorOwned as Error, Spot};
/// What reads a digital signal: the same in an app and in a module.
pub use eventfull_signal as signal;
pub use info::{Info, iq, samples_of};
pub use input::{Cause, EVENTS_MAX, Event, Events, Gap, SAMPLES_MAX, Samples};
pub use module::{Job, Make, Module};
pub use no_settings::NoSettings;
pub use outputs::{OUTPUT_BYTES_MAX, OutTrack, Outputs, Target};
pub use pipeline::{Pipeline, Work};
pub use plan::Planning;
pub use signals::{CHANGES_MAX, Signals};
pub use source::{Going, Opened, Opens, STOP_WAIT, Source, SourceWork, Turn};
pub use tracks::{Track, Tracks};
pub use windows::{WINDOW_BYTES_MAX, WINDOW_MAX, Window, Windows};

/// A result with the error of pipelines.
pub type Result<T, E = Error> = core::result::Result<T, E>;

/// An input or an output of a pipeline: its place among the inputs, or among the outputs, of its [Info].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Port(pub u16);

impl Port {
    pub(crate) fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// The work stopped by `cause`, such as an error of a library.
pub fn failed(cause: impl core::fmt::Display) -> Error {
    Error::failed(cause.to_string())
}

/// What the crates that run a pipeline share.
#[doc(hidden)]
pub mod private {
    use std::any::Any;

    /// What a panic of the author's code said.
    pub fn said(panic: &(dyn Any + Send)) -> &str {
        let text = panic.downcast_ref::<&str>().copied();
        let text = text.or_else(|| panic.downcast_ref::<String>().map(String::as_str));
        text.unwrap_or("it did not say why")
    }
}
