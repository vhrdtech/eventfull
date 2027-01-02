# eventfull_benchmarks

Benchmarks of event time representations:

- candidate codecs for the start ticks of a sealed chunk:
  - raw i64, fixed-width offsets, frame of reference, linear frame of reference
  - delta and delta-of-delta bit-packing and varints, Elias-Fano
- live append with a reorder window
- bit layouts for SIMD decoding
- per-pixel rendering of a timeline lane
- video decode through `eventfull_ffmpeg`'s range reader, per device (`media-read`: 1080p60 H.264 against real time)
- allocations and bytes allocated per frame, warm and cold, in the lane and store read benches (a counting global allocator in this binary only)

Workloads come from `eventfull_datagen`; real captures are read from a data folder when present.

## Running

```sh
cargo run --release -p eventfull_benchmarks -- run DATA_DIR --quick
cargo run --release -p eventfull_benchmarks -- series-ingest /tmp
cargo run --release -p eventfull_benchmarks -- keep-soak SCRATCH/new [SECONDS]
cargo run --release -p eventfull_benchmarks -- blocking SCRATCH
cargo run --release -p eventfull_benchmarks -- summary-kernel
cargo run --release -p eventfull_benchmarks -- selfperf /tmp
cargo run --release -p eventfull_benchmarks -- dataset-plot
cargo run --release -p eventfull_benchmarks -- ruler
cargo run --release -p eventfull_benchmarks -- xy-view
cargo run --release -p eventfull_benchmarks -- xy-film
cargo run --release -p eventfull_benchmarks -- refresh-cost SCRATCH
TMPDIR=SCRATCH cargo run --release -p eventfull_benchmarks -- event-lane [EVENTS]
TMPDIR=SCRATCH cargo run --release -p eventfull_benchmarks -- event-rows [EVENTS]
TMPDIR=SCRATCH cargo run --release -p eventfull_benchmarks -- view-bins [EVENTS [LANES]]
cargo run --release -p eventfull_benchmarks -- widget SCRATCH [EVENTS [HOURS]]
cargo run --release -p eventfull_benchmarks -- series-lane ~/data/eventfull-bench [HOURS]
cargo run --release -p eventfull_benchmarks -- series-sweep ~/data/eventfull-bench [HOURS]
cargo run --release -p eventfull_benchmarks -- gpu-lanes [FRAMES] [--save DIR]
LIBGL_ALWAYS_SOFTWARE=1 cargo run --release -p eventfull_benchmarks -- gpu-lanes --software
cargo run --release -p eventfull_benchmarks -- media-read [FILE]
cargo run --release -p eventfull_benchmarks -- live-stream [FILE [MINUTES]]
cargo run --release -p eventfull_benchmarks -- project-open SCRATCH
cargo run --release -p eventfull_benchmarks -- remote-look SCRATCH
RUNS=1070 KEEP=DIR cargo run --release -p eventfull_benchmarks -- remote-look SCRATCH
SERIES=32 EVENTS=27 cargo run --release -p eventfull_benchmarks -- remote-look SCRATCH
LIVE_S=20 cargo run --release -p eventfull_benchmarks -- remote-look SCRATCH
STEPS=8 cargo run --release -p eventfull_benchmarks -- remote-look SCRATCH
[RUNS=100,1000] cargo run --release -p eventfull_benchmarks -- many-runs SCRATCH
cargo run --release -p eventfull_benchmarks -- history SCRATCH [removed|shown|followed|asked]
cargo run --release -p eventfull_benchmarks -- store-open SCRATCH
cargo run --release -p eventfull_benchmarks -- store-open-runs SCRATCH [RUNS]
cargo run --release -p eventfull_benchmarks -- store-open-file PROJECT
cargo run --release -p eventfull_benchmarks -- store-open-write COPY-OF-PROJECT
cargo build --release -p eventfull_export_trial --bin export_trial && cargo run --release -p eventfull_benchmarks -- export-blocks SCRATCH [MIB]
cargo build --release -p eventfull_table_trial --bins && cargo run --release -p eventfull_benchmarks -- reader-tracks SCRATCH [CASE]
cargo run --release -p eventfull_benchmarks -- simd
cargo run --release -p eventfull_benchmarks -- alloc-survey SCRATCH
DHAT_DIR=OUT CARGO_PROFILE_RELEASE_DEBUG=line-tables-only cargo run --release -p eventfull_benchmarks --features dhat -- alloc-survey SCRATCH
cargo run --release -p eventfull_benchmarks -- dhat-top OUT/dhat-series-ingest.json [N]
RUSTFLAGS="-C target-cpu=x86-64-v3" cargo run --release -p eventfull_benchmarks -- simd
```

## Allocation survey

