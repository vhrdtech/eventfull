//! Allocations counted per call, for the lane and store read benches: what a per-frame bump allocator would save.
//!
//! The global allocator is a counting one over the system's (`ve_alloc_count`), installed in this binary only. It
//! counts every thread of the process, so a bench that runs worker threads (the GPU driver's) includes them. With the
//! `dhat` feature the global allocator is dhat's instead, and [count] reads its totals: only while a profiler runs, as
//! `alloc-survey` starts one around each measured part.

use std::fmt;

#[cfg(not(feature = "dhat"))]
#[global_allocator]
static GLOBAL: ve_alloc_count::CountingAlloc = ve_alloc_count::CountingAlloc;

// the counting allocator stays a dependency for the build without the feature
#[cfg(feature = "dhat")]
use ve_alloc_count as _;

#[cfg(feature = "dhat")]
#[global_allocator]
static GLOBAL: dhat::Alloc = dhat::Alloc;

/// Allocations and bytes asked for since the process started.
#[cfg(not(feature = "dhat"))]
fn totals() -> (u64, u64) {
    ve_alloc_count::totals().expect("CountingAlloc is the global allocator")
}

/// Allocations and bytes asked for since the running profiler started.
///
/// # Panics
///
/// When no dhat profiler runs.
#[cfg(feature = "dhat")]
fn totals() -> (u64, u64) {
    let s = dhat::HeapStats::get();
    (s.total_blocks, s.total_bytes)
}

/// What one call allocated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Allocs {
    /// Calls to allocate, allocate zeroed and reallocate.
    pub(crate) count: u64,
    /// Bytes those calls asked for: a reallocation counts its new size, not only its growth.
    pub(crate) bytes: u64,
}

impl fmt::Display for Allocs {
    /// `1234 allocs 56.7 KiB`
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} allocs {:.1} KiB", self.count, self.bytes as f64 / 1024.0)
    }
}

/// Runs `f` once and returns what it allocated, on any thread.
pub(crate) fn count(f: impl FnOnce()) -> Allocs {
    let before = totals();
    f();
    let after = totals();
    Allocs { count: after.0 - before.0, bytes: after.1 - before.1 }
}

/// The median over `all` by count, the allocation count and bytes of the middle one.
pub(crate) fn median(mut all: Vec<Allocs>) -> Allocs {
    all.sort_by_key(|a| a.count);
    all.get(all.len() / 2).copied().unwrap_or_default()
}

#[cfg(all(test, not(feature = "dhat")))]
mod tests {
    use super::*;

    /// At least those of the closure: every thread of the process counts, and the test harness has one of its own.
    #[test]
    fn counts_a_vec_and_its_growth() {
        let a = count(|| {
            let mut v: Vec<u8> = Vec::with_capacity(1000);
            v.push(1);
            std::hint::black_box(&v);
            v.reserve_exact(5000);
            std::hint::black_box(&v);
        });
        assert!(a.count >= 2, "the vec and its growth: {a}");
        assert!(a.bytes >= 1000 + 5001, "a growth counts its whole new size: {a}");
    }
}
