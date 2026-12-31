//! What an app shows of a job.

use std::time::Duration;

use eventfull_feed_api::{HowOwned, RunId};
use eventfull_pipeline_api::StatusOwned;
use exact_units::Permille;

/// How a job goes, over all its starts.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    /// What it does now.
    pub state: State,
    /// What the pipeline said last: positions, refused items, its share of time, its last error.
    pub status: StatusOwned,
    /// How far it is behind the newest item of its inputs; None where that is not known.
    pub behind: Option<Duration>,
    /// How much of the recorded inputs is worked off: all of it once the job finished. None before, and where one is live.
    pub done: Option<Permille<u16>>,
    /// How often it was started again.
    pub restarts: u32,
    /// Why it was started again last, or what else went wrong beside its work: a sentence for the person.
    pub last_fault: Option<String>,
    /// The runs that came out, oldest first; the last one is written now. A job that goes on after its program died has
    /// several, and no item is in two of them.
    pub runs: Vec<RunId>,
    /// Whether it is a source: it reads what comes once, so nothing takes the place of its runs.
    pub is_source: bool,
    /// What is open for a source, so that a person sees what is read while it runs.
    #[cfg(feature = "program")]
    pub opened: Vec<crate::OpenView>,
}

/// What a job does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Its program starts.
    Starts,
    /// It works, or waits for items.
    Runs,
    /// It is over, and how.
    Over(HowOwned),
}
