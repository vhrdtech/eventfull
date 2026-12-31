# eventfull_pipeline

The author's kit for pipeline modules of eventfull: decoders, receivers, detectors, simulations. An author writes one type
that takes items or samples and puts out others. It never sees a block, a thread, a store or a link.

- `Pipeline`: `info` says what goes in and comes out, `plan` and `start` read the settings, then `events`, `samples`, `gap`
  and `finish` do the work.
- `Source`: a pipeline without inputs, whose items come from outside. The app opens what it needs and hands over the bytes.
- `Tracks`: the tracks that go in, with their clocks and rates.
- `Outputs`: where the work puts its items and samples.
- `items!`: makes types of the author's crate items of a track, with their definitions.
- `Module`: the pipelines of a module. An app links it, or `eventfull_pipeline_program` serves it as a program.
- `Engine`: runs a job between any reader and any writer of a block feed. The app and the program both use it, so the result
  is the same bit for bit.

It starts no thread, reads no clock, knows no runtime and builds for `wasm32-unknown-unknown`.
