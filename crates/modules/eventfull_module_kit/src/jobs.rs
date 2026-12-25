//! The works a module runs side by side.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The most works one module runs at once.
pub const JOBS_MAX: u16 = 16;

/// The works that run, each with a number.
#[derive(Debug)]
pub struct Jobs<J>(Mutex<Running<J>>);

#[derive(Debug)]
struct Running<J> {
    /// The number of the next one.
    next: u32,
    jobs: BTreeMap<u32, Arc<Mutex<J>>>,
}

impl<J> Default for Jobs<J> {
    fn default() -> Self {
        Self(Mutex::new(Running { next: 0, jobs: BTreeMap::new() }))
    }
}

impl<J> Jobs<J> {
    /// Whether no other one can start.
    pub fn is_full(&self) -> bool {
        self.lock().jobs.len() >= usize::from(JOBS_MAX)
    }

    /// Takes in `job` and gives its number; none where [JOBS_MAX] run already.
    pub fn start(&self, job: J) -> Option<u32> {
        let mut running = self.lock();
        if running.jobs.len() >= usize::from(JOBS_MAX) {
            return None;
        }
        let mut id = running.next;
        while running.jobs.contains_key(&id) {
            id = id.wrapping_add(1);
        }
        running.next = id.wrapping_add(1);
        running.jobs.insert(id, Arc::new(Mutex::new(job)));
        Some(id)
    }

    /// Lets the job `id` go on by `act`, which also says whether it goes on after that. One that does not is dropped. None
    /// where there is no such job.
    ///
    /// Other jobs go on meanwhile. A job whose code panicked is gone: nobody knows what is left of it.
    pub fn step<T>(&self, id: u32, act: impl FnOnce(&mut J) -> (T, bool)) -> Option<T> {
        let job = self.lock().jobs.get(&id).cloned()?;
        // the place is free again however this ends, also by a panic
        let mut end = End { jobs: self, id, goes_on: false };
        // a poisoned job is on its way out in the call that panicked
        let (answer, goes_on) = act(&mut *job.lock().ok()?);
        end.goes_on = goes_on;
        Some(answer)
    }

    /// Drops the job `id`. One that is not there is no error.
    pub fn cancel(&self, id: u32) {
        let job = self.lock().jobs.remove(&id);
        // the author's code in the drop runs without the list
        drop(job);
    }

    fn lock(&self) -> MutexGuard<'_, Running<J>> {
        // no code of an author runs under this lock, so the list is whole
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The end of one step: it drops the job unless that goes on.
struct End<'a, J> {
    jobs: &'a Jobs<J>,
    id: u32,
    goes_on: bool,
}

impl<J> Drop for End<'_, J> {
    fn drop(&mut self) {
        if !self.goes_on {
            self.jobs.cancel(self.id);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::{JOBS_MAX, Jobs};

    #[test]
    fn a_job_goes_on_until_it_says_otherwise() {
        let jobs = Jobs::default();
        let id = jobs.start(1).expect("room");
        assert_eq!(jobs.step(id, |job| (*job, true)), Some(1));
        assert_eq!(jobs.step(id, |job| (*job, false)), Some(1));
        assert_eq!(jobs.step(id, |job| (*job, true)), None);
    }

    #[test]
    fn there_is_room_for_so_many() {
        let jobs = Jobs::default();
        let ids: Vec<u32> = (0..JOBS_MAX).map(|n| jobs.start(n).expect("room")).collect();
        assert!(jobs.is_full() && jobs.start(0).is_none());
        let last = *ids.last().expect("more than none");
        jobs.cancel(last);
        jobs.cancel(last);
        assert!(jobs.start(0).is_some_and(|id| !ids.contains(&id)), "a number is not used again at once");
    }

    #[test]
    fn a_job_that_panicked_is_gone() {
        let jobs = Jobs::default();
        for _ in 0..=JOBS_MAX {
            let id = jobs.start(()).expect("the place of a job that panicked is free");
            let panicked = catch_unwind(AssertUnwindSafe(|| jobs.step(id, |()| -> ((), bool) { panic!("the panic of the test") })));
            assert!(panicked.is_err());
            assert_eq!(jobs.step(id, |()| ((), true)), None);
        }
    }
}