`alloc-survey SCRATCH` prints a table of allocations and bytes per unit for each path (BUILD-9): series and events ingest per push and chunk into a project file and into a memory run, close, open, series timeline, summaries, columns and samples, event reads and segments, event and series lane layout alone and with paint, ww_tape chunk and records writes, open, entries and block reads. The counting allocator counts every thread.

Built with `--features dhat`, the same run writes `dhat-PATH.json` per path into `DHAT_DIR`; `line-tables-only` debug info gives the stacks their lines. `dhat-top FILE [N]` ranks a profile's sites by allocations and by bytes: a site is the innermost frame outside the standard library with its caller, printed with the heaviest stack's callers. The files also open in dhat's own viewer (`dh_view.html`).

## Recordings of a reader

`reader-tracks SCRATCH [CASE]` reads an hour of stereo sound, 691 MB, by a reader module (DATA-10): in the app and as a confined program, by reads of 1 MiB and of 1 KiB, into a run and dropped, on a thread of its own, on one thread and in turns. It prints wall time and the CPU time of the app and the module (Linux). The same sound without a module is beside it. SCRATCH needs 3 GB; run it on a quiet PC. The confined cases depend on how fast the PC wakes a thread on another core, so compare them on one PC only.

## SIMD decoding

`simd` also times these hand-written kernels; elsewhere the scalar code runs:

- AVX-512 kernels (`src/simd_avx512.rs`: interleaved over 8 or 16 lanes, and horizontal with VBMI byte permutes) when the
  CPU has AVX-512F, BW, VBMI and VBMI2.
- AVX2 kernels for the horizontal layout (`src/simd_avx2.rs`, pshufb byte gathers) when the CPU has AVX2.
- On aarch64, NEON kernels instead (`src/simd_neon.rs`: horizontal with tbl byte shuffles, interleaved over 8 lanes).

## Codec checks

Every codec is checked against the raw sequence before it is timed; `cargo test -p eventfull_benchmarks` runs the
same checks on small workloads.

## Blocking pushes

`blocking SCRATCH` times every push of an event and of a series batch alone, 10 M a case (`N=` sets it). It prints the
50th to 99.99th percentile, the longest and the time spent in pushes over 10 us.

The seals, syncs and piece cuts inside some pushes show in those figures. Then it times:

- a reader's snapshot and reads beside a writer
- the time from a push to a waiting reader's wake
- what a push pays per subscriber

A baseline of timed calls that do nothing shows the machine's own preemption. The scratch folder decides what a sync
costs (tmpfs: nothing).

## Series ingest

`selfperf SCRATCH` records ten minutes of 60 Hz frames with the self-performance recorder at its defaults and gives the time per frame (mean, median, p99, worst) on and off, and the run's bytes per frame. Then, for runs of 1, 160 and 1440 minutes, in memory and in a folder, the cost of showing them as the gallery's Live page does: opening the run's chain, following it in place after a flush (the chain's `ChainReader::refresh`, then the lanes' `SeriesTrack::refresh`), and laying out each series lane over the newest 10 s. On build-1 at load 10 (20 Nov 2026): on, mean 7.2 µs, median 4.1 µs, p99 174 µs (the flush frames); off, 23 ns; 212 bytes a frame. Following a flush of a folder run takes 0.10, 0.26 and 0.14 ms at 1, 160 and 1440 minutes, the four lanes' part 0.07, 0.14 and 0.09 ms; each series lane lays out in 0.1 to 0.4 ms; opening the chain again would take 1.9, 34 and 162 ms. A run in memory stays at its bound: following takes 0.1 ms and opening 5 ms however long it ran.

`series-ingest SCRATCH` times one high-rate series through its `SeriesWriter` (complex i16 and i32, raw and delta
codecs, with and without summaries) in MB/s of sample bytes. `summary-kernel` times a single-pass kernel for the
level-0 summary nodes of complex i16 against ww_tape's `SeriesSummaries::push` on the same data.

Measured on build-1 (AMD Genoa VM, load 1.4 to 4.4, 16 Nov 2026). The case is complex i16 raw with every summary, on
ww_tape's single-pass summary kernels (wire_weaver STD-133, cd108b96b):

| Into | Ingest | Plain writes of random bytes | `dd` of zeros |
|---|---|---|---|
| tmpfs | 878 to 902 MB/s | 3462 to 3792 MB/s | |
| btrfs `compress=zstd:1` on a shared virtio disk | 156 to 436 MB/s | 102 to 426 MB/s | 807 MB/s |

On that disk the ingest is as fast as the disk takes incompressible bytes. A compressing file system writes constant
bytes almost for free, so `dd` of zeros is no measure of it.

