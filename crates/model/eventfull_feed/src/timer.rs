//! The time a host of a feed goes by.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

/// A sleep of a [Timer].
pub type Sleeping = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The clock that a host counts its patience by. A test gives one that it moves itself.
pub trait Timer: Send + Sync + 'static {
    /// The time since any fixed moment. It never goes back.
    fn now(&self) -> Duration;

    /// Ready once [now](Self::now) is at `at` or later.
    fn sleep_until(&self, at: Duration) -> Sleeping;
}

/// The first of two times, None for never.
pub fn first_of(a: Option<Duration>, b: Option<Duration>) -> Option<Duration> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// The one sleep of a task that polls: it is set anew only where the time changes.
pub struct Alarm {
    timer: Arc<dyn Timer>,
    set: Option<(Duration, Sleeping)>,
}

impl Alarm {
    /// An alarm that is not set.
    pub fn new(timer: Arc<dyn Timer>) -> Self {
        Self { timer, set: None }
    }

    /// The clock.
    pub fn now(&self) -> Duration {
        self.timer.now()
    }

    /// Ready once it is `at`. Never for None.
    pub fn poll_at(&mut self, cx: &mut Context<'_>, at: Option<Duration>) -> Poll<()> {
        let Some(at) = at else {
            self.set = None;
            return Poll::Pending;
        };
        let (_, sleep) = match &mut self.set {
            Some(set) if set.0 == at => set,
            set => set.insert((at, self.timer.sleep_until(at))),
        };
        ready!(sleep.as_mut().poll(cx));
        self.set = None;
        Poll::Ready(())
    }
}
