//! Tests only: [Counting], a global allocator over the system's that counts allocations and their bytes per thread.
//!
//! A thread reads its own counts ([count], [counts]), so tests side by side in one binary see only their own. A
//! thread that calls [count_this_thread] also adds its allocations to one shared count ([counted]) until it calls
//! [count_no_more]: a stretch of a thread's work counted apart from the rest. A `realloc` counts as one allocation of its new size. [live_bytes] counts the bytes held by
//! every thread of the process: a test run alone in its process (nextest) sees its own.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

thread_local! {
    // Owned by the allocator below; each thread reads its own counts.
    static ALLOCATED: Cell<(u64, u64)> = const { Cell::new((0, 0)) };
    // Owned by the allocator below; set by the thread it marks.
    static SHARED: Cell<bool> = const { Cell::new(false) };
}

/// Allocations of every thread that called [count_this_thread], so far.
static SHARED_ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

/// Bytes allocated and not freed yet, by every thread.
static LIVE_BYTES: AtomicI64 = AtomicI64::new(0);

/// `size_bytes` more held (less when negative).
fn held(size_bytes: i64) {
    LIVE_BYTES.fetch_add(size_bytes, Ordering::Relaxed);
}

/// A size of the allocator's as a signed count.
fn signed(size_bytes: usize) -> i64 {
    i64::try_from(size_bytes).expect("a layout's size is at most isize::MAX")
}

/// The system allocator, counting each thread's allocations. Install it as a test binary's `#[global_allocator]`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Counting;

fn add(size_bytes: usize) {
    ALLOCATED.with(|c| {
        let (n, bytes) = c.get();
        c.set((n + 1, bytes + size_bytes as u64));
    });
    if SHARED.with(Cell::get) {
        SHARED_ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
    }
}

// SAFETY: every call goes to the system allocator with the caller's arguments unchanged; only the counters are added.
#[expect(unsafe_code, reason = "a GlobalAlloc impl is unsafe by definition")]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        add(layout.size());
        // SAFETY: the caller's layout, passed on.
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            held(signed(layout.size()));
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        add(new_size);
        // SAFETY: `ptr` and `layout` came from this allocator, which is the system's; the caller upholds the rest.
        let moved = unsafe { System.realloc(ptr, layout, new_size) };
        if !moved.is_null() {
            held(signed(new_size) - signed(layout.size()));
        }
        moved
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        held(-signed(layout.size()));
        // SAFETY: allocated by this allocator, which is the system's, with this layout.
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// Allocations this thread made so far.
pub fn count() -> u64 {
    ALLOCATED.with(Cell::get).0
}

/// Allocations and their bytes this thread made so far.
pub fn counts() -> (u64, u64) {
    ALLOCATED.with(Cell::get)
}

/// Adds this thread's allocations from now on to the shared count.
pub fn count_this_thread() {
    SHARED.with(|c| c.set(true));
}

/// Ends what [count_this_thread] began on this thread.
pub fn count_no_more() {
    SHARED.with(|c| c.set(false));
}

/// Allocations of every thread that called [count_this_thread], so far.
pub fn counted() -> u64 {
    SHARED_ALLOCATIONS.load(Ordering::Relaxed)
}

/// Bytes allocated and not freed yet, by every thread of the process.
pub fn live_bytes() -> i64 {
    LIVE_BYTES.load(Ordering::Relaxed)
}
