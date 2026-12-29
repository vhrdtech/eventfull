# eventfull_feed

Both ends of a block feed: the tracks of a run, live or recorded, go from one program to another as tape blocks.

- `Sender` cuts what a `Source` supplies into frames within the limits of the other side.
- `Receiver` checks every frame, puts blocks together and gives them as items: `News`.
- `Carrier` is what frames travel over. A carrier over a wire_weaver link is planned (FEED-8).
- `queue` is a carrier between two ends in one process.
- `ReadItems` and `WriteItems` are what an author reads and writes with. `FeedReader` is the first over a carrier.
- `Pump` writes what a reader gives into a writer.
- `Cutter` encodes items as blocks.

The crate does no I/O and has no clock: time is an argument, waiting is a poll. `Timer` is the port for the caller's clock. It needs no store and builds for
`wasm32-unknown-unknown`. Feature `fakes` adds a carrier in memory that delays, cuts and breaks by a seed.

`eventfull_feed_api` holds the contract, `eventfull_feed_store` joins a feed to a store.
