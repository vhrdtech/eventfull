# eventfull_testalloc

Tests only: `Counting`, a global allocator over the system's that counts allocations and their bytes per thread. A test reads its own thread's counts (`count`, `counts`), so tests running side by side in one binary don't see each other's allocations.

A thread can also join a shared count (`count_this_thread`, read with `counted`): a test counts a worker thread it starts, such as a timeline's worker.

Install it in a test binary:

```rust,ignore
#[global_allocator]
static ALLOCATOR: eventfull_testalloc::Counting = eventfull_testalloc::Counting;
```

The `GlobalAlloc` impl is the crate's only `unsafe` code, each block with its `SAFETY:` comment. It is a dev-dependency of `eventfull_store`, `eventfull_view` and `eventfull_timeline`.
