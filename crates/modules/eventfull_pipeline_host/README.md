# eventfull_pipeline_host

The app's side of a pipeline. A job reads tracks of some runs and writes a run, both through the trait `Runs` of
`eventfull_feed`, so this crate knows no store.

- `Linked` runs a pipeline that is built into the app: `run` on a thread the app gives, or `poll_for` in short turns. The
  turns can be on the app's own thread, as a browser needs it.
- `Remote` (feature `program`) runs one in a program of its own, over the block feed.

Both give the same output bit for bit: the engine is that of `eventfull_pipeline`.

A source has no inputs. The app gives a job its `Openers`: parts of the app that open a network card, a USB bus or the like.
`Openers::to_open` says what a source wants opened, the app shows it, and `agreed` takes what the person agreed to. A job
that would open anything else does not start. The module gets the bytes and never the device.
