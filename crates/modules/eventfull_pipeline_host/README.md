# eventfull_pipeline_host

The app's side of a pipeline. A job reads tracks of some runs and writes a run, both through the trait `Runs` of
`eventfull_feed`, so this crate knows no store.

- `Linked` runs a pipeline that is built into the app: `run` on a thread the app gives, or `poll_for` in short turns. The
  turns can be on the app's own thread, as a browser needs it.
- `Remote` (feature `program`) runs one in a program of its own, over the block feed.

Both give the same output bit for bit: the engine is that of `eventfull_pipeline`.
