//! The time a job goes by.

use std::error::Error;
use std::fmt;
use std::future::poll_fn;
use std::pin::{Pin, pin};
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use tokio::time::{Instant, sleep_until};

use crate::HostError;

/// A sleep of a [Timer].
pub type Sleeping = Pin<Box<dyn Future<Output = ()> + Send>>;

/// The clock that a job counts its patience and its restarts by. A test gives one that it moves itself.
pub trait Timer: Send + Sync + 'static {
    /// The time since any fixed moment. It never goes back.
    fn now(&self) -> Duration;

    /// Ready once [now](Self::now) is at `at` or later.
    fn sleep_until(&self, at: Duration) -> Sleeping;
}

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

/// The first of two times.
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

/// A program that did not answer a call in this time. It hangs, so it is not asked to end but killed.
#[derive(Debug)]
pub(crate) struct Unanswered(Duration);

impl fmt::Display for Unanswered {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "it did not answer within {:?}", self.0)
    }
}

impl Error for Unanswered {}

/// What `call` to a program gives, or [HostError::Program] with [Unanswered] after `patience`; None for as long as it takes.
pub(crate) async fn within<T>(
    timer: &Arc<dyn Timer>,
    patience: Option<Duration>,
    call: impl Future<Output = Result<T, HostError>>,
) -> Result<T, HostError> {
    let mut alarm = Alarm::new(Arc::clone(timer));
    let limit = patience.map(|patience| (patience, alarm.now().saturating_add(patience)));
    let mut call = pin!(call);
    poll_fn(|cx| {
        if let Poll::Ready(answer) = call.as_mut().poll(cx) {
            return Poll::Ready(answer);
        }
        let Some((patience, until)) = limit else { return Poll::Pending };
        alarm.poll_at(cx, Some(until)).map(|()| Err(HostError::Program(Box::new(Unanswered(patience)))))
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::PoisonError;
    use std::task::Waker;

    use super::*;

    const PATIENCE: Duration = Duration::from_secs(30);

    /// A clock that is moved by hand, and polled again after it.
    #[derive(Default)]
    struct Hand(Arc<Mutex<Duration>>);

    impl Timer for Hand {
        fn now(&self) -> Duration {
            *self.0.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn sleep_until(&self, at: Duration) -> Sleeping {
            let clock = Self(Arc::clone(&self.0));
            Box::pin(poll_fn(move |_| if clock.now() >= at { Poll::Ready(()) } else { Poll::Pending }))
        }
    }

    #[test]
    fn a_call_without_an_answer_ends_with_the_patience() {
        let time = Arc::new(Mutex::new(Duration::from_secs(5)));
        let timer: Arc<dyn Timer> = Arc::new(Hand(Arc::clone(&time)));
        let set = |to: Duration| *time.lock().unwrap_or_else(PoisonError::into_inner) = to;
        let mut cx = Context::from_waker(Waker::noop());
        let silent = || std::future::pending::<Result<(), HostError>>();

        let mut limited = pin!(within(&timer, Some(PATIENCE), silent()));
        let mut unlimited = pin!(within(&timer, None, silent()));
        assert!(limited.as_mut().poll(&mut cx).is_pending());
        assert!(unlimited.as_mut().poll(&mut cx).is_pending());
        set(Duration::from_secs(34));
        assert!(limited.as_mut().poll(&mut cx).is_pending(), "it counts from the call");
        set(Duration::from_secs(35));
        let Poll::Ready(Err(HostError::Program(error))) = limited.as_mut().poll(&mut cx) else {
            panic!("the patience is over");
        };
        assert!(error.is::<Unanswered>());
        assert_eq!(error.to_string(), "it did not answer within 30s");
        assert!(unlimited.as_mut().poll(&mut cx).is_pending());

        let mut answered = pin!(within(&timer, Some(Duration::ZERO), async { Ok(7) }));
        assert!(matches!(answered.as_mut().poll(&mut cx), Poll::Ready(Ok(7))), "an answer that is there counts");
    }
}
