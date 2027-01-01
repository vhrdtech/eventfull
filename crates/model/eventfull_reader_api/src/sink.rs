//! Where the recordings of a file go, on the app's side.
//!
//! It is here, below both, so that a store can offer a sink without knowing the host, and the host needs no store.

use std::convert::Infallible;
use std::error::Error;
use std::fmt;
use std::task::{Context, Poll};

use eventfull_feed::{EventRef, FeedSample, LevelsBatch, RunsError, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Late, RunId};
use eventfull_time::Tick;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackNum};

use crate::{RecordingOwned, RestOwned};

/// Where the recordings of a file go. The app decides the run's record, its clock and its place on a track.
///
/// One job calls, in this order:
///
/// 1. [begin](Self::begin) and [end](Self::end) for each recording, one after the other. A recording that was not begun
///    is not ended.
/// 2. [close](Self::close), once and last, however the job ended.
///
/// These three are called on the thread that polls the job, and what they take counts against no module. The writer may
/// work on another thread, or on the same one between two calls of the module, where there is no other.
pub trait RecordingSink {
    /// Writes the tracks of a recording.
    type Writer: WriteItems<Error: Error + Send + Sync + 'static> + Send + 'static;

    /// Begins a run for the `tracks` of `recording` that were asked for.
    ///
    /// # Errors
    ///
    /// The app does not want it, or no run can begin. Either ends the job.
    fn begin(&mut self, recording: &RecordingOwned, tracks: &[TrackNum]) -> Result<(RunId, Self::Writer), BeginError>;

    /// One recording is over, and `how`. It is not shown yet, also where it finished: a later one may still fail.
    ///
    /// Not called for a writer that was lost with its thread.
    ///
    /// # Errors
    ///
    /// The end of the run cannot be written. It ends the job.
    fn end(&mut self, writer: Self::Writer, how: &HowOwned) -> Result<(), RunsError>;

    /// The whole job is over. Only now is what came shown, or taken back whole.
    ///
    /// # Errors
    ///
    /// The change cannot be written. A job that was done then fails.
    fn close(&mut self, over: JobEnd<'_>) -> Result<(), RunsError>;
}

/// Why a recording does not begin.
#[derive(Debug)]
pub enum BeginError {
    /// The app does not take it, such as for want of room: a sentence for the person.
    Refused {
        /// The sentence.
        reason: String,
    },
    /// It cannot begin.
    Failed(RunsError),
}

impl fmt::Display for BeginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused { reason } => f.write_str(reason),
            Self::Failed(_) => f.write_str("no run can begin for the recording"),
        }
    }
}

impl Error for BeginError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Refused { .. } => None,
            Self::Failed(e) => Some(e),
        }
    }
}

impl From<RunsError> for BeginError {
    fn from(error: RunsError) -> Self {
        Self::Failed(error)
    }
}

/// How a job ended. The [Display](fmt::Display) of an error in it is the sentence for the person.
#[derive(Debug, Clone, Copy)]
pub enum JobEnd<'a> {
    /// All of it came.
    Done(&'a RestOwned),
    /// The person stopped it.
    Cancelled,
    /// [begin](RecordingSink::begin) refused a recording, with this sentence.
    Refused(&'a str),
    /// The module is at fault: it broke the contract, or did not answer.
    Faulty(&'a (dyn Error + Send + Sync + 'static)),
    /// The file is unfit, or the app could not read it or store what came.
    Failed(&'a (dyn Error + Send + Sync + 'static)),
}

impl JobEnd<'_> {
    /// Whether all of it came, so that it may be shown.
    pub const fn is_done(&self) -> bool {
        matches!(self, Self::Done(_))
    }
}

/// The sink of an app that asks for tables only.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoRecordings;

impl RecordingSink for NoRecordings {
    type Writer = NoWriter;

    fn begin(&mut self, _: &RecordingOwned, _: &[TrackNum]) -> Result<(RunId, NoWriter), BeginError> {
        Err(BeginError::Refused { reason: "This app takes no recordings.".to_owned() })
    }

    fn end(&mut self, writer: NoWriter, _: &HowOwned) -> Result<(), RunsError> {
        match writer.0 {}
    }

    fn close(&mut self, _: JobEnd<'_>) -> Result<(), RunsError> {
        Ok(())
    }
}

/// The writer of [NoRecordings]: there is none.
#[derive(Debug)]
pub struct NoWriter(Infallible);

impl WriteItems for NoWriter {
    type Error = Infallible;

    fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
        match self.0 {}
    }

    fn define(&mut self, _: &DescribeOwned) -> Result<(), Infallible> {
        match self.0 {}
    }

    fn restart(&mut self, _: TrackNum) -> Result<(), Infallible> {
        match self.0 {}
    }

    fn begin_track(&mut self, _: TrackNum, _: ItemNum) -> Result<ItemNum, Infallible> {
        match self.0 {}
    }

    fn push(&mut self, _: TrackNum, _: EventRef<'_>) -> Result<(), Infallible> {
        match self.0 {}
    }

    fn start_samples(&mut self, _: TrackNum, _: SeriesGrid) -> Result<(), Infallible> {
        match self.0 {}
    }

    fn push_flagged<T: FeedSample>(&mut self, _: TrackNum, _: &[T], _: u32) -> Result<(), Infallible> {
        match self.0 {}
    }

    fn push_levels(&mut self, _: &LevelsBatch) -> Result<(), Infallible> {
        match self.0 {}
    }

    fn gap(&mut self, _: Gap) -> Result<(), Infallible> {
        match self.0 {}
    }

    fn mark(&mut self, _: TrackNum, _: Tick) -> Result<(), Infallible> {
        match self.0 {}
    }

    fn late(&mut self, _: Late) -> Result<(), Infallible> {
        match self.0 {}
    }

    fn end(&mut self, _: TrackNum, _: &HowOwned) -> Result<(), Infallible> {
        match self.0 {}
    }
}
