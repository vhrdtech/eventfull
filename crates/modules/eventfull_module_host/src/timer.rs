//! The time of the runtime that a link to a module is polled on.

use std::time::Duration;

use eventfull_feed::{Sleeping, Timer};
use tokio::time::{Instant, sleep_until};

/// The time of the tokio runtime that polls the job.
#[derive(Debug, Clone, Copy)]
pub struct TokioTimer {
    started: Instant,
}

impl TokioTimer {
    /// A clock that starts now.
    pub fn start() -> Self {
        Self { started: Instant::now() }
    }
}

impl Timer for TokioTimer {
    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    fn sleep_until(&self, at: Duration) -> Sleeping {
        match self.started.checked_add(at) {
            Some(at) => Box::pin(sleep_until(at)),
            // past what the clock can count
            None => Box::pin(std::future::pending()),
        }
    }
}
