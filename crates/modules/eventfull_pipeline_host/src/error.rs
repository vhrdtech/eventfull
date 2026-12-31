//! Why a job cannot go on.

use std::error::Error;
use std::fmt;

use eventfull_feed::RunsError;
use eventfull_pipeline_api::{Breach, PipelineErrorOwned};

/// Why a job did not start, or stopped for another reason than its pipeline.
#[derive(Debug)]
#[non_exhaustive]
pub enum HostError {
    /// The pipeline refuses the job.
    Pipeline(PipelineErrorOwned),
    /// The request does not offer the tracks of the runs.
    Tracks,
    /// The runs cannot be used.
    Runs(RunsError),
    /// An item could not be read or written.
    Items(Box<dyn Error + Send + Sync>),
    /// The module broke the contract.
    Module(Breach),
    /// What the source needs is not opened.
    #[cfg(feature = "program")]
    Open(crate::OpenRefused),
    /// The module's program did not answer, or its feed broke.
    Program(Box<dyn Error + Send + Sync>),
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Pipeline(e) => write!(f, "the pipeline refuses: {e}"),
            Self::Tracks => f.write_str("the request offers other tracks than the runs have"),
            Self::Runs(e) => e.fmt(f),
            Self::Items(_) => f.write_str("the items of the job do not go through"),
            Self::Module(e) => write!(f, "the module broke the contract: {e}"),
            #[cfg(feature = "program")]
            Self::Open(e) => write!(f, "the source does not start: {e}"),
            Self::Program(_) => f.write_str("the program of the module does not work"),
        }
    }
}

impl Error for HostError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Pipeline(e) => Some(e),
            Self::Tracks => None,
            Self::Runs(e) => Some(e),
            Self::Items(e) | Self::Program(e) => Some(e.as_ref()),
            Self::Module(e) => Some(e),
            #[cfg(feature = "program")]
            Self::Open(e) => Some(e),
        }
    }
}

impl From<RunsError> for HostError {
    fn from(error: RunsError) -> Self {
        Self::Runs(error)
    }
}

impl From<PipelineErrorOwned> for HostError {
    fn from(error: PipelineErrorOwned) -> Self {
        Self::Pipeline(error)
    }
}
