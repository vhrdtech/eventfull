# eventfull_store

eventfull runs on disk. A producer run is written into a project file `<name>.wwt` (and stream files beside it) and read back,
also after a crash or damage.

```text
<name>.wwt                              the project file: entries, runs, clocks, events tracks, slow series
<name>.files/<run id>-<track id>.wwt    a stream file: one track on a chain of its own
.<name>.compact                         the copy a compact writes, renamed over the project file
```

## Writing

- `RunWriter` writes a run:
  - clocks and maps from `eventfull_time`, tracks as ww_tape `TrackDef`s, the run record as a typed describe item;
  - items sealed into chunk blocks with their item trees, pieces cut by size or chunk count;
  - a finish block (complete or aborted, with the reason as a typed item).
- Between piece heads a chain writes only the describe records added since it last wrote.
- Each track is written through its own handle (`EventsWriter`, `SeriesWriter`), used from its own thread. Worker
  threads write their tracks at once, taking the shared chain's lock only to write a sealed chunk.
- Readers in the process (`LiveRun::snapshot`) wait only for a track's short open-chunk lock.
- Series tracks (`add_series_track`, `push_samples`, `gap`, `rescale`) keep their numbers in their element's type,
  integers for fixed point. Samples use ww_tape's sample codecs, each chunk's head carrying its time grid and scale,
  with summaries per piece.
- A series whose declared rate reaches `RunOptions::own_chain_bytes_per_s` (or that asks, `SeriesChain::Own`) gets a
  stream file of its own; the others share the project file.

## Reading

- `ChainReader` reads a chain: pieces found by their tails or checkpoints, ordered and checked as a chain (whole,
  head cut, open). It also reads a directory of every track's chunks, items by range, samples by index and their grids.
- `ReadMode::Salvage` reads on after damage and marks suspect items. `RunReader` opens every chain of a run.
- `RunOptions::deterministic()` gives the same bytes for the same calls in the same order, from one thread or
  from several taking turns. Handles written from several threads at once interleave their chunks as the threads
  run, so their bytes differ from run to run.

ww_tape owns every byte; this crate only maps eventfull's model onto it.
