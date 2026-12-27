# eventfull_remote_store

A project on another PC, opened to read as one on this PC is.

`RemoteStoreFiles` gives a store the files of a `ww_tape_remote::RemoteFolder`: the application brings the transport,
the folder keeps what was read in a cache on this PC's disk, and `Store::open_read` reads through both.

```rust
use eventfull_remote_store::RemoteStoreFiles;
use eventfull_store::{Follow, ReadView, Store, StoreError, StoreOptions};

let root = Path::new("/other-pc/project"); // nothing needs to be there
let files = RemoteStoreFiles::open(transport, &cache, remote_options, root, Duration::from_secs(30))?;
let options = StoreOptions { files: files.clone(), ..StoreOptions::default() };
let store = Store::open_read(&root.join("p.wwt"), options, follow)?;

// a lane: answers at once
let view = ReadView::new();
match view.read(|| store.read_run(run)) {
    Err(StoreError::NotHere(missing)) => { /* asked for: draw "loading", look again when files.arrivals() changed */ }
    Err(StoreError::Link(why)) => { /* the other PC is not reached: say so */ }
    read => { /* as over a local store */ }
}
```

- A read waits for its bytes, at most the time given. Inside `ReadView::read` it answers at once.
- Inside `ReadWait::read` a read waits until `ReadWait::end` calls it back, as a player needs at a seek.
- Bytes not here and an error of the link are answers of their own. Neither is damage, and neither is remembered.
- An open to write is refused with `Refused::NotWritable`.
- Feature `fakes` gives `FakeHome`, another PC in memory, for tests.
