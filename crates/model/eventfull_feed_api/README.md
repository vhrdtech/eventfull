# eventfull_feed_api

The contract of a block feed: the tracks of a run, live or recorded, go from one program to another as tape blocks.

- `FeedApi`: `attach`, a credit sink of frames in, a reliable stream of frames out, `detach`. Other contracts mount it.
- `Taken`: how many frames a side has taken in this attach. Both sides say it.
- `Frame`: a part of a definition or of a block, a gap, a mark (complete up to this time), or the end of a track.
- `Attach` and `Attached`: which runs, where each side goes on, and how much each side takes.
- `Bundle`: the definitions of item types, with their hash.
- `NoFeed`: the feed of a module that has none; it refuses every attach, with a sentence that says why.
- `Limits`: the most a side takes, in bytes and counts. Both sides check them before they take memory.

A position is an item's number in its track of one run. Nothing depends on how the items are cut into blocks.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types, `local`
the async trait `Feed` and `NoFeed`.

`eventfull_feed` sends and receives these frames. `eventfull_feed_store` joins them to a store.