The plain-write lanes use random bytes for that reason. With one piece and no sync until the finish, the pushes take
2.1 s for 2 GiB and the final sync takes 10 s.

## Exports over recorded blocks

`export-blocks SCRATCH [MIB]` exports a recording of complex i16 through a confined module in its own process (MOD-24), and compares
the file with the recording. `export_trial` stands beside the binary, built with the same profile. Three ways take turns, over `MIB`
(512) and four times as many, raw and compressed, the median of three rounds each, with a sync at the end:

- `NoModule`: this process reads the store and writes the file.
- `Columns`: the format `wav`, whose samples and bytes go by calls.
- `Blocks`: the format `sigmf`, whose samples go over the feed.

Measured on 26 Dec 2026 on two PCs that were busy, so only the ratios within a row compare. MB/s of samples:

| PC | Recording | No module | Columns | Blocks |
|---|---|---|---|---|
| gpd-omarchy (laptop, 24 threads, load 31) | raw, 512 MiB | 750 | 191 | 286 |
| | raw, 2 GiB | 528 | 134 | 415 |
| | compressed to 54 %, 512 MiB | 613 | 166 | 348 |
| | compressed to 54 %, 2 GiB | 465 | 140 | 242 |
| build-2 (VM, 16 cores, load 53) | raw, 512 MiB | 401 | 105 | 127 |
| | raw, 2 GiB | 465 | 96 | 142 |
| | compressed to 54 %, 512 MiB | 325 | 111 | 148 |
| | compressed to 54 %, 2 GiB | 311 | 104 | 141 |

The loads are those at the end of a run. On build-2 each thread waited for a core about as long as it ran.

The module held 14 to 16 MiB at both lengths, and the app 56 to 88 MiB, the benchmark's own memory included. A SHA-512 of the file, made
in the module, took the rate on build-2 from 135 to 98 MB/s, so `sigmf` writes none.

## Event lane

`event-lane [EVENTS]` times the event lane's layout (eventfull_view, frame 2's glyphs) on a 2000 point lane of a busy
CAN bus, against a budget of 2 ms. The default is 120 M frames.

Windows hold 1, 10, 100, 500, 2000, 5000 and 50 000 frames a point. Every regime of the store's segments is timed that
way: single items, merged items, leaf blocks read from their chunks, and summaries.

The run is written in a temporary folder: give `TMPDIR` a folder on disk, never `/tmp` (about 200 s to write).

## Event rows

`event-rows [EVENTS]` times overlapping items in rows (TL-199) on a 2000 point lane. A busy CAN bus of 10 M frames,
which never overlap, is laid out without rows and with the row index a widget lends it: the two must take the same
time. A walk of the bus into rows is forced once to show its cost; a widget never makes it for a lane without
overlaps. A track of 1 M spans of 24 pieces, about 17 at once, is walked into packed and keyed rows at the widget's
budget a call, then laid out in one row, packed and keyed, its rows folded at 8.

Measured on build-1, 10 Dec 2026, median ms of warm layouts:

| Items a point | Bus, no rows | Bus, rows lent | Pieces, one row | Packed, folded at 8 | Keyed, folded at 8 |
|---|---|---|---|---|---|
| 1 | 0.499 | 0.498 | 0.615 | 0.824 | 0.883 |
| 100 | 0.744 | 0.745 | 1.170 | 1.679 | 1.559 |
| 2000 | 1.040 | 1.020 | | | |

The walk of 1 M pieces takes 87 ms packed and 315 ms keyed, spread over frames: the slowest call takes 5.4 ms. A
keyed item counts 4 against the budget, since its key is read from its payload.

Warm frames lay out again on a reader that has read the window. Cold ones are the first frame on a new reader
(`EventsRun::reopen`), the median of 5 readers a window.

Measured on build-1 at load 4 to 7, 19 Nov 2026, store 0.12.30. The numbers are median ms of the store's segments alone
and of the lane (horizontal histogram):

| Items a point | Window | Store, warm | Lane, warm | Lane, cold |
|---|---|---|---|---|
| 1 | 1.06 s | 0.15 | 0.44 | 0.61 |
| 10 | 10.6 s | 0.53 | 0.62 | 1.01 |
| 100 | 106 s | 0.40 | 0.43 | 2.82 |
| 500 | 530 s | 0.26 | 0.37 | 12.2 |
| 2000 | 2122 s | 0.50 | 0.70 | 46.7 |
| 5000 | 5304 s | 0.31 | 0.55 | 0.75 |
| 50 000 | 53 045 s | 0.40 | 0.64 | 1.20 |

The lane adds about 0.1 to 0.3 ms to the store's read. Warm, every window is under the budget.

Cold, between a leaf block a point and single items, the store parses every chunk of the window (TL-65).

## View bins

