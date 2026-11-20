//! The test binary's allocator, counting allocations and their bytes per thread so a test sees only its own.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    // Owned by the allocator below; each test thread reads its own counts.
    static ALLOCATED: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
}

pub struct Counting;

// SAFETY: every call goes to the system allocator unchanged; only the counters are added.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.with(|c| {
            let (n, bytes) = c.get();
            c.set((n + 1, bytes + layout.size() as u64));
        });
        // SAFETY: the caller's layout, passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: allocated by `alloc` above with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// Allocations and their bytes this thread made so far.
pub fn counts() -> (u64, u64) {
    ALLOCATED.with(Cell::get)
}
