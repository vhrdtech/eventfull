//! The way of what the app opened into a program.

use std::pin::Pin;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_pipeline::Opens as _;
use eventfull_pipeline_api::OpenedPartOwned;
use wire_weaver_client::{CreditConfig, Sink, StreamError};

use crate::openers::{Opening, Shown};

/// The most news handed over at one poll, so that the rest of the job has its turn too.
const NEWS_MAX: u32 = 64;

type Sent = (Box<Sink<OpenedPartOwned>>, Result<(), StreamError>);

/// The stream into the program.
enum Way {
    Free(Box<Sink<OpenedPartOwned>>),
    /// The program has no room for one of them yet
    Busy(Pin<Box<dyn Future<Output = Sent> + Send>>),
    /// The source is over, or its program is
    Gone,
}

/// What is open for the source of a program, and its way there. Dropped, it ends all that is open.
pub(crate) struct Hand {
    opening: Option<Opening>,
    shown: Shown,
    way: Way,
}

impl Hand {
    pub(crate) fn new(opening: Opening, mut sink: Sink<OpenedPartOwned>) -> Self {
        // a job whose output waits long takes nothing for as long; whether its program hangs is asked elsewhere
        sink.set_credit_config(CreditConfig { stall_timeout: None, query_interval: Duration::from_millis(200) });
        Self {
            shown: opening.shown(),
            opening: Some(opening),
            way: Way::Free(Box::new(sink)),
        }
    }

    pub(crate) fn shown(&self) -> &Shown {
        &self.shown
    }

    /// Ends what is open. The rest of it still goes to the program.
    pub(crate) fn stop(&mut self) {
        if let Some(opening) = &mut self.opening {
            opening.stop();
        }
    }

    /// Hands over what there is. It is never over: the feed of the job says when the source is.
    pub(crate) fn poll(&mut self, cx: &mut Context<'_>) {
        for _ in 0..NEWS_MAX {
            if self.poll_one(cx).is_pending() {
                return;
            }
        }
        cx.waker().wake_by_ref();
    }

    fn poll_one(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if let Way::Busy(sending) = &mut self.way {
            let (sink, sent) = ready!(sending.as_mut().poll(cx));
            self.way = if sent.is_ok() { Way::Free(sink) } else { Way::Gone };
        }
        if matches!(self.way, Way::Gone) {
            // nobody takes any more of it
            self.opening = None;
        }
        let Some(opening) = &mut self.opening else { return Poll::Pending };
        let Some(part) = ready!(opening.poll_next(cx)) else {
            return Poll::Pending;
        };
        self.way = match std::mem::replace(&mut self.way, Way::Gone) {
            Way::Free(mut sink) => match sink.try_send_owned(&part) {
                Ok(true) => Way::Free(sink),
                Ok(false) => Way::Busy(Box::pin(async move {
                    let sent = sink.send_owned(part).await;
                    (sink, sent)
                })),
                Err(_) => Way::Gone,
            },
            other => other,
        };
        Poll::Ready(())
    }
}