`view-bins [EVENTS [LANES]]` times a frame of event lanes read from the view cache of bins (TL-91): 100 lanes of 2000
points over one busy CAN bus of 10 M events by default, each lane with its own `BinCache`, labels on, laid out one
after another on one thread as the widget's worker does. The target is a 60 Hz frame, 16.7 ms, for every lane at full
zoom-out once the bins are built.

Cases: the first frame (every tile built), warm frames over kept bins (wall time, then the thread's CPU time, median
and fastest, and allocations), the same frames from the store's segments, two pans, a zoom in by 4 and out by 2. Each
names the tiles built (joined from a finer level, walked, searched) and reused.

The lanes share one track, so the store's parsed chunks are shared while each lane builds its own bins. The run is
written in a temporary folder: give `TMPDIR` a folder on disk.

Measured on build-1 at load 18, 24 Nov 2026, 10 M events, 100 lanes:

| Case | Frame, ms | Tiles built | Tiles reused |
|---|---|---|---|
| First frame | 19 178 | 3000 | 0 |
| Warm, from bins | 11.2 median, 13.6 slowest; CPU 11.1 | 0 | all |
| Warm, from the store's segments | 43.4 median, 50.4 slowest | | |
| Pan by a tenth of the window | 15.0 | 0 | 2700 |
| Zoom in by 4 | 1827 | 3200 | 0 |
| Zoom out by 2 from it | 1614 | 1000 | 2200 |

A warm frame allocates nothing. A lane lays out about 1500 segments from bins against 4900 bins kept at its level.
The first frame walks every item of the track once per lane (TL-94).

## Widget

`widget SCRATCH [EVENTS [HOURS]]` drives the timeline widget over a store (TL-92), headless, against E7's targets.
The cases are a busy track of 10 M events, a 10 h phase series (3 i16 channels at 48 kHz) and 100 tracks of 100 k
events, all visible. Each store is written in a folder of SCRATCH, deleted after: about 10 GB, so give a folder on disk.

Per frame it times the UI thread (the frame and its tessellation, the lane bodies' GPU instances built on the CPU)
and the worker's draw list answering it (`Timeline::list_time`). A case is within a 60 Hz frame, 16.7 ms, when the
95th percentile of both is. The first build counts frames and time until the timeline settles, bins built under the
list budget (TL-94). Allocations are every thread's together.

Measured on gpd-omarchy at load 2.3, 24 Nov 2026. Frames are p50/p95/max ms:

| Case | UI | Worker | Allocations a frame |
|---|---|---|---|
| 10 M events, pan at full zoom-out | 0.22/0.24/0.71 | 0.05/0.08/0.16 | 1495, 1.35 MiB |
| 10 M events, pan a 10 s window | 0.15/0.16/0.19 | 0.06/0.09/0.13 | |
| 10 h series, pan at full zoom-out | 0.15/0.27/0.42 | 0.53/0.62/1.19 | 1301, 0.40 MiB |
| 10 h series, pan a 1 min window | 0.14/0.21/0.28 | 0.46/0.77/0.92 | |
| 100 tracks, still at full zoom-out | 1.50/1.70/1.74 | | |
| 100 tracks, pan at full zoom-out | 1.83/2.70/3.38 | 4.26/5.12/6.69 | 8888, 4.32 MiB |

Every case is within the frame. First builds: 10 M events 113 ms over 22 frames, 100 tracks 1.29 s over 35 frames.
The series' first list takes 2.7 s (TL-98). A still frame allocates as many as a pan: the allocations are egui's own
on the UI thread; the worker's warm list allocates nothing (`eventfull_timeline` `tests/ui/widget.rs`).

`CASE=singles` opens 5000 series of one channel under one parent, in a run being written, 61 lanes on screen: the first
frame, still, growing and panned. Its first frame takes about 1 s, of it the lanes' layout 93 to 143 ms (build-1 at a
load of 12 to 17, 31 Dec 2026). What is read once a lane, such as the tracks beside it, shows in that layout.

`CASE=live-many` draws 60 events tracks being written, a run each: panned, still and growing by 4 items a track a frame.

## Ruler

`ruler` times the time ruler's layout (eventfull_view, frame 12) per frame, against a budget of 0.2 ms. The cases are:

- each style in both orientations at the five zooms of frame 12 on a 2000 point ruler
- a true-time window over 100 000 idle and data stretches

## Dataset plots

`dataset-plot` times a plot and a map of data without time (`eventfull_dataset_view`, DATA-3 and DATA-4) at 1600 x 900
points, both in memory. A read is a job's work, a layout is a frame's. A zoom reuses what the whole read learned of the
columns.

Measured on build-2 (AMD EPYC Genoa, 16 cores, load 32 from other work), 25 Dec 2026, median and slowest ms:

