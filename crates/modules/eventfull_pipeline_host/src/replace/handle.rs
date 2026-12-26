//! What an app does with an attachment while its jobs run.

use std::error::Error;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::{Context, Waker};

use eventfull_feed_api::RunId;
use eventfull_pipeline_api::PipelineErrorOwned;

use super::Change;
use crate::job::JobHandle;
use crate::{HostError, View};

/// Changes and stops the job of a [Replacing](super::Replacing), and says how it goes. Each clone is a handle on the same.
pub struct ReplacingHandle<R, P>(pub(super) Arc<Shared<R, P>>);

impl<R, P> Clone for ReplacingHandle<R, P> {
    fn clone(&self) -> Self {
        Self(Arc::clone(&self.0))
    }
}

impl<R, P> fmt::Debug for ReplacingHandle<R, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReplacingHandle").field("view", &self.view()).finish()
    }
}

/// What an app shows of an attachment whose job may be replaced.
#[derive(Debug, Clone, PartialEq)]
pub struct ReplacingView {
    /// The runs that count, oldest first: an old result until the new one is whole. None while the first one is still
    /// written; several where a job went on in a new run after its program died.
    pub stands: Vec<RunId>,
    /// The job that was started last; None before the first.
    pub job: Option<View>,
    /// What a change waits for; None where there is none.
    pub waits: Option<Waits>,
    /// Why the last change was refused, a sentence for the person. The next change takes it away.
    pub refused: Option<String>,
}

/// What a change waits for before it begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Waits {
    /// More changes, such as the next letter of a script.
    More,
    /// The answer of its module, whether it takes the tracks and settings.
    Check,
    /// The end of the job before it, which was told to stop.
    Stop,
}

/// A change came after the end of its [Replacing](super::Replacing). A new one takes it, beside the run that stands.
pub struct TooLate<R, P>(
    /// The change.
    pub Box<Change<R, P>>,
);

impl<R, P> fmt::Debug for TooLate<R, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("TooLate").field(&self.0).finish()
    }
}

impl<R, P> fmt::Display for TooLate<R, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the job is over already")
    }
}

impl<R, P> Error for TooLate<R, P> {}

impl<R, P> ReplacingHandle<R, P> {
    /// Replaces the job by `change`, in the place of an earlier change that has not begun.
    ///
    /// # Errors
    ///
    /// All is over, or was told to stop.
    pub fn change(&self, change: Change<R, P>) -> Result<(), TooLate<R, P>> {
        let mut state = self.0.lock();
        if state.is_stopped || state.is_over {
            return Err(TooLate(Box::new(change)));
        }
        let earlier = state.change.replace(change);
        let waker = state.waker.take();
        // neither the app's runs nor its waker are touched under the lock
        drop(state);
        drop(earlier);
        waker.into_iter().for_each(Waker::wake);
        Ok(())
    }

    /// Stops the job and drops a change that waits. What was written stays where nothing older stands.
    pub fn stop(&self) {
        let mut state = self.0.lock();
        state.is_stopped = true;
        let (change, job, waker) = (state.change.take(), state.job.clone(), state.waker.take());
        drop(state);
        drop(change);
        if let Some(job) = job {
            job.stop();
        }
        waker.into_iter().for_each(Waker::wake);
    }

    /// Switches an optional output of the job at work. A change brings its own switches.
    ///
    /// # Errors
    ///
    /// No job has begun, or as [JobHandle::switch].
    pub async fn switch(&self, output: u16, on: bool) -> Result<(), HostError> {
        let job = self.0.lock().job.clone();
        match job {
            Some(job) => job.switch(output, on).await,
            None => Err(PipelineErrorOwned::NoJob.into()),
        }
    }

    /// How it goes.
    pub fn view(&self) -> ReplacingView {
        let state = self.0.lock();
        let (stands, job, waits, refused) = (state.stands.clone(), state.job.clone(), state.waits, state.refused.clone());
        drop(state);
        ReplacingView { stands, job: job.map(|job| job.view()), waits, refused }
    }
}

/// What the handles and the work share.
pub(super) struct Shared<R, P>(Mutex<State<R, P>>);

struct State<R, P> {
    /// The newest change that the work has not taken yet: one place, however many come
    change: Option<Change<R, P>>,
    is_stopped: bool,
    /// The work heard of the stop
    is_stop_told: bool,
    is_over: bool,
    waker: Option<Waker>,
    stands: Vec<RunId>,
    job: Option<JobHandle>,
    waits: Option<Waits>,
    refused: Option<String>,
}

/// What a handle said.
pub(super) enum News<R, P> {
    Stop,
    Change(Change<R, P>),
}

impl<R, P> Shared<R, P> {
    pub(super) fn new(stands: Vec<RunId>, first: Change<R, P>) -> Self {
        Self(Mutex::new(State {
            change: Some(first),
            is_stopped: false,
            is_stop_told: false,
            is_over: false,
            waker: None,
            stands,
            job: None,
            waits: None,
            refused: None,
        }))
    }

    /// What a handle said since the last call; the task of `cx` is woken by the next.
    pub(super) fn take(&self, cx: &Context<'_>) -> Option<News<R, P>> {
        let mut state = self.lock();
        state.waker = Some(cx.waker().clone());
        if state.is_stopped && !state.is_stop_told {
            state.is_stop_told = true;
            return Some(News::Stop);
        }
        state.change.take().map(News::Change)
    }

    /// Shows which runs stand and what a change waits for.
    pub(super) fn show(&self, stands: &[RunId], waits: Option<Waits>) {
        let mut state = self.lock();
        state.stands.clear();
        state.stands.extend_from_slice(stands);
        state.waits = waits;
    }

    /// Shows the job that begins.
    pub(super) fn show_job(&self, job: JobHandle) {
        let before = self.lock().job.replace(job);
        drop(before);
    }

    /// Shows why a change was refused.
    pub(super) fn show_refused(&self, why: Option<String>) {
        self.lock().refused = why;
    }

    /// Ends it unless a change waits: whether it is over. No change is lost between the two.
    pub(super) fn close(&self) -> bool {
        let mut state = self.lock();
        state.is_over = state.change.is_none();
        state.is_over
    }

    /// Ends it, whatever waits.
    pub(super) fn end(&self) {
        let mut state = self.lock();
        state.is_over = true;
        state.waits = None;
        let change = state.change.take();
        drop(state);
        drop(change);
    }

    fn lock(&self) -> MutexGuard<'_, State<R, P>> {
        // each change of the state is whole, and no code of an app runs under this lock
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
