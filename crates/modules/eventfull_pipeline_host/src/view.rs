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
    /// The share of the recorded inputs that is worked off; None while one is live.
    pub done: Option<Permille<u16>>,
    /// How often it was started again.
    pub restarts: u32,
    /// Why it was started again last: a sentence for the person.
    pub last_fault: Option<String>,
    /// The run that comes out now.
    pub run: Option<RunId>,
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
