//! The count of one track behind the Contents section: a [`Job`] and its last report as figures.

use std::sync::Arc;
use std::time::Duration;

use eventfull_core::{RunId, TrackId};
use eventfull_spread::{Job, Report, Target, Wake};
use eventfull_store::Store;
use eventfull_view::inspect::contents::{Figures, ProgressShown, Step, Subject};
use eventfull_view::inspect::type_tree::no_resolve;

/// One track counted, from its start or to its end.
#[derive(Debug)]
pub(super) struct Count {
    run: RunId,
    subject: Subject,
    /// None once it ended.
    job: Option<Job>,
    /// The report laid out.
    report: Option<Arc<Report>>,
    figures: Figures,
    /// How many times the figures were laid out.
    laid: u64,
    /// When they last were, in seconds of the window's time.
    laid_at: f64,
}

impl Count {
    /// Starts to count `subject` of `track`; `wake` is called when there is more to show.
    pub(super) fn start(store: &Arc<Store>, (run, track): (RunId, TrackId), subject: Subject, wake: Wake) -> Self {
        let target = Target { run, track, what: subject.what().clone() };
        let (job, step) = match Job::start(Arc::clone(store), target, no_resolve, wake) {
            Ok(job) => (Some(job), Step::Counting),
            Err(e) => (None, Step::Failed(e.to_string())),
        };
        Self {
            run,
            subject,
            job,
            report: None,
            figures: Figures {
                figure: None,
                progress: ProgressShown { step, share: 0.0, text: String::new() },
                quiet: Vec::new(),
            },
            laid: 0,
            laid_at: 0.0,
        }
    }

    pub(super) fn run(&self) -> RunId {
        self.run
    }

    pub(super) fn subject(&self) -> &Subject {
        &self.subject
    }

    pub(super) fn figures(&self) -> &Figures {
        &self.figures
    }

    /// Tells one layout of its figures from the next.
    pub(super) fn laid(&self) -> u64 {
        self.laid
    }

    /// Whether everything counted so far is on its way to more: neither ended nor waiting for a writer.
    pub(super) fn is_counting(&self) -> bool {
        self.job.is_some() && self.figures.progress.step == Step::Counting
    }

    /// Whether its thread still runs, a live track's too.
    pub(super) fn is_running(&self) -> bool {
        self.job.is_some()
    }

    /// The track's one fact, from what is counted.
    pub(super) fn fact(&self) -> Option<String> {
        self.subject.fact(self.report.as_deref()?)
    }

    /// Lays out a new report where there is one, at time `now`. A live track's figures hold still for `hold`: then this
    /// answers how long is left until the next may be taken.
    pub(super) fn look(&mut self, now: f64, hold: Duration) -> Option<Duration> {
        let job = self.job.as_ref()?;
        if self.figures.progress.step == Step::Following {
            let left = self.laid_at + hold.as_secs_f64() - now;
            if left > 0.0 {
                return Some(Duration::from_secs_f64(left));
            }
        }
        let report = job.report();
        if self.report.as_ref().is_some_and(|held| Arc::ptr_eq(held, &report)) {
            return None;
        }
        self.figures = self.subject.figures(&report);
        self.laid += 1;
        self.laid_at = now;
        if report.state.is_end() {
            self.job = None;
        }
        self.report = Some(report);
        None
    }

    /// Asks the count to stop; what is counted until then stays.
    pub(super) fn cancel(&self) {
        if let Some(job) = &self.job {
            job.cancel();
        }
    }
}
