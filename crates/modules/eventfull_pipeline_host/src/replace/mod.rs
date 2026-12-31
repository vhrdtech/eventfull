//! A job that is replaced: a module rebuilt, a setting or a script changed (MOD-20).

mod change;
mod handle;
mod written;

use std::error::Error;
use std::future::poll_fn;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_feed::Runs;
use eventfull_feed_api::{HowOwned, RunId};
use eventfull_module_host::TokioTimer;
use exact_units::Bytes;

use crate::job::{Ended, Job, JobHandle, Programs, Sleeping, Timer};
use crate::{HostError, Policy};
use change::{Checked, check};
use handle::{News, Shared};
use written::{Counting, Written};

pub use change::Change;
pub use handle::{ReplacingHandle, ReplacingView, TooLate, Waits};

/// How long a change waits for the next one, so that typing gives one run.
pub const CHANGE_WAIT: Duration = Duration::from_millis(300);

/// A change waits for the next one only while the job before it has written less than this.
pub const WRITTEN_SMALL_MAX: Bytes<u64> = Bytes::new(1 << 20);

/// The jobs of one attachment, one after the other: each change is a new job that makes the result again.
///
/// - A change begins once its module took the tracks and settings. One that is refused, or whose file is not allowed,
///   changes nothing: the job at work goes on, and [ReplacingView::refused] says why.
/// - The job at work is stopped before the next one begins, so there is never more than one.
/// - A change that comes while the one before it waits for that stop takes its place once its own module took it. One that
///   is refused leaves the place to the one before.
/// - An old result stands until the new one is whole, and is replaced in one call of [Runs::replace]. A new one that does
///   not become whole is taken back, and the old one stands on. So does one that the runs refuse to put in its place.
/// - Nothing takes the place of what a source read, as it cannot be read again: a change is a new run from then on, and all
///   runs before stand beside it.
/// - Where nothing older stands, what the first job wrote does, whole or not.
/// - A result has several runs where its job went on in a new one after its program died. They stand and are replaced
///   together. A run that broke and was made again is no part of it, and is taken back.
/// - Changes that follow each other within [CHANGE_WAIT] give one job.
/// - A change is looked at between two batches of a linked pipeline. One batch that never ends holds it off for ever:
///   [ReplacingHandle::stop] still ends that, from another thread. A program never holds a change off.
///
/// Dropped before its end, its job ends as a dropped [Job] does.
pub struct Replacing<R: Runs, P: Programs> {
    shared: Arc<Shared<R, P>>,
    policy: Policy,
    timer: Arc<dyn Timer>,
    /// The runs that count, oldest first
    stands: Vec<RunId>,
    /// What the job wrote that ended last; None before one did
    written: Option<Written>,
    /// How the last job ended, or why there was none
    last: Option<Result<Ended, HostError>>,
    /// A job began
    is_begun: bool,
}

impl<R: Runs, P: Programs> Replacing<R, P> {
    /// Begins with the job `first`, beside the runs `old` of the result that stands already; none where there is no
    /// result.
    pub fn new(old: Vec<RunId>, first: Change<R, P>, policy: Policy) -> (Self, ReplacingHandle<R, P>) {
        let shared = Arc::new(Shared::new(old.clone(), first));
        let handle = ReplacingHandle(Arc::clone(&shared));
        let replacing = Self {
            shared,
            policy,
            timer: Arc::new(TokioTimer::start()),
            stands: old,
            written: None,
            last: None,
            is_begun: false,
        };
        (replacing, handle)
    }

    /// The same by the clock `timer`, and its jobs by it too.
    #[must_use]
    pub fn with_timer(mut self, timer: Arc<dyn Timer>) -> Self {
        self.timer = timer;
        self
    }

    /// Runs the jobs until one is over and no change waits. Gives the runs that stand then, and how the last job ended:
    /// after one that failed, they are the old ones.
    ///
    /// # Errors
    ///
    /// The first change was refused, the last job did not run, or the runs refused its result.
    /// [stands](ReplacingView::stands) says what counts then.
    ///
    /// # Panics
    ///
    /// Outside a tokio runtime with its time on, unless it has another [timer](Self::with_timer) and linked pipelines only.
    pub async fn run(mut self) -> Result<Ended, HostError> {
        let mut works = Works { job: None, next: None, ready: None };
        loop {
            self.shared.show(&self.stands, works.waits());
            let event = poll_fn(|cx| works.poll(&self.shared, cx)).await;
            match self.take_in(&mut works, event) {
                Act::Wait => {}
                Act::Check(change) => {
                    let checks = check(change, Arc::clone(&self.timer), self.policy.patience);
                    works.next = Some(Next::Checks(Box::pin(checks)));
                }
                Act::Begin(checked) => {
                    let left = self.take_left_over(&checked.runs);
                    match left.and_then(|()| begin(checked, &self.policy, Arc::clone(&self.timer))) {
                        Ok(job) => {
                            self.shared.show_job(job.handle.clone());
                            works.job = Some(job);
                        }
                        // a change that came meanwhile may still go on
                        Err(error) => self.last = Some(Err(error)),
                    }
                }
            }
            // nothing goes on any more: it is over, unless a change came just now
            if works.is_idle() && self.shared.close() {
                self.shared.show(&self.stands, None);
                let stopped = Ended { runs: self.stands.clone(), how: HowOwned::Cancelled };
                return self.last.take().unwrap_or(Ok(stopped));
            }
        }
    }