| Case | Median | Slowest |
|---|---|---|
| 1 000 000 rows, read whole | 25.2 | 41.2 |
| the same, a zoom to a hundredth, x rising | 0.21 | 0.31 |
| the same, x up and down | 5.3 | 8.2 |
| the same, x in no order | 61.5 | 84.3 |
| the same, the whole laid out | 0.06 | 2.5 |
| 4096 x 4096 cells, read whole | 99.7 | 151.7 |
| the same, colours by quantiles | 277 | 291 |
| the same, a zoom to a hundredth of each axis | 0.02 | 0.05 |
| the same, the whole laid out | 0.01 | 0.06 |

## XY view

`xy-view` times the XY view (`eventfull_timeline::xy`, TL-150) headless in an 800 x 600 point egui context. It draws
three runs of a figure-eight at 1 kHz, the current one and two ghosts, with the cursor and a 2 s selection. Each frame
counts the view, its trace and the tessellation; the paths column is the trace and shapes alone. The 10 min runs are
written to a store in `TMPDIR` (about 22 MB) and read back with `read_path`; the 1 h runs are built in memory.

Measured on m1-omarchy (Apple M1, 10 cores), 4 Dec 2026, median ms over 200 frames:

| Runs | Case | Points | Paths | Frame | p95 |
|---|---|---|---|---|---|
| 3 x 10 min | fitted | 36 283 | 1.39 | 2.14 | 2.89 |
| 3 x 10 min | panning | 36 283 | 1.34 | 2.05 | 2.79 |
| 3 x 10 min | zoomed 20 x | 37 136 | 0.64 | 1.49 | 1.92 |
| 3 x 1 h | fitted | 31 984 | 3.62 | 4.26 | 6.01 |
| 3 x 1 h | panning | 31 984 | 3.62 | 4.27 | 4.77 |
| 3 x 1 h | zoomed 1000 x | 22 428 | 1.01 | 1.50 | 1.96 |

Without a GPU a path draws at most 16 384 points a frame however long it is: fitted, the hour's laps draw at a coarser
step, and the view says so (TL-374). Reading
a 10 min run takes 25 ms.

The live lines (TL-271) write a fourth run while the view shows it: 16 poses a frame, read on with `XyRead::read_on`
after `Store::refresh_held`, the view tracing on over the new samples only. On build-1 (14 cores), 21 Dec 2026, median
ms over 200 frames:

| Live poses | Read on | Samples read | Frame | Traced | Points | `read_path` again |
|---|---|---|---|---|---|---|
| 13 200 | 0.013 | 48 | 0.05 | 16 | 2 446 | 2.06 |
| 43 200 | 0.014 | 48 | 0.17 | 16 | 7 864 | 4.11 |
| 163 200 | 0.017 | 48 | 0.33 | 16 | 14 000 | 13.19 |

The read on takes the 48 new samples whatever the length, the refresh included: the store's series timeline is kept
across refreshes (CORE-199). The frame grows with the points drawn, at most 16 384.

The light lines (TL-329) draw one path as lines and as phosphor through `GpuLanes`, headless at 800 x 600: still, growing
by 16 poses a frame, and lit again whole each frame. On build-2 (16 threads, no GPU: llvmpipe), 23 Dec 2026, under a load
of about 20, median ms over 200 frames:

| Light | Points | Segments lit a frame | UI | Tessellate | Prepare | egui's pass | Wall |
|---|---|---|---|---|---|---|---|
| lines, still | 15 620 | 0 | 0.14 | 0.76 | 0.26 | 26.9 | 29.6 |
| phosphor, still | 15 620 | 0 | 0.13 | 0.02 | 0.04 | 19.5 | 21.0 |
| phosphor, live | 14 454 | 15 | 0.19 | 0.02 | 0.06 | 15.7 | 43.5 |
| phosphor, again | 15 620 | 15 620 | 1.55 | 0.02 | 0.10 | 15.3 | 61.0 |

Lighting the texture and blurring its halo run before egui's pass, so only the wall time counts them. Not measured on a
GPU yet.

## XY film

`xy-film` times a film on the XY view (TL-374): 40 s of 192 kHz stereo, 7 680 000 samples, that draw 60 pictures a second
in a view of 1200 x 900 points. It counts what the UI thread pays a frame: the strokes found and handed to a provider
that only copies them. egui's own work, the upload and the GPU are not in it, and no fast GPU was measured yet.

On build-2 (16 threads), 25 Dec 2026, under a load of about 26, ms over 300 frames:

| At 60 frames a second | Strokes a frame | Median | p95 | Slowest |
|---|---|---|---|---|
| play, 20 ms glow | 1603 | 0.20 | 2.60 | 5.24 |
| play, 1 s glow | 1603 | 0.20 | 3.22 | 4.25 |
| play, 10 s glow | 1603 | 0.21 | 3.23 | 6.24 |
| backwards, 20 ms glow | 7518 | 0.91 | 3.93 | 4.13 |
| backwards, 10 s glow | 28 365 | 3.97 | 5.11 | 8.45 |
| a jump a frame, 20 ms glow | 7510 | 0.94 | 1.25 | 1.68 |

A frame has 16.7 ms. Backwards with a glow of 10 s, every frame lights the newest strokes and leaves the oldest, faintest
ones; the view says so.

| The whole path | Frames | Median | p95 | Slowest | Together |
|---|---|---|---|---|---|
| light for ever | 144 | 2.65 | 8.98 | 11.64 | 625 |
| lines | 178 | 7.41 | 9.73 | 12.86 | 1039 |

## Refresh cost

`refresh-cost` times what a live view pays per refresh and per frame as its run grows (CORE-199). Each round adds 1000
items to an events track, 20 puts to a state track and 8192 samples to an i16 series with summaries, all in the project
file, sealed and flushed. A reader held across the rounds refreshes, then reads a frame: the series timeline and 1600
columns over the whole series, the last 200 items of the events and state lanes, and the state at the end. The work
columns are `ChainReader::work` per refresh: series chunks taken, blocks listed, grid blocks listed, puts ordered.

On build-1 (14 cores), 21 Dec 2026, median ms over the rounds since the line before:

| Rounds | Items | Samples | Refresh | Series | Events | State | Series work | Listed | Grid | State work |
|---|---|---|---|---|---|---|---|---|---|---|
| 20 | 20 000 | 163 840 | 0.065 | 0.006 | 0.057 | 0.014 | 1 | 0 | 0 | 20 |
| 100 | 100 000 | 819 200 | 0.078 | 0.011 | 0.088 | 0.022 | 1 | 0 | 0 | 20 |
| 250 | 250 000 | 2 048 000 | 0.058 | 0.010 | 0.075 | 0.017 | 1 | 0 | 0 | 20 |
| 500 | 500 000 | 4 096 000 | 0.067 | 0.130 | 0.087 | 0.019 | 1 | 0 | 0 | 20 |
| 1000 | 1 000 000 | 8 192 000 | 0.070 | 0.186 | 0.095 | 0.021 | 1 | 0 | 0 | 20 |
| 2000 | 2 000 000 | 16 384 000 | 0.055 | 0.180 | 0.080 | 0.016 | 1 | 0 | 0 | 20 |

Every column stays flat while the run grows a hundredfold: a refresh takes what the round added. The series frame steps
up once, at 500 rounds, where the columns fold the next summary level and decode its newest block again each frame.
After a refresh, the events lane spends about 16 us building its page directory again, flat in the track's length.

## Series open

`series-open SCRATCH` writes one i16 series of 1 Mi chunks of 4 KiB (about 8 GiB with summaries) and times a fresh reader's first look: the open, the series timeline and a zoomed-out lane's summaries. A chain's cost at open grows with its index entries, not its bytes, so this stands in for 1 TB of 1 MiB chunks. `CHUNKS=` sets the chunks, `GAPS=` the gaps. Medians of 5 fresh readers, page cache warm, on build-1 (6 Dec 2026):

| Grids | Open | Series timeline | Summaries, 8225 nodes | First look |
|---|---|---|---|---|
| 1 | 195 ms | 45 ms | 172 ms | 412 ms |
| 993 | 197 ms | 65 ms | 183 ms | 444 ms |

All three grow with the entries: the open parses each (186 ns), the timeline walks each chunk, the summaries build the chunk directory. TL-98's lazy index targets them.

With the chunk directory built from index page rows (TL-98, 7 Dec 2026), the summaries take 3.0 ms (1 grid) and 2.8 ms (993 grids), the first look 20.5 ms and 19.0 ms; open 17.4 / 15.9 ms, timeline 0.1 / 0.3 ms.

With a series track's chunks paged (TL-98), the open reads index page rows only. At 64 Ki chunks it fell from 18 ms to 2 ms, and the first look from 32 ms to 22 ms: the timeline still builds the whole list (3 ms before, 10 ms after).

Cold first look (7 Dec 2026, build-1): each case also runs with the project's pages dropped before every fresh reader (`cold.rs`: fsync, then `posix_fadvise(DONTNEED)`; no root needed, the kernel's dentry and inode caches stay warm, so a real cold disk is a little slower). Without `CHUNKS=` the bench runs 64 Ki and 1 Mi chunks. Medians of 5, ms:

