# eventfull_store

eventfull results on disk. A producer run is written as a result folder of ww_tape piece chains and read back,
also after a crash or damage.

```text
<root>/<result id>/events/00000000.wwt     every event and span track, a chain of tape pieces
<root>/<result id>/events/00000001.wwt
<root>/<result id>/<track id>/00000000.wwt one series track
```

- `ResultWriter` writes a result: clocks and maps from `eventfull_time`, tracks as ww_tape `TrackDef`s, the run
  record as a typed describe item, items sealed into chunk blocks with their item trees, pieces cut by size or
  chunk count, and a finish block (complete or aborted, with the reason as a typed item).
- `ChainReader` reads a chain: pieces found by their tails or checkpoints, ordered and checked as a chain (whole,
  head cut, open), a directory of every track's chunks, items by range. `ReadMode::Salvage` reads on after damage
  and marks suspect items.
- `ResultOptions::deterministic()` gives the same bytes for the same calls.

ww_tape owns every byte; this crate only maps eventfull's model onto it.
