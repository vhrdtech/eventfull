//! Where an engine's threads come from: its own pool, kept from batch to batch, or one the application shares.

use std::sync::Arc;

use rayon::iter::{IntoParallelRefMutIterator, ParallelIterator};

/// A source of threads an engine computes its batches on.
///
/// An engine splits a batch of time steps into at most [Self::width] jobs and hands them to [Self::run] at once.
/// How the jobs are spread over threads never changes a result: each job writes time steps of its own.
pub trait ThreadSource: Send + Sync {
    /// Jobs it runs at the same time, at least one.
    fn width(&self) -> usize;

    /// Run every one of `jobs` once, as many at a time as it has threads, and return once all have returned.
    fn run(&self, jobs: &mut [&mut (dyn FnMut() + Send)]);
}

impl ThreadSource for rayon::ThreadPool {
    fn width(&self) -> usize {
        self.current_num_threads().max(1)
    }

    fn run(&self, jobs: &mut [&mut (dyn FnMut() + Send)]) {
        self.install(|| jobs.par_iter_mut().for_each(|job| job()));
    }
}

/// The caller's thread alone.
struct Caller;

impl ThreadSource for Caller {
    fn width(&self) -> usize {
        1
    }

    fn run(&self, jobs: &mut [&mut (dyn FnMut() + Send)]) {
        for job in jobs {
            job();
        }
    }
}

/// The threads an engine computes on, a handle cloned at no cost.
///
/// [Self::new] starts a pool of its own, kept until the last clone drops; [Self::shared] takes a [ThreadSource] the
/// application shares among its jobs.
#[derive(Clone)]
pub struct Threads(Arc<dyn ThreadSource>);

impl Threads {
    /// A pool of `threads` threads of its own, started now; one thread or none: the caller's thread, no pool.
    pub fn new(threads: usize) -> Result<Self, ThreadsError> {
        if threads <= 1 {
            return Ok(Self::caller());
        }
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|k| format!("spectrogram-{k}"))
            .build()
            .map_err(ThreadsError)?;
        Ok(Self(Arc::new(pool)))
    }

    /// The caller's thread alone.
    pub fn caller() -> Self {
        Self(Arc::new(Caller))
    }

    /// The threads of `source`, shared with whatever else uses it.
    pub fn shared(source: Arc<dyn ThreadSource>) -> Self {
        Self(source)
    }

    /// Jobs a batch is split into at most.
    pub fn width(&self) -> usize {
        self.0.width().max(1)
    }

    /// Run `jobs` on the source: on the caller's thread when there is only one.
    pub(crate) fn run(&self, jobs: &mut [&mut (dyn FnMut() + Send)]) {
        match jobs {
            [] => {}
            [job] => job(),
            _ => self.0.run(jobs),
        }
    }
}

impl core::fmt::Debug for Threads {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Threads").field(&self.width()).finish()
    }
}

/// Why a pool of threads did not start.
#[derive(Debug)]
pub struct ThreadsError(rayon::ThreadPoolBuildError);

impl core::fmt::Display for ThreadsError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "the spectrogram's threads did not start: {}", self.0)
    }
}

impl std::error::Error for ThreadsError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.0)
    }
}
