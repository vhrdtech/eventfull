//! What a host asks of a pipeline.

use eventfull_module_api::GroupValue;
#[cfg(feature = "std")]
use eventfull_module_api::GroupValueOwned;
use exact_units::Millis;
use shrink_wrap::prelude::*;
use ww_tape::{ClockDef, TrackDef};
#[cfg(feature = "std")]
use ww_tape::{ClockDefOwned, TrackDefOwned};

/// A job: the tracks and settings of a pipeline.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Request<'i> {
    /// The id of the pipeline.
    pub pipeline: &'i str,
    /// The values of every settings group the pipeline names, each once.
    pub settings: RefVec<'i, GroupValue<'i>>,
    /// The tracks, those of the first input first. The feed numbers them as they are numbered here.
    pub tracks: RefVec<'i, Offered<'i>>,
    /// Whether each output is on, in the order of the pipeline's outputs.
    pub on: RefVec<'i, bool>,
    /// How long items of the other inputs wait for one that says nothing; those given then count as out of order. None:
    /// without a limit, so the same result comes at every run.
    pub wait_max: Option<Millis<u32>>,
}

/// A track that goes in.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Offered<'i> {
    /// Which input it is for: its place in the pipeline's list.
    pub input: u16,
    /// Its definition, with its number in the feed. Its clock is named by its number in the feed.
    pub def: TrackDef<'i>,
    /// Its clock, with that number.
    pub clock: ClockDef<'i>,
    /// Whether it is still recorded.
    pub live: bool,
}
