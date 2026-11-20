# eventfull_selfperf

eventfull's own performance recorded as ordinary tracks of a run of their own, on the host clock. Frame times (UI pass, interval, layout, the recorder's own), store read and parse times, memory and ingest rate are series; frames over budget are events naming the slowest lane.

Off by default: off, it writes nothing and counts nothing.

## Use from an app

1. Make the recorder once, when the setting is on: `SelfPerf::create(root, producer, &Settings { enabled: true, ..Settings::default() }, Arc::new(SystemHost::new()))`. `root` is a run root of the app's choosing; the run's folder is `SelfPerf::run_dir`. Nothing removes it: that is the app's call.
2. Each frame, read `host.now()` before and after the UI pass and hand a `Frame` to `SelfPerf::frame`: the two ticks, whether the frame before asked for this one at once, the layout time of the app's lanes, the bytes its caches and group sums hold, the items its writers took, and its slowest lane.
3. Show the run beside the app's own tracks: its clock is the host clock (key `0x4057`, 1 GHz, a tick a nanosecond of `CLOCK_MONOTONIC`), so a run stamped with the same clock shares the axis. `tracks::hitch_id` names the hitch track before its first hitch.
4. On exit or when the setting goes off, `SelfPerf::close`. `SelfPerf::counts` tells how many points were cut from long frames and how many frames came out of order.

Frames a second are 1000 / the interval channel: no channel of their own. Store read cost per track is not split out: the store's counters are process-wide; a hitch names the slowest lane with its time instead.

Tests and benches use `ManualHost`: the same frames give the same run bytes.

The cost per frame: `cargo run --release -p eventfull_benchmarks -- selfperf /tmp` (the bench README has the numbers).