    /// What follows from `event`.
    fn take_in<J, C>(&mut self, works: &mut Works<J, C, R, P>, event: Event<J, R, P>) -> Act<R, P> {
        match event {
            Event::News(News::Stop) => {
                works.next = None;
                works.ready = None;
                if let Some(job) = &works.job {
                    job.handle.stop();
                }
            }
            Event::News(News::Change(change)) => {
                self.shared.show_refused(None);
                if self.begins_at_once(works) {
                    return Act::Check(change);
                }
                works.next = Some(Next::Waits {
                    wait: self.timer.sleep_until(self.timer.now().saturating_add(CHANGE_WAIT)),
                    change,
                });
            }
            Event::Waited(change) => return Act::Check(change),
            Event::Checked(Ok(checked)) => {
                if let Some(job) = &works.job {
                    job.handle.stop();
                }
                // in the place of one that did not begin yet
                works.ready = Some(checked);
            }
            Event::Checked(Err(error)) => {
                self.shared.show_refused(Some(sentence(&error)));
                if works.is_idle() && self.last.is_none() {
                    self.last = Some(Err(error));
                }
            }
            Event::Ready(checked) => return Act::Begin(checked),
            Event::Over(job, ended) => self.settle(&job, ended),
        }
        Act::Wait
    }

    /// Whether a change begins without a wait for the next one: the first of all, or after a job that wrote much.
    fn begins_at_once<J, C>(&self, works: &Works<J, C, R, P>) -> bool {
        if works.ready.is_some() {
            return false;
        }
        if let Some(job) = &works.job {
            return job.runs.written.get() >= WRITTEN_SMALL_MAX;
        }
        match &self.written {
            Some(written) => works.next.is_none() && written.get() >= WRITTEN_SMALL_MAX,
            // how much an older result holds is not known
            None => works.next.is_none() && self.stands.is_empty(),
        }
    }

    /// Puts the output of `job`, which is over, in the place of the one that stands, or takes it back.
    fn settle<J>(&mut self, job: &Running<J, R>, ended: Result<Ended, HostError>) {
        self.written = Some(job.runs.written.clone());
        let (runs, is_whole) = match &ended {
            Ok(ended) => (ended.runs.clone(), ended.how == HowOwned::Finished),
            Err(_) => (job.handle.view().runs, false),
        };
        // such as one that broke and was made again, or that began for a job which then did not
        let rest: Vec<RunId> = job.runs.made().into_iter().filter(|run| !runs.contains(run)).collect();
        let changed = if job.handle.view().is_source {
            // what it read cannot be read again: the runs before it stay in view, and its own stand beside them
            self.stands.extend(runs);
            Ok(())
        } else if self.stands.is_empty() {
            self.stands = runs;
            Ok(())
        } else if is_whole && !runs.is_empty() {
            self.replace(&job.runs, runs)
        } else {
            take_back(&job.runs, &runs)
        };
        let changed = changed.and(take_back(&job.runs, &rest));
        self.last = Some(match (ended, changed) {
            (Ok(ended), Ok(())) => Ok(Ended { runs: self.stands.clone(), how: ended.how }),
            // of a job that did not run, its own error is the one to tell
            (Err(error), _) | (Ok(_), Err(error)) => Err(error),
        });
    }

    /// The runs `new` take the place of those that stand.
    fn replace(&mut self, runs: &Counting<R>, new: Vec<RunId>) -> Result<(), HostError> {
        if let Err(error) = runs.replace(&self.stands, &new) {
            // both would count
            drop(take_back(runs, &new));
            return Err(error.into());
        }
        self.stands = new;
        Ok(())
    }

    /// Takes back what an earlier start of the app left without an end, before the first job.
    fn take_left_over(&mut self, runs: &R) -> Result<(), HostError> {
        if std::mem::replace(&mut self.is_begun, true) {
            return Ok(());
        }
        for run in runs.left_over()? {
            if !self.stands.contains(&run) {
                // one that the runs keep, such as one that a person named, stays in view and holds no job back; the next
                // start of the app finds it again
                drop(runs.take_back(run));
            }
        }
        Ok(())
    }
}

