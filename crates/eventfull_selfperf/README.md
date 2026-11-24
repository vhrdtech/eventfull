# eventfull_selfperf

eventfull's own performance recorded as ordinary tracks, on the host clock:

- series of frame times (UI pass, interval, layout, the recorder's own);
- series of store read and parse times, memory and ingest rate;
- events for frames over budget, each naming the slowest lane.

The recorder is an ordinary producer: it declares its clock and tracks in a run the app lends it and pushes through their handles. It creates no run and writes no file. Where the run lives and when it ends are the app's: the gallery keeps it in memory with a bound (`RunWriter::create_in_memory`).

Off by default: with no run lent (`SelfPerf::off()`), it declares nothing and counts nothing.

## Use from an app

1. When the setting goes on, make or pick a run and attach: `SelfPerf::attach(&mut run, &Settings::default(), Arc::new(SystemHost::new()))`. The recorder takes the run's host clock or adds it, and adds its tracks from `RunWriter::next_track_number`.
2. Each frame, read `host.now()` before and after the UI pass and hand a `Frame` to `SelfPerf::frame`: the two ticks, whether the frame before asked for this one at once, the layout time of the app's lanes, the bytes its caches and group sums hold, the items its writers took, and its slowest lane.
3. Show the run beside the app's own tracks: its clock is the host clock (key `0x4057`, 1 GHz, a tick a nanosecond of `CLOCK_MONOTONIC`), so a run stamped with the same clock shares the axis. `SelfPerf::tracks` names the five track ids, the hitch track's before its first hitch too.
4. On exit or when the setting goes off, `SelfPerf::close`, then finish the run. `SelfPerf::counts` tells how many points were cut from long frames, how many frames came out of order and whether the store refused a write (which stops the recorder).

Two numbers have no track of their own:

- Frames a second are 1000 / the interval channel.
- Store read cost per track is not split out, because the store's counters are process-wide; a hitch names the slowest lane with its time instead.

Tests and benches use `ManualHost`: the same frames give the same run bytes.

The cost per frame is measured by a bench; its README has the numbers:

```sh
cargo run --release -p eventfull_benchmarks -- selfperf /tmp
```
