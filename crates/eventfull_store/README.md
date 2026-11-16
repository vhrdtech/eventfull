# eventfull_store

eventfull results on disk. A producer run is written as a result folder of ww_tape piece chains and read back,
also after a crash or damage.

```text
<root>/<result id>/events/00000000.wwt     the shared chain: every events track and every slow series
<root>/<result id>/events/00000001.wwt
<root>/<result id>/<track id>/00000000.wwt one high-rate series track
```

- `ResultWriter` writes a result: clocks and maps from `eventfull_time`, tracks as ww_tape `TrackDef`s, the run
  record as a typed describe item, items sealed into chunk blocks with their item trees, pieces cut by size or
  chunk count, and a finish block (complete or aborted, with the reason as a typed item). Between piece heads a
  chain writes only the describe records added since it last wrote.
- Each track is written through its own handle (`EventsWriter`, `SeriesWriter`), used from its own thread: worker
  threads write their tracks at once, taking the shared chain's lock only to write a sealed chunk. Readers in the
  process (`LiveResult::snapshot`) wait only for a track's short open-chunk lock.
- Series tracks (`add_series_track`, `push_samples`, `gap`, `rescale`) keep their numbers in their element's type,
  integers for fixed point, in ww_tape's sample codecs, with their segments as sticky records and summaries per
  piece and segment. A series whose declared rate reaches `ResultOptions::own_chain_bytes_per_s` (or that asks,
  `SeriesChain::Own`) gets an aligned chain of its own; the others share the events chain.
- `ChainReader` reads a chain: pieces found by their tails or checkpoints, ordered and checked as a chain (whole,
  head cut, open), a directory of every track's chunks, items by range, samples by index and their segments.
  `ReadMode::Salvage` reads on after damage and marks suspect items. `ResultReader` opens every chain of a result.
- `ResultOptions::deterministic()` gives the same bytes for the same calls in the same order, from one thread or
  from several taking turns. Handles written from several threads at once interleave their chunks as the threads
  run, so their bytes differ from run to run.

ww_tape owns every byte; this crate only maps eventfull's model onto it.
