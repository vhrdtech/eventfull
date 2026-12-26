//! How an app runs a job, and what it does when that fails.

use std::time::Duration;

/// How a job is run, whatever its pipeline.
///
/// How far a job may be behind a live track is not here: the runs give what is left to read
/// ([Runs::reader](eventfull_feed::Runs::reader)), and leave items out where the person chose to keep up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Policy {
    /// How often it is started again within [restarts_within](Self::restarts_within), after its program died or hung.
    pub restarts_max: u32,
    /// The time in which the restarts are counted.
    pub restarts_within: Duration,
    /// How long one batch may take, and how long a program may say nothing, before it hangs; None for as long as it takes,
    /// as a script of the person may.
    pub patience: Option<Duration>,
    /// What a new start does with a recorded track. A live one always goes on.
    pub recorded: Recorded,
    /// The longest an item waits for others at each side of a program's feed.
    pub delay_max: Duration,
}

/// What a new start does with a recorded track.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Recorded {
    /// It begins again, so the result is as if nothing had happened.
    #[default]
    Again,
    /// It goes on after the last item worked off, and the result has a gap there.
    GoOn,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            restarts_max: 3,
            restarts_within: Duration::from_mins(10),
            patience: Some(Duration::from_secs(30)),
            recorded: Recorded::Again,
            delay_max: Duration::from_millis(20),
        }
    }
}
