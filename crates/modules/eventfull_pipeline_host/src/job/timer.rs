//! The time a job goes by.

use std::error::Error;
use std::fmt;
use std::future::poll_fn;
use std::pin::pin;
use std::sync::Arc;
use std::task::Poll;
use std::time::Duration;

use eventfull_feed::{Alarm, Timer};

use crate::HostError;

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
    use std::task::{Context, Waker};

    use eventfull_feed::Sleeping;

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
