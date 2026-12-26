//! Where the items of a job lie, and where its output goes.

use std::error::Error;
use std::fmt;

use eventfull_feed_api::{HowOwned, Input, RunId};
use ww_tape::{ClockDefOwned, TrackDefOwned};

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
