//! Where the items of a job lie, and where its output goes.

use std::error::Error;
use std::fmt;

use eventfull_feed_api::{HowOwned, Input, Position, RunId};
use eventfull_time::Tick;
use ww_tape::{ClockDefOwned, TrackDefOwned, TrackNum};

use crate::read::ReadItems;
use crate::source::Source;
use crate::write::WriteItems;

/// The runs of one job: the tracks that go in, and the run that comes out. What runs a job knows no store by it.
///
/// Each call of [source](Self::source), [reader](Self::reader) and [begin](Self::begin) starts anew, for a job that is done
/// again.
pub trait Runs: Send + 'static {
    /// Supplies the inputs to a feed.
    type Source: Source<Error: Error + Send + Sync + 'static> + Send + 'static;
    /// Reads the inputs in this program.
    type Reader: ReadItems<Error: Error + Send + Sync + 'static> + Send + 'static;
    /// Writes the output.
    type Writer: WriteItems<Error: Error + Send + Sync + 'static> + Send + 'static;

    /// The tracks that go in, under the numbers of the feed.
    ///
    /// # Errors
    ///
    /// They cannot be read.
    fn tracks(&self) -> Result<Vec<RunTrack>, RunsError>;

    /// The run and the first item of each of them, in the same order.
    ///
    /// # Errors
    ///
    /// They cannot be read.
    fn inputs(&self) -> Result<Vec<Input>, RunsError>;

    /// Supplies the inputs to a program.
    ///
    /// # Errors
    ///
    /// They cannot be read.
    fn source(&self) -> Result<Self::Source, RunsError>;

    /// Reads the inputs.
    ///
    /// # Errors
    ///
    /// They cannot be read.
    fn reader(&self) -> Result<Self::Reader, RunsError>;

    /// Begins a run for the output.
    ///
    /// # Errors
    ///
    /// No run can begin.
    fn begin(&self) -> Result<(RunId, Self::Writer), RunsError>;

    /// Closes the run of `writer`: whole when the output `Finished`, and else cut short. What was written stays.
    ///
    /// # Errors
    ///
    /// The end of the run cannot be written.
    fn end(&self, writer: Self::Writer, how: &HowOwned) -> Result<(), RunsError>;

    /// The same runs, read from the items at `done` on: a job goes on there after its program died. A track that `done`
    /// does not name begins where it did.
    ///
    /// # Errors
    ///
    /// `done` names a track that does not go in, or another run of it.
    fn after(&self, done: &[Position]) -> Result<Self, RunsError>
    where
        Self: Sized;

    /// The same runs for one job, from its first start to its end: a job takes them once, before it begins. What is made of
    /// them by [after](Self::after) belongs to the same job. By default nothing is kept between its starts.
    ///
    /// # Errors
    ///
    /// They cannot be read.
    fn for_job(&self) -> Result<Self, RunsError>
    where
        Self: Sized,
    {
        self.after(&[])
    }

    /// The job has worked off everything before `done`, and a new start would go on there. It is said some times a second while
    /// the job works. By default nobody waits for it.
    ///
    /// # Errors
    ///
    /// What follows from it cannot be written.
    fn worked(&self, done: &[Position]) -> Result<(), RunsError> {
        let _ = done;
        Ok(())
    }

    /// The job is over and is not started again. It is said once, after each output was ended. By default nobody waits for it.
    ///
    /// # Errors
    ///
    /// What follows from it cannot be written.
    fn over(&self, how: &HowOwned) -> Result<(), RunsError> {
        let _ = how;
        Ok(())
    }

    /// The start of the newest final item of each track, where it is known: what a job is behind. By default none is.
    ///
    /// # Errors
    ///
    /// They cannot be read.
    fn newest(&self) -> Result<Vec<(TrackNum, Tick)>, RunsError> {
        Ok(Vec::new())
    }

    /// The outputs `new` are whole and stand in the place of `old` from now on: all of `old` are hidden and all of `new`
    /// shown, or nothing changes. A job that went on after its program died has several. By default all stay in view.
    ///
    /// # Errors
    ///
    /// The change cannot be written.
    fn replace(&self, old: &[RunId], new: &[RunId]) -> Result<(), RunsError> {
        let _ = (old, new);
        Ok(())
    }

    /// Takes an ended output back that nobody needs, such as a broken one that was made again. By default it stays.
    ///
    /// # Errors
    ///
    /// The change cannot be written.
    fn take_back(&self, run: RunId) -> Result<(), RunsError> {
        let _ = run;
        Ok(())
    }

    /// Outputs of this job that an earlier start of the app left without an end. By default none is known.
    ///
    /// # Errors
    ///
    /// They cannot be read.
    fn left_over(&self) -> Result<Vec<RunId>, RunsError> {
        Ok(Vec::new())
    }
}

/// A track that goes into a job.
#[derive(Debug, Clone, PartialEq)]
pub struct RunTrack {
    /// Its definition, with its number in the feed.
    pub def: TrackDefOwned,
    /// Its clock, with the number the definition names.
    pub clock: ClockDefOwned,
    /// Whether it is still written.
    pub live: bool,
}

/// Why the runs of a job cannot be used.
#[derive(Debug)]
pub struct RunsError(pub Box<dyn Error + Send + Sync>);

impl fmt::Display for RunsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the runs of the job cannot be used")
    }
}

impl Error for RunsError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.0.as_ref())
    }
}
