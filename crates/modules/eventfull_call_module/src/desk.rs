//! The reports of a call, and whether one still runs.

use core::future::poll_fn;
use core::task::{Poll, Waker};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use eventfull_module_api::{REPORT_MAX, ReportOwned};
use eventfull_module_kit::share;
use wire_weaver::call::ItemStream;

/// The end of the app that a call has: it hears the reports.
#[derive(Debug, Clone)]
pub struct Desk {
    calls: Arc<Calls>,
    /// Gone once the call is answered or dropped.
    runs: Weak<()>,
}

impl Desk {
    /// Says what the call does now, as a few words, and how much of it is done, from 0 to 1 where that is known: `None` or a number.
    ///
    /// Each report gives the call 10 s more, so report where the work got on, once in each step. A report replaces one that was
    /// not sent yet. It rests, so the app can also cancel here: a call that computes for long reports, or waits, several times a second.
    ///
    /// Without a call, such as from a task that outlived it, nothing is said.
    pub async fn report(&self, text: impl Into<String>, done: impl Into<Option<f64>>) {
        if self.runs.strong_count() == 0 {
            return;
        }
        let mut text = text.into();
        text.truncate(text.floor_char_boundary(REPORT_MAX));
        self.calls.keep(ReportOwned { text, done: done.into().map(share) });
        // the server sends what its streams gave before it looks at the call again
        futures_lite::future::yield_now().await;
    }
}

/// The calls of a module that run, and their newest report.
#[derive(Debug, Default)]
pub(crate) struct Calls(Mutex<State>);

#[derive(Debug, Default)]
struct State {
    /// The calls that run.
    running: usize,
    /// How many reports there were.
    count: u64,
    /// The newest report, until no call runs.
    newest: Option<ReportOwned>,
    /// Who waits for a report or for the end of the calls.
    waiting: Vec<Waker>,
}

impl State {
    /// Wakes `waker` at the next change.
    fn wait(&mut self, waker: &Waker) {
        if !self.waiting.iter().any(|known| known.will_wake(waker)) {
            self.waiting.push(waker.clone());
        }
    }
}

impl Calls {
    fn state(&self) -> MutexGuard<'_, State> {
        // each change is whole before anything can panic
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Changes the state, then wakes all who wait.
    fn change(&self, change: impl FnOnce(&mut State)) {
        let waiting = {
            let mut state = self.state();
            change(&mut state);
            core::mem::take(&mut state.waiting)
        };
        for waker in waiting {
            waker.wake();
        }
    }

    fn keep(&self, report: ReportOwned) {
        self.change(|state| {
            state.count += 1;
            state.newest = Some(report);
        });
    }

    /// A call that begins now, and its desk. It runs until the first is dropped.
    pub(crate) fn begin(self: &Arc<Self>) -> (Running, Desk) {
        self.change(|state| state.running += 1);
        let runs = Arc::new(());
        let desk = Desk { calls: Arc::clone(self), runs: Arc::downgrade(&runs) };
        (Running { calls: Arc::clone(self), _runs: runs }, desk)
    }

    /// Waits until no call runs.
    pub(crate) async fn settled(&self) {
        poll_fn(|cx| {
            let mut state = self.state();
            if state.running == 0 {
                return Poll::Ready(());
            }
            state.wait(cx.waker());
            Poll::Pending
        })
        .await;
    }

    /// The reports from now on. A listener that is slow gets the newest only.
    pub(crate) fn reports(self: &Arc<Self>) -> ItemStream<ReportOwned> {
        let calls = Arc::clone(self);
        let mut seen = calls.state().count;
        Box::pin(futures_lite::stream::poll_fn(move |cx| {
            let mut state = calls.state();
            if state.count != seen {
                seen = state.count;
                if let Some(report) = &state.newest {
                    return Poll::Ready(Some(Ok(report.clone())));
                }
            }
            state.wait(cx.waker());
            Poll::Pending
        }))
    }
}

/// A call that runs. Dropped with it, answered or not.
#[derive(Debug)]
pub(crate) struct Running {
    calls: Arc<Calls>,
    _runs: Arc<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.calls.change(|state| {
            state.running = state.running.saturating_sub(1);
            if state.running == 0 {
                // it would show at the next call
                state.newest = None;
            }
        });
    }
}
