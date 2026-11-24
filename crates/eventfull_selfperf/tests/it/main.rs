//! eventfull_selfperf's tests: frames recorded into a scratch run and read back through the store.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod record;

/// Counts the allocations of the whole test process, for the warm frames' bound.
#[global_allocator]
static GLOBAL: ve_alloc_count::CountingAlloc = ve_alloc_count::CountingAlloc;
