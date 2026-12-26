//! The contract of eventfull's export modules: how recorded data becomes files of other programs.
//!
//! The host pushes blocks of typed columns, and each answer gives bytes for the files. The host alone opens, writes and
//! renames files, so a module needs no right on the PC. The same trait serves a format built into the app and one in a
//! program of its own.
//!
//! One export, from the host's side:
//!
//! 1. `check` says what the files would not keep, which files there are and what they will be. Nothing is started.
//! 2. `begin` gives a [JobId].
//! 3. `write` takes one [Block] at a time. Its [Step] is the back pressure: `Next::Block` asks for the next one, and
//!    `Next::Take` for calls of `take` first.
//! 4. `finish` after the last block, then `take` until `Next::Done`.
//!
//! Tracks of [`Shape::SampleBlocks`] do not come in blocks of columns: after `begin` their recorded blocks go in over the
//! feed, and calls of `give` take the bytes until `Next::Done`. `write`, `finish` and `take` are not for such an export.
//!
//! `cancel` stops it at any point. Any error ends it.
//!
//! What the types cannot say:
//!
//! - **Losses come first.** `check` names them from the request alone. `Next::Done` adds only what the data had to show.
//! - **Numbers are exact.** Integers, decimals, fractions and ticks never pass through a float on the way to a module.
//! - **Not recorded** is neither 0 nor empty.
//! - **Times are whole ticks** of the track's [Clock]. Tracks with several buses or signals come merged by time.
//! - **Files are data.** An extension that a system opens as a program is refused: [opens_as_program].
//! - **The limits** are constants of this crate, and both sides check them.
//!
//! Feature `std` adds the owned types. Feature `local` adds `ExportModule`, the contract as an async trait.
#![cfg_attr(not(feature = "std"), no_std)]

mod answer;
mod check;
mod data;
mod error;
mod format;
mod grid;
mod limits;
#[cfg(feature = "std")]
mod owned;
mod recorded;
mod request;

use core::time::Duration;

use eventfull_module_api::Contract;
use ww_api::prelude::*;

pub use answer::{ExportError, FilePlan, JobId, Loss, LossKind, Next, Piece, Place, Step, Verdict};
#[cfg(feature = "std")]
pub use answer::{ExportErrorOwned, FilePlanOwned, LossOwned, NextOwned, PieceOwned, StepOwned, VerdictOwned};
pub use check::{IntType, is_extension, is_format_id, is_suffix, opens_as_program};
pub use data::{Block, CanFlags, CanFrames, CellState, Cells, Data, GridSteps, Level, Levels, Values};
#[cfg(feature = "std")]
pub use data::{BlockOwned, CanFramesOwned, CellsOwned, DataOwned, GridStepsOwned, LevelsOwned, ValuesOwned};
pub use error::{FormatPart, FormatsError};
pub use format::{FormatInfo, Formats, Preview, ShapeKind, Takes};
#[cfg(feature = "std")]
pub use format::{FormatInfoOwned, FormatsOwned};
pub use grid::FrameGrid;
pub use limits::{
    BLOCK_BYTES_MAX, COLUMNS_MAX, EXTENSIONS_MAX, FACTS_MAX, FILES_MAX, FORMAT_ABOUT_MAX, FORMATS_MAX, GIVE_BYTES, GIVES_MAX, INPUTS_MAX,
    LOSSES_MAX, MEDIA_TYPE_MAX, NAME_PART_MAX, SENTENCE_MAX, STEP_BYTES_MAX, TRACKS_MAX,
};
#[cfg(feature = "local")]
pub use local::{ExportModule, ExportModuleDyn};
#[cfg(feature = "std")]
pub use owned::sentence;
#[cfg(feature = "std")]
pub use recorded::RecordedOwned;
pub use recorded::{Parts, Recorded, RecordedInput, feed_run, job_of};
pub use request::{Axis, Channel, Clock, Column, Fact, Kind, Ratio, Request, Role, Scalar, Scale, Shape, Stored, Track};
#[cfg(feature = "std")]
pub use request::{AxisOwned, ChannelOwned, ColumnOwned, FactOwned, RequestOwned, ScalarOwned, ShapeOwned, TrackOwned};

/// The wire version of the contract, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// How a host treats an export module: a minute per call, no safe stop, no devices, the credit of a feed.
pub const CONTRACT: Contract =
    Contract::new("eventfull_export_api", VERSION, Duration::from_secs(60)).with_credit(eventfull_feed_api::INPUT_CREDIT);

/// Writes recorded data in the file formats of other programs.
#[ww_api_root]
pub trait ExportModuleApi {
    /// What the module says about itself. Its formats are in there too, see [Formats::of].
    ww_impl!(module: eventfull_module_api::ModuleApi);
    /// Takes the inputs of tracks of [`Shape::SampleBlocks`], one attach each, in the order of the request. The output run of
    /// an attach is [feed_run]; it takes no tracks back.
    ww_impl!(feed: eventfull_feed_api::FeedApi);
    /// Whether this export can be written, what it would not keep, and which files it makes. Starts nothing.
    #[effect(read)]
    fn check(request: Request<'i>) -> Result<Verdict<'i>, ExportError<'i>>;
    /// Starts an export. Checks the request again.
    #[effect(edit)]
    fn begin(request: Request<'i>) -> Result<JobId, ExportError<'i>>;
    /// Takes the next block. The host sends one at a time.
    #[effect(edit)]
    fn write(job: JobId, block: Block<'i>) -> Result<Step<'i>, ExportError<'i>>;
    /// No block follows. Gives the first bytes of the end.
    #[effect(edit)]
    fn finish(job: JobId) -> Result<Step<'i>, ExportError<'i>>;
    /// The next bytes, after `Next::Take`.
    #[effect(edit)]
    fn take(job: JobId) -> Result<Step<'i>, ExportError<'i>>;
    /// The next bytes of an export whose tracks come over the feed. It waits for them, and answers without any after a while.
    ///
    /// `nth` counts the calls of the export from 0, and the answers follow it: [GIVES_MAX] may wait at once.
    #[effect(edit)]
    fn give(job: JobId, nth: u32) -> Result<Step<'i>, ExportError<'i>>;
    /// Drops an export at any point. An export that is not there is no error.
    #[effect(edit)]
    fn cancel(job: JobId);
}

/// `ExportModule`, the contract as an async trait, and `ExportModuleDyn` for trait objects.
#[cfg(feature = "local")]
mod local {
    wire_weaver::ww_codegen!(crate::ExportModuleApi, local_trait = "ExportModule");
}
