//! A job on a thread that has other things to do, such as that of a page.

use std::fmt;
use std::future::poll_fn;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

/// A turn that leaves a page its frames: 4 ms of the 16 ms between two of them.
pub const TURN: Duration = Duration::from_millis(4);

/// How far the turn under way is.
#[derive(Debug, Clone, Copy)]
enum Now {
    /// The thread was given back, or is to be before anything is done.
    Between { is_given_back: bool },
    /// It began at a time, and something was done in it or not.
    Under { since: Duration, did: bool },
}

/// The clock of the turns and how long one is.
struct Clock {
    now: Box<dyn Fn() -> Duration + Send + Sync>,
    time: Duration,
    /// Held for one look, never while anything else runs
    turn: Mutex<Now>,
}

/// Gives the thread back between two steps of a job, once its turn is over. Without a clock it never does.
///
/// A step is what cannot be cut: a call of the module, a piece of a recording written, a call of the app's sink. The job,
/// the host's end of the feed and the writer on the same thread share one.
#[derive(Clone, Default)]
pub(crate) struct Turns(Option<Arc<Clock>>);

impl fmt::Debug for Turns {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Turns").field(&self.0.as_ref().map(|clock| clock.time)).finish()
    }
}

impl Clock {
    fn change<T>(&self, change: impl FnOnce(&mut Now) -> T) -> T {
        change(&mut self.turn.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn is_over(&self, turn: Now) -> bool {
        match turn {
            Now::Between { is_given_back } => !is_given_back,
            Now::Under { since, did } => did && (self.now)().saturating_sub(since) >= self.time,
        }
    }
}

impl Turns {
    /// Turns of about `time` by the clock `now`. What was done before the first one is not known, so it begins with a rest.
    pub fn new(now: impl Fn() -> Duration + Send + Sync + 'static, time: Duration) -> Self {
        let turn = Mutex::new(Now::Between { is_given_back: false });
        Self(Some(Arc::new(Clock { now: Box::new(now), time, turn })))
    }

    /// Whether nothing more may be done in this turn. [poll_rest](Self::poll_rest) then ends it.
    pub fn is_over(&self) -> bool {
        self.0.as_ref().is_some_and(|clock| clock.is_over(clock.change(|turn| *turn)))
    }

    /// Before a step. A turn that is over is pending once, with its task woken; the next poll begins another one.
    pub fn poll_rest(&self, cx: &mut Context<'_>) -> Poll<()> {
        let Some(clock) = &self.0 else {
            return Poll::Ready(());
        };
        let is_over = self.is_over();
        clock.change(|turn| {
            if is_over {
                *turn = Now::Between { is_given_back: true };
            } else if let Now::Between { .. } = *turn {
                *turn = Now::Under { since: (clock.now)(), did: false };
            }
        });
        if is_over {
            cx.waker().wake_by_ref();
            return Poll::Pending;
        }
        Poll::Ready(())
    }

    /// A step is done: each turn has at least one, however short its time.
    pub fn did(&self) {
        if let Some(clock) = &self.0 {
            clock.change(|turn| {
                if let Now::Under { did, .. } = turn {
                    *did = true;
                }
            });
        }
    }

    /// Rests if the turn is over, and counts the step that follows.
    pub async fn step(&self) {
        poll_fn(|cx| self.poll_rest(cx)).await;
        self.did();
    }
}
