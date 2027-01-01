//! The contract of eventfull's reader modules: how the file of another program becomes tables and tracks.
//!
//! The module asks for bytes at an offset, the host gives them, and the module gives tables, grids and recordings with units and
//! conditions. The host alone opens the file and tells nothing of where it is, so a module needs no right on the PC. The
//! same trait serves a reader built into the app and one in a program of its own.
//!
//! One file, from the host's side:
//!
//! 1. `recognise` says which readers of the module know the file, from its name, its size and its first bytes.
//! 2. `begin` gives a [JobId], then `take` its first [Step].
//! 3. `Next::Give` asks for bytes: `give` takes them. `Next::Take` asks for a call of `take`.
//! 4. `Next::Choose` says what the file holds and what would be left out. Nothing is taken in before the host calls `read`
//!    with the parts and the tracks it [Wanted]. To look only, it calls `cancel`.
//! 5. Rows follow in blocks, part after part, between further asks, until `Next::Done`.
//! 6. The recordings come after the rows, each through the feed. At `Next::Open` the host attaches the feed for a run of
//!    its own, with no inputs, and calls `take`. The module defines the tracks and writes. At `Next::Room` the host
//!    calls `take` once it has taken that many frames. Each track ends with an `End`, the recording with `Finish`.
//!
//! `cancel` stops it at any point. Any error ends it. `JobCheck` follows a job on either side and names what is not due.
//!
//! What the types cannot say:
//!
//! - **Nothing is dropped in silence.** What a reader met and does not give is a [LeftOut]. What only the rows show
//!   comes with `Next::Done`. A track with fewer samples than the file states is named there as [Short].
//! - **A number keeps the type of the file.** A count of 16 bits stays one.
//! - **The same file, settings and version give the same tables.** [MadeBy](eventfull_table_api::MadeBy) names them.
//! - **A damaged file is an error in words,** `Unfit`, never a panic and never a table with a guess in it.
//! - **Each call answers in a short step,** so that `cancel` arrives.
//! - **The limits** are constants of this crate and of `eventfull_table_api`, and both sides check them.
//!
//! Feature `std` adds the owned types and the checks. Feature `local` adds `ReaderModule`, the contract as an async trait.
//! Feature `sink` adds `RecordingSink`, which an app implements to take recordings: no part of the wire.
#![cfg_attr(not(feature = "std"), no_std)]

mod answer;
mod breach;
mod check;
#[cfg(feature = "std")]
mod clock;
#[cfg(feature = "std")]
mod flow;
mod info;
mod limits;
#[cfg(feature = "std")]
mod messages;
mod recording;
#[cfg(feature = "std")]
mod recording_check;
mod request;
#[cfg(feature = "sink")]
mod sink;
#[cfg(feature = "std")]
mod turns;

use core::time::Duration;

use eventfull_module_api::Contract;
use eventfull_table_api::{JobError, JobId};
use ww_api::prelude::*;

pub use answer::{Ask, Axis, AxisPlaces, Extent, Found, Guess, LeftOut, Next, Part, PartShape, Quantity, Recognised, Rest, Step, Sure};
#[cfg(feature = "std")]
pub use answer::{
    AxisOwned, AxisPlacesOwned, FoundOwned, GuessOwned, LeftOutOwned, NextOwned, PartOwned, PartShapeOwned, QuantityOwned, RecognisedOwned,
    RestOwned, StepOwned,
};
pub use breach::{FeedBreach, ReadBreach, TrackBreach};
#[cfg(feature = "std")]
pub use clock::defined_clock;
pub use info::{ReaderInfo, Readers, Signature};
#[cfg(feature = "std")]
pub use info::{ReaderInfoOwned, ReadersOwned, SignatureOwned};
pub use limits::{
    ABOUT_BYTES_MAX, ASK_BYTES_MAX, ASK_COST_MIN, ASKED_FREE_MAX, AXES_MAX, EXTENSION_MAX, EXTENSIONS_MAX, FILE_NAME_MAX, FRAME_WAIT_MAX,
    HEAD_BYTES_MAX, LEFT_OUT_MAX, PASSES_MAX, PLACES_MAX, RECORDINGS_MAX, ROOM_FRAMES_MAX, SIGNAL_TEXT_MAX, SIGNATURE_BYTES_MAX,
    SIGNATURES_MAX,
};
#[cfg(feature = "local")]
pub use local::{ReaderModule, ReaderModuleDyn};
pub use recording::{Amount, DateTime, FoundClock, FoundTrack, Recording, Short, Start, Wanted, WantedRecording};
#[cfg(feature = "std")]
pub use recording::{FoundClockOwned, FoundTrackOwned, RecordingOwned, StartOwned, WantedOwned, WantedRecordingOwned};
pub use request::{FileHead, FileInfo, Request};
#[cfg(feature = "std")]
pub use request::{FileHeadOwned, FileInfoOwned, RequestOwned};
#[cfg(feature = "sink")]
pub use sink::{BeginError, JobEnd, NoRecordings, NoWriter, RecordingSink};
#[cfg(feature = "std")]
pub use turns::JobCheck;

/// The wire version of the contract, from `Cargo.toml`.
pub const VERSION: ww_version::WireVersion = ww_api::wire_version!();

/// How a host treats a reader module: 10 s per call, no safe stop, no devices, the credit of the feed.
pub const CONTRACT: Contract =
    Contract::new("eventfull_reader_api", VERSION, Duration::from_secs(10)).with_credit(eventfull_feed_api::INPUT_CREDIT);

/// Reads the files of other programs.
#[ww_api_root]
pub trait ReaderModuleApi {
    /// What the module says about itself. Its readers are in there too, see [Readers::of].
    ww_impl!(module: eventfull_module_api::ModuleApi);
    /// The samples and items of a recording, between `Next::Open` and its end. The attach names no inputs.
    ww_impl!(feed: eventfull_feed_api::FeedApi);
    /// Which of its readers know this file. Starts nothing.
    #[effect(read)]
    fn recognise(head: FileHead<'i>) -> Result<Recognised<'i>, JobError<'i>>;
    /// Starts to read a file. A call of `take` follows.
    #[effect(edit)]
    fn begin(request: Request<'i>) -> Result<JobId, JobError<'i>>;
    /// Lets the module go on, after `begin`, `Next::Take`, `Next::Open` and `Next::Room`.
    #[effect(edit)]
    fn take(job: JobId) -> Result<Step<'i>, JobError<'i>>;
    /// Gives the bytes that `Next::Give` asked for, all of them.
    #[effect(edit)]
    fn give(job: JobId, bytes: RefVec<'i, u8>) -> Result<Step<'i>, JobError<'i>>;
    /// Asks for rows and tracks of what was found, after `Next::Choose`.
    #[effect(edit)]
    fn read(job: JobId, wanted: Wanted<'i>) -> Result<Step<'i>, JobError<'i>>;
    /// Drops a job at any point. A job that is not there is no error.
    #[effect(edit)]
    fn cancel(job: JobId);
}

/// `ReaderModule`, the contract as an async trait, and `ReaderModuleDyn` for trait objects.
#[cfg(feature = "local")]
mod local {
    wire_weaver::ww_codegen!(crate::ReaderModuleApi, local_trait = "ReaderModule");
}
