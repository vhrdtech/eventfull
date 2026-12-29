//! The errors steps and readers answer with, and their jobs.

use core::fmt::Display;
use core::task::Poll;

use eventfull_table_api::{Breach, JobErrorOwned, JobId, Place};
use wire_weaver::call::CallError;

use crate::{JOBS_MAX, Jobs, Refused};

/// A result with the error of steps and readers.
pub type Result<T> = core::result::Result<T, JobErrorOwned>;

/// What a call of steps and readers answers.
pub type Answer<T> = core::result::Result<T, CallError<JobErrorOwned>>;

impl From<Refused> for JobErrorOwned {
    fn from(refused: Refused) -> Self {
        Self::Setting {
            group: refused.group.to_owned(),
            field: refused.field,
            reason: refused.reason,
        }
    }
}

/// A work stopped by `cause`, such as an error of a library.
pub fn failed(cause: impl Display) -> JobErrorOwned {
    JobErrorOwned::Failed { reason: cause.to_string() }
}

/// Something the module can't work on because of what is at `place`; `reason` is a sentence that names a way out.
pub fn unfit(place: Place, reason: impl Into<String>) -> JobErrorOwned {
    JobErrorOwned::Unfit { place, reason: reason.into() }
}

/// More than the module can hold; `reason` is a sentence.
pub fn too_large(reason: impl Into<String>) -> JobErrorOwned {
    JobErrorOwned::TooLarge { reason: reason.into() }
}

/// What a kit answers where the author's own code is about to break the contract. The host never gets what is wrong.
pub fn own_fault(breach: Breach) -> JobErrorOwned {
    if matches!(breach, Breach::TooMany { .. }) {
        too_large(format!("The result is larger than an app takes: {breach}."))
    } else {
        failed(format!("The module is faulty: {breach}."))
    }
}

/// `result` as the answer of a call, its texts fit to be shown.
///
/// # Errors
///
/// That of `result`.
pub fn answer<T>(result: Result<T>) -> Answer<T> {
    result.map_err(|error| CallError::Api(error.with_sentences()))
}

impl<J> Jobs<J> {
    /// Answers a call that begins the job which `make` gives.
    ///
    /// # Errors
    ///
    /// `Busy` where no other job can run, else that of `make`.
    pub fn begin(&self, make: impl FnOnce() -> Result<J>) -> Answer<JobId> {
        let busy = || JobErrorOwned::Busy { jobs_max: JOBS_MAX };
        answer(if self.is_full() {
            Err(busy())
        } else {
            make().and_then(|job| self.start(job).map(JobId).ok_or_else(busy))
        })
    }

    /// Answers a call that lets `job` go on by `act`. An error ends the job, and so does an answer after which it `is_over`.
    ///
    /// # Errors
    ///
    /// `NoJob` where it does not run, else that of `act`.
    pub fn go_on<T>(&self, job: JobId, act: impl FnOnce(&mut J) -> Result<T>, is_over: impl FnOnce(&J) -> bool) -> Answer<T> {
        match self.poll_on(job, |job| Poll::Ready(act(job)), is_over) {
            Poll::Ready(step) => step,
            Poll::Pending => unreachable!("a step that is ready"),
        }
    }

    /// As [go_on](Self::go_on), for a call that may have to wait: `act` keeps who to wake, and the job stays as it is.
    ///
    /// A job that is dropped while a call waits for it wakes that call, which then gets `NoJob`: that is the job's to do.
    ///
    /// # Errors
    ///
    /// As [go_on](Self::go_on).
    pub fn poll_on<T>(&self, job: JobId, act: impl FnOnce(&mut J) -> Poll<Result<T>>, is_over: impl FnOnce(&J) -> bool) -> Poll<Answer<T>> {
        let step = self.step(job.0, |job| {
            let step = act(job);
            let goes_on = match &step {
                Poll::Pending => true,
                Poll::Ready(step) => step.is_ok() && !is_over(job),
            };
            (step, goes_on)
        });
        step.unwrap_or(Poll::Ready(Err(JobErrorOwned::NoJob))).map(answer)
    }
}

#[cfg(test)]
mod tests {
    use core::task::Poll;

    use eventfull_table_api::JobErrorOwned;
    use wire_weaver::call::CallError;

    use super::failed;
    use crate::Jobs;

    /// A call that waits leaves the job as it is; one that fails or ends it is the last.
    #[test]
    fn a_job_that_waits_goes_on() {
        let jobs = Jobs::default();
        let id = jobs.begin(|| Ok(1)).expect("room");
        assert!(jobs.poll_on(id, |_| Poll::<super::Result<()>>::Pending, |_| true).is_pending());
        assert!(matches!(jobs.poll_on(id, |job| Poll::Ready(Ok(*job)), |_| false), Poll::Ready(Ok(1))));
        assert!(matches!(
            jobs.poll_on(id, |_| Poll::Ready(Err::<(), _>(failed("no"))), |_| false),
            Poll::Ready(Err(_))
        ));
        let gone = jobs.poll_on(id, |job| Poll::Ready(Ok(*job)), |_| false);
        assert!(matches!(gone, Poll::Ready(Err(CallError::Api(JobErrorOwned::NoJob)))));
    }
}
