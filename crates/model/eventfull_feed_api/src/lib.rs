//! The contract of a block feed: the tracks of a run, live or recorded, from one program to another as tape blocks.
//!
//! One feed, from the caller's side:
//!
//! 1. `attach` names the runs that go in, the run that comes out, and where each side goes on.
//! 2. Frames go into the sink `input` under its credit, and come out of the stream `output`.
//! 3. Each side says how many frames it has taken: the caller in `output_taken`, the module in `input_taken`.
//! 4. Every track ends with an [End], each direction with [Frame::Finish]. `detach` stops both directions at any point.
//!
//! What the types cannot say:
//!
//! - **A position is an item's number** in its track of one run. Nothing depends on how the items are cut into blocks.
//! - **Frames of an earlier attach are void.** The caller opens `input`, `output` and the two counts after the answer to
//!   `attach`, and again after each attach. The module takes nothing more from what was opened before: old frames may
//!   still wait there.
//! - **Definitions come first.** Each track, clock, map and type is defined in the feed before the first block needing it.
//!   An `attach` starts anew: everything needed is defined again.
//! - **Nothing is left out in silence.** Items that don't come are named by a [Gap] with their count and the cause.
//! - **Blocks come whole or not at all.** The parts of a block follow on each other within its track; parts of blocks of
//!   different tracks may mix.
//! - **The other side is not trusted.** Every length, number, time and text is checked against [Limits] before use.
//!
//! Feature `std` adds the owned types and their checks. Feature `local` adds `Feed`, the contract as an async trait.
#![cfg_attr(not(feature = "std"), no_std)]

mod attach;
mod bundle;
#[cfg(feature = "std")]
mod check;
mod error;
mod frame;
mod limits;
#[cfg(feature = "local")]
mod none;

use ww_api::prelude::*;

pub use attach::{Attach, Attached, Input, Next, Position, RunId, Taken, Wanted};
#[cfg(feature = "std")]
pub use attach::{AttachOwned, AttachedOwned, WantedOwned};
pub use bundle::Bundle;
#[cfg(feature = "std")]
pub use bundle::BundleOwned;
#[cfg(feature = "std")]
pub use check::{Bad, Part};
pub use error::FeedError;
#[cfg(feature = "std")]
pub use error::FeedErrorOwned;
pub use frame::{BlockPart, DefinePart, End, Frame, Gap, GapCause, How, Late, Mark};
#[cfg(feature = "std")]
pub use frame::{BlockPartOwned, DefinePartOwned, EndOwned, FrameOwned, HowOwned};
pub use limits::{
    BLOCK_MIN, BUNDLES_BYTES_MAX, BUNDLES_MAX, DEFINITIONS_MAX, DELAY_MAX, FRAME_MIN, INPUT_CREDIT, Limits, OUTPUT_WINDOW, REASON_MAX,
    REPLACED_MAPS_MAX, TRACKS_MAX, UNFINISHED_MIN, UNPACKED_MIN, WANTED_MAX,
};
#[cfg(feature = "local")]
pub use local::{Feed, FeedDyn};
#[cfg(feature = "local")]
pub use none::NoFeed;

/// The wire version of the contract, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// Tape blocks between two programs, both ways. A contract mounts it by `ww_impl!(feed: eventfull_feed_api::FeedApi)`.
#[ww_trait(local = "Feed")]
pub trait FeedApi {
    /// Starts a feed, or goes on with one after its link broke. The frames of an earlier attach are void.
    #[effect(edit)]
    fn attach(request: Attach<'i>) -> Result<Attached<'i>, FeedError<'i>>;
    /// Frames into the module.
    #[credit]
    #[effect(edit)]
    sink!(input: Frame<'i>);
    /// Frames out of the module.
    #[reliable]
    stream!(output: Frame<'i>);
    /// How much of `output` the caller has taken. A new count replaces the one before, so at most one is on the way.
    #[credit]
    #[effect(edit)]
    sink!(output_taken: Taken);
    /// How much of `input` the module has taken. A new count replaces the one before, so at most one is on the way.
    #[reliable]
    stream!(input_taken: Taken);
    /// Stops the feed at any point. No feed running is no error.
    #[effect(edit)]
    fn detach();
}

/// `Feed`, the contract as an async trait, and `FeedDyn` for trait objects.
#[cfg(feature = "local")]
mod local {
    wire_weaver::ww_codegen!(crate::FeedApi, local_trait = "Feed");
}
