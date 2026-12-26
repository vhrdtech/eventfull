//! Whether a program lives, by what it tells.

use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_feed_api::Position;
use eventfull_pipeline_api::{PipelineModule, StatusOwned};
use eventfull_pipeline_client::PipelineProgram;
use exact_units::Micros;
use futures_lite::Stream;
use wire_weaver::CallContext;
use wire_weaver::call::{BoxFuture, Error, ItemStream};

/// The most statuses taken at one poll: the last one counts.
const STATUSES_MAX: usize = 16;

/// What a program tells of its job.
enum Statuses {
    Asked(BoxFuture<'static, Result<ItemStream<StatusOwned>, Error>>),
    Open(ItemStream<StatusOwned>),
    /// It ended or failed: asked for again only to know whether the program lives
    Gone,
}

/// The statuses of a program, and its hangs: a batch that takes longer than the patience, or no word for that long.
///
/// A program without work says nothing by itself, so after half of the patience it is asked.
pub struct Pulse {
    program: Arc<PipelineProgram>,
    patience: Option<Duration>,
    statuses: Statuses,
    /// When it said something last
    heard: Duration,
    /// When it was asked whether it lives, since then
    asked: Option<Duration>,
    batch: Option<Batch>,
}

/// A batch at work.
struct Batch {
    since: Duration,
    working: Micros<u64>,
    done: Vec<Position>,
}

fn ask(program: &Arc<PipelineProgram>) -> Statuses {
    let program = Arc::clone(program);
    Statuses::Asked(Box::pin(async move { program.status(&CallContext::local()).await }))
}

impl Pulse {
    pub fn new(program: &Arc<PipelineProgram>, patience: Option<Duration>, now: Duration) -> Self {
        Self {
            program: Arc::clone(program),
            patience,
            statuses: ask(program),
            heard: now,
            asked: None,
            batch: None,
        }
    }

    /// The newest status since the last call. The task is woken for the next one.
    pub fn poll(&mut self, cx: &mut Context<'_>, now: Duration) -> Option<StatusOwned> {
        let mut newest = None;
        for _ in 0..STATUSES_MAX {
            match &mut self.statuses {
                Statuses::Asked(asked) => match asked.as_mut().poll(cx) {
                    Poll::Ready(Ok(open)) => self.statuses = Statuses::Open(open),
                    Poll::Ready(Err(_)) => self.statuses = Statuses::Gone,
                    Poll::Pending => return newest,
                },
                Statuses::Open(open) => match open.as_mut().poll_next(cx) {
                    Poll::Ready(Some(Ok(status))) => {
                        self.hear(now, &status);
                        newest = Some(status);
                    }
                    Poll::Ready(Some(Err(_)) | None) => self.statuses = Statuses::Gone,
                    Poll::Pending => return newest,
                },
                Statuses::Gone => return newest,
            }
        }
        cx.waker().wake_by_ref();
        newest
    }

    fn hear(&mut self, now: Duration, status: &StatusOwned) {
        self.heard = now;
        self.asked = None;
        let Some(working) = status.working else {
            self.batch = None;
            return;
        };
        let since = match &self.batch {
            Some(batch) if batch.working <= working && batch.done == status.done => batch.since,
            _ => now,
        };
        self.batch = Some(Batch { since, working, done: status.done.clone() });
    }

    /// Why the program counts as hung at the time `now`. Asks it for a word where it was silent for long.
    pub fn hangs(&mut self, now: Duration) -> Option<String> {
        let patience = self.patience?;
        if self.batch.as_ref().is_some_and(|batch| now >= batch.since.saturating_add(patience)) {
            return Some(format!("one batch took longer than {} s", patience.as_secs_f64()));
        }
        let half = patience / 2;
        match self.asked {
            Some(asked) if now >= asked.saturating_add(half) => Some(format!("the program said nothing for {} s", patience.as_secs_f64())),
            None if now >= self.heard.saturating_add(half) => {
                self.asked = Some(now);
                self.statuses = ask(&self.program);
                None
            }
            _ => None,
        }
    }

    /// When to look at [hangs](Self::hangs) again.
    pub fn wake_at(&self) -> Option<Duration> {
        let patience = self.patience?;
        let silent = self.asked.unwrap_or(self.heard).saturating_add(patience / 2);
        let batch = self.batch.as_ref().map(|batch| batch.since.saturating_add(patience));
        Some(batch.map_or(silent, |batch| batch.min(silent)))
    }
}