| Chunks | Cache | Open | Series timeline | Summaries | First look |
|---|---|---|---|---|---|
| 64 Ki | warm | 1.4 | 0.0 | 1.0 | 2.4 |
| 64 Ki | cold | 7.0 | 0.0 | 2.6 | 9.6 |
| 1 Mi | warm | 15.3 | 0.0 | 2.6 | 17.9 |
| 1 Mi | cold | 110 | 0.1 | 11.0 | 121 |

At 1 Mi chunks the cold open costs about 3 ms per piece (34 pieces).

With each definition read once per chain (7 Dec 2026, build-1, the same run before and after, two rounds each), the 1 Mi chunks open falls from 14.5 to 16.0 ms warm to 3.6 to 6.5 ms. A cold open makes 510 reads (4.2 MiB from the disk with readahead) instead of 1455 (24.5 MiB), and takes 20 to 84 ms instead of 93 to 100 ms; build-1's disk varies that much from run to run. The bench prints a `cold reads:` line with the read calls and disk bytes of each step of one cold first look.

## Events open

`events-open SCRATCH` writes one events track of 1 Mi chunks of 4 items (`CHUNKS=` sets the chunks) and times a fresh reader's first look: the open, `event_reads`, a `get`, a `count` of the whole track and the segments of the whole track at about 1600 points, warm and cold (as in *Series open*). Medians of 5, ms (build-1, 7 Dec 2026):

| Cache | Open | event_reads | get | count | Segments | First look |
|---|---|---|---|---|---|---|
| warm | 3.9 | 1.7 | 0.07 | 0.8 | 69.4 | 75.9 |
| cold | 1.9 | 4.3 | 0.21 | 0.9 | 192 | 199 |

The segments over the whole track were far over a frame: they opened the index page groups under every point. Since TL-98's segments from page rows they take the counts and held ordinals from the groups' facts and open no group (gpd-omarchy, 8 Dec 2026, runs interleaved with the build before, project file on disk, ms):

| Cache | Segments before | Segments after | First look before | First look after |
|---|---|---|---|---|
| warm | 48.5 to 60.8 | 3.1 to 4.8 | 52.0 to 65.3 | 5.7 to 9.4 |
| cold | 171 to 173 | 3.6 to 4.2 | 178 to 180 | 9.9 to 12.0 |

`event-reads` warm segments stay within noise (medians, µs, at 1, 100 and 500 items a point): bursty 33, 700, 298 before, 34, 690, 309 after; periodic 113, 471, 278 before, 113, 445, 291 after.

## Series lane

`series-lane SCRATCH [HOURS]` times the series lane's layout (eventfull_view, frame 4) on a 2000 point lane over frame 4's
phase currents. These are three `i16` channels at 48 kHz, 10 h by default.

It writes the run into a new folder inside SCRATCH, deleted when done (about 1.2 GB an hour, 12 GB for 10 h).
Give a folder on disk, never `/tmp`.

Windows: the whole run, then zooms by 100, overlay and lanes in both orientations, against a budget of 3 ms. The store's
read of the same nodes or samples alone is timed beside them.

Measured on build-1, 19 Nov 2026, median ms of the lane (horizontal overlay) and of the store alone:

| Run | Window | Read | Lane | Store |
|---|---|---|---|---|
| 10 h | 36 000 s | level 3, 6 592 nodes | 0.71 | 0.47 |
| 10 h | 360 s | level 1, 16 888 nodes | 0.98 | 2.07 |
| 10 h | 3.6 s | level 0, 2 702 nodes | 0.50 | 0.18 |
| 10 h | 36 ms | 1 730 samples | 0.16 | 0.11 |
| 10 h | 0.36 ms | 19 samples | 0.12 | 0.12 |

Zoomed out the lane reads the store's columns (`series_columns`); writing the 10 h run took 11 min. The store column is
its `series_columns` read alone.

In a 1 h run the 36 s window reads level 0 at about 13 nodes a point (27 008 nodes).

Before CORE-50 it took 3.7 to 3.9 ms of the lane and 4.8 ms of `series_summaries` alone. After it, 0.70 ms of the
lane and 0.36 ms of the store (build-1, load 7).

A case over budget fails the run.

## Series sweep

`series-sweep SCRATCH [HOURS]` times the store's `series_columns` alone over every octave of window, from 1 sample to the
whole run. The run is 1 h of frame 4's phase currents unless `HOURS` says.

It uses 2000 columns, warm (reader kept) and cold (a reader that read nothing yet), with the nodes folded and summary
blocks under them. Windows no level holds a column of time the samples read instead.

`SWEEP_K` times one octave, `SWEEP_REPEAT` that many times over, for a profile. On build-1, 20 Nov 2026, load 7, median
ms:

| Window | Read | Nodes folded / blocks | Warm | Cold |
|---|---|---|---|---|
| 1 to 2^16 samples | samples | - | 0.09 to 0.12 | 0.9 to 1.1 |
| 2^17 | level 0 | 2 049 / 257 | 0.08 | 0.61 |
| 2^20 | level 0 | 2 049 / 2 049 | 0.25 | 5.8 |
| 2^24 | level 1 | 2 050 / 2 050 | 0.29 | 7.3 |
| whole run | level 2 | 2 642 / 1 324 | 0.22 | 5.2 |

Before CORE-50 a column folded its 1 to 8 nodes one by one. That took warm 2.2 to 2.3 ms at 2^20 and 2^24
(16 392 nodes), cold 15 to 17 ms.

A cold read decodes every node of the 2 KB summary blocks under the window once, about 2.5 µs a block. Its cost follows
the blocks, not the columns.

## GPU lanes

`gpu-lanes [FRAMES] [--software | --any] [--save DIR]` draws 1, 10 and 100 lanes of each kind headless into one offscreen
target through egui's wgpu renderer. It draws them two ways:

- the painters' egui shapes (`Egui`)
- wgpu directly in an egui paint callback (`Direct`, `src/gpu_lanes/`), with:
  - envelope columns as (along, min, max, mean) instances mapped in the shader
  - event glyphs as rect, segment, diamond and hatch instances with their antialiasing in `lanes.wgsl`
  - texts staying with egui

Series lanes are frame 4's phase currents zoomed out (about 10 500 columns a lane), event lanes frame 2's glyph board and
zooms.

A line per case:

- CPU time of egui's frame with the painters, of the instances alone, of tessellation, of upload and encoding
- GPU time of the render pass from timestamps, the frame until the GPU finished, bytes written to the GPU and draw calls
- how far the direct path's picture is from egui's

`--software` takes a CPU adapter (lavapipe, or llvmpipe through GL with `LIBGL_ALWAYS_SOFTWARE=1`), `--any` the tests' pick.

On a Radeon 890M (RADV), 19 Nov 2026, median ms of a frame, before TL-67 and TL-71. The mesh column was egui with each
envelope's columns as one mesh, which the series painter now is (TL-71):

| Lanes | Series egui | Series mesh | Series direct | Events egui | Events direct |
|---|---|---|---|---|---|
| 1 | 8.1 | 1.5 | 0.33 | 0.19 | 0.13 |
| 10 | 50 | 16 | 1.3 | 0.72 | 0.40 |
| 100 | 478 | 129 | 13 | 6.9 | 2.9 |

On llvmpipe the same frames take 18, 13 and 7.3 ms for one series lane, 1583, 933 and 496 ms for 100 lanes.

The tests (`gpu_lanes::tests`) draw both paths and hold them together:

- a mean channel difference of at most 1 of 255 and at most 1 % of pixels more than 24 apart for series lanes
- 0.1 and 0.5 % for event lanes

The differences are antialiasing of joins, rounded corners and diamond tips.

## Dense event scenes

Dense event scenes come at the end, with a third path for them:

- 10, 50 and 200 lanes of about 1000 egui shapes a lane
- 50 lanes of about 200 shapes a lane

The layout merges marks a few points apart, so a 2000 point lane holds at most about 210 marks. The scenes count shapes
instead.

The 1000 shape lanes are windows of a busy CAN bus (bursts of 12 frames every 2 ms) drawn as histogram and hatched groups:

- 50 marks and 925 shapes a lane
- 59 % rects (histogram bars), 39 % line segments (hatch lines), 2 % texts

A block or solid glyph lane caps at about 210 to 400 shapes, so those windows give way to the histogram. The 200 shape
lanes are single-frame span bars with rounded corners.

`EguiMesh` puts each event lane's rect-like shapes into one mesh and leaves the rest to egui. Median wall ms of a
frame:

| Lanes x shapes | Radeon egui | Radeon mesh | Radeon direct | llvmpipe egui | llvmpipe mesh | llvmpipe direct |
|---|---|---|---|---|---|---|
| 10 x 1000 | 1.7 | 1.8 | 0.73 | 12 | 11 | 6.5 |
| 50 x 1000 | 10.0 | 10.8 | 3.8 | 60 | 57 | 29 |
| 50 x 200 | 7.9 | 7.9 | 0.80 | 78 | 81 | 12 |
| 200 x 1000 | 41 | 44 | 14 | 233 | 224 | 103 |

A rounded span costs egui about 2.5 KB of vertices, the shader one instance.

The direct path's span pictures differ from egui's in 3.2 % of pixels, a dozen at each rounded corner. Its test therefore
allows 4 % of pixels.

The mesh keeps egui's corners (0.0024 %) and the event tolerance.
