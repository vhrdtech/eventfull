//! Allocations counted per call, for the lane and store read benches: what a per-frame bump allocator would save.
//!
//! The global allocator is a counting one over the system's (`stats_alloc`), installed in this binary only. It counts
//! every thread of the process, so a bench that runs worker threads (the GPU driver's) includes them.

use std::alloc::System;
use std::fmt;

use stats_alloc::{INSTRUMENTED_SYSTEM, Region, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

/// What one call allocated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Allocs {
    /// Calls to allocate, allocate zeroed and reallocate.
    pub(crate) count: u64,
    /// Bytes those calls asked for: a reallocation counts its growth.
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
    let region = Region::new(GLOBAL);
    f();
    let s = region.change();
    Allocs {
        count: (s.allocations + s.reallocations) as u64,
        bytes: (s.bytes_allocated + s.bytes_reallocated.max(0) as usize) as u64,
    }
}

/// The median over `all` by count, the allocation count and bytes of the middle one.
pub(crate) fn median(mut all: Vec<Allocs>) -> Allocs {
    all.sort_by_key(|a| a.count);
    all.get(all.len() / 2).copied().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_a_vec_and_its_growth() {
        let a = count(|| {
            let mut v: Vec<u8> = Vec::with_capacity(1000);
            v.push(1);
            std::hint::black_box(&v);
        });
        assert_eq!(a.count, 1);
        assert!(a.bytes >= 1000);
        assert_eq!(count(|| {}), Allocs::default());
    }
}