impl<R: Runs, P: Programs> Drop for Replacing<R, P> {
    /// A change that comes later is told so.
    fn drop(&mut self) {
        self.shared.end();
    }
}

/// Takes all of `gone` back, also where one of them fails. The first error is the one to tell.
fn take_back<R: Runs>(runs: &Counting<R>, gone: &[RunId]) -> Result<(), HostError> {
    let mut all = Ok(());
    for run in gone {
        let taken = runs.take_back(*run).map_err(HostError::from);
        all = all.and(taken);
    }
    all
}

/// Begins the job of `checked`.
fn begin<R: Runs, P: Programs>(
    checked: Checked<R, P>,
    policy: &Policy,
    timer: Arc<dyn Timer>,
) -> Result<Running<impl Future<Output = Result<Ended, HostError>> + use<R, P>, R>, HostError> {
    let Checked { place, request, runs, openers } = checked;
    let runs = Counting::new(runs);
    let (job, handle) = Job::new(place, request, runs.after(&[])?, policy.clone());
    let job = job.with_timer(timer).with_openers(openers);
    Ok(Running { future: Box::pin(job.run()), handle, runs })
}

/// A job at work.
struct Running<J, R> {
    future: Pin<Box<J>>,
    handle: JobHandle,
    /// To change its output once it is over
    runs: Counting<R>,
}

/// All that goes on at once: `J` is the work of a job, `C` the check of a change.
struct Works<J, C, R, P> {
    job: Option<Running<J, R>>,
    /// The newest change
    next: Option<Next<C, R, P>>,
    /// A change that was checked and begins once the job is over, which was told to stop, and no newer change is on its way
    ready: Option<Checked<R, P>>,
}

/// A change on its way.
enum Next<C, R, P> {
    Waits { wait: Sleeping, change: Change<R, P> },
    Checks(Pin<Box<C>>),
}

/// What happened.
enum Event<J, R, P> {
    News(News<R, P>),
    Waited(Change<R, P>),
    Checked(Result<Checked<R, P>, HostError>),
    /// A checked change may begin
    Ready(Checked<R, P>),
    Over(Running<J, R>, Result<Ended, HostError>),
}

/// What is to be done.
#[expect(clippy::large_enum_variant, reason = "one at a time, handed on at once")]
enum Act<R, P> {
    Wait,
    Check(Change<R, P>),
    Begin(Checked<R, P>),
}

impl<J, C, R, P> Works<J, C, R, P> {
    /// Whether nothing goes on and nothing waits.
    fn is_idle(&self) -> bool {
        self.job.is_none() && self.next.is_none() && self.ready.is_none()
    }

    /// What the newest change waits for.
    fn waits(&self) -> Option<Waits> {
        match &self.next {
            Some(Next::Waits { .. }) => Some(Waits::More),
            Some(Next::Checks(_)) => Some(Waits::Check),
            None => self.ready.is_some().then_some(Waits::Stop),
        }
    }
}

impl<J, C, R, P> Works<J, C, R, P>
where
    J: Future<Output = Result<Ended, HostError>>,
    C: Future<Output = Result<Checked<R, P>, HostError>>,
{
    /// The next event. What it ends is no longer here.
    fn poll(&mut self, shared: &Shared<R, P>, cx: &mut Context<'_>) -> Poll<Event<J, R, P>> {
        // first, so a change that is here already goes before the end of the wait
        if let Some(news) = shared.take(cx) {
            return Poll::Ready(Event::News(news));
        }
        if let Some(mut job) = self.job.take() {
            if let Poll::Ready(ended) = job.future.as_mut().poll(cx) {
                return Poll::Ready(Event::Over(job, ended));
            }
            self.job = Some(job);
        }
        match self.next.take() {
            Some(Next::Waits { mut wait, change }) => {
                if wait.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(Event::Waited(change));
                }
                self.next = Some(Next::Waits { wait, change });
            }
            Some(Next::Checks(mut checks)) => {
                if let Poll::Ready(checked) = checks.as_mut().poll(cx) {
                    return Poll::Ready(Event::Checked(checked));
                }
                self.next = Some(Next::Checks(checks));
            }
            None => {
                if self.job.is_none()
                    && let Some(checked) = self.ready.take()
                {
                    return Poll::Ready(Event::Ready(checked));
                }
            }
        }
        Poll::Pending
    }
}

/// `error` and what caused it, for the person. A cause that the text names already is not said again.
fn sentence(error: &HostError) -> String {
    let mut said = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        let text = error.to_string();
        if !said.contains(&text) {
            said.push_str(": ");
            said.push_str(&text);
        }
        cause = error.source();
    }
    said
}
