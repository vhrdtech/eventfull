# eventfull_pipeline_api

The contract between an app and what makes tracks of tracks, as wire_weaver types: a decoder, a receiver, a detector. The
same contract serves a pipeline built into the app and one in a program of its own.

- `PipelineModuleApi`: `describe`, `check`, `start`, `switch`, `stop` and the stream `status`. The items go both ways over
  the block feed it mounts.
- `Pipelines`: the pipelines of a module, as its shape carries them. Each says the tracks it takes, the outputs it gives
  with their types, and how their items are shown. `Pipelines::of` reads them from a shape and checks them.
- `Plan`: which tracks come out, said before anything runs.
- `Status`: how far the work is, what it refused, how long it is at the batch in work.
- `CONTRACT`: the contract's id, wire version and time limits. The other limits are constants too.

One program runs one job, so a crash costs one result.

The crate does no I/O, is `no_std` and builds for `wasm32-unknown-unknown`. Feature `std` adds the owned types and the
checks, `local` the async trait `PipelineModule`.
