# eventfull_async

Futures and streams over an eventfull store, for readers that run in async code.

They wait for a store's changes and
for a track's items without blocking a thread, on any executor: tokio, smol, async-std or a hand-written one. The
crate takes no runtime; its one dependency besides the store is `futures-core`, for `Stream`.

```rust
use eventfull_async::SubscriptionExt;
use eventfull_store::Count;
use eventfull_store::store::{ItemsWait, Look};

let mut sub = store.subscribe();
while let Look::Changed(changes) = sub.changed().await {
    // look at the tracks that changed
}
// or: wait until a live track holds 1000 final items
match sub.items(run, track, 1000, Count::Stable).await {
    ItemsWait::Reached(n) => { /* n >= 1000 */ }
    ItemsWait::Closed(n) => { /* the run closed with n items */ }
    ItemsWait::ReadFiles => { /* a run closed elsewhere: read its files on a blocking thread */ }
    other => { /* no such track, writer dropped, store gone */ }
}
```

- Every future here is cancel-safe.
- A dropped `changed()` loses no change: changes are found by comparing versions.
- An `items()` future takes nothing from the subscription. A push below the count never wakes it.
- It is woken only when its count is reached, its run closes, its writer is dropped or the store goes.
- A dropped future lets go of its task. A poll reads no file.

Reads stay synchronous. A snapshot and a read are CPU work over the page cache.

Run them on a blocking thread (`spawn_blocking` in tokio) or on the thread that draws, not on an async worker. A
snapshot takes about 2 us and a read of the newest 2000 items 110 us, with milliseconds in the tail under load
(`eventfull_benchmarks blocking`).
