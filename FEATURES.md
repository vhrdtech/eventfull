# eventfull features and roadmap

This file is the single source of truth for what eventfull does, what is broken and what is planned, for humans
and AI agents alike. [CHANGELOG.md](CHANGELOG.md) records what changed and when; this file records the current
state.

Split out of [IOWeaver](https://github.com/vhrdtech/io_weaver) on 7 Oct 2026, with git history. Every entry was
checked against the code on 3 Dec 2026.

## How to use this file

- **Status** of each item:
  - ✅ done
  - 🚧 in progress or partially done (the note says what is missing)
  - 🐛 implemented, but with known bugs
  - 📋 planned
  - 💡 idea, not committed to
  - 🔍 probably done or obsolete, needs a check before closing
  - ❌ dropped or superseded (in [Dropped and superseded](#dropped-and-superseded))
- **IDs** (`CORE-1`, `TL-1`) are stable: never renumber or reuse one. New items take the next free number of
  their area. Use the ID in commit messages, CHANGELOG entries and code `TODO`s (`// TODO(CORE-3): ...`).
- **Target**: no tag means not scheduled.
- **Entries** are grouped by area and sorted by ID. Each is a heading line (status, ID, slug), then a short list:
  what it does, then `Where:`, `Tested:`, `Bug:`, `Open:`, `Seen in:`, `Source:` and `Refs:` where they apply.
- When finishing work, update the entry in the same commit: mark it ✅ and name the code and tests. Don't delete done
  entries. Entries that turn out obsolete go to [Dropped and superseded](#dropped-and-superseded) with a one-line
  reason.
- A bug you find but don't fix gets an entry (🐛 on the feature, or a new item) with what triggers it.
- Small code-level gaps stay as `TODO` comments; only those that limit users or block a feature get an item.
- Items that came from the [survey of other tools](#survey-of-other-timelines-13-oct-2026) end with a class in
  italics: *expected* (users will assume it is there), *differentiator* (few tools do it well) or *delight* (not
  expected, liked once seen), and name the tools it was seen in (`Seen in:`). *Expected* ones are 📋, the rest 💡
  until picked.
- Entries with a `Source:` were collected on 13 Oct 2026 from the consumers' trackers (see
  [Where the collected items come from](#where-the-collected-items-come-from)).

## Crates

| Crate | Role |
|---|---|
| `eventfull_core` | The contract: track identity and definitions, runs, run records, the store journal, user items and ops, anchors, markers, media refs, as wire_weaver types with a versioned schema snapshot. No I/O. |
| `eventfull_time` | Clocks with exact rates and resolutions, ticks, spans, periods, clock maps with error bounds, epochs and axis anchors. no_std with alloc, builds for WASM. |
| `eventfull_picture` | The picture contract of decoders: pictures in checked planes (I420, NV12, gray, RGB, RGBA), YUV colour, a frame index, `VideoRead`. no_std, builds for WASM. |
| `eventfull_sound` | The sound contract of decoders: interleaved sound buffers, their shape, audio stream info, `SoundRead`. no_std, builds for WASM. |
| `eventfull_ffmpeg` | FFmpeg behind the media contracts (native, the one crate linking it): `VideoRead` and `SoundRead` over any file, frames and sound of any range, hardware decode on VA-API and CUDA, a probe. |
| `eventfull_image` | Still pictures: PNG and JPEG decoded to pictures, a still or a folder of stills as a `VideoRead`, JPEG encoding. Pure Rust, builds for WASM. |
| `eventfull_packets` | Media packets on tape: the packet track, its keyframe index, FFmpeg's packet source over its mapped file. |
| `eventfull_player` | A media player: decode ahead on threads, the sound device as the clock, seek, scrub, J/K/L speeds, reverse. |
| `eventfull_audio_out` | Sound out for the player through cpal: the device's play position as the player's clock, a lost device. |
| `eventfull_store` | Runs in one project file (or in memory) through ww_tape, high-rate tracks in stream files of their own: written deterministically, read back by range, followed by another process, recovered after a crash, salvaged after damage. |
| `eventfull_async` | Runtime-neutral futures and streams over a store: wait for changes and for items without blocking a thread. |
| `eventfull_view` | The view model without egui: view state, a shared view context, the saved layout, lanes, commands and edit intents. |
| `eventfull_datagen` | Seeded synthetic workloads (bursty traffic, jittered and exact periods, frames, sparse events, spans) for tests, demos and benches. No dependencies. |
| `eventfull_samples` | Seeded sample runs written to a store in a scratch folder: an events track of any items on a clock of choice, frame 2's CAN run and a decoder naming its frames. |
| `eventfull_sample_decoders` | Decoders of the samples' tracks: CAN frames as labels, colour categories and packets; generated video as a frame source. |
| `eventfull_selfperf` | eventfull's own frame times, store read times, memory and ingest rate recorded as tracks of a run. |
| `eventfull_evolution` | The wire_weaver evolution check of the saved data, and the save of its snapshots at a release. |
| `eventfull_store_ops` | Tests only: a store's operations as data, a naive model, a check of a memory and a file store against it; the fuzz corpus. |
| `eventfull_testalloc` | Tests only: a counting global allocator, per thread. |
| `eventfull_testfork` | Tests only (unix): a child forked and held at a chosen point, to force the races a fork opens. |
| `eventfull_benchmarks` | Benchmarks of event time codecs, live append, SIMD bit layouts and lane rendering on generated and real workloads, the lane and store read benches also counting allocations and bytes allocated per frame, warm and cold (`allocs.rs`, a counting global allocator in this binary only; binary, not published). |
| `eventfull_headless` | egui_kittest harnesses on a CPU rasteriser, so a rendered picture is the same on every PC. |
| `eventfull_book_shots` | The ww_tape book's data figures: eventfull lanes over ww_tape's example_drive hour, rendered headless to PNG (binary `eventfull-book-shots`, not published). |
| `eventfull_gallery` | A native gallery of the new UI elements, a page each, under switches for theme, orientation and UI scale, with a frame-time readout (opened by `eventfull-scenarios`, not published). |
| `eventfull_scenario` | The frame of the scenarios: the `Scenario` trait, steps, metrics and checks, a headless runner and a worker thread, report tables. No egui. |
| `eventfull_scenarios` | The scenarios, a module each: `project-layers`, `crash-recovery`. |
| `eventfull_scenarios_ui` | The Scenarios page in the gallery's frame: steps, controls, the stage's store in the timeline widget. |
| `eventfull_scenarios_args` | The clap arguments both scenario binaries share: size, seed, scratch, scenario names. |
| `eventfull_scenarios_run` | Binary `eventfull-scenarios-run`: the scenarios headless, Markdown tables and a JSON report, no egui (not published). |
| `eventfull_scenarios_app` | Binary `eventfull-scenarios`: the scenarios in a window (not published). |
| `eventfull_timeline` | egui painters of the timeline (ruler, lane texts, packet card, debug overlay, text cuts, theme) and the widget over a store (`widget/`); lane bodies go to a `SurfaceProvider`. |
| `eventfull_gpu` | The lane bodies drawn on the GPU: a surface provider on ve_gpu's wgpu batch; pictures as YUV textures. |

## Core storage (`CORE`)

- ✅ **CORE-4 segmentation**
  - `EventReads::segments` groups items too close together to tell apart, so a zoomed-out lane draws a bounded number of
    segments, never every item. Lanes must not bypass it (AGENTS.md).
  - A segment is an aligned block of items (ordinals `k << s .. (k + 1) << s`), each item in its coarsest block narrower
    than the window. Any window, no levels kept, the same answer live and closed.
  - Cuts nest across windows and do not move with the range; a segment's count, flags and times are exactly its items'.
  - `ChunkChecks::Strict` gives exact segments. `ChunkChecks::Overview` answers zoomed out from leaf block summaries and
    the item tree, reading no chunk (CORE-81).
  - Where: `eventfull_store/src/read/segments.rs`.
  - Tested: `eventfull_store/tests/it/segments.rs` (the invariants against a naive model by proptest, cases S1 to S12).
  - Refs: tpm P2555#17nov-2314b, `prj/P2555-eventfull/design/ram-store.md`.
- ✅ **CORE-7 repeating-sequences**
  - `RepeatFinder` finds repeated runs in a track's items, fed one by one, batch and live alike: any period up to
    `depth`, the longest stretch winning, at least two whole cycles; greedy from the left.
  - A repeat carries its sequence and cycle count (`eventfull_core::RepeatedSequence`). Held payload bytes are bounded
    by `RepeatOptions::history_bytes_max`; past it the finder decides early (`RepeatEnd::Limit`).
  - `push_gap` and suspect items end the open repeat; `peek` shows it. `find_repeats` and `write_repeats` wrap it; a bad
    depth, items out of order or a destination that can't take spans are `Refused::Repeat`. O(depth) per item, counted
    by `RepeatFinder::steps`.
  - Where: `eventfull_store/src/repeating.rs`.
  - Tested: unit tests in `repeating.rs` (cases R1 to R10, steps and held bytes bounded);
    `eventfull_store/tests/it/repeating.rs` (a round trip as a track, refusals); bench `repeating`.
  - Open: writing the result as a derived unsaved run (waits for RS3).
  - Refs: tpm P2555#17nov-2314c, `prj/P2555-eventfull/design/ram-store.md` §4.
- ✅ **CORE-15 repeats-compare-flags**
  - `RepeatOptions::compare_flags` makes items' flags part of a repeat's match; off by default.
  - Where: `eventfull_store/src/repeating.rs`.
  - Tested: `repeating.rs` unit tests `repeat_flags_in_or_out_of_the_key`, `repeat_flags_propagated_when_asked`.
- ✅ **CORE-19 save-load-file-format**
  - Runs are saved as ww_tape files: a project file `<name>.wwt` holds every run's events tracks and slow series
    (CORE-69). Each high-rate series or own events track has a stream file `<name>.files/<run>-<track>.wwt`
    (`layout.rs`, CORE-121). Each file is a chain of tape pieces.
  - Writing (`write.rs`, `series.rs`, `describe.rs`): each chain holds the run's definitions (producer, bundles,
    `eventfull_time` clocks and maps, ww_tape track definitions) and its `RunDescribe` in every piece.
  - Events chunks are sealed by item count and payload bytes (`RunOptions::chunk_items`, `chunk_bytes`), in ww_tape's
    time and payload codecs, with an item tree per piece. Series chunks are in ww_tape's sample codecs, sealed by bytes
    and at every new grid (gap, restart, change of scale); each chunk head carries its grid.
  - Series default to delta for fixed point and ALP for floats in the project file, raw in a stream file
    (`default_codec`). Series summaries per piece go on across a change of scale. Pieces are cut by size or chunk count
    (`RunOptions::cut`, `ProjectOptions::cut`). A close is `CloseAs::Closed`, or `CloseAs::Aborted` with a reason.
  - Reading (`read/mod.rs`): `ChainReader` finds pieces by tail or checkpoint, checks the chain (whole, head cut, open)
    and keeps a chunk directory. It reads items by range and samples by index with their grids, up to the first damage,
    and says where it stopped. `ReadMode::Salvage` reads on after damage and marks suspect items.
  - `RunReader` opens every chain of a run and names a stream file its manifest lists that is not there
    (`RunReader::missing`). Piece files are opened only while read, at most `StoreOptions::open_files_max` at once
    (`OPEN_FILES_MAX`, 64; `sources.rs`).
  - Tested: a piece cut at every byte reads its longest good prefix, for events and series (`tests/it/cut.rs`); damage
    costs only its chunk (`salvage.rs`). Deterministic mode writes the same bytes twice (`determinism.rs`); events,
    spans, flags and the description round-trip (`round_trip.rs`).
- 🚧 **CORE-20 track-compression**
  - A series track's sample codec is chosen per track (`RunWriter::add_series_track`'s `codec`): any of ww_tape's, such
    as `Codec::DELTA`, `Codec::DELTA2` (delta-delta), `Codec::ALP` for floats and packed 10, 12 and 24 bit.
  - Without one, a series in the project file takes delta for fixed point and ALP for floats; one in a stream file is
    stored raw (`series.rs` `default_codec`).
  - Open: float XOR; a live XOR-diff for analog tracks.
  - Source: IOWeaver TL-1 and TL-15, N#36, N#162.
- 📋 **CORE-22 per-record-metadata**
  - A fixed number of bytes per record for metadata, such as the decoded message type.
  - Items carry 32 bits of `flags` and one u64 per stored relation (`EventsWriter::push_related`, `relations.rs`),
    nothing else.
  - Open: a metadata column of a declared width per events track.
  - Source: EF sub-tracker, N#66.
- 📋 **CORE-23 aggregate-operators**
  - Generic min, max, average, sum and count over a track or a time range.
  - `EventReads::count` counts a range's items, and `SeriesReads::summaries` gives a series' summary nodes.
  - Open: one aggregate operator over any track and range.
  - Source: EF sub-tracker.
- 📋 **CORE-24 query-filter**
  - A generic filter operator over the data, expressions only, and a query language or syntax on top of it (N#110).
  - Its first users: search by number, exact or in a range, trying the number kinds asked for (u8, u16, ...) and
    ignoring a set of known ids. Filtered-only views and click-to-filter-out.
  - CORE-46 is the search over sequences.
  - Source: EF sub-tracker; IOWeaver ANA-4, N#96, N#92, N#73.
- 📋 **CORE-25 sql-query**
  - SQL query support.
  - Source: EF sub-tracker.
- 🚧 **CORE-27 sub-ns-timebase**
  - A picosecond time base and an initial offset for FPGA captures and RF samples, several time bases in one piece; or
    processing that does not depend on the time base at all.
  - Built: a track counts ticks of its own `Clock` (`eventfull_time`, CORE-62), at any exact rate, 1 ps included, its
    origin naming tick 0. A run defines several clocks (`RunWriter::add_clock`); a piece holds those of the tracks it
    has data of (CORE-74).
  - Open: tracks across epochs (`EpochChain`, `WideTick`) for captures longer than an i64 of ticks, about 106 days at 1
    ps; the store does not use them yet.
  - Source: IOWeaver TL-14, N#116, N#36; RockFace TL-13, RF N#199.
- 🚧 **CORE-28 clock-domains**
  - Tracks belong to a clock domain, and domains shift relative to each other. One track can be stretched to fit the
    start and stop points of another, with a warning when the stretch looks too large.
  - Clock sync between devices without external wires (CAN, rePort) feeds the same model.
  - Built: clocks, maps with error bounds and composition (CORE-62); a run's maps (`RunWriter::add_map`); manual map
    segments as project calls (CORE-125). `Tracks::has_path` tells whether maps join two clocks (`catalogue.rs`); the
    ruler draws a second clock through its map (`eventfull_view` `ruler/clock.rs`).
  - Open: reads apply no map: a layer on another clock is `Missing::OtherClock` (`timeline.rs`). Map tracks, the stretch
    to fit with its warning, and item times taken through a path of maps are missing.
  - Source: N#36, N#131.
  - Refs: TL-23 (the widget side).
- 🚧 **CORE-29 wall-clock-timestamps**
  - Clock timestamps instead of `Instant`, and the time calculation in general; say so when time jumps after a clock
    change.
  - Built: the wall clock is a `Clock` with origin `ClockOrigin::UnixEpoch`; a jump is a new map segment, a backward
    step a gap (CORE-62).
  - Open: a writer noticing a jump and saying so; RockFace's move off `Instant`.
  - Source: RockFace TL-4, RF N#44. RockFace BUG-5 "timestamps drift over long periods" is probably the same ground
    (`time.rs:56`, `time.rs:71` TODOs there).
- 📋 **CORE-30 track-clear-rewind**
  - Clear all tracks and rewind to 0, keeping the last run when one is running.
  - Source: RockFace TL-12, RF N#186.
- 📋 **CORE-31 track-error-notes**
  - A place on a track for errors about the track and not one event: a decoder output that failed to serialize, a broken
    import row.
  - Apps then stop logging such errors and dropping them.
  - Source: IOWeaver `decoder_core/src/writer.rs:167` and `csv_importer/i2c.rs:469` TODOs.
- 🚧 **CORE-32 timing-instrumentation**
  - Time injection, segmentation and rendering, and graph the numbers.
  - Built: the self-performance tracks record each frame's UI pass and layout time, the store's read and parse time
    (CORE-95) and the items ingested a second, drawn on the timeline (TL-69).
  - Open: the time a writer spends taking items in is not recorded; only benches measure it (`store-live`, `blocking`).
  - Source: N#66.
  - Refs: feeds TL-34.
- 💡 **CORE-33 contiguous-array-iteration**
  - Reads return contiguous arrays instead of one element at a time, with a speed comparison; vectorization should give
    a large gain.
  - Event reads give one item at a time (`EventReads::times`, `ItemTimes`); series reads give runs of samples
    (`SamplesRead`).
  - Source: N#66.
- ✅ **CORE-34 parallel-segment-inject**
  - Data is segmented into chunks and injected on several tracks at once: a `RunWriter` hands out a write handle per
    track (`EventsWriter`, `SeriesWriter`), each sealing its own chunks from its own thread. The project's `TapeMux`
    orders them.
  - Where: `eventfull_store/src/write.rs`.
  - Source: EF sub-tracker.
- 🚧 **CORE-35 bit-tracks**
  - Tracks of 1-bit and 2-bit values.
  - A series of `bool` samples is stored 8 per byte (ww_tape `Element::Bool`).
  - Open: the series lane refuses a `Bool` series (`SeriesLaneError::Element`, eventfull_view `series/mod.rs`); 2-bit
    values.
  - Source: EF sub-tracker.
- ✅ **CORE-36 periodic-data-tracks**
  - Fixed-rate series ingest. A `SeriesWriter` takes whole frames in a driver's batches (`push_samples`, `push_flagged`
    with a flags word for the summaries), seals 1 MiB chunks, and feeds ww_tape's summaries once per chunk while it is
    in cache.
  - A series in a stream file of its own stores raw samples by default, so sealed chunks are its device format, read in
    place.
  - Measured on build-1 (`eventfull_benchmarks series-ingest`, load 1.4, 16 Nov 2026) into tmpfs: complex i16 raw 1.35
    GB/s without summaries, 0.90 GB/s with every summary, on ww_tape's single-pass summary kernels.
  - Into build-1's virtio disk ingest runs at 156 to 436 MB/s, as fast as plain writes of incompressible bytes there
    (102 to 426 MB/s; the disk is shared and noisy). btrfs `compress=zstd` makes `dd` of zeros (807 MB/s) no measure of
    the disk. With one piece and no sync until the finish, pushes take 2.1 s for 2 GiB and the final sync 10 s.
  - Where: `eventfull_store/src/series_writer.rs`, `series.rs`.
  - Tested: a 48 kHz and a 100 kHz series in one run read back exactly with exact sample times
    (`tests/it/fixed_rate.rs`); bench `series-ingest`.
  - Open: no direct I/O and no sync off the writing thread; sealed chunks are not yet handed to live readers in place.
  - Refs: tpm P2555#13nov-1920b, wire_weaver STD-133.
- 💡 **CORE-37 expression-tracks**
  - For tracks that support it, a math expression that produces another track; compiled to wasm, a JIT-able scripting
    language or Python.
  - Source: N#36 "Expressions".
- 💡 **CORE-38 event-compacter**
  - Group similar events, show the first few, then "… N similar", then the latest.
  - `RepeatFinder` (CORE-7) is the existing piece; IOWeaver ANA-1 wants it wired to a view.
  - Patterns to recognise: polling (R→R→R→R, W→R→W→R or RS→RS→RS until a different value is read) and keep-alive (the
    same loop ending in a different write: nothing new was read and something else was done).
  - Source: P2555 backlog, N#147.
- 📋 **CORE-41 kind-statistics**
  - Per kind of event (a CAN id, a higher-level protocol id, an I2C address): a running total since the start of the
    capture, the last device reset or a chosen time mark.
  - Also the count in the previous N seconds, the time of the previous and the next one, and the frequency, shown or
    graphed.
  - Source: N#87 "Count of kind", N#89; journal 1 Jun 2024.
  - Refs: builds on CORE-23.
- 💡 **CORE-42 time-density-index**
  - An index that keeps a time and the number of events around it, assuming lookups of a time window are cheap.
  - Segmentation (CORE-4) and block summaries (CORE-81) already give counts per window; what this would add is open.
  - Source: journal 1 Jun 2024.
- 📋 **CORE-43 triggers**
  - Trigger on some amount of events within a window, and on a sequence of events.
  - Source: N#93, N#94; "configurable triggers that catch rare events and show them clearly" in the 2024 log collector
    concept (tpm `ideas/P2405-logweaver/notes.md`).
- 💡 **CORE-44 causality-analysis**
  - "Probably caused by / probably causes", with a confidence where possible. Differences tell going up from going down;
    all permutations when the structure is unknown.
  - With user events (TL-25) marked several times as positive and negative, the system works out the most probable
    cause.
  - Source: N#90, N#95; journal 1 Jun 2024.
- 🚧 **CORE-45 state-tracks**
  - Read a sequence of input signals as a state and inject it as events, such as power and sleep states from the power
    rails.
  - Built: a track kind holds the transitions: an events track with `TrackRepeat::State`, each item the track's state
    from its tick on, read with `ChainReader::state_at` (CORE-74).
  - Open: the state decoder that reads input signals as a state.
  - Source: N#53 "State decoder / observer", N#36.
  - Refs: drawn by TL-39.
- 📋 **CORE-46 structural-search**
  - Search for a sequence across the events of one or several tracks, such as `read(0x13) == 0x21; delay(1ms);
    write(0x14, 0x00)`.
  - Extractors: register read or write with an optional address and value or bitmask; positive or negative pulse with an
    optional duration; positive or negative edge; sequences; OR, AND, XOR.
  - Sources mix: a write on I2C, then a transmit on USART, then an IRQ pulse. The extractors that know a protocol come
    from the app; the engine is here.
  - Open: a strict syntax that covers all cases, read as expressions or as function calls.
  - Source: IOWeaver ANA-2, N#30.
- 📋 **CORE-47 virtual-events**
  - Events generated from configurable conditions or a structural search and written to a track, to look at them on the
    timeline.
  - Source: IOWeaver ANA-3, N#45.
  - Refs: needs CORE-46.
- 🚧 **CORE-48 late-events-backfill**
  - After a lost connection, the app loads everything the device recorded meanwhile into the past of a live track. The
    same for a recording pulled from an SD card later.
  - The ranges that exist on the device but are not pulled yet show on the timeline (TL-26 draws them).
  - Built, the store side: an item starting before its track's newest final item goes to the run's one backfill run,
    made with the first such item. Its run record names the live run as its input, and it takes every item, however late
    (CORE-71, CORE-85, `write.rs`).
  - The timeline reads a run with its backfill run as one layer, late items in place (CORE-70).
  - Open: the app side: the reload after a lost connection, SD card pulls, the ranges not pulled yet.
  - Source: N#103 "Real time reload of missed events"; IOWeaver DEV-17, N#71.
- 📋 **CORE-49 import-export-formats**
  - Export tracks to CSV, XLS, JSON, RON and Matlab; import existing formats for analysis or to add to a capture, VCD
    and GTKWave among them.
  - IOWeaver has importers for CSV (CAN, I2C) and MDF of its own; what is generic about them would move here. Not the
    native format, which is CORE-19.
  - Source: N#107, N#106, N#129.
- ✅ **CORE-50 bucket-downsampling**
  - Min, mean and max per bucket of a series, in levels of 16 times more samples each, not wall-clock tiers. For any
    element, f32 included.
  - `ChainReader::series_summaries` reads the stored summary nodes of one level over a range of samples: min, max, sum,
    sum of squares, clipped count, flags, mean and max of |IQ|^2 per channel. A stretch too short for the level gives
    its highest node; `series_level` picks the level for a pixel's samples.
  - Blocks are found by binary search, so the cost follows the nodes returned, not the track's length.
  - A reader keeps the summary blocks it read decoded, up to `SERIES_BLOCKS_KEPT` (32 MiB), and `SeriesReads::visit`
    hands out nodes borrowed from them. A kept block also keeps its nodes merged in aligned groups of 2, 4 and 8, made
    at first use.
  - `series_columns` folds the nodes of the level a column holds into columns on that level's node grid, a power-of-two
    count of nodes wide (up to twice the columns asked). Each column is the exact fold of the samples it names, unmoved
    by a pan and nested across zooms.
  - A column of whole blocks folds one group, so a warm read folds about one node a column. Neighbouring blocks are read
    at once and decoded column by column.
  - Float columns take infinities as the nodes hold them: an infinity is the column's extreme and makes its sums
    infinite, a NaN makes the sums NaN, and `clipped` counts both. This is the contract, not skipped.
  - Summary blocks have verdicts in the project's verdict table (CORE-79), checked before a kept copy is used and by a
    verify.
  - 1 h of 48 kHz x 3 i16, 2000 columns, every octave of window (bench `series-sweep`): warm 0.08 to 0.29 ms, cold 0.6
    to 7.3 ms.
  - Where: `eventfull_store/src/read/series_summaries.rs`, `read/series_columns.rs`, `read/series_reads.rs`.
  - Tested: `tests/it/fixed_rate.rs` (every node of every level against a naive model, in own and shared chains across
    cuts; the last minute and 10 h at 100 Hz read nodes and blocks of the same order). `tests/it/series_verdicts.rs`
    (kept blocks read no file, a bad block bad for every reader, columns exact and nested on a fixed grid, merged
    groups, columns over a bad chunk, `float_columns_fold_infinities_and_nan_as_the_nodes_hold_them`).
  - Refs: CORE-23, TL-20; P2555#19nov-0130, P2555#19nov-0757. tpm_mesh_dash's load history is a series track (APP-23
    there; tpm P2555 `#7oct-1749`).
- ✅ **CORE-51 sync-track**
  - A track usable from a plain thread, without tokio: the store's API is synchronous and needs no async runtime.
  - Writing: `RunWriter` keeps each events track's open chunk in a `LiveTrack` (`live.rs`); items may come out of order
    by start, sorted into the open chunk. The oldest `chunk_items` final items are sealed (CORE-85), written while
    readers still see them open, then moved to the sealed list in one short critical section.
  - Reading in the writer's process: `LiveRun::snapshot` copies each track's sealed list (shared segments) and open
    chunk (shared until it changes). A `RunSnapshot` is read without the writer's locks, sealed chunks through a
    `ChunkCache` of chunk bytes as read (`events.rs`, `write.rs`).
  - Changes: `Store::subscribe` gives coalesced changes from a flag per subscriber, with a waker for repaints
    (`notify.rs`).
  - Live log: slow tracks' items go to record blocks within the latency, 50 ms by default (`livelog.rs`,
    `RunOptions::live_log`, `RunWriter::tick`). Followers show them open, and `ChainReader::unsealed` reads them from a
    run whose writer stopped.
  - Other processes: a store open to read follows the runs another process writes in its project file (`follow.rs`,
    CORE-121), waiting at a block the end of the file cuts. A reader follows each item (31 ms worst measured); a writer
    killed with SIGKILL loses only what its log had not written.
  - A reader at 60 frames per second leaves append time unchanged (bench `store-live`).
  - Tested: `tests/it/live.rs` (a naive model at every step), `tests/it/follow.rs`, `tests/it/store.rs`,
    `tests/it/livelog.rs`, `tests/it/procs.rs` (two processes).
  - Refs: tpm P2555 `#7oct-1749`, P2555#13nov-1920. Recovery at a project's open is CORE-121; `Store::memory` is
    CORE-126.
- 🚧 **CORE-52 event-links**
  - A typed link from one event to another, on any track: request to response, write to ACK, IRQ to handler to log line,
    a decoded event to its source bytes.
  - A track declares named relations, each with a target track by run and identity (ww_tape `RelationDef`,
    `RelationTarget`); with `RelationValues::Stored` each item carries a value pointing into the target (`source`,
    `parent`, `entity.<field>`). `EventsWriter::push_related` writes them (CORE-53).
  - From an item, `Relations::value` gives its link; `Relations::find` gives the items linking into a span of values,
    the reverse link. `TrackFacts::relations` (`RelationFact`) lists a track's relations and targets.
  - Open: following a valued link to the target track's item in another run in one call (only `context` relations
    resolve their run, `Store::context_at`); arrows between linked events (TL-52).
  - Where: `eventfull_store/src/read/relations.rs`, `relations.rs`, `catalogue.rs`.
  - Tested: `tests/it/relations.rs`.
  - Seen in: Perfetto flows, Trace Compass arrows, Tracy (asked for). *differentiator*
- ✅ **CORE-53 parent-child-events**
  - An event can have a parent and sub-spans: transaction > frame > field > bit, a defmt span and its log lines, the
    address / data / ack parts of one I2C transfer with their own times.
  - `EventsWriter::push_related` gives one u64 per relation with stored values (`push` is refused on such a track). A
    relation that never decreases is checked against both neighbours at the item's place. Values ride in the live log
    and in relation columns, and survive a crash (`project/resume.rs`).
  - Lookups by value (`Relations::find`, `children`, `parent_item`, `value`, `enclosing`; `HeldRelations::relations`)
    cover the run and its backfill run. A monotone relation is searched per stretch between breaks (ww_tape
    `relation_break`); the rest is scanned up to `RELATION_SCAN_CHUNKS_MAX` chunks, past chunks whose value bounds or
    times can't hold the answer (`ChunkLoc::values`).
  - A lookup names items as reads do: an `ItemRef` for a sealed chunk, provisional for an open item.
  - `Store::context_at` reads `context` relations (no values) from the one run of the store claiming the target's
    record, its own or an alias (`Store::claim_record`, CORE-87), refused when several claim it
    (`Refused::AmbiguousTarget`).
  - Where: `eventfull_store/src/events.rs`, `relations.rs`, `read/relations.rs`, `livelog.rs`.
  - Tested: `tests/it/relations.rs`; bench `relations` (`eventfull_benchmarks`).
  - Seen in: Ellisys, Total Phase, Tracy, PulseView decoder stacks; drawn by TRK-8 (nested lanes, planned). *expected*
  - Refs: R3-2 of the relations design.
- 🚧 **CORE-54 bucket-representative**
  - A segment of a zoomed-out window carries a representative event (the longest or the most severe, never just the
    first) and rate, not only a count.
  - Bucket widths snap to a fixed ladder so results are reused while a zoom animates: segments are ordinal-aligned
    blocks of `2^k` items whose cuts nest across windows (CORE-81). A group carries count, first start, latest end and
    flags OR (`Segment::Group`).
  - Track data is prepared off the UI thread and the last result kept for drawing (eventfull_timeline
    `widget/worker.rs`: the worker fills one draw list while the UI draws the other).
  - Open: a representative item per segment, and its rate; drawn by TL-42.
  - Seen in: Perfetto mipmaps, Tracy. *expected*
  - Refs: extends CORE-4.
- ✅ **CORE-55 last-at-or-before**
  - A cheap query for the last event of a track at or before a time: `EventReads::last_at_or_before` (CORE-77).
  - It feeds the value-at-cursor readout (TRK-2), replay (IX-15) and every "state at time T" view of an app.
  - Where: `eventfull_store/src/read/events/mod.rs`.
  - Tested: `tests/it/event_reads.rs` (against a naive model).
  - Seen in: Foxglove message latching, rerun. *expected*
- 🚧 **CORE-56 retention-ring-buffer**
  - For long live captures keep the last N seconds or bytes and drop the oldest, with a pre / post window kept around a
    trigger (CORE-43). The evicted range and any range where data was lost are recorded so TL-26 can draw them.
  - A memory project keeps the last N bytes: past its `MemoryBound` at a cut the oldest pieces are dropped
    (`ProjectFile::memory`, `Store::memory`; CORE-98, CORE-126).
  - What a bound dropped is recorded per track (`Dropped`: items, last tick dropped, first tick held;
    `RunWriter::memory_held`, `memory_first_tick`), and lanes mark the dropped stretch (eventfull_view `dropped.rs`,
    `DroppedMark`).
  - Lost ranges read as named holes: `HoleWhy::Gap` (a source lost, CORE-136), `HoleWhy::Damaged`, `HoleWhy::Pruned`.
  - A project file drops data only when asked: `Store::prune_track` drops one closed track's items and keeps its
    summaries (CORE-133); `Store::compact` removes the bytes of deleted runs (CORE-134).
  - Where: `eventfull_store/src/project/memory.rs` (`Ring`), `live.rs` (`Dropped`), `head.rs`, `project/compact.rs`.
  - Tested: `tests/it/memory.rs`, `gaps.rs`, `prune.rs`, `compact.rs`; eventfull_view `tests/it/dropped.rs`.
  - Open: a bound by time (the last N seconds); a retention policy for a project file; the pre / post window around a
    trigger (CORE-43); capture ranges drawn by TL-26.
  - Seen in: CANoe global buffer, SystemView overflow. *expected*
- 🚧 **CORE-57 severity-model**
  - Severities beyond the user flags (note, warning, error) with a group (checksum, malformed, sequence, timing), so
    errors can be summarised, counted and muted per kind.
  - A track's `FlagTable` (eventfull_view `events/mod.rs`) names each flag bit with a `Severity` (`Normal`, `Warning`,
    `Error`). A store group ORs its items' flags, so the error kinds a group holds show at any zoom (TL-42).
  - Open: a note severity, counts per kind (summaries keep the flags OR only), muting per kind; AX-10 uses it.
  - Seen in: Wireshark expert info. *expected*
- 💡 **CORE-58 several-timestamps-per-event**
  - One event holds device time and host receive time, and has a sequence index; any of them can drive the axis (TL-58).
  - An item has one start and end on its track's clock; clock maps (CORE-28) relate a device clock to a host clock per
    clock, not per item.
  - Seen in: rerun timelines, Foxglove timestamp source, SystemView target / recording time. *differentiator*
  - Refs: CORE-28, CORE-29.
- 💡 **CORE-59 decoder-field-schema**
  - A decoder describes its events to the library: named fields with a path that addresses one (the thing dragged in
    TBL-6), a kind key ("same CAN id"), label variants from long to short (TL-43), and a "boring" mark on fields and
    events (TL-57).
  - A `Decoder` registered per item type gives labels longest first, a colour category and tooltip lines; the fields
    fallback names fields from the type's bundle (TL-90, eventfull_view `decode/`).
  - Open: field paths, a kind key, the boring mark.
  - Seen in: *differentiator*
- 💡 **CORE-60 capture-filter**
  - Drop events on ingest by a filter. Low priority: every tool that has both says keep everything and filter the view.
  - Seen in: Wireshark, Total Phase. *expected*
- 💡 **CORE-61 view-time-duration-filter**
  - Hide events shorter than a minimum on one track, at query time, without touching the data and adjustable after the
    capture.
  - Seen in: Saleae's glitch filter, which must be set before capturing (a standing complaint). *differentiator*
- ✅ **CORE-62 time-types**
  - Crate `eventfull_time`: no_std with alloc, built for `wasm32-unknown-unknown` too.
  - Clocks with key, origin, exact rate and resolution (`clock.rs`). `Tick`, `Ticks`, `At`, half-open `TickSpan` and
    `ClockSpan` (`tick.rs`). Exact `Period` and `SeriesTiming` (`period.rs`).
  - `ClockMap`: strictly increasing `MapSegment`s with `Ratio64` slopes and error bounds (`map/mod.rs`). Exact inverse,
    outward span images, composition along a `MapPath` that refuses or refits a slope past u64. `ClockMap::with_manual`
    overrides an estimated map.
  - `EpochChain` and `WideTick` for captures longer than an i64 covers (`epoch.rs`); `AxisAnchor` and `Affine` for views
    (`axis.rs`).
  - Feature `shrink_wrap`: the wire forms on the types themselves, and `ClockDef` / `ClockMapDef` for `Clock` and
    `ClockMap` (`wire.rs`). A read refuses what the constructors refuse. Wire `w1.0`, saved data (CORE-135).
  - Where: `crates/eventfull_time/src/`.
  - Tested: `eventfull_time/tests/it/` (`map_props.rs`, `wire.rs`, `exact_positions.rs`), `map/tests.rs`.
- ✅ **CORE-63 core-contract**
  - `eventfull_core` holds wire_weaver types only, and does no I/O.
  - Track identity: key plus dimensions, the same `TrackId` as ww_tape (`ids.rs`). Re-exported from ww_tape:
    `TrackKind`, `EventsDef`, `Ends`, `GridDef`, `SeriesGrid`, `Items`, `Element`, `ElementDesc`, `SampleShape`,
    `SeriesSummarySpec`, `TypeRef`, `TypedItem`, `Dimension`, `track_id`, `track_key`.
  - Runs: `RunRecord` with settings, inputs and an application value (`run.rs`). `RunId` is SHA-256 of the record plus a
    nonce; `RunId::to_tape` is its ww_tape owner.
  - The `Project` trait and its entries (CORE-117, `entry.rs`). `UserItem`s with `Anchor`s on the pointed-at clock and
    an optional exact item; `Marker`, `Label`, `Grade`, `Drawing` (`user.rs`).
  - `MediaRef`, `Frame`, `Packet` and `Key` (`media.rs`); `TrackHints` and `HintedTrack` (`hints.rs`); `TrackHead`
    (`head.rs`). The time types are `eventfull_time`'s, re-exported.
  - Saved data on wire `w1.2` (`VERSION`, CORE-135), checked by `just lint` against `api_snapshots/`. `own_snapshot!()`
    embeds the saved bundle of the crate's version and its ApiHash, which `type_ref` names.
  - `just api-save` writes the snapshots through `eventfull_evolution`, which depends on no eventfull crate and so
    builds right after a version bump (`crates/eventfull_evolution/src/main.rs`).
  - Tested: `eventfull_core/tests/it/round_trip.rs`, `evolution.rs`.
- 🚧 **CORE-64 run-single-file**
  - A run's events and series in one file: the project file holds every run's events tracks and slow series, and
    `SeriesChain::Shared` puts any series there (CORE-69).
  - Open: aligned series chunks in the project file, small blocks filling the gaps. Conversions both ways: a stream
    file's track into the project file, and a track's blocks into a stream file of its own.
  - Refs: time-storage Q43.
- ✅ **CORE-66 run-pointers**
  - Which runs a track shows are puts in the project file (CORE-119, CORE-121). `Store::put` shows a run over some
    tracks, over a range or everything it holds, as the newest layer of each.
  - `Store::set_current` puts a run whole over every track it holds (a rerun). `Store::withdraw` takes a put back for
    some tracks; `Store::layers` and `StoreSnapshot::layers` give each track's layers.
  - A put is refused for a run not in the project, hidden or unreadable, a track it lacks or an origin track, more than
    `PUT_TRACKS_MAX` (4096) tracks, and a track on an unknown clock or another clock than the layers below. An aborted
    run is refused unless `Aborted::Allow`.
  - Run records list each track read with its identity and range (`TrackRead`); `Store::run_record` reads one back. Run
    ids are the record hash plus a nonce, 0 in deterministic mode (`RunOptions::live`).
  - Subscribers get `Change::Project` for each put and withdrawal.
  - Where: `store.rs` (`check_put`, `read_checked`).
  - Tested: `tests/it/runs.rs`, `tests/it/timeline.rs` (`a_put_on_another_clock_is_refused`).
- ✅ **CORE-68 store-track-handles**
  - A write handle per track: `RunWriter::add_events_track` returns an `EventsWriter`, `add_series_track` a
    `SeriesWriter`. Each owns its track's open chunk and is used from its own thread, so worker threads write their
    tracks at once.
  - A seal copies the items out under the track's short lock and encodes them outside any lock. The chunk goes to the
    project's mux through the track's sender, or into its stream file from the handle's thread (`events.rs`,
    `series_writer.rs`, `write.rs`).
  - A dropped handle goes back to the run: `RunWriter::events` and `series` take it again, waiting while the run seals
    that track. `close(CloseAs::Closed)` is refused with `Refused::TrackHeld` while one is out, and nothing changes.
    `CloseAs::Aborted` always ends the run; handles still out keep what they sealed and refuse later calls with
    `Refused::Closed`.
  - A track is added only after everything that can refuse it passed. One whose first writes fail stays a dead track
    that doesn't block the close.
  - Readers: `LiveRun::snapshot` takes the tracks no writer holds first (`LiveTrack::try_snapshot`, `snapshot_ready`)
    and waits only on the busy ones (`live.rs`). Items taken out to be sealed count as sealed for the live log, so a
    track turning slow during a seal doesn't log them again.
  - The run's describe records go out as what changed since the last; the manifest is split into records of at most 64
    track ids (`describe.rs` `MANIFEST_TRACKS_MAX`). Deterministic mode: the same calls in the same order give the same
    bytes, from one thread or several taking turns.
  - Tested: `tests/it/handles.rs`: 8 threads writing 8 tracks beside a reader, overlapping readers beside a writer. Also
    handles parked and taken again during a seal, an abort with a handle out, a track whose chain can't be made.
    `tests/it/determinism.rs`: threads taking turns write the same bytes.
  - Measured (`eventfull_benchmarks store-live`, 24 cores): 16 writers append at 43 ns/item together. A reader at 60
    frames per second waits 10 to 21 µs for a busy track with 1 and 4 writers. With 16 writers it waits up to 0.23 ms.
- ✅ **CORE-69 slow-series-shared-chain**
  - A series gets a stream file of its own only by `SeriesChain::Own`, or when its declared rate reaches
    `RunOptions::own_chain_bytes_per_s` (1 MiB/s by default). The rate is the clock rate over the period, times the
    frame's bytes.
  - The others store their chunks and summaries in the project file with the events tracks: `SeriesChain::Shared`, and
    `Auto` below the rate, at an unknown rate or past `own_chains_max`.
  - `RunOptions::own_chains_max` (128) limits only own chains. `RunReader::chain_of` finds a track's chain.
  - Where: `eventfull_store/src/series_writer.rs`, `write.rs`.
  - Tested: `tests/it/handles.rs` (`ten_thousand_slow_series_and_four_fast_ones_write_with_a_handful_of_files`,
    `an_auto_series_goes_to_the_shared_chain_past_the_cap`); `tests/it/series.rs` (slow series round-trip across cuts,
    each piece reading alone).
- ✅ **CORE-70 timeline-layers-merge**
  - `Store::timeline` gives the timeline: every track's current layers, from the project's puts, merged on read
    (`timeline.rs`).
  - A layer reaches its range, else what its run's record covers, else the run's extent of the track (growing while
    live). The newest layer reaching a tick owns it, found by one sweep over layer edges; an item shows when its run
    owns its start (`merge.rs`).
  - A read is a `Cursor` handing out `Batch`es. A chunk is decoded once its first start is due, about one per source at
    a time. A run's backfill runs are sources of its layer, overlapping chunks merging like layers (`parts.rs`).
  - Every layer has a `TrackState`: present, partial (a backfill run gone), missing (gone, no track, unreadable, another
    clock, unknown clock, other shape) or pruned. A missing run owns its range, else its covers, else every tick, so
    older data never shows through it.
  - A read reports `Hole`s in start order with the items and goes on with what is whole: missing, backfill, damaged
    chunk (cut to the ticks its layer owns), pruned, gap. A part that fails to load ends the batch and is tried again by
    the next; parts out of order fail the read.
  - An instant range holds the items containing its tick. Tracks hold their runs; a timeline reads a run when a track of
    it is first built.
  - Opened runs are kept LRU (`RUN_READERS_MAX`, 256); a run's files are checked for a change once per timeline
    (`parts.rs` `Stamp`).
  - `Timeline::coverage`; `Timeline::stale`, direct inputs exact to track and range read, with no put and an unknown
    range as answers of their own; `Timeline::join`, an overlap join of two runs as a cursor, refused for a missing run
    or two clocks (`lineage.rs`).
  - A backfill run is known by the note the store writes into its files (`StoreNote::Backfill`), never by its record's
    shape. Series tracks merge their samples by CORE-116.
  - Tested: property tests against naive models with spans and backfill runs, a fresh process reading the same timeline
    (`tests/it/timeline.rs`).
- ✅ **CORE-71 backfill-any-order**
  - A run has at most one backfill run, and no item is too late. The backfill run's tracks keep the reorder window, but
    their sealed chunks may overlap in time and come in any order of start, each sorted inside.
  - A backfill run's tracks write no ww_tape item tree, which takes items in order of start only (`events.rs`). The
    run's own tracks stay strictly ordered.
  - A live track's `ChunkList` says whether its chunks overlap and sorts them by start once per snapshot for a read;
    streams give a run's open items where their first start falls (`parts.rs`). `TrackSnapshot::items` and
    `ChainReader::items` read overlapping chunks in order of first start and sort; at a bad chunk they give the items
    starting before it.
  - A merge decodes a sealed chunk once, from its first item that may show, as columns allocated once and shrunk only
    when mostly unused. It makes each item when it hands it out.
  - It allocates at most about `StoreOptions::read_alloc_bytes_max` (256 MiB by default), counted as allocated: held and
    parked chunks, and one decode's block and lz4 column. Past it the chunk whose next item comes last is let go and
    decoded again from there when due (`merge.rs`, `read/mod.rs` `decode_items`).
  - `Cursor::stats` counts chunk decodes, items decoded, bytes read and decompressed, bytes held and the largest
    decode's buffers. `TimelineTrack::overlap_depth` says how deep a track's chunks overlap. Nested backfill runs
    written by v0.10.x still read.
  - Bench `store-overlap`, 1 M items and 1 M late ones (overlap depth 244): 132 ns per item with the default budget, one
    decode per chunk, against 104 ns straightened. A 4 MiB budget decodes chunks again: 0.22 decodes and 46 us per item.
    Bench `store-live` shows the ordered path's append time unchanged.
  - Straighten: `Store::straighten`, on the user's command, writes a closed run's events tracks merged with its backfill
    runs as one strictly ordered run. It holds the run's record, an id hashed from the record and the note, its clocks,
    maps and track definitions, and `StoreNote::Straightened`. A second straighten returns the run.
  - It refuses unless every chain of the run and its backfill runs reads whole (`RunRefused::NotWhole` names the file).
    An aborted source makes the new run aborted, its reason `STRAIGHTENED_FROM` and the sources' reasons; else a
    recovered one makes it close after a `Recovered` fact.
  - A straighten hides nothing and puts nothing. The new run replaces the events tracks only; series tracks stay on the
    run (`Straightened::series_left`). `Store::set_current` of it shows it over its events tracks
    (`Straightened::events`).
  - Item ordinals change: each events track gets two origin tracks, one `OriginStretch` per stretch of consecutive items
    of one run, by new ordinal (`StoreNote::OriginMap`) and by source (`StoreNote::OriginBySource`). The by-source
    stretches are sorted in batches spilled to `<name>.files/scratch` beside the project file, in memory for a memory
    project.
  - A reference taken before resolves after (`Store::item_straightened`) and back (`Store::item_origin`) by a binary
    search over chunks, also once the run is hidden. Decoded chunks and probed first stretches are cached under
    `StoreOptions::origin_cache_bytes_max` (4 MiB by default, `origin.rs`). A straightened run that doesn't read whole
    is refused (`RunRefused::NotWhole`), never answered "no such item".
  - Origin tracks take no put (`RunRefused::OriginTrack`) and are read through the run. A failed straighten is aborted
    and deleted; a straighten after a failed or stopped one is refused with `Refused::Exists`.
  - Where: `write.rs`, `events.rs`, `merge.rs`, `parts.rs`, `straighten.rs`, `origin.rs`.
  - Tested: `tests/it/timeline.rs` (a property test of items in any order and lateness read back in order, live and from
    the files; a heavy-overlap read within the byte budget; 1000 overlapping chunks decoding each item once),
    `tests/it/straighten.rs`.
- ✅ **CORE-72 store-on-ww-tape-writer**
  - eventfull_store writes through ww_tape's own writers: the project file through one `TapeMux` (CORE-121), each stream
    file as a ww_tape `PieceChain` (`chain.rs`).
  - A chain cuts when `cut_due` says so and keeps only what it wrote of the describe state. Definitions go in before the
    data that needs them (CORE-74).
  - Recovery runs at a project's open (`project/resume.rs`): ww_tape resumes the file after its last whole block. The
    live log's items past each events track's last chunk are sealed, stream files close after their last whole block,
    and `Recovered` and `Closed` entries end the run.
  - The project file's kernel lock refuses a second writer; a run another writer holds is refused
    (`RunRefused::Writing`).
  - Tested: `tests/it/recover.rs` (a run killed at every block boundary recovers what a reader took; many runs killed at
    every block keep every whole entry; damage with data after it; an own series chain; a backfill run; state tracks; a
    track with no data), `tests/it/chains.rs`.
  - Refs: P2555#16nov-1143, tpm P2555 `project-file.md`.
- ✅ **CORE-73 provisional-item-names**
  - An item gets an `ItemRef` only once its chunk is sealed; one still open, in a run or its backfill run, gets a
    `ProvisionalItem` (`item_name.rs`).
  - `TimelineItem::name` and the join's results are an `ItemName`, sealed or provisional; `TimelineItem` carries no raw
    ordinal.
  - A provisional names the item for the read that gave it, has no conversion into an `ItemRef` and is no wire type. No
    place that keeps a reference (anchors, `based_on`, origin tracks, origin lookups) takes it; a straighten refuses an
    item still open.
  - `Store::resolve` finds it again by its start, its place among the open items with that start and a check of its end,
    flags and payload. It gives the `ItemRef` once sealed, a fresh provisional while open, or gone.
  - A sealed late item's `ItemRef` names its backfill run, which `Store::item_straightened` resolves after a straighten.
  - Tested: `tests/it/timeline.rs` (`an_open_item_is_provisional_until_sealed_and_resolves_after_a_reorder`,
    `a_late_item_open_in_the_backfill_run_is_provisional_and_seals_naming_that_run`).
- ✅ **CORE-74 tape-format-1**
  - eventfull_store on ww_tape format 1. Each chain holds the run's ww_tape `Definitions` beside its writer, under the
    same lock (`chain.rs`).
  - The writer puts a definition before the data that needs it, so a piece holds only the tracks it has data of, with
    their clocks, maps and bundles. The run record, manifest and notes are typed-item puts in every piece. The producer
    and layout are writer options (own series chains aligned).
  - State tracks: an events track with `TrackRepeat::State` puts each item (instants, no flags), and each new piece puts
    its item in force again; `ChainReader::state_at` reads it. A push of the payload in force at a later tick writes
    nothing: the state keeps its first tick.
  - Every reader shows a state track's items: a live snapshot and a follower as open items, the timeline from the files
    as an open part, a straighten as puts. The timeline's part is suspect where a lost put may have ended a state.
  - The live log counts on the reserved clock `LIVE_LOG_CLOCK` (`u32::MAX`).
  - A prefix read takes each piece's definitions from its index (`TapeReader::definitions_at`) and passes over a bad
    block of puts as damage (`read/mod.rs`). A `state_at` read that a lost record of the track may change is not
    `whole`.
  - A chain of another ww_tape format is refused by name and version (`Refused::OtherFormat`), never shown as holes.
  - A track with no data reads back present and empty: the project file puts its definition when it is defined
    (CORE-121), a stream file a `Declared` item at its close (`chain.rs`). A straighten numbers the clocks its files
    define anew, by key.
  - Live in-process reads take a chunk's offset from what ww_tape's `write_chunk` placed (ww_tape TAPE-2).
  - Tested: `tests/it/chains.rs`, `tests/it/recover.rs` (state tracks across cuts and recovery), the whole store suite.
  - Refs: tpm P2555#17nov-1455.
- 🐛 **CORE-75 live-hammer-append-slower**
  - On ww_tape format 1, `eventfull_benchmarks store-live` with one writer and a reader snapshotting without pause
    appended at 233 to 337 ns per item, against 167 to 170 ns on v0.12.1 (load 5 to 6). Every other case, 4 and 16
    writers included, was within noise.
  - Suspected in ww_tape: `write_chunk` and `write_block` read back and decoded each block they were handed, under the
    shared lock. Nothing to change here.
  - On ww_tape 99ed211 (no re-decode in `write_chunk`; load 1.0 and 6.7): one writer with the hammering reader at 159 to
    296 ns against 238 to 328 on v0.12.1, no longer slower.
  - Bug: one writer without a reader appends at 130 to 162 ns against 107 to 109 on v0.12.1. A bench case; no ignored
    test.
  - Open: measure again at a lower 5-minute load.
- ✅ **CORE-76 series-chunk-grids**
  - Each series chunk's head carries its samples' `SeriesGrid` and scale (ww_tape TAPE-3). A series track is a stream
    track with no records: no segment puts, no state policy (`series_writer.rs`).
  - A gap starts a new grid more than a period after the last sample, else `SeriesError::GridTooClose`.
  - `ChainReader::series_timeline` builds the grids from the chunk heads alone and names as `Damage` each chunk whose
    head doesn't read or that the timeline refuses (`read/mod.rs`). `samples` stops at (prefix) or leaves out (salvage)
    such a chunk.
  - Tested: `tests/it/series.rs` (grids, gaps, a damaged head, an overlapping chunk), `tests/it/fixed_rate.rs`.
- ✅ **CORE-77 packed-event-reads**
  - Reads of an events track on its packed chunk bytes, nothing decoded ahead: `EventReads` (`read/events/mod.rs`), from
    `ChainReader::event_reads` or `TrackSnapshot::reads`.
  - Queries: lower bound, last at or before (CORE-55), get by ordinal, times or payload alone, counts in a range by two
    lower bounds, iteration either way. `scan` gives a decoded group at a time; the summary node of any ordinal range
    comes from group headers and group flag ORs.
  - A chunk is checked and parsed once and kept parsed up to a byte budget. The stored item tree reads by level with
    `ChainReader::event_tree` (`read/event_tree.rs`), the stored-tree walk shared with series summaries.
  - A track whose chunks overlap (a backfill run's) is refused (`Refused::UnorderedTrack`), as is a track of another
    kind. A bad chunk, or one whose head differs from its directory entry, is `StoreError::Damaged` for each query that
    reaches it, in either read mode. Lost chunks are gaps every query steps over.
  - A state track's suspect items stay suspect. Nodes are `EventSummary`, not ww_tape's type.
  - Tested against a naive model: `tests/it/event_reads.rs` (equal starts, long spans, negative and extreme ticks,
    chunks of 128 to 4096, reorder window, live snapshots, damage, gaps, a stopped writer's log, a state track),
    `read/events/tests.rs` (entries and heads that differ). Bench `event-reads` on 10 M events.
  - Refs: tpm P2555#13nov-1920c.
- ✅ **CORE-79 store-read-path**
  - Cache: a `ChunkCache` holds each chunk as a `ParsedChunk`, its CRCs checked once and its columns parsed over its
    bytes (`read/chunk.rs`), counted as its block plus its lz4-decoded payloads. `TrackSnapshot::items`, a snapshot's
    `EventReads` and the timeline's snapshot parts read it without checking its CRCs again (`ChunkCache::checks`,
    `EventReads::parses` count).
  - Decoding: chunk items decode a group of 128 at a time, payloads walked in order. `iter_items` (batches of 16
    doubling to 1024), `iter_times` and `scan` hold their chunk, parsed once past the budget.
  - Directory (`read/directory.rs`): shared per chunk list or per chain reader and track, kept at each seal in segments
    of 64, a failure kept. It carries level-0 item tree nodes (`LeafNode`, 2048 items), so `EventReads::node` reads
    chunks only outside whole nodes; `EventReads::leaf_edge` puts a slice edge on a node edge. `items()` and column
    reads take the directory without its leaf nodes, built at the first `node`.
  - One check (`read/check.rs`) for every read that takes a chunk's items: CRCs, head against index entry, columns. Its
    users: `EventReads`, `ChainReader::items`, the timeline cursor's parts, the cache, followed runs.
  - Verdicts (`verdicts.rs`): what a check finds moves the chunk's verdict forward: unverified, intact, failed,
    salvaged, damaged. There is one table per project file, known by its device and inode, kept for the process's life
    (`VerdictTable::of_project`, `Store::verdicts`). It is keyed by run, track, first item and backing, and shared by
    every store, reader by the index, snapshot and opened run of the project, across a live run's hand-over to its file.
    A salvaging reader and a `ChainReader` of bytes keep a table of their own.
  - Generations: a reader takes each piece file's device, inode, size and change time at open. A file replaced, gone or
    written again in place (only an unfinished piece may grow) starts a new generation of verdicts, unverified, and the
    store's stale open files close. A reader opened before keeps its own generation: a chunk it hasn't read answers
    damage, never the other recording's items. `VerdictTable::forget` is public for a restore byte for byte.
  - A verdict keeps the index entry it was first judged by; a reader whose entry differs is refused
    (`Refused::EntriesDiffer`). A cached copy that fails is let go and the piece read once more; a read not made is no
    damage.
  - A failing check that doesn't salvage records failed; a salvaging read records salvaged, or damaged when nothing was
    salvageable. What a read answers follows from the verdict and its mode alone (`Verdict::answer`): prefix reads stop
    at failed and past, salvaging reads only at damaged. A damaged verdict is final; the store never repairs, rewrites,
    truncates or drops a damaged chunk.
  - Verdicts are in memory only, kept until a compact removes the run (`VerdictTable::forget`). `VerdictTable::run`
    lists a run's; `ChunkVerdict::record` gives `eventfull_core::ChunkVerdictRecord` for an application's own track. Two
    chunks claiming one first item share a verdict.
  - The rule: a query says of a chunk only what reads found out about it, never something that depends on its range.
    Damage once found shows at every zoom and in every reader of the table.
  - `ChunkChecks::Overview` (default) takes unverified chunks, one written here too, from the nodes, counted in
    `EventSummary::unread` and `EventCount::unread`. `ChunkChecks::Strict` checks the unverified ones first.
    `EventReads::verify` reads every chunk of a range again from its backing, an intact one too, keeping nothing parsed,
    so bytes gone bad after a good read are found.
  - `len`, `extent`, `latest_end` and the ordinals are index facts, read from entries alone. Iterators look at a held
    chunk's verdict before each item, `scan` at each batch, the timeline cursor at each decode group of 128 items.
    Ranges of chunks are judged a segment of 64 verdicts at a time from per-segment counts.
  - A snapshot copies only the open items changed since a copy no snapshot holds, and a seal drops the copies (`live.rs`
    `OpenCopy`).
  - Memory per chunk of 4096 items: a 64 B entry; 20 B of place, items and verdict cell; 2 to 3 leaf nodes of 48 B;
    block summaries over them (at most two 48 B entries per leaf node, CORE-81); 21 B in the table. A table goes once
    its path names another file.
  - Series (`read/series_reads.rs`, `SeriesReads`): `samples` go through the one check, which for a series chunk wants a
    samples column. Summaries judge only the chunks of their range, at every level, and stop where samples stop; unread
    chunks are counted (`SummaryRead::unread`) or checked first (`Strict`).
  - A summary node over a chunk found bad (salvaged too) or refused by the timeline is left out wherever the chunk lies,
    its part of the range uncovered: nodes and uncovered parts tile the range. An overview reads no chunk, heads
    included: summary blocks and verdicts only.
  - Samples, `Strict` and `verify` read their range's chunks and build the timeline up to the range's end from the heads
    before it, each head once per reader. The timeline records its findings as verdicts, so a range strict or verify
    found clean stays clean until its bytes change. A salvaging summary covers only samples a chunk it found holds;
    `series_timeline` damage is of heads alone.
  - Tested: `tests/it/damage.rs` (`agreement`: the review's probes, held chunks, verify and the cache, two stores of one
    project), `tests/it/verdicts.rs` (unread counts, tables outliving stores, a run written again, pieces written again
    or put back, bit rot found by verify), `tests/it/series_verdicts.rs` (summaries and samples agreeing, strict,
    verify, lost and hurt heads, salvaged and refused chunks, a restored copy, a proptest of every series shape). Also
    `tests/it/live.rs`, `tests/it/store.rs` (damage kept across hand-over and reopen), and in the crate
    `read/events/tests.rs` (proptests of every query shape and mode, wrong entries in real index bytes, transient
    failures, damage final), `merge.rs`, `verdicts.rs`, `read/directory.rs`, `read/chunk.rs`, `write.rs`, `live.rs`.
    Benches `read-path`, `series-read`.
  - Open: new reads over a closed run check its chunks again (no parsed cache on `ChainReader`). A short run of payloads
    in the middle of a chunk is looked up item by item, as ww_tape's payloads walk only from the first item.
  - Refs: tpm P2555#18nov-0015b, RS7; verdicts P2555#18nov-1114.
- ✅ **CORE-80 residency-read**
  - What of a track is where, for the thin strip along a lane: `EventReads::residency(ticks, columns)` and
    `SeriesReads::residency(samples, columns)` give per column the chunks in RAM, on disk and checked, on disk and
    unread, and found bad (`ResidencyColumn`, worst first by `state()`).
  - In RAM: a chunk cache, the reads' own parsed chunks, pieces in memory, the open items.
  - Reads nothing: the chunk directory, the verdict table every read records in and what is held. Cost: O(log chunks) a
    column, a sixty-fourth of the range's chunks (`Directory::tally` from per-segment counts) and the chunks held there.
  - A view compares `residency_version()` (the track's verdict changes, the cache's and the reads' kept chunks) and asks
    again when it differs; a new snapshot's reads, again.
  - Where: `read/residency.rs`.
  - Tested: `tests/it/residency.rs` (a closed run, a live run through the cache and its open items, pieces in memory, no
    piece read, a proptest against a model of reads, rot, verify and new reads), `tests/it/series_verdicts.rs`
    (`series_residency_shows_what_reads_found`), `read/directory.rs`.
  - Refs: tpm P2555#18nov-2042 (the store half).
- ✅ **CORE-81 segments-from-summaries**
  - `EventReads::segments` zoomed out answers from block summaries, reading no chunk. A segment is the coarsest
    ordinal-aligned block of `2^k` items narrower than the window, or one item; strict end segments are clipped to the
    range's items.
  - An overview zoomed out reads no chunk: its cut stops at leaf blocks of 2048 items and its end segments are whole
    blocks that may reach past the range. Zoomed in it cuts like strict but reads only the range's chunks, those of
    items reaching in included. Chunks without leaf nodes are `Segment::Entries`, flags unknown. Cuts nest across
    windows; items reaching in are found lazily.
  - The directory keeps summaries of aligned blocks over the leaf nodes (`read/pyramid.rs`); `node` takes at most two
    blocks per size (`EventReads::pieces_taken`). A cut looks at no more than `2 (C + 2 + L)` blocks per size for `C`
    columns and `L` items wider than a column (`Segments::visits`), and reads chunks only for 2048-item blocks it cuts.
  - Under a leaf block a parsed chunk keeps the sums of its ordinal-aligned blocks of 128 and 16 items (count, first and
    last start, latest end, flags OR; `read/chunk.rs`, counted held), so the cut decodes items only under 16
    (`Segments::items_decoded`). The walk for items reaching in looks only at chunks without leaf nodes. Zoomed out, a
    leaf block over a salvaged chunk is given from its summary.
  - Measured: 10 M items, 1600 columns, whole run: 0.45 ms (86 ms before). 100 M items, 2000 columns, 1 to 50 000 items
    a column: 0.11 to 0.52 ms warm.
  - Where: `eventfull_store/src/read/segments.rs`, `read/pyramid.rs`, `read/chunk.rs`.
  - Tested: `tests/it/segments.rs` (a naive model at two windows and two ranges: nesting, pan invariance, overview
    against its own naive model, no chunk read; zoomed in, strict's cut and only the range's chunks, an item reaching in
    alone; counts of blocks looked at and chunks read; reaching found lazily; items decoded under a leaf block; lost
    ordinals), `read/events/tests.rs` (damage in every shape and mode, no leaf nodes, damage outside the range with and
    without them, a salvaged chunk, a lone item of a damaged chunk), `live.rs` (`the_cache_counts_block_sums`).
  - Refs: tpm P2555#19nov-0008, P2555#19nov-0442.
- ✅ **CORE-82 open-chunk-reparse-check**
  - Reading the newest 2000 items from a new snapshot per frame (`eventfull_benchmarks read-path`) cost 33 to 39 ns per
    item on ww_tape 046e724, against 14.5 to 17.7 on v0.12.17.
  - Not a parse: the open chunk is columns in memory that no ww_tape read touches, and a snapshot with its reads takes
    about 2 us. The open items' path was no longer inlined once the crate graph changed (bisected to c5514b6).
  - `ItemsIter::next`, `next_held`, `open_item` and helpers are marked `#[inline]` (`read/events/mod.rs`): 21 to 25 ns
    per item, against 41 to 50 before and 15 to 24 on v0.12.17 (A/B, load 28, 19 Nov 2026).
- ✅ **CORE-83 relation-contract**
  - eventfull_core's part (R2) of the relations design.
  - `InputCheckpoint` (with `OpenRead`, `RangeHashed`): one reader of a run's input read up to a point, an item of the
    run's lineage track. It names the source run and track id, the reader's number and the whole chunks read
    (`first..end`).
  - Their range hash is ww_tape's `TapeReader::range_hash` from `TrackHash::START`, with the chunks stated and read, or
    why none. A checkpoint also holds the tail read past them, the late items found there and the source's own, and
    whether it was written at the finish (CORE-87).
  - `LineageOff`: a run that read inputs without its lineage. `RunRecord::aliases`: the ids a copied run had, a
    `#[default]` trailing field, so older records read with none.
  - A checkpoint or relation target names `(run, track id)`: exact for runs of an eventfull project, absent for a
    ww_tape file of another kind whose tracks carry owners (`Absent::ForeignOwner`).
  - Tested: `eventfull_core/tests/it/round_trip.rs` (`input_checkpoints`, `a_run_record_reads_across_its_aliases`).
  - Open: late notices, a runtime type of the store, not wire (R3).
  - Refs: tpm `prj/P2555-eventfull/design/relations-format.md`, rev 3. The store's part: CORE-85, CORE-87,
    `relations.rs`, `read/relations.rs`.
- ✅ **CORE-84 fork-held-locks**
  - A child process forked at the wrong moment (an app spawning a process, a test harness running a test binary) holds
    copies of every descriptor until it execs, and with them every lock on them.
  - The project file is the only lock (CORE-121): ww_tape_fs locks it by the kernel's lock on the open file and gives
    the lock back in a forked child. An open right after the writer is dropped recovers the run while the child lives.
  - Tested: `tests/it/recover.rs` (`a_child_forked_without_exec_holds_no_project_lock`, `a_project_has_no_lock_file`).
  - Refs: P2555#18nov-2253.
- ✅ **CORE-85 final-items**
  - An events track's reorder window W is set per track (`EventsOptions::window`), the run's `RunOptions::window` by
    default (`REORDER_WINDOW_DEFAULT`, 64). W is at most `REORDER_WINDOW_MAX` (4096).
  - An open item is final once W later items exist, at once when W is 0. An item starting before the newest final one
    goes to the backfill run; one at or after it goes in after every item with its start, so a final item never moves.
  - A backfill run's track seals by count and bytes past W like any other, and its open items are never final. A state
    track is read by tick and has no stable items; a put before its newest stays in the run and is counted late.
  - `TrackSnapshot::stable_items()` counts the sealed and final open items, stable in the writer's process.
    `durable_items()` counts those also in the files (live log records written), which a crash keeps. A follower's are
    the sealed ones, and a state track's.
  - Late items are counted per track (`TrackSnapshot::late_items()`, `RunClosed::late_items`), in memory only
    (`events.rs`, `live.rs`).
  - Tested: `tests/it/window.rs` (stable prefixes nest under random interleavings, the late boundary, state tracks, the
    largest window, a backfill run's byte cap, a crash with a record waiting), `live.rs` unit test (the durable count
    across the log's switch-off), `tests/it/live.rs` (a naive model at every step).
  - Refs: tpm `prj/P2555-eventfull/design/relations-format.md` (*The stable prefix*).
- ✅ **CORE-86 count-over-lost-chunk**
  - `EventReads::count` says lost chunks' ordinals apart from `items`, the items held (what a walk and segments give).
    `lost` and `lost_spans` are those certainly inside the range; `lost_at_ends` the stretches at its ends whose items
    may start inside or outside.
  - The directory keeps its gaps (`read/directory.rs` `gaps_in`) and counts those between the range's end chunks without
    a walk. `lost_stretches` is exact; `lost_spans` lists the first `LOST_SPANS_MAX`.
  - A lost last chunk, which leaves no gap, comes from the reader (`ChainReader::lost_tail`): lost to the furthest end
    its item tree, an index entry or a chunk head names.
  - Damage after the track's last chunk that no head or index ties to a block is `tail_damage`, apart: the track may go
    on there, and it never counts as lost items. `tail_damage_places` counts them all; the list holds the first
    `LOST_SPANS_MAX`. A block failing its whole-block check (an index, a summary) can't be tied to its kind, so its
    bytes count as `tail_damage` unless an index lists them.
  - `count` reads at most the two end chunks, and a damaged one fails it with its damage. The damage's `ordinals` name
    the chunk's items (`Damage::with_ordinals`), built on demand so a directory entry stays 64 B. `node` reads the
    chunks of its two end leaf blocks, up to 8 an end at 256 items a chunk.
  - Tested: `read::events::tests` (`a_lost_chunk_is_never_a_smaller_count`,
    `a_lost_last_chunk_is_never_a_smaller_count`, `lost_spans_are_bounded_and_counted`,
    `tail_damage_lists_the_first_places_and_counts_all`, `count_and_node_read_only_the_end_chunks`,
    `a_damaged_end_chunk_fails_count_and_node`). `tests/it/salvage.rs`
    (`another_tracks_lost_chunk_is_never_a_tracks_lost_items`,
    `a_salvaged_chunk_of_another_track_is_never_damage_after_a_tracks_end`), `tests/it/recover.rs`
    (`a_lost_last_chunk_before_the_live_log_costs_no_item`).
  - Refs: P2555#19nov-0157.
- ✅ **CORE-87 input-lineage**
  - A producer reads its inputs through its run's writer, and the run keeps their lineage as it goes (R3-3).
  - `RunWriter::open_input` gives an `InputReader`, a reader number per call: the source's items by ordinal up to its
    final items. Past them only with `InputOptions::past_stable`, refused for a run whose relation values point into
    that source (`InputRefused::PastStable`, either order).
  - `RunOptions::lineage` (on by default): the store-owned events track `LINEAGE_TRACK` gets an `InputCheckpoint` per
    reader with something new at every piece cut. Also after `checkpoint_chunks` source chunks (64, at least
    `CHECKPOINT_ITEMS_MIN`, 1024 items), after `checkpoint_interval` of the writer's clock (10 s live), and at the
    finish (`at_finish`).
  - A checkpoint states what was read, never what output was derived from: whole chunks `first..end`, their hash, the
    tail read past them, the late items found and the source's own late count. The hash (`RangeHashed::Folded`) folds
    the unit hashes the source's writer stated at seal, in memory: the fold reads no file and costs the same per chunk
    however long the source is.
  - Off, the run notes `LineageOff` when it opens an input. `run_lineage` reads the lineage back: per reader how far it
    is covered and whether reads after are known (`ReadsAfter::Unknown` after a crash).
  - Reverse map and aliases (`claims.rs`): `Store::read_by` gives the runs whose lineage names a run's track as read, by
    its id or an alias, and apart the runs whose records only declare it. `Store::claim` and `claim_record` give the run
    claiming an id or a target's record, `Claim::None` or `Claim::Ambiguous`, never one picked. Runs are learned at
    registration and once per run for the project's runs (`learn_known`).
  - Verification (`checkpoints.rs`): `Store::verify_lineage(run, ChunkChecks)` checks each checkpoint against the run
    claiming its source. Answers: `StatedEqual` by the source's index (`Overview`), `ProvenEqual` once each unit hash is
    proven from its bytes (`Strict` verifies the source's pieces whole), `Changed { proven }`, `Damaged`, `Absent`
    (`Gone`, `Unresolved`, `Ambiguous`, `ForeignOwner`).
  - `Unchecked` ranges: `NotRead` (between checkpoints), `LineageGone` (with the run's own head pieces),
    `LineageDamaged` (across lineage items that don't read), `OtherHash`. Lineage items that don't read, undecodable
    ones and readers at or above `INPUTS_MAX` (1024) are `LineageFault`s; the checkpoints after them stand.
  - Reads after the last checkpoint and stale reads past the final items are reported apart, never acted on. A source
    track with an owner is refused as an input (`InputRefused::ForeignOwner`).
  - Limits: `ALIASES_MAX` (256) aliases per record (`RunRefused::AliasesAboveMax`); `CLAIMANTS_LISTED_MAX` (64)
    claimants listed, with the count of all.
  - Where: `crates/eventfull_store/src/input.rs`, `write.rs` (`Core::write_checkpoints`), `claims.rs`, `checkpoints.rs`.
  - Tested: `tests/it/input.rs`, `tests/it/claims.rs`, `tests/it/checkpoints.rs`, `input::tests`, `checkpoints::tests`;
    bench `inputs`.
  - Refs: relations-format.md *Lineage as the decoder goes*.
- ✅ **CORE-88 index-only-late-refusal**
  - A track with a relation the store can't build yet (values for an index only, `RelationValues::IndexOnly`, until R4)
    is refused when it is added, with `DescribeError::RelationNotBuilt`. It never reaches the chain's describe flush.
  - Where: `crates/eventfull_store/src/describe.rs` (`check_alone`).
  - Tested: `tests/it/relations.rs` (`a_relation_not_built_yet_is_refused_when_its_track_is_added`).
- ✅ **CORE-89 follower-lost-tail**
  - A followed run's snapshot count gives the follower's damage after a track's last chunk as `tail_damage`, as a reader
    of the files does. The walk stops at a block that doesn't read, and the rest of the file is damage no block is known
    to own (`follow.rs`, `TrackSnapshot::reads`).
  - Tested: `tests/it/follow.rs` (`a_followers_count_says_the_damage_after_a_lost_last_chunk`).
- ✅ **CORE-90 collected-source-forgotten**
  - A checkpoint whose source the project held reads as gone, never `Unresolved`: the project's model keeps every run's
    state, hidden and removed runs too.
  - A source the project holds but can't read is `Absent::Gone(Gone::Run { removed })`, `removed` once a compact or a
    prune took its bytes (`store.rs` `not_here`). A hidden source whose bytes remain is still checked. Only a run the
    project never held is `Absent::Unresolved`.
  - Tested: `tests/it/checkpoints.rs` (`a_source_of_another_project_is_unresolved`,
    `a_deleted_source_is_still_checked`).
  - Open: no test checks a source whose bytes a compact removed.
- ✅ **CORE-91 group-sums-apart**
  - The sums of each chunk's ordinal-aligned blocks of 128 items are kept apart from the chunk bodies, in a store per
    verdict table (`read/group_sums.rs`). Each block takes 32 bytes, at most `StoreOptions::group_sums_bytes_max` in
    all, itself at most `GROUP_SUMS_BYTES_MAX` (64 MiB); least recently used out. `Store::group_sums` counts it.
  - It is filled by the writer at seal and by the first parse of a chunk read from files. A block is served only while
    its chunk's verdict answers items: strict reads check a chunk first, and a block over chunks no read checked counts
    them unread.
  - A cut of blocks between 128 and 2048 items reads no chunk body, warm or cold, whatever the chunk cache holds. `node`
    takes whole blocks of 128 from it too, counting their chunks unread. A lower bound past a chunk's last start reads
    no chunk.
  - Tested: `read::events::tests::a_cut_of_128_item_blocks_parses_no_chunk_after_the_first_frame`, `tests/it/live.rs`
    (`a_live_cut_of_128_item_blocks_parses_no_chunk`), `read::group_sums::tests`, `tests/it/verdicts.rs`
    (`segments_from_kept_sums_count_unchecked_chunks_unread`, `the_kept_sums_stay_under_the_store_setting`). Bench
    `read-path` `sweep` with `SWEEP_BUDGET` below the window.
  - Refs: tpm P2555#19nov-1104.
- 🚧 **CORE-92 async-handles**
  - Track handles for async code. Built, the reader half: `Subscription::poll_changed` gives a `Look`, changes or the
    store gone; a subscription's flag keeps one task waker, woken at the next raise (`eventfull_store/src/notify.rs`).
  - `Subscription::poll_items` gives an `ItemsWait`: reached, closed below the count with its count, no such track, read
    the files, writer gone, store gone. Both are over `core::task` only.
  - A live track keeps its own item waits (`TrackWaits`) and, per `Count` (sealed, stable, durable;
    `LiveTrack::counts`), the lowest count waited for in an atomic. A push below every one costs three loads and takes
    no store-wide lock.
  - A wait is woken only when its count is reached (at a push, a seal or a write of the live log, after the run's shared
    lock is let go), its run closes, its writer is dropped or the store goes. It leaves the subscription's flag alone.
  - A poll reads no file: a run closed here answers from its counts at the close, kept in memory; one the store holds no
    count of answers `ReadFiles`. Waits on followed runs and on backfill runs not made yet are looked at after each
    refresh.
  - The crate `eventfull_async` wraps them as runtime-neutral, cancel-safe futures (`changed`, `items`) and a stream
    (`changes`); a dropped future lets go of its task. Reads stay synchronous.
  - Tested: `eventfull_async` `tests/it` (hand-polled wakes, a wait woken only at its count, two waits at their own
    counts, a seal, drops, the latest task, a close, a dropped writer, the store gone; tokio with pushes from the test's
    thread). `store::tests` (a change and a push inside a poll's window by a pause point, a durable wait woken by a
    tick's log write with the shared lock free, a reached wait off the list),
    `notify::tests::a_stored_task_is_woken_once_at_the_next_raise_and_let_go`. Bench `blocking` (push cost per item wait
    on its track).
  - Open: the writer half, a writer thread per chain with room per track and `try_push` (tpm P2555#19nov-1314); a cursor
    stream (P2555#19nov-1315).
  - Refs: tpm `prj/P2555-eventfull/design/async-handles.md`.
- ✅ **CORE-93 hub-raise-per-subscriber**
  - A raise of the store's hub while every subscriber's flag is raised already costs one atomic load and allocates
    nothing: the hub counts the flags that are clear (`eventfull_store/src/notify.rs`).
  - A take counts its flag before clearing it, so the count is never too low and no raise skips a clear flag.
  - Tested: `notify::tests` (`a_raise_with_every_flag_raised_visits_no_subscriber`,
    `a_dropped_subscriber_whose_flag_was_clear_leaves_no_count`,
    `a_take_held_after_its_swap_loses_no_other_subscribers_raise` with a pause point inside a take,
    `no_subscriber_sleeps_with_an_unseen_raise_while_others_look` with 8 threads looking beside 2 raising). Bench
    `blocking`: with 256 subscribers that never look, a push used to cost 3.5 us at p50.
- ✅ **CORE-94 read-explain**
  - What a read stands on, for the debug overlay (TL-68) and tests (`read/explain.rs`). `EventReads::explain(ticks,
    columns)` and `SeriesReads::explain(samples, columns)` give the range's chunks (`ChunksExplain`), grouped per column
    (CORE-96).
  - Per chunk: ordinals, ticks, source and offset, bytes, raw-over-stored ratio, state (RAM, disk, unread, damaged) and,
    for a chunk the reads hold parsed, its codec. Also the unread, lost and damaged stretches with their places, the
    open items, and for a series the summary blocks per level.
  - Stretch lists stop at `EXPLAIN_STRETCHES_MAX` (64), beside the full count. Reads nothing: the directory, the
    verdicts and what is held.
  - `EventReads::counters()` gives parses, bytes fetched, summary pieces and kept bytes, a failed check's fetch counted
    too. `Answered::of_segment` and `SeriesColumns::answered` name the level that answered: items, sums of 16 or 128,
    item tree, entry, series nodes and their group, samples.
  - Tested: `tests/it/explain.rs`, `tests/it/series_verdicts.rs` (`a_series_explain_lists_chunks_and_summary_blocks`).
- ✅ **CORE-95 read-time-counters**
  - The time the store's reads spend in piece file reads and in parses, with the reads' bytes and counts, summed over
    the process while a `Counting` from `count_read_times(clock)` lives (`read_times.rs`, `ReadTimes::now`, `since`).
  - Parses: a chunk block checked and split, items decoded, a run of items for an event read, a summary block decoded or
    its nodes taken, samples decoded. Opening a chain counts as reads only.
  - Time comes from the `LiveClock` given, so tests set it. Off by default: a relaxed load per read or parse; on, two
    clock reads and three atomic adds.
  - The self-performance tracks show a frame's store read and parse time (TL-69).
  - Tested: `read_times.rs` unit tests, `tests/it/read_times.rs`.
- ✅ **CORE-96 explain-levels-memory**
  - The explain (CORE-94) answers for a range at a view's resolution and says what it holds in memory, for the debug
    overlay's layout and memory styles (TL-76).
  - `EventReads::explain(ticks, columns)` and `SeriesReads::explain(samples, columns)` group the chunks by the column
    they start in (`ChunkGroup`: count, ordinals, ticks, items, bytes, sources, states, bytes held, the chunk itself
    when alone), so every chunk of any range is in one group. `ChunksExplain::largest` is the track's largest chunk.
  - `levels` (`LevelBlocks` per `Rung`, finest first): an events track's sums of 16 and of 128 (an entry per group: how
    many of its chunks have them), its item tree's levels, a series track's stored levels. Each block is held or not and
    stamped by the last read that took it (`SeriesReads::stamp`). A level lists its blocks one by one while they are no
    more than the columns, else joins them per column.
  - Memory held has one definition, each byte once (`held_bytes`, `memory` per column, `track_held_bytes` for the whole
    track): what the parse budget counts, sums kept apart, item tree blocks, series blocks kept; the sums levels add
    none.
  - Work grows with the columns, not the range: binary searches, the directory's prefix sums, verdict counts per 64
    chunks, one look per chunk held (0.44 ms at 100 000 chunks, 500 columns). Reads nothing, makes no sums, stamps
    nothing.
  - Where: `eventfull_store/src/read/explain.rs`, `read/events/explain.rs`, `read/series_reads.rs`.
  - Tested: `tests/it/explain.rs` (`an_explain_gives_the_summary_levels_and_the_bytes_held` against the reads' own
    counters, `an_explain_covers_a_long_run_at_the_columns_resolution`,
    `sums_entries_say_how_many_of_their_chunks_hold_sums`), `series_verdicts.rs`
    `a_series_explain_lists_chunks_and_summary_blocks`.
- ✅ **CORE-97 chain-refresh**
  - `ChainReader::refresh` follows a chain still being written, in place, without opening it again. It walks the piece
    being written on from where its good bytes ended, as a store open to read walks its project file, and takes what an
    open takes: chunk and summary blocks, definitions, records, live log items. A block cut by the end of the file waits
    for the next refresh.
  - `PieceSources::rescan` looks for sources again: a memory chain's new pieces and its dropped ones. A new piece is
    read by its own index, as is a piece after the tail of the last one in the same file, as a project file's chain cuts
    its pieces. A new piece relinks the chain's pieces, once per piece.
  - Kept caches grow with the new chunks: the chunk directory and its leaf nodes (`Directory::add_nodes`), the series
    timeline on its next read. `Refreshed` names the tracks that changed, whether definitions did, and whether the chain
    was read again whole (`Refreshed::reopened`).
  - Cost does not grow with the run: a refresh after one more chunk reads 161 bytes with 100 or 10 000 chunks before it;
    about 50 us and 85 allocations after 10 000 one-second seals of 4 series and 1 events track. `ChainReader::samples`
    looks only at the chunks holding its range (`SamplesRead::chunks_visited`); `SeriesTrack::refresh` (eventfull_view)
    reads only the samples past those it saw.
  - Read again whole: a `ReadMode::Salvage` reader, a source gone, a chain that no longer links up in the order read, a
    block the walk can't place, a chunk older than its track's newest, a source cut back below what was read.
  - Where: `eventfull_store/src/read/refresh.rs`, `sources.rs`.
  - Tested: `tests/it/refresh.rs` (a live writer cutting pieces and adding a track, a copy grown 97 bytes at a time:
    each step equal to a fresh open; bytes read; salvage; the same allocations, bytes allocated and bytes read after 100
    and 3000 seconds of many pieces), eventfull_view `tests/it/follow.rs` (`SeriesTrack::refresh` on
    `eventfull_samples::series::LiveSeries`), `read::directory::tests::nodes_added_in_steps_are_those_added_at_once`.
  - Refs: tpm P2555#19nov-1515.
- ✅ **CORE-98 memory-run**
  - A run in a memory project, bounded by bytes, for the self-performance recording (TL-69):
    `ProjectFile::memory(options, MemoryBound { bytes_max })`, then `RunWriter::begin_in`; `Store::memory` over it
    (CORE-126). The bound is 32 MiB by default (`MEMORY_BYTES_DEFAULT`), at least `MEMORY_BYTES_MIN` (1 MiB), else
    `Refused::MemoryBoundTooSmall`.
  - No file, no lock, no stream files, no verdict files, no live log and no checkpoint index blocks: what they recover
    after a crash goes with the process. Every track goes to the project's pieces, an own series or events chain too; a
    late item goes to the run's backfill run in the same project, and a closed run reopens there (CORE-126).
  - Its pieces are ww_tape `MemPieces` (`sink.rs`: `RunTapes`, `RunSink`, `RunSource`, `SinkError`; a piece reserves its
    cut and a quarter). A piece is cut at `ProjectOptions::cut` bytes, an eighth of the bound or
    `MEMORY_PIECE_BYTES_MAX` (1 MiB), whichever is least.
  - At each cut the oldest whole pieces are dropped while the pieces hold more than the bound (`Ring`), so held bytes
    stay at most the bound plus the piece being written. What the writer and each reader keep per chunk, block, record
    or piece goes with its piece: live chunk lists, directories, verdict cells and group sums, the chunk cache, series
    blocks, relation caches.
  - The bound does not cover what stays per track or definition, the caches' own bounds, open chunks, snapshots a caller
    keeps, nor the pieces a reader not refreshed since a drop still holds (`MemoryBound` docs).
  - `RunWriter::memory_held` counts what is held and dropped (`MemoryHeld`); `memory_first_tick` names the first tick
    each track, or any track, still has. Ordinals are never lowered: a track whose chunks were all dropped keeps its
    count and its reads' `end_ordinal`; its `extent` is of items held (None).
  - `Dropped { items, last_tick_dropped, first_tick_held }` names what went, up to the start of its last dropped item
    (`TrackSnapshot::dropped`, `ChainReader::dropped`, `EventCount::dropped`, `ChunksExplain::dropped`). A reader takes
    its base from the first held piece's head. A read through an older snapshot of a chunk no cache holds answers
    `StoreError::NoLongerHeld { piece }`.
  - A reader in the process reads it through `RunWriter::memory_chain` (`MemoryChain`, a `PieceSources` in memory whose
    source `i` is piece `i`, `PieceSources::first` the first held). `refresh` drops the dropped pieces in place
    (`read/refresh.rs`), also when it fell behind the whole chain, at the cost of the segments dropped (`Held`,
    `Numbered`, `Pyramid::drop_before`).
  - A refresh reads the chain again whole only when it can't number the pieces held as an open would, holds live log or
    lost state records, or a source was cut back below its walk. A refresh takes what it found only at its end: one that
    fails leaves the reader as it was; a source failing while a new piece is indexed fails the refresh, never turns into
    damage. `verdict_cells` counts the verdict cells a writer or reader holds.
  - Measured (writer and a reader refreshed each frame, 150 s, release, load about 20, no reopen): resident set above
    the baseline 28.1 to 39.8 MiB at an 8 MiB bound, 64.0 to 74.0 MiB at 32 MiB, 185.9 to 189.3 MiB at 128 MiB (1.45 to
    4.98 times the bound). The heap grows 0.67 to 0.96 MiB per GiB dropped, only by ww_tape's entry per piece cut
    (CORE-99).
  - Where: `eventfull_store/src/project/memory.rs` (`MemoryBound`, `Ring`, `MemoryHeld`), `sink.rs`, `sources.rs`
    (`MemoryChain`), `write.rs`.
  - Tested: `tests/it/memory.rs` (held bytes within the bound and a piece, drops counted; a reader refreshed across
    drops never read again and equal to a fresh open at each step; a refresh that drops costs what a cut costs, with the
    bound and 8 times it; a bound below the least refused; a drop lets go of the writer's and a reader's verdict cells;
    a chain without its first pieces; the live chunk cache, also letting go of dropped pieces; the live lists after
    drops and `NoLongerHeld`; a track wholly dropped keeps its count and end ordinal in the writer's reads, a follower
    and a fresh open; a refresh meeting a read error leaves its reader whole; a reader behind its whole chain drops it
    in place; records of dropped pieces go; every series and late item kept in its pieces; puts alone stay within the
    bound), `tests/it/refresh.rs` (a piece cut back under a reader; a reader opened on a long piece refreshes as one
    opened early), `live::tests` (a list cut short at the front), `verdicts::tests` (a drop lets the oldest cells go),
    `read::directory::tests`, `read::pyramid::tests`, `read::held::tests`.
  - Open: CORE-99, CORE-100.
- 🐛 **CORE-99 memory-run-piece-entries**
  - A run in memory still grows by about 0.7 KB per piece dropped, 0.7 MiB per GiB, past its bound. Verdict cells, group
    sums and the caches go with their piece.
  - Bug: ww_tape's `PieceChain` keeps a `ChainPiece` with its track starts for every piece ever finished and has no way
    to let them go (`project/memory.rs` `MemoryBound` docs). No ignored test.
  - Refs: tpm P2646#20nov-1222.
- 📋 **CORE-100 memory-run-cut-cost**
  - A refresh at a cut of a run in memory costs about 250 us, at a drop about 600 us at the high rate (load about 20).
  - The cost is ww_tape's `TapeReader::open` and `definitions_at` of the new piece (its describe set read and decoded
    again), `FileBlocks` reading each block whole, and freeing what a drop lets go on the reader's thread.
  - Open: tens of microseconds needs ww_tape to open a piece without its definitions or look them up by hash, and the
    frees off the follow.
- ✅ **CORE-101 producer-joins-run**
  - A producer adds its tracks to a run another part of the app made, with the regular calls only (TL-69).
    `RunWriter::clock_number` finds a clock equal to its own; `next_track_number` gives a number no track has.
  - `SeriesWriter::gap` before the first sample moves the tick the track was added with, so a producer declares its
    tracks before it learns its first tick.
  - Tested: `tests/it/handles.rs` (`a_producer_finds_a_clock_and_a_free_track_number`), `tests/it/series.rs`
    (`a_gap_before_the_first_sample_moves_its_tick`).
- ✅ **CORE-103 memory-run-quiet-definitions**
  - A fresh open of a run in memory keeps the definition of a track whose chunks were all dropped, as a follower does:
    each new piece starts with the definitions of the tracks it carries (ww_tape TRACK-5, through the project's
    `TapeMux`).
  - Tested: `tests/it/memory.rs` `a_track_wholly_dropped_keeps_its_definition`.
- 🚧 **CORE-104 run-facts**
  - What is said about a run after its record lives in the project file, as `Entry` records (CORE-117) on the run's
    facts track: `FACTS_TRACK`, one per run, told apart by owner (`project/mod.rs`).
  - The store writes `Began`, `TracksAdded`, `Gap`, `Reopened` and `PruneTrack`, and puts and withdrawals (`Store::put`,
    `Store::withdraw`). Any other run call goes through `Store::call`.
  - Every close writes `Abort` or `Recovered` where they apply, then `Closed` (`write.rs` `Ending::facts_of`).
  - Where: `eventfull_core/src/entry.rs`; `eventfull_store/src/project/mod.rs`, `write.rs`.
  - Open: `InputRead::last_close`, the close record an input was read up to, is never written: the store writes None and
    compares the model's close and begin instead (`store.rs` `finished_before`).
- ✅ **CORE-105 no-finished-state**
  - A run is never finished, only closed; a writer may reopen it and write on. `RunWriter::close(CloseAs)` closes it,
    `CloseAs::Closed` or `CloseAs::Aborted { why }`, said, not obeyed; `RunClosed` lists each stream file's closed
    pieces.
  - `RunWriter::reopen_in` and `Store::reopen` take a closed run again with a `Reopened` entry. Each events track goes
    on at its next ordinal with its chunks listed, its backfill run is taken again for late items, and each series is
    parked until told when its next sample is (`SeriesWriter::continue_grid`, `gap`, `restart`; else
    `Refused::NeedsTime`). A run whose writer stopped is recovered first. Refused while a writer writes the run
    (`RunRefused::Writing`) and for a run with a pruned track.
  - A close puts a `Declared` item for each track with no data, so its definitions outlive the close (`chain.rs`
    `declare`); a damaged block holding that item loses the track, and the reader reports the damage.
  - A close writes its facts as entries on the run's facts track: an `Abort` or `Recovered`, then `Closed` (`write.rs`
    `Ending`). The model's `RunState` reads them (CORE-138). Recovery closes after a `Recovered` entry, not aborted; a
    put refuses such a run unless `Aborted::Allow`, and a straighten of one stays recovered.
  - A writer is a runtime fact: the project file's kernel lock keeps a second writer out; `Change::Run { writer }`,
    `StoreSnapshot::closed`.
  - A store open to read follows a reopened run on from the project file's index (`follow.rs`). The store's kept readers
    check each run's `Stamp` (sessions closed, tracks pruned, compacts) before reuse (`parts.rs`).
  - Where: `eventfull_store/src/write.rs`, `project/resume.rs`, `store.rs`.
  - Tested: `tests/it/reopen.rs`, `runs.rs`, `follow.rs`, `store.rs`, `straighten.rs`.
  - Refs: P2555 removed-ranges, *No finished state*.
- 🐛 **CORE-106 reopened-series-codec**
  - A series in the shared chain reopened takes `default_codec`, not the codec its chunks were written with. Samples
    read, as the codec is per chunk; the producer's choice is lost.
  - Bug: `series_writer.rs` `SeriesTrack::reopened`. No ignored test.
  - Open: the last chunk's codec from the chain reader.
- ✅ **CORE-107 delete-reopen-race**
  - A delete and a reopen are entries of one project file, applied by its model in one order; the file's kernel lock
    keeps a second writer process out. The race of a delete in one process and a reopen in another is gone.
  - `Store::delete_run` hides a run (`DeleteRun`), refused for a run not closed (`Refusal::Open`) or with a put in
    force; its bytes go only at `Store::compact` (CORE-134), refused while a run is written.
  - Where: `eventfull_core/src/model.rs` (`delete_run`), `eventfull_store/src/project/mod.rs`.
  - Tested: eventfull_core `tests/it/model.rs` (a delete of an open run refused).
- ✅ **CORE-108 idle-poll-cost**
  - A store open to read follows its one project file (`ProjectFollower`); no per-run chain directory is listed to see
    whether a writer reopened a run. A reopen is a `Reopened` entry in the file.
  - Kept run readers check a counter `Stamp` (sessions closed, tracks pruned, compacts), not the files.
  - Where: `eventfull_store/src/follow.rs`, `parts.rs`.
- 📋 **CORE-109 records-blocks-as-events**
  - An events track a writer puts in records blocks, not chunks (example_drive's `log` and `temp`, a slow track), should
    read as events.
  - `ChainReader` takes an events track's records only as live log items, after a mark on the live log track
    (`livelog.rs` `LogReader::record`), so `event_reads` gives such a track no items.
  - Open: the book's drive-hour shot leaves `log` and `temp` out until it lands (TL-79, TL-39).
- ✅ **CORE-110 lone-tape-prefix**
  - `ChainReader` in `ReadMode::Prefix` reads a lone tape, a closed piece a bare `TapeWriter` wrote without a piece head
    (example_rf's RF capture), as a chain of one piece by its index.
  - A headless piece beside chain pieces, or one with a lost head, reads only in Salvage.
  - Where: `eventfull_store/src/read/mod.rs` (`is_lone`).
  - Tested: `tests/it/lone.rs`.
- ✅ **CORE-111 track-catalogue**
  - `Catalogue` gives `TrackFacts` per track identity a view shows (tracks with a current pointer, plus tracks of runs
    being written that no pointer names): label, path, display name, dimensions, clock, kind, value type, relations,
    hints.
  - Facts come from the newest layer whose run defines the track. Definitions are kept per run (`Store::described`,
    `LiveRun::described`). `Tracks::has_path` follows clock maps either way.
  - The version moves only on a structural change; item changes allocate nothing.
  - Where: `eventfull_store/src/catalogue.rs`.
  - Tested: `tests/it/catalogue.rs`.
  - Refs: LP-1 of P2555 lane placement.
- ✅ **CORE-112 producer-hints**
  - A producer gives a track `TrackHints` (place `Auto`/`ByPath`/`Beside`/`Over`, shown or hidden, size class) with
    `RunWriter::hint` before adding it; after, `Refused::HintAfterAdd`.
  - They are written as a `HintedTrack` describe item with the track's definition, so no reader sees the track without
    them; once per track. A backfill run's copy of the track takes them too.
  - `TrackFacts::hints` gives them, the default when none.
  - Where: `eventfull_core/src/hints.rs`, `eventfull_store/src/describe.rs`.
  - Tested: `tests/it/catalogue.rs`, `round_trip.rs`.
  - Refs: LP-2 of P2555 lane placement.
- ✅ **CORE-113 live-series-changes**
  - A series track of a run written in this process has a version, moved at each push of frames and each chunk it seals
    (`LiveRun::series_changed`). `Store::subscribe` reports it as `Change::Track`, as an events track's items.
  - `HeldRun` derefs mutably, so a reader of a run being written follows it in place (`ChainReader::refresh`).
  - Where: `eventfull_store/src/live.rs`, `series_writer.rs`.
  - Tested: `tests/it/store.rs` `a_subscriber_sees_a_series_seal`.
- ✅ **CORE-114 series-only-run-clock**
  - A closed run of series in chains of their own and no events track lists its tracks in the catalogue:
    `Store::described` takes each series' clock from its chain with its definition, as only that chain defines it.
  - Tested: `tests/it/catalogue.rs` `a_closed_run_of_one_series_shows_it`.
- ✅ **CORE-116 series-layers-merge**
  - A series track's current layers are merged on read. A series layer without range or covers reaches its run's
    samples, first tick to last.
  - `TimelineTrack::series_merge` cuts each layer's stretches to the ticks it owns (`LayerStretch`: source run, samples,
    period, owned span), marks a seam where a stretch follows another layer's span or a hole, and reports a missing
    layer's ticks as holes. A layer whose series holds another element or channel count than the newest is
    `Missing::OtherShape`. `series_merge_with` takes a run's newer stretches, for a run followed while written.
  - `TimelineTrack::series` reads samples, summaries and columns over the merge, each stretch from its run's chain; a
    column whose nodes reach past its stretch's samples is left empty and its samples uncovered. Warm column reads
    allocate nothing.
  - The view lays a lane out over the merge (`SeriesTrack::open_merged`, chains by source through `SeriesChains`), a
    line broken and `SeriesLane::seams` marked where layers meet; the GPU lanes draw a seam as a solid line.
  - The widget draws every series track over its current layers (`widget/reads.rs`), a run being written among them
    followed in place and its layer merged again at each change.
  - Where: `eventfull_store/src/timeline_series.rs`.
  - Tested: `tests/it/timeline_series.rs`, eventfull_view `tests/it/series_layers.rs`, eventfull_timeline
    `a_rerun_layer_draws_over_its_ticks`.
- ✅ **CORE-117 core-project**
  - The `Project` trait (`lib.rs`): a `#[ww_trait]` with one method per change to a project, each taking the payload of
    the `Call` of its name.
  - An `Entry { wall, actor, open, call, inverse }` holds a call (`entry.rs`). `Call::track` gives a call's track: a
    call about one run goes on its facts track, an undo on the track of what it names. The rest go on the project track.
  - Run calls: began, tracks added, put, withdraw, cut, keep, abort, closed, recovered, reopened, delete and restore
    run, prune track, gap.
  - Project calls: create, opened, saved as, attach, relink, detach, user items, map segments, pins, store transactions,
    restore points, prune, compact, mirrors, combine, undo, redo, revert.
  - `Refusal` says why a call is refused (`project.rs`). `ProjectModel` applies calls in memory and gives each its
    inverse (`model.rs`).
  - `RunDescribe` holds a run's id, record, store notes and manifest; the store puts it in every piece holding the run's
    tracks (`describe.rs`).
  - Tested: `eventfull_core/tests/it/entries.rs` (every call round-trips in an entry, takes its track and matches a
    trait method by name). `model.rs`: any calls in any order, then one and its inverse or its undo, give the state
    before.
- ✅ **CORE-119 put-layers**
  - `ProjectModel::layers` gives a track's layers from puts (`layers.rs`). A put is above the puts its `over` reaches,
    through withdrawn ones too.
  - Puts that don't reach each other are both layers, ordered by wall, run and ordinal, each marked `concurrent`. An
    unranged put hides the puts it reaches.
  - An undone withdrawal puts the tracks back on the put withdrawn, in its place. Pins come above every put
    (`Shows::Pin`, CORE-125).
  - The store reads layers from the model: `Store::layers`, the timeline and its coverage, the catalogue and lineage.
  - Where: `eventfull_core/src/layers.rs`; `eventfull_store/src/store.rs`, `timeline.rs`, `catalogue.rs`, `lineage.rs`.
  - Tested: `eventfull_core/tests/it/layers.rs` (puts and withdrawals in any interleaving match a stack per track;
    concurrent puts; an undone withdrawal).
- ✅ **CORE-120 owner-reads**
  - `ChainReader::open_as` with `TrackOwner::Of(owner)` reads one owner's tracks of a chain many runs share, as a
    project file holds them (`describe.rs`, `read/mod.rs`).
  - Track definitions of other owners are passed over without listing them, and with them their chunks, summaries and
    records. `RunDescribe`, `HintedTrack` and `LineageOff` are taken only for the owner's run.
  - `TrackOwner::Piece` (`ChainReader::open`) reads the pieces' own tracks. `TrackOwner::Entries` reads the entry tracks
    of every owner, for a project's open.
  - Tested: `eventfull_store/tests/it/owners.rs` (one file of two pieces written by `TapeMux`, a track per owner: each
    reader in prefix and salvage mode gets only its items); describe items by run (`describe.rs`).
- ✅ **CORE-121 project-file**
  - A project is one file `<name>.wwt` written by one `TapeMux` (`project/mod.rs`): `ProjectFile::create`, `open`,
    `close`. The file's kernel lock refuses a second writer.
  - Entries: project calls are applied to the `ProjectModel`, then written as `Entry` records on the project track. A
    call about one run goes on that run's facts track. An open reads every entry track back in file order
    (`TrackOwner::Entries`, `ChainReader::entry_order`).
  - An open writes nothing until its first call, which writes `Opened` first. A run is deleted only once closed
    (`Refusal::Open`).
  - Runs: `RunWriter::begin_in` defines a run's clocks and tracks through the mux with the run as owner
    (`project/run.rs`). Its describe items are held for its pieces (`ItemCarry::Owner`). Each track's `ChunkSender`
    sends its chunks with their summary leaves, read back live by placement (`PieceHome::File`).
  - `Began`, `TracksAdded` and `Closed` go on the run's facts track. Maps, hints, state and series tracks, the live log,
    lineage and late items go into the file too. A track is put when defined (`TapeMux::put_definitions`): one with no
    data reads back present and empty.
  - Each input reader's newest checkpoint is a state of its own (`lineage_now`), carried into every piece the mux
    starts.
  - `Store::open(path)` is an open project: puts and withdrawals give each track's layers (`Store::put`,
    `Store::layers`). A track with a chain of its own goes to a stream file `<name>.files/<run>-<track>.wwt`
    (`layout.rs`). A memory project keeps its pieces in a bounded ring (`ProjectFile::memory`, `project/memory.rs`).
  - Recovery: `ProjectFile::open` recovers each run left unclosed (`project/resume.rs`): the live log's items sealed,
    its stream files closed, `Recovered` and `Closed` entries. An open reads past a damaged entry block
    (`ProjectFile::lost`) and recovers what it can of each run, the rest a hole (`holes`). A file torn before its first
    entry opens as the project its head names. `ProjectFile::close` ends the runs still written.
  - Reopen: `RunWriter::reopen_in` writes a closed run on after a `Reopened` entry, its tracks retaken under their file
    numbers (`track_number`). `RunFile` holds a run alone in a project (`project/run_file.rs`).
  - Following: `Store::open_read` opens a project file another process writes, to read: no lock, every write refused
    (`Refused::ReadOnly`). One ww_tape_fs `ChainFollower` walks the file as it grows and hands each block to its owner
    (`follow.rs`).
  - Entries go to the project's model. A run's chunks, live log and state records go to its follow, shown as a
    `RunSnapshot` while written and read from the file once closed. A thread woken by inotify (`Follow::Watched`) or
    `Store::refresh` reads on and raises the subscriptions. The thread waits without the follower's lock (ww_tape_fs
    `FollowWake`): a refresh waits only for a read in progress.
  - Where: `eventfull_store/src/project/`, `write.rs`, `follow.rs`, `layout.rs`.
  - Tested: `project/tests.rs` (entries across a reopen, an open without a call byte-equal, a second writer, a refused
    call, run calls replayed in file order, a damaged entry, a torn file). `tests/it/project.rs`: two runs written at
    once read back by owner, live and after close; a memory project of puts alone keeps its bound.
    `tests/it/recover.rs`, `reopen.rs`: the store's suites, a kill at every block boundary keeping every whole entry,
    reopen of events, series and backfill runs, a plain ww_tape reader splitting the file by owner.
    `tests/it/follow.rs`, `procs.rs`: sealed chunks, a block cut by the file's end, state tracks, a reopened run, writes
    refused, a reader in another process, a writer killed by SIGKILL. `store.rs` unit test
    `a_refresh_returns_while_the_follower_thread_waits`.
  - Open: CORE-122, CORE-123, CORE-132.
  - Refs: tpm `prj/P2555-eventfull/design/project-file.md`.
- 📋 **CORE-122 recovery-relation-breaks**
  - A recovery at a project's open may meet a damaged chunk whose relation values the live log continues. It has no way
    to accept or refuse that relation break: the open does not ask (`project/resume.rs`).
  - Open: decide the refusal at `ProjectFile::open`, and set the accepted break's flag (`relation_break`) on the
    recovered chunk.
- 🐛 **CORE-123 follow-past-damage**
  - A store open to read stops following its project file at the first block that doesn't check, also in bytes the
    writer finished. No entry or chunk after it is read until the store is opened again; `Store::follow_damage` names
    the rest of the file.
  - Bug: ww_tape_fs's `ChainFollower` waits at such a block for good (`follow.rs`). Ignored test: `tests/it/follow.rs`
    `damage_in_a_finished_chunk_is_passed_and_the_rest_read`.
  - Open: a `ChainFollower` that steps over a bad block a later good block follows.
- ✅ **CORE-124 store-undo**
  - `Store::undo_entry` and `Store::redo_entry` undo or redo a named entry on the project track (`store.rs`). They raise
    the store's subscribers, so a timeline follows an undone put.
  - The actor's own stack is `Store::undo` and `Store::redo` (CORE-125).
  - Tested: `tests/it/store.rs` `an_undone_put_goes_and_a_redo_brings_it_back`.
- ✅ **CORE-125 user-layer**
  - Markers, labels, pins and manual map segments as `Project` calls on the project track. Undo, redo and revert are one
    stack in file order across the project track and every facts track.
  - Model (`model.rs`): `apply` takes each entry's actor. An undo, a redo or a revert applies the named entry's inverse;
    that entry leaves force, and the one it named comes back, down the chain.
  - Stack: `undo_next` takes the actor's newest edit in force, a revert included. `redo_next` takes its newest undo
    since its last edit.
  - Refusals: `OtherActor` for an undo of another actor's entry, which is a revert. `ChangedSince` where a later entry
    in force changed the same item, pin, segment, put, cut, run, file or mirror.
  - Items: `item_version` gives the entry that last put an item, for `EditIntent`'s stale check (API-5); `items_on`
    lists them by track.
  - Pins: checked like a put, a layer above every put (`layers.rs`, `Shows::Pin`); a pinned run is not deleted.
  - Map segments: those of two clocks don't overlap (`MapOverlap`). `ProjectState::with_manual` overrides an estimated
    map (`ClockMap::with_manual` in eventfull_time).
  - Store: `ProjectFile::undo`, `redo`, `undo_next`, `redo_next`, `call_of`, `item_version`; `Store::call`, `undo` and
    `redo` raise the subscriptions. `CallHook` (`project/hook.rs`) accepts, adjusts or vetoes every call made through
    the project, undos too (`Refused::Vetoed`). A writer's own calls don't pass it.
  - Tested: `eventfull_core/tests/it/undo.rs` (a put, a delete and a marker undone in all six orders; any undo and redo
    steps walk the edits' states). `eventfull_store/tests/it/user_layer.rs`: undo and redo across reopens, a revert
    under another actor's change, a hook's adjust and veto, two actors through one writer. `timeline.rs`
    `a_pin_shows_its_run_over_the_puts`.
  - Open: the widget's edits, drawings, conflicts shown in place and `based_on` copies are API-5.
  - Refs: tpm `prj/P2555-eventfull/design/project-file.md`, piece E.
- ✅ **CORE-126 store-memory**
  - `Store::memory(options, MemoryBound)`: a store over a memory project (`ProjectFile::memory`). Runs, puts, timelines,
    snapshots, run reads, reopens, backfill runs and straightens work as in a file (`store.rs`).
  - `RunReader` reads `ProjectPieces`: a project file, a memory project's pieces or a pruned track's head
    (`sources.rs`). `Store::path` is None in memory.
  - A straighten in memory sorts its origin stretches in memory (`origin.rs`). The bound counts a backfill run's pieces
    with its run's.
  - No other process opens a memory store, and nothing recovers it.
  - Tested: the integration tests in `store.rs`, `runs.rs`, `timeline.rs`, `timeline_series.rs`, `straighten.rs`,
    `reopen.rs`, `gaps.rs` and `live_series.rs` run one body on both backings (`on_both!`, `common::At`);
    `memory::the_bound_counts_the_pieces_of_a_backfill_run`.
- ✅ **CORE-127 reopened-backfill-read**
  - A run reopened in the store reads its backfill run's items while it is written, before a late item of the new
    session takes the backfill run again.
  - Found by the model test (CORE-129).
  - Where: `eventfull_store/src/timeline.rs` (`add_backfills_after`).
  - Tested: `reopen::a_reopened_run_reads_its_backfill_run_before_its_next_late_item`.
- ✅ **CORE-128 backfill-track-numbers**
  - A late item of a reopened run reaches its backfill run under a track number and clock number of the backfill run's
    own, also when the two runs number their tracks differently (else `TrackNumberTaken`).
  - Found by the model test (CORE-129).
  - Where: `eventfull_store/src/write.rs` (`Shared::backfill_track`).
  - Tested: `reopen::late_items_of_a_reopened_run_reach_its_backfill_run_under_its_numbers`.
- ✅ **CORE-129 store-model-test**
  - `eventfull_store_ops` holds a store's operations as data: runs begun, events tracks added, items pushed at any
    start, seals, closes, reopens, cuts, snapshots, reads.
  - A naive model gives the items they leave. `check` applies them to a memory store and a file store in step and
    compares each snapshot and timeline read with the model.
  - Where: `crates/eventfull_store_ops/` (`ops.rs`, `model.rs`, `drive.rs`); `fuzz/`, the cargo-fuzz target `store-ops`.
  - Tested: a proptest of random sequences (`tests/it/model.rs`). `just fuzz-store-ops` makes them from bytes;
    `tests/it/seeds.rs` replays the seeds; `just test` runs a short `just fuzz-smoke`.
  - Refs: CORE-127 and CORE-128, the bugs it found.
- ✅ **CORE-130 live-series**
  - A series' open frames, held by its writer until a seal, are read in the writer's process: in `RunSnapshot::series`
    (`OpenSeries`) and through the timeline. The timeline's series merge, samples, summaries and columns read them after
    the chain's chunks (`ChainReader::set_open_series`).
  - Summaries and columns leave the open frames uncovered, for the caller to read samples.
  - The writer keeps them in shared blocks of 4096 scalars (`BLOCK_SCALARS`), so a reader copies at most one block. A
    seal writes its chunk before it lets the frames go, and a timeline takes the frames before it opens the chain: no
    frame is missed or read twice.
  - A push raises subscribers. A stream file puts its series' definition at once, so a reader knows the series before
    its first chunk.
  - Where: `eventfull_store/src/open_series.rs`.
  - Tested: `tests/it/live_series.rs` on both backings (a reader thread beside the writer);
    `store::a_subscriber_sees_a_series_seal`.
- ✅ **CORE-131 events-own-file**
  - An events track in a stream file of its own, `<name>.files/<run>-<track>.wwt`, as a high-rate series has
    (`EventsOptions::chain`, `EventsChain::Own`; `events.rs` `OwnEvents`). For bulk items such as media packets: the
    project file stays small and the track's file goes alone.
  - Chunk payloads are aligned to 4 KiB and stored raw, never lz4, so a `MappedTape` reads each item in place
    (`payload_codec`). The handle's thread writes them and builds the item tree, one per piece. Items up to 16 MiB
    round-trip.
  - Counted in `RunOptions::own_chains_max` with the series. A state track is refused one; a memory project keeps the
    track in its pieces.
  - Its open items never go to the live log: a crash keeps its sealed chunks. Late items go to the backfill run's own
    stream file of the track, with no tree.
  - Recovery closes the file after its last whole block; `reopen_in` takes it again at the track's next ordinal. A track
    added again is refused before its stream file is touched. A reopened run that lost a track's definition makes the
    file anew when the producer adds the track again (`write.rs` `add_stream_track`). `own_chains` counts the stream
    files of tracks taken again.
  - `RunReader::sealed_ends` (`read/sealed.rs`) gives each producer track's `SealedEnd`: items sealed, the newest start
    and the latest end, for a step that resumes from them. `RunReader::streams` and `RunClosed::streams` hold every
    stream file, series and events.
  - Following: a store open to read follows each stream file the run's manifest names while the run is not closed
    (`follow.rs` `StreamFollow`). Its chunks join the track's sealed chunks and its definitions merge into the run's;
    damage in it ends that track alone.
  - Tested: `tests/it/events_stream.rs`: aligned payloads and tree blocks over several pieces, 16 MiB items, live reads
    in the process. A cut at every block boundary of the stream file keeps every sealed item and its sealed end. Reopen
    after a close and after a stop, the backfill run's stream file, refusals, memory. Followed while written and after a
    reopen, damage in the stream file. Payloads raw though they compress, a track added again, a file cut to its piece
    head, a stop before the first chunk.
- 🐛 **CORE-132 follow-series**
  - A store open to read shows no series track of a run another process writes, in the project file or a stream file.
    The run's series read once it is closed.
  - Bug: the follower's `RunSnapshot` holds events tracks only: `RunFollow::snapshot` leaves `series` empty
    (`follow.rs`).
- ✅ **CORE-133 prune-track**
  - `Store::prune_track` removes the stream file of one track of a closed run and keeps the run, its record and the
    track's head (`head.rs`). The head is the file's bytes without its chunks' payloads: a value of the project file's
    `heads` bytes track, named by a `PruneTrack` entry (`Call::PruneTrack`, `TrackHead`).
  - The host's hook is asked first, with the head encoded and its value's id, length and hash known. A veto, or an
    adjust that changes the prune (`PRUNE_ADJUSTED`), leaves the project file as it was.
  - Then three steps, each synced: the head, the entry, the file removed. An open removes the file of a pruned track
    still there.
  - Reads: the head opens as the file (`ProjectPieces::Head`), every chunk's verdict `Pruned`. Summaries, series
    columns, the item tree and event segments read as before; items and samples are a named hole (`TrackState::Pruned`,
    `HoleWhy::Pruned`), never a failure.
  - A pruned chunk is not bad: residency and explain count it apart (`Residency::Pruned`, `ResidencyColumn::pruned`,
    `ChunksExplain::pruned`). Verify finds no damage; the debug overlay draws it faint, never in the error colour.
  - Refused while the run is written, for a track of the project file, twice, and on a store open to read. A pruned run
    is not reopened; a follower sees the prune at its next refresh.
  - Tested: `tests/it/prune.rs` (every other stream file and track byte-equal, the project file appended to; a cut at
    every block boundary of the prune, with and without the file: whole or pruned, never lost summaries; a veto and an
    adjust leave the project file byte-equal).
- ✅ **CORE-134 project-compact**
  - `Store::compact` removes the bytes of every hidden run (`Store::delete_run`) and reports them (`Compacted`: the
    runs, the project file's length before and after, the stream files' bytes, `bytes_freed`).
  - The project file is copied without the hidden runs' definitions, items and chunks; blocks holding nothing of theirs
    are relayed whole. The `Compact` entry naming them ends the copy. The copy is a part file beside the project
    (`layout::compact_part`), synced and renamed over it; then their stream files are deleted (`compact.rs`,
    `project/compact.rs`).
  - Their entries stay; `restore_run` refuses them from then on (`Refusal::Removed`). A kill leaves the old project or
    the compacted one: an open removes a part file left and the stream files of removed runs.
  - A reader opened before reads the file it opened. A store open to read sees another file at the path at its next
    refresh and follows the new one from its first block (`follow.rs`).
  - Refused while a run is written (`RunRefused::Writing`) or a reader holds a hidden run (`RunRefused::Held`). Refused
    on a store open to read, for a memory project (`Refused::InMemory`) and as a plain `call` (`Refused::OwnApi`). The
    host's hook is asked first (`COMPACT_ADJUSTED`).
  - Tested: `tests/it/compact.rs` (the bytes gone and the kept runs read the same, before and after a reopen; readers
    through the compact; the refusals; a kill at every block boundary of the copy and with every subset of the stream
    files deleted; a follower in this process and in another).
- ✅ **CORE-135 saved-format-w1**
  - The types of `eventfull_time`, `eventfull_core` and `eventfull_view` are saved data on wire_weaver's stable line w1,
    now `w1.0`, `w1.2` and `w1.4` (each crate's `[package.metadata.wire_weaver]` and `VERSION`). They change only by its
    evolution rules (AGENTS.md *Saved formats*).
  - `just lint` runs `eventfull-evolution check` (`crates/eventfull_evolution/`). It fails on a change the wire version
    is not bumped for, or a crate back on w0, and keeps main's snapshots as they are.
  - The crate version stays the release's; `just api-save` saves the new version's snapshots after the release's bump.
  - Every piece of a project file and of a stream file names its format: a `FileFormat` item of
    `eventfull_core::VERSION`, put before the store's records (`chain.rs` and `project/mod.rs` `put_format`, a compact's
    copy).
  - An open, a reader, a refresh and a follower refuse a file of a newer revision or another line, or a store file
    naming none. The refusal is `Refused::FileFormat` with a message, before anything is taken; the file stays as it was
    (`describe.rs` `format_refused`).
  - Tested: `eventfull_store/tests/it/format.rs`; `eventfull_core/tests/it/evolution.rs`.
- ✅ **CORE-136 track-gaps**
  - A track of a run says it recorded nothing over a stretch where its source was lost: a capture stopped while the
    stream went on, a stream that dropped.
  - A `Gap` entry in the project file (`Call::Gap`, `Project::gap`, wire `w1.1`): durable at the call, kept by recovery
    and a reopen, never undone. The model joins a track's gaps in order (`RunState::gaps`, `Store::gaps`).
  - `EventsWriter::gap(to)` seals the open items and says the gap from their end to `to`. `gap_over(span)` says a given
    span, refused before the sealed end (`Refused::GapOverItems`). An item starting in the latest gap is refused
    (`ItemRule::InGap`).
  - The timeline takes a run's gaps out of its layer's reach (`timeline.rs` `push_reach`), so a put of the run covers
    none of it. A layer below shows through, else a hole `HoleWhy::Gap`.
  - Packets: `PacketWriter::gap()` (`eventfull_packets` `write.rs`) marks the stream lost; its next packet ends a gap
    from the sealed packets' end, on the packet track and its keys track. A stretch no longer than one unit of the
    stream's time base says nothing. `PacketTape::gap()` does it for every stream.
  - `TapePackets` seeks into a gap land after it, never before a gap at or before the target (`source.rs`);
    `TapePackets::gaps()` lists them. A series' gap (`SeriesWriter::gap`) only starts a new grid, with no hole.
  - Tested: `eventfull_store/tests/it/gaps.rs` (holes, a layer below, a reopen, a follower while written).
    `eventfull_packets/tests/it/gap.rs`: seeks, no gap where no packet was lost, and a child killed by SIGKILL at 10
    seeded points around a gap keeps every sealed packet and the gap.
- ✅ **CORE-137 retaken-track-entry**
  - A writer killed after a track's definition and before its `TracksAdded` entry leaves a track the project does not
    name. A recovery or reopen takes it again and names it in a `TracksAdded` entry (`project/resume.rs` `name_tracks`),
    so a put over it is accepted.
  - Tested: `tests/it/recover.rs` `a_track_defined_before_a_kill_without_its_entry_is_named_by_the_recovery` (a stream
    file's track, the project file cut at each block boundary between, a put before and after a reopen that writes to
    it).
- ✅ **CORE-138 aborted-last-close**
  - A run's aborted and recovered marks follow its last close (`RunState::aborted`, `recovered`, `ended_aborted`): an
    `Abort` or `Recovered` entry sets one, a `Reopened` entry clears both. `abort` keeps the last reason.
  - Puts (`Store::read_checked`) and a straighten's end (`straighten.rs` `end_of`) read them, so an aborted or recovered
    run reopened and closed cleanly takes a put without `Aborted::Allow`. A fold of the entries, so files written before
    read the same.
  - Where: `eventfull_core/src/model.rs`.
  - Tested: `tests/it/reopen.rs` (`a_reopened_run_closed_cleanly_takes_a_put`,
    `a_reopened_run_aborted_again_refuses_a_put`), eventfull_core `tests/it/model.rs`.
- ✅ **CORE-139 head-project-id**
  - `ProjectFile::read_id` reads a project file's id from its start alone, at most `HEAD_BYTES_MAX` (64 KiB,
    `project/mod.rs`), no lock taken. The first piece's head names the project.
  - The file format item after the head is checked first (`Refused::FileFormat`); a head naming no project is
    `Refused::NotAProject`. A file whose writer has put its head and not yet its format reads as that project.
  - An open and an open to read take the id the same way (`project/mod.rs` `head_project`). A catalogue's lookup costs a
    few hundred bytes, where `Store::open_read` reads every entry and run.
  - Tested: `tests/it/read_id.rs` (a written project, one with a run being written, every refusal, a file cut inside and
    past its head, a stream file, a missing file).
- ✅ **CORE-140 follow-open-cost**
  - Each run's reader takes its share of the project file's index, read once per file and kept for the process
    (`read/project_index.rs`).
  - A store open to read follows the file from its newest checkpoint and takes what lies before from that index:
    definitions and entries, then the runs not closed. Each shared definition is decoded once for all runs.
  - A stream file of a run not closed is followed from its newest checkpoint, or the close of a piece just cut. What
    lies before is taken from its pieces' indexes.
  - Measured on a copy of a broadcast of 264 closed runs and an 877 MB project file (`eventfull_benchmarks
    store-open-file`, page cache warm): `Store::open_read` 2.0–3.3 s → 90 ms (35 ms with the index kept). A timeline of
    all 47 tracks 13.3 s → 230 ms; every run's open 11.7 s → 0.4 s.
  - `store-open-runs`: a run's open takes 0.6 ms at 50 runs and at 500; `Store::open_read` of 500 runs 910 → 40 ms.
  - `store-open`, 60 fps packets of 12,500 bytes at load average 40: a stream file of 1 h (2.7 GB) 1.5 s → 129 ms. Of 4
    h (10.9 GB): 10.2 s → 0.6 s while written, 13.2 s → 168 ms once its writer was killed.
  - Refs: an open to write is CORE-142.
- ✅ **CORE-141 follow-memory**
  - What a store open to read keeps while followed stays bounded.
  - A reader's chunk lists (`Held`, `read/held.rs`) grow as they fill: a reader of a short run of 3 tracks holds 20 KB,
    not 550 KB.
  - The process keeps one index of a growing project file, the newest. A store followed through 600 refreshes holds
    about what one opened once on the same bytes holds.
  - A follower lets go of a run's chunks, logged items and state records at its close; a reopen takes them again from
    the project file's index. A closed run keeps its definitions only, 35–70 KB in the test.
  - A run's reader keeps the project file's pieces without their index entries (ww_tape `PieceInfo::without_entries`).
    The process's index is found again for the same bytes, read while a writer wrote them or not.
  - Measured: a catalogue of a copy of a broadcast of 263 closed runs keeps 21.5 MB, where it kept 3.2 GB (12 MB a
    reader).
  - Tested: `tests/it/follow.rs` (`a_reader_of_a_short_run_holds_little`,
    `a_store_followed_through_many_refreshes_holds_what_one_opened_once_holds`,
    `a_store_refreshed_while_a_writer_appends_lets_go_of_closed_runs`,
    `a_catalogue_of_many_closed_runs_keeps_little_per_run`).
- ✅ **CORE-142 write-open-cost**
  - An open to write after a writer stopped takes over the blocks after the last close of the project file's last piece.
    Its close closes that piece even when the open made no call, so the next open takes over nothing.
  - The project file is cut every `PROJECT_CUT_BYTES_DEFAULT` (64 MiB, the default of `ProjectOptions::cut`). A writer
    stopped mid-piece leaves at most about that much to take over.
  - Measured on a copy of a broadcast's 877 MB project file left unclosed (`eventfull_benchmarks store-open-write`, page
    cache warm): the first open 1.56 s and its close 230 ms, every open after it 94–115 ms.
  - Tested: `tests/it/project.rs` (`an_open_closes_the_piece_a_stopped_writer_left`,
    `a_stopped_writer_of_a_cut_project_leaves_one_piece`, `a_project_is_cut_by_size_by_default`).
- ✅ **CORE-143 series-chunk-seams**
  - A series track written a run per chunk draws one line, with no seam at each chunk's edge.
    `TimelineTrack::series_merge` marks a seam only where a layer cuts a run.
  - Where two runs abut, the first's samples ending at the edge and the next's starting there with none missing, the
    stretch joins the one before (`LayerStretch::joins`). The view draws joined stretches of one scale as one line and
    one envelope, with no seam or cut.
  - A rerun over part of a run still has a seam at each end.
  - Tested: eventfull_view `tests/it/series_layers.rs` `chunk_runs_join_with_no_seam`, eventfull_timeline
    `tests/ui/widget.rs` `a_series_of_chunk_runs_draws_no_seam`.
  - Refs: P2644#2dec-1513b.
- ✅ **CORE-144 compact-follower-flake**
  - `compact::a_follower_in_another_process_follows_a_compact` failed now and then under host load: `no entry found for
    key` at `hidden_removed` (`state.runs[&run]`). The follower's state lacked a run the test looked up.
  - Fixed by CORE-145: a followed state shows only once a whole refresh is applied. The flake was seen on 5da93c27,
    which lacks that fix (c494dc18).
  - Tested: `tests/it/compact.rs` `a_follower_in_another_process_follows_a_compact`.
- ✅ **CORE-145 followed-state-race**
  - A store open to read shows the project's state as of its last whole refresh.
  - A refresh applies the entries it reads to the model one by one, and a compact empties the model first. The state and
    its version are shown only once the store's runs are in step with them. So a run the state names is one
    `Store::read_run` finds.
  - Tested: `store::tests::a_followed_state_shows_only_runs_the_store_holds`;
    `compact::a_follower_in_another_process_follows_a_compact` under load (CORE-144).
- ✅ **CORE-146 refresh-growth**
  - What a store open to read keeps stays flat as a writer appends runs between its refreshes.
  - The process keeps one index of a project file, the newest, also when the reader that took the older one doesn't
    write the file (`read/project_index.rs`).
  - A run's reader keeps the hashes of the definitions it took, not the file's definitions as its open's index had them.
    The follow lets go of a closed run's shared definitions.
  - Tested: `read::project_index::tests::the_index_of_a_grown_file_takes_the_place_of_the_older`,
    `follow::a_catalogue_refreshed_while_runs_are_appended_stays_flat`.
- ✅ **CORE-147 run-defs-once**
  - A run keeps one copy of its definitions, and nothing that grows with the other runs.
  - A reader of one run's tracks in a project file passes the other runs' track definitions without listing them
    (`Described::others` stays empty under `TrackOwner::Of`).
  - A closed run's reader and its index share one copy of the run's definitions. A follow lets go of a closed run's
    definitions until a reopen.
  - Tested: `follow::a_catalogue_refreshed_while_runs_are_appended_stays_flat`.
- ✅ **CORE-148 record-before-began**
  - A run's describe items, its record among them, go into the project file before its `Began` entry. The entry is
    checked against the model first, with nothing written (`project/mod.rs` `ProjectInner::begin`).
  - So every run the file names has its record, and `Store::run_record` reads it after a kill at the run's start. A kill
    between leaves describe items no entry names, never read.
  - Tested: `eventfull_store/tests/it/recover.rs` `a_project_of_many_runs_killed_at_every_block_keeps_every_whole_entry`
    (at each block boundary every run the open names reads its record). `eventfull_packets/tests/it/recover.rs`: every
    run a cut file names is reopened.
  - Refs: P2644#3dec-0428.
- ✅ **CORE-150 tape-layout-change**
  - eventfull_store on ww_tape's format change of TAPE-7, TAPE-8 and TAPE-9, still format 1: piece head rows of 96
    bytes, finish rows of 136, index entries of 120, track owners and hashes, relations.
  - A chain of the layout before the change (eventfull v0.12.17 and earlier) is refused by name
    (`Refused::OtherLayout`), never read in part. Such data is written again, not converted.
  - A salvage read takes neither of two good blocks of one seq with other bytes (ww_tape's `FileError::Conflict`): both
    are damage, and the chunk taken first is let go (`read/mod.rs`).
  - A straighten verifies every finished piece before it copies (`ChainReader::verify_pieces`, ww_tape's
    `TapeReader::verify`: content hash, index against the walk, relation order).
  - Tested: `tests/it/salvage.rs` (`a_salvage_takes_neither_of_two_chunks_of_one_seq`), `tests/it/straighten.rs`
    (`a_run_whose_piece_does_not_verify_is_not_straightened`).
  - Open: no test covers the refusal of the old layout; fixture `tests/fixtures/v0_12_17` is used by none. Two chunks of
    the same items found twice are deduplicated by first item, the first kept. ww_tape's range hash could tell a copy by
    its unit hash, but a salvaged chunk's unit hash is not its intact copy's: that check needs the chunk's intactness
    first.
  - Refs: CHANGELOG entries up to 0.13 name it CORE-81, an ID it shared with segments-from-summaries.

## Timeline widget (`TL`)

- ✅ **TL-10 egui-upgrade**
  - `egui` 0.36 in `[workspace.dependencies]`, one version for eventfull, IOWeaver and RockFace (vhrd_egui PLT-1
    one-egui-version).
  - The bump from 0.33 dropped `ui.visuals_mut().clip_rect_margin = 0.0`: 0.36 removed the field, its margin is zero
    by default.
  - Refs: CORE-11.
- ✅ **TL-11 kittest-suite**
  - Headless egui_kittest tests of the painters and the widget, laid out by `eventfull_view` over `eventfull_samples`
    runs, checked by pixels read back and image snapshots on a CPU rasteriser (llvmpipe through
    `eventfull_headless::cpu_harness` and `gpu_harness`).
  - Where: `crates/eventfull_timeline/tests/ui/` (edit, ruler, theme, transport, widget, window) and
    `crates/eventfull_gpu/tests/it/` (lane bodies with their texts: events, series, packets, pictures, overlay,
    dropped, window); snapshots in each crate's `tests/snapshots/`.
  - Refs: TL-92, TL-95.
- ✅ **TL-13 random-lane-order**
  - Lanes come in a stable order: layout position, then track path, then track id (`eventfull_view::lanes`,
    `ordered`), never the order a host or the store hands tracks in.
  - Tested: `eventfull_view` `tests/it/lanes.rs` (`identity_order_and_default_groups`,
    `layout_orders_pins_hides_folds_and_groups`).
- 🚧 **TL-15 pan-zoom-controls**
  - Pointer: the wheel scrolls lanes or time, Ctrl+wheel and pinch zoom about the pointer, middle-drag pans, right-drag
    zooms, double-click fits the run (TL-119). The overview's box pans and zooms (TL-146); the width button zooms to a
    standard width (TL-139).
  - Commands with default keys: `view.fit_all` (Home), `view.zoom_in` (W), `view.zoom_out` (S),
    `view.zoom_to_selection` (Z), `view.go_to` (`eventfull_view::command`, IX-12). The ruler is the time strip (TL-47).
  - Open: the widget binds no key to the view commands; the host maps keys (IX-11). Zoom buttons.
  - Source: IOWeaver TL-2, N#158, launch.
- 🚧 **TL-16 resize-tracks**
  - The user resizes a lane: a drag on its lower edge in the heads sets `LaneDef::across_px`, a double-click resets it
    (TL-135).
  - Open: a changed layout for tracks with richer data as a lane grows (TRK-5 height presets).
  - Source: IOWeaver TL-3, N#159, launch.
- ✅ **TL-17 track-side-panel**
  - The window's heads column lists each track's head next to its lane: name, the host's note on hover (TL-134), the
    info button, the resize edge (TL-135). With time down the heads sit in a band over the lane columns.
  - Where: `eventfull_view::arrange` (header column 232, 170 or 128 points by width), `eventfull_timeline`
    `widget/heads.rs`, `window/`.
  - Refs: TL-85.
  - Source: IOWeaver TL-1, N#36.
- 📋 **TL-18 reorder-tracks**
  - Reorder lanes by drag and drop. Lanes already follow the layout's position first (TL-13); nothing drags them.
  - Source: IOWeaver TL-1, N#36.
- ✅ **TL-19 track-groups**
  - Collapsible groups of tracks: by path prefix and from the layout, folded or open (`eventfull_view::lanes`). A
    folded group is one summary lane (command `lanes.fold`, `lanes.unfold`).
  - The window draws group heads; a click on one folds or unfolds it (`eventfull_timeline::window`). With time down
    the outermost groups sit on the group tier over their columns.
  - Tested: `eventfull_view` `tests/it/lanes.rs`, `tests/it/arrange.rs`; `eventfull_gallery` `tests/it/window.rs`
    (`a_group_head_folds_and_unfolds`).
  - Open: inner open groups have no head with time down (TL-86).
  - Source: IOWeaver TL-1, N#36.
- 🚧 **TL-20 analog-track**
  - Plots of numeric tracks. Series lanes draw min-max columns, lines with sample dots, a linear or log value axis with
    autoscale and a range rule (TL-45). Several series share one lane (TL-97).
  - Open: other plot kinds (enum states, angle arrows and 2D orientation, FFT), a "quick graph" button on any numeric
    value, a plot on a separate canvas, styling.
  - Source: IOWeaver TL-4 and VIEW-8, N#161, N#50, N#36; RockFace TL-9, RF N#134, N#133, N#154, N#171, N#173, N#177;
    journal 1 Jun 2024.
- ✅ **TL-21 overview-track**
  - The window's overview strip shows the run with the visible window as a box. A drag inside the box pans, a drag of
    either end moves that end (a zoom about the other), a click beside it centres the window there.
  - Where: `eventfull_timeline/src/window/overview.rs` (`OVERVIEW_LABEL`), `eventfull_view::arrange`.
  - Tested: `eventfull_timeline` `tests/ui/window.rs`
    (`the_overview_box_pans_on_a_drag_and_zooms_on_a_drag_of_either_end`).
  - Open: what the strip draws is TL-51.
  - Refs: TL-146.
  - Source: IOWeaver TL-5, N#164.
- 🚧 **TL-22 time-modes-indicator**
  - Time shown as human-readable time, ms or ns. The ruler shows wall time and offsets from the cursor, the window
    start or a pinned tick (`eventfull_view::ruler::OffsetReference`, S26; TL-47).
  - Open: an indicator with T+hh:mm:ss.zzz since the capture start, M+ since a marker, and the clock since the last
    reboot.
  - Source: IOWeaver TL-1, N#36.
- 🚧 **TL-23 clock-domain-ui**
  - Each clock with no map path to the view's reference clock gets a lane group of its own (`eventfull_view::lanes`).
    The widget lays it out on that clock's own axis from its first item, under a comb row of its own time, its head
    naming the clock (TL-92).
  - Open: a separator with drag handles between clock domains, no dragging a track out of its domain, the tracks on
    one clock highlighted.
  - Refs: CORE-28.
  - Source: N#36.
- 🚧 **TL-24 comments-annotations**
  - User items pinned to an instant or a range (notes, flags, labels, grades) and drawings (strokes, rectangles,
    ellipses, arrows) are built (API-5, MRK-1).
  - Open: colours on events, jumping between comments, measurements, text boxes, overlays that pick a place not
    colliding with others.
  - Source: IOWeaver TL-7 and TL-8, N#78, N#127, N#66.
- ✅ **TL-25 user-event-injection**
  - The user drops an event on the timeline by click or key, to help find causes: a marker, note, flag, label or grade
    by its edit key, a span by Alt-drag (API-5).
  - Where: `eventfull_timeline` `widget/edit.rs`.
  - Tested: `eventfull_timeline` `tests/ui/edit.rs`.
  - Source: IOWeaver TL-9, N#95.
- 📋 **TL-26 capture-ranges**
  - Draw a track's active ranges, capture / no-capture and error ranges, and connect / disconnect as cut ends of the
    track.
  - The data exists: a track's gaps (`Gap` entries, `Store::gaps`, CORE-136). Lanes mark dropped stretches (TL-78).
  - Open: lanes draw no gap, error range or cut end.
  - Source: N#66, N#36; RockFace SRC-1, RF N#181.
- 🚧 **TL-27 jump-navigation**
  - Commands `nav.next_item` (N), `nav.previous_item` (Shift+N), `nav.next_error` (E), `nav.previous_error`
    (Shift+E) select the item and bring it into view; `view.go_to` puts the cursor on a tick (`eventfull_view::command`,
    IX-12).
  - Open: first / last, buttons, a toast saying how far the jump went, jump here from a list view or a search. Also by
    kind: a similar event, the same kind, transaction, id or length, the next event on a different track.
  - Source: N#36 "Navigation"; IOWeaver ANA-5, N#121; N#86, N#88, N#64.
- 📋 **TL-28 highlight-and-dim**
  - Dim parts of a track or whole tracks, highlight single events, groups and time ranges, driven by search results or
    a decoder's results in another track; blink on a search result.
  - Hover dimming exists (TL-92, `Surface::focus`).
  - Source: N#36 "Highlight"; IOWeaver ANA-6, N#124.
- 📋 **TL-29 rollback-slider**
  - A handle sets a virtual end of the capture and hides everything after it, with pause and resume, and a switch back
    to real time. Needs the data processing behind it.
  - Source: N#36 "Rollback"; IOWeaver TL-10, N#133, for CAN.
- 🚧 **TL-30 density-view**
  - A group of events draws its density: a histogram, a bar per `BIN_PX` (2 points), or a block shaded by the log of
    its count (`eventfull_view::events::GroupGlyph`, saved per lane). Heights follow the lane's `CountScale`.
  - Packet groups draw a density bar per 2 points (TL-99).
  - Open: a density mode on the vertical axis like a chart; spreading a clump out when zoomed in or when there is
    room; a clump drawn as a candle where decoded numbers exist.
  - Source: IOWeaver TL-13, N#97, N#36; journal 1 Jun 2024.
- 🚧 **TL-31 transpose-waterfall**
  - Time runs down with lanes as columns (`Orientation::Vertical`, TL-85), columns with heads and resize edges
    (TL-135).
  - Open: a table mode that removes the gaps between events (list mode, E16).
  - Source: IOWeaver TL-11, N#160, N#36.
- 📋 **TL-32 striping**
  - Alternating stripes in the timeline.
  - Source: IOWeaver TL-12, N#63.
- 📋 **TL-33 timing-overlay**
  - Timing requirements drawn on top of a track's signals.
  - Source: IOWeaver TL-1, N#36.
- 🚧 **TL-34 debug-overlay**
  - The debug overlay shows piece and chunk lines, the summary level that answered each column, bytes read and held,
    and unread or damaged stretches (TL-68, TL-76).
  - Open: overlapping events in another colour and their count, the number of elements in view, the hovered track's
    stats.
  - Refs: CORE-32.
  - Source: N#36 "Debug" and "Performance"; RockFace `main_window/status_bar.rs:27` TODO.
- 🚧 **TL-35 hover-snapping**
  - Hover takes the nearest mark within `HOVER_REACH_PX` (3 points; `eventfull_timeline` `widget/mod.rs`). A lone item
    narrower than 3 points is a diamond of 4 points half size (`INSTANT_HALF_PX`). A group's tooltip lists its first
    16 items (TL-92).
  - Open: a wider hover reach when nothing else is near, a scroll area for a group's items, no tooltip when more than a
    few events overlap.
  - Source: N#66, N#36.
- 💡 **TL-37 phosphor-glow**
  - Float tracks drawn like an oscilloscope's phosphor.
  - Source: IOWeaver TL-16, N#163; EF sub-tracker.
- 🚧 **TL-38 media-tracks**
  - Pictures, video frames, a 3D orientation view (a rotating model) and stack traces as track content.
  - Video: the host implements `eventfull_view::frames::FrameSource`, a `FrameIndex` (`index()`) and pictures, full
    size or thumbnails; eventfull decodes nothing. `FixedRate` (`eventfull_picture`) answers the index for a constant
    rate exactly (60000/1001 fps on a 1 ns clock).
  - `PictureLane` lays frames out at zoom, a tile per power of two of frames so a pan keeps them, by keys zoomed out
    (TL-130). `FrameView` shows the cursor's frame and holds the last picture while the next decodes.
  - `eventfull_gpu::GpuPictures` uploads a picture's planes once per `Arc` and converts BT.601, BT.709 or BT.2020,
    limited or full range, in WGSL; gray and RGB too (TL-108). It refuses without wgpu (`NoWgpu`). Painters:
    `paint_frame_view`, `paint_picture_lane`.
  - The source's clock must be the view's: a single asset's media clock is the run's clock. Video as store tracks:
    TL-124, TL-125.
  - Tested: `eventfull_view` `tests/it/frames.rs`; `eventfull_gpu` `tests/it/pictures.rs` (colours read back,
    snapshots on llvmpipe, play on a manual clock); gallery pages Video and Media.
  - Open: the picture lane as a lane of the timeline widget over a packet track (hosts draw it beside the timeline),
    the media clock and its map, thumbnails as results, jumping from a frame to the source file, 3D orientation,
    stack traces.
  - Refs: P2555#30nov-1937, P2555#13nov-1920d.
  - Source: N#36.
- 🚧 **TL-39 builtin-track-renderers**
  - Ready-made rendering for the kinds every app has, so each app doesn't write its own. Items without a decoder show
    their fields by name, else their text, else hex (`eventfull_view::decode`, TL-90). Packet and key items of media
    tracks decode by default (`decode/media.rs`).
  - Open: bytes of a stream (USART), log lines with level and module, state transitions (CORE-45), notes at a time.
    Protocol frames (CAN, I2C) stay with the app's decoders.
  - Source: N#36 list of track kinds; RockFace LOG-8 plain-text track, RF N#120.
- 🚧 **TL-40 colour-by-event-type**
  - A lone item's mark takes a colour category from its payload (`Decoder::category`, TL-90) or from its flags
    (`FlagTable::with_category`, `CategoryBits`). Errors and warnings propagate up through a group's flags (CORE-4).
  - Open: groups carry no category (`eventfull_view/src/events/merge.rs`).
  - Source: N#36 "Color coding".
- 💡 **TL-41 hdr-charts**
  - HDR output for charts and FFTs.
  - Source: N#143.
- 🚧 **TL-42 aggregation-glyphs**
  - One visual language for "this is several events, zoom in": a minimum width, a pattern, and the count printed in
    place of the name. A merged bubble lists the first values and the count.
  - The representative is the longest or most severe (CORE-54). Errors never merge into normal events; a lone event
    never disappears (1 px minimum). The collapse decision does not flicker at the screen edges; a double-click on a
    group zooms to fit it.
  - Event lanes: `eventfull_view::events` merges store segments under 3 px when one neighbour is under 4 px
    (`MERGE_GAP_PX`, `MERGE_NARROW_PX`).
  - Errors go in their own pass, drawn on top. A store group whose flags hold an error is an error mark on its pixel,
    labelled by the names of its error bits ("CRC, form", `FlagTable`). It is counted only where its items were read,
    while the normal glyph under it counts its items.
  - Wide groups get a density histogram on a grid of ticks fixed by the scale, a block or a hatch (OQ1, a setting).
  - Heights rise by the log of the count, one item lowest, a step each decade up to the lane's `CountScale` (S31: 10^4,
    10^6 the default, 10^9). It is saved in `LaneDef::scale`; a count past it draws full with a chevron
    (`GroupMark::over`).
  - Panning never changes what is shown of the same items. Groups never cross a cell line: aligned blocks of the item
    tree whose starts lie within `CELL_PX` (256 pt). A lane reads every cell it meets whole, so a group the edge cuts
    counts the whole group.
  - The merge and glyph rules run in ticks. A glyph and its label are laid out whole and cut by the lane's edge
    (`Mark::reach`, `Label::reach`). Labels are placed within their cell from the cell alone. A long burst shows as
    several groups, one per cell.
  - A frame finds the cells from the item tree and makes one `EventReads::segments` call over them at a point's ticks.
    It is bounded by `SEGMENTS_PER_PX_MAX` and `EDGE_SEGMENTS_MAX` and reads the payloads of the items it labels.
  - `eventfull_timeline::events` paints it in both orientations; the gallery shows it on its Event lane page.
  - Where: `eventfull_view/src/events/` (`mod.rs`, `merge.rs`, `cells.rs`), `eventfull_timeline/src/events.rs`.
  - Tested: eventfull_view `tests/it/events.rs` `a_pan_never_changes_a_glyph_or_its_label`.
  - Open: holds; a double-click on a group to zoom to fit it.
  - Seen in: Tracy, Perfetto, Saleae, Vampir, vis-timeline. *expected*
  - Refs: supersedes the ad-hoc part of TL-30 and TL-3; E3 frame 2.
- 🚧 **TL-43 label-fitting**
  - The decoder offers several label lengths ("0x123 [8] 01 02..", "0x123", "123"). The widget draws the longest that
    fits, more detail as the event gets wider. The full text is always on hover.
  - Event lanes fit the decoder's longest label (`Decoder::labels`, longest first) clear of the lane's edges, the next
    glyph and the labels placed before it. Error labels go first and win; an error with no room still shows its shortest
    label on a backing.
  - Where: `eventfull_view/src/events/labels.rs`, `src/decode/mod.rs`.
  - Open: one key cycling the amount of text on the canvas: none, labels, labels and values.
  - Seen in: Tracy name shortening, Sonic Visualiser; Perfetto #142 is the complaint. *expected*
  - Refs: CORE-59.
- 🚧 **TL-44 instant-glyphs-and-holds**
  - A zero-duration event is a fixed-size diamond or triangle whatever the zoom, filled when several coincide. An
    unchanged value between two samples is a hold bar.
  - Instants are diamonds of 4 px half size, 5 px for errors (`INSTANT_HALF_PX`, `INSTANT_ERROR_HALF_PX`), for an item
    drawn narrower than `INSTANT_BELOW_PX` (3 px).
  - Where: `eventfull_view/src/events/mod.rs`, `src/events/merge.rs`.
  - Open: hold bars.
  - Seen in: Blender dope sheet, Godot, Tracy messages. *expected*
  - Refs: settles the minimum-width question of TL-35 and TL-9.
- 🚧 **TL-45 analog-drawing-rules**
  - Per pixel column a min-max line with an inner mean or RMS band. Zoomed in, a line with a dot per sample once samples
    are about 4 px apart. The dots say "these are real samples".
  - Hover reads min, mean and max of the bucket when zoomed out. Step or linear interpolation, and a gap policy: connect
    never, always, or under a threshold.
  - A Y range that follows the visible window or is locked, log scale, reference lines. Off-scale values hidden, clipped
    or overlapping.
  - The value axis in the header is the control: drag pans, wheel zooms, double-click autoscales, right-click picks
    units. Tracks with the same unit share a scale unless unlinked. Stack and fit commands, a normalised overlay, a
    derivative view, a min and max band.
  - Series lanes: `eventfull_view::series` folds the summary level of at most a point's samples into min-max columns
    with a mean. It draws a line through the samples with a dot each from 6 px apart (`DOTS_FROM_PX`). A restart is a
    cut.
  - Reads are bounded by `NODES_PER_PX_MAX` and `RAW_SAMPLES_PER_PX_MAX`. Columns lie on one grid from sample 0, a power
    of two wide, half a point to a point (`column_width`). The store's (`ChainReader::series_columns`) serve zoomed out;
    below the coarsest summary node the same are folded from samples.
  - So a pan never changes a column, and a coarser column is the finer ones under it.
  - NaN and infinite samples stay out of envelopes, lines and ranges: they are counted and marked at the lane's edge
    (`EdgeMark`). Each lane clips what it draws and marks samples past its range.
  - A growing track's range follows `RangeRule`, a setting: widen with a mark where it widened (the default), or fixed.
    Channels overlay or get a lane each (S5).
  - The value at the cursor is the sample on its tick, or the two it lies between, marked, written exactly
    (`CursorValue`). The value under the pointer reads the same way (TL-131).
  - The value axis is one per lane over every stretch, linear or log (`ValueScale`, saved in `LaneDef::values`). Lanes
    sharing a scale share a `ValueAxisState`.
  - Log is symmetric about zero, linear within its floor, so zero and negative values stay on the axis. The floor is the
    decade under the smallest magnitude away from zero of any scale's data, 1 to `LOG_DECADES_MAX` (6) decades under the
    top.
  - Log ticks are decades with SI prefixes, every second, fifth or tenth labelled when crowded.
  - A change of the track's scale is a dashed mark saying what a count is worth before and after
    (`SeriesLane::rescales`). An example is an autoranging meter going from mA to µA, with or without a restart.
  - The lane's head is the axis' control (`value_axis_control`): double-click fits the range to the window's data on
    either scale. Right-click opens linear, log, fit and whole track; L toggles linear and log.
  - `eventfull_timeline::series` paints it in both orientations; the gallery's Series lane page shows it live.
  - Where: `eventfull_view/src/series/` (`mod.rs`, `scale.rs`, `range.rs`, `cursor.rs`),
    `eventfull_timeline/src/series.rs`.
  - Tested: eventfull_view `tests/it/series.rs`; eventfull_gallery `tests/it/series.rs`; eventfull_gpu `autorange_*`
    snapshots.
  - Open: a bucket's min, mean and max on hover zoomed out; an RMS band; step interpolation and a gap policy; reference
    lines. Drag and wheel on the axis; units on right-click; a scale shared by unit. Stack and fit commands, a
    normalised overlay, a derivative view.
  - Seen in: Audacity, Joulescope, Vivado, iZotope RX, Vampir, Grafana, asammdf, After Effects. *expected*
  - Refs: the drawing side of TL-20; data from CORE-50; E4 frame 4.
- 📋 **TL-46 state-track-rules**
  - Value to label and colour maps, and thresholds that turn a number into named states. Equal consecutive values merge.
  - A hold or timeout policy: a state stops being drawn when no update came for too long. An "unknown" look, pending
    states, a light background for a lifetime.
  - Labels that can be hidden to compress lanes.
  - Seen in: Grafana state timeline, Foxglove State Transitions, SystemView. *expected*
  - Refs: details for TL-39 and CORE-45.
- 🚧 **TL-47 ruler-design**
  - Two tiers: a coarse row that stays readable ("12:03:14", "T+5 s") over a fine row of offsets ("+250 ms"). The
    leftmost label is the absolute time of the window and ticks are offsets from it.
  - Digit grouping for full precision ("1:23 456,789,012 ns"); the largest unit that needs no fractions; hover shows the
    exact time.
  - Several rulers stacked (since capture start, wall clock, since a marker, device uptime, sample or event index), each
    with a unit menu on right-click. Named zoom presets in 1-2-5 steps on keys.
  - Built: `eventfull_view::ruler` lays out the ruler along a `TimeAxis` in three styles (S2 in `Layout`): A instrument
    scale (the default), B vernier, C compact.
  - Wall time and offsets from the cursor are two scales on one ladder, with tick life and labels fitted per
    orientation, the prefix shown once. The cursor flag shows the tick in full, exact where its decimal ends. The
    selection shows its exact Δ and rate; markers show; a second clock's comb goes through its map.
  - Offsets count from the cursor else the window start, from the window start, or from a pinned tick (S26,
    `ViewState`). While playing, they count from where play began (TL-141).
  - Time is exact: each clock's `Grid` holds its ticks and every ladder step down to its tick (attoseconds at most). A
    rounded text starts with "~".
  - Above a day, clocks on the Unix epoch read UTC dates, without leap seconds. "18 Nov 2026" is the default and ISO the
    S29 setting's other value (`RulerInput::date`). Steps are 2, 5, 10 and 15 days from each month's first, then months
    and years.
  - Labels and landmarks fade over `LABEL_FADE_PX` (24 pt) toward the ends and toward what takes their room. The edge
    label cross-fades with the last tick label: panning never pops a label.
  - The ruler has its own size (S30, an app setting: `RulerSize` 85, 100, 115, 125, 150 %; `LabelFit::scale`,
    `Theme::ruler_sized`). Text, combs and thickness grow together, rounded to whole points.
  - A device comb through a map of many segments keeps one level along the axis, that of its most compressed segment,
    and names only real jumps. `ClockComb::rates` gives each segment's rate in ppm.
  - `eventfull_timeline::ruler` paints it with time across or down, with the A B C switch in its head cell. The head
    names the first wall label's time in full, decimal zeros dropped (`head_time`), never cut.
  - The head text uses the tick font where the label font is too wide, then lines broken at a space or before the
    decimal point. In a short head it sits beside the switch.
  - Where: `eventfull_view/src/ruler/`, `eventfull_timeline/src/ruler.rs`.
  - Tested: eventfull_view `tests/it/ruler.rs`; eventfull_timeline `tests/ui/ruler.rs` (`the_head_shows_the_full_time`);
    bench `eventfull_benchmarks ruler`.
  - Open: hover readout of the exact time; stacked rulers; zoom presets on keys (TL-139 gives a menu of standard widths
    in decades).
  - Seen in: Tracy, Surfer, GTKWave, Pro Tools, Gantt timescales, SystemView. *expected*
  - Refs: the "proper time strip" of TL-15 and the cure for TL-7; E2 frame 12.
- 💡 **TL-48 anchored-period-grid**
  - Besides the adaptive 1-2-5 grid, a grid with a user period and phase, taken from a marker pair or an event. It
    shows the bit time of a bus or a 10 ms frame, with cycle numbers on the ruler.
  - With snapping (IX-6) it gives "step one bit at a time".
  - Seen in: Ableton's tempo grid, Surfer clock highlighting, GTKWave ruler marks. *differentiator*
- 💡 **TL-49 cycle-ruler**
  - For periodic systems (a control loop tick, CAN SYNC, a sample period), a lane under the ruler has one cell per
    cycle. Its label shrinks with width, and separators are projected over all tracks.
  - An overview bar per cycle: height is duration, colour is against the target (under half, under, over, far over).
    The maximum wins when cycles merge; a click goes to the worst one. The overrun part is painted on the timeline.
  - Seen in: Tracy frame sets and frame-time graph, Trace Compass periodic marker sets. *differentiator*
  - Refs: TL-32, CORE-36.
- 🚧 **TL-50 gap-collapse**
  - A view rule "fold idle time longer than T on all visible tracks to N px". Each break is a torn column labelled with
    the hidden duration; a click expands one, and a toggle restores true time.
  - Rulers and measurements keep reporting real time, and a list of bursts with their timestamps comes with it. While
    the view sits in a long empty span and true time is kept, a "Skip 4.2 s idle" pill jumps to the next activity.
    Never silent, never changes data.
  - Built: `eventfull_view::TimeAxis` folds idle stretches into `FOLD_ALONG_PX` (22) point bands (`IdleMode::Folded`,
    the default, S4, in `ViewState`); the ruler marks folds and skip pills. The axis takes idle stretches as `Spans`
    (sorted, apart), found by bisection.
  - A fold never draws the true time left more than `FOLD_STRETCH_MAX` (8) times as wide. A fold closes over
    `FOLD_RAMP_PX` as its stretch comes into view, and the limits leave the last fold partly open
    (`FoldOptions::closed`). So the scale beside a fold moves with the pan and never jumps; a partly open fold keeps
    its ticks, faded.
  - Where: `eventfull_view/src/axis.rs`; `eventfull_timeline/src/ruler.rs` (skip pills).
  - Open: finding idle stretches (the widget passes `NO_SPANS`), click to expand, the toggle and the list of bursts.
  - Seen in: rerun's zigzag cuts, vis-timeline `hiddenDates`, Descript, chart axis breaks, R&S history.
    *differentiator*
  - Refs: TL-26, TL-31.
- 🚧 **TL-51 overview-content**
  - The overview strip (TL-21) draws density or a min / max envelope of a chosen track and the worst flag per column.
    It also shows markers and chapters, search hits as ticks, capture gaps and loaded ranges, and the cursor.
  - Click centres, drag moves, drag an edge zooms, double-click fits. A few pixels high it is a zoom scrollbar with
    draggable ends; tall, a fully interactive second timeline; for 50+ tracks, a 2D minimap with tracks as rows.
  - The top peaks get a label ("burst: 4.2k frames/s", "first error") and jump on click. Hovering shows a small card
    with a miniature of that window, the time and the highest-priority events there. A stacked histogram by severity
    or kind is one of its layers.
  - Built: the strip shows the window's box; a drag inside it pans, a drag of either end moves that end, a click beside
    it centres the window there (`eventfull_timeline/src/window/overview.rs`). Content comes from the host through
    `LaneContent::overview`.
  - Tested: `eventfull_timeline` `tests/ui/window.rs`
    `the_overview_box_pans_on_a_drag_and_zooms_on_a_drag_of_either_end`,
    `time_running_down_the_overview_box_drags_along_its_height`.
  - Open: no content is drawn yet (`LaneContent::overview` draws nothing by default, no host fills it); double-click to
    fit, peak labels, the hover card and the layers.
  - Seen in: lnav, Wireshark's scrollbar, klogg, YouTube "most replayed", Premiere, iZotope RX, Kibana, DaVinci
    Resolve's cut page, Pro Tools Universe. *expected* for the strip, *differentiator* for the layers.
- 💡 **TL-52 event-link-arrows**
  - Arrows between linked events (CORE-52) across tracks, drawn only for the hovered or selected event, so the view
    does not fill with lines. Follow a link forward or backward by key.
  - "Show chain" highlights a whole causal chain and dims the rest; a click locks the highlight so the view can be
    panned. The user can draw a link between two events as an annotation.
  - A sequence-chart view (a line per endpoint, an arrow per event) and the critical path of a chain.
  - Seen in: Perfetto, Trace Compass, Tracy, Gantt dependencies, Wireshark flow graph, Chrome annotations, Grafana
    Tempo. *differentiator*
  - Refs: TBL-1 "races" is the same data in the table.
- 📋 **TL-53 colour-rules-and-modes**
  - The user switches the colour mode per track at run time: by kind (hash of the kind key), by flags, by duration, by
    a numeric field with a scale. Each mode has a legend, and severity wins a merge.
  - On top, user rules: an ordered list of (name, filter expression, colours), first match wins. Each rule can be
    switched off, imported and exported, and the event says which rule coloured it.
  - Ctrl+1..9 colours the selected kind for the session.
  - Seen in: Wireshark colouring rules, Tracy, Vampir, Ellisys, klogg. *expected*
  - Refs: TL-40, CORE-24.
- 💡 **TL-54 semantic-zoom**
  - Zoomed out, a group shows rate, throughput or error ratio, not only a count, and an explicit mark says "more here
    than drawn".
  - Seen in: Ellisys Instant Timing, Trace Compass, lnav. *differentiator*
  - Refs: TL-42.
- 🚧 **TL-55 tooltip-rules**
  - Tooltips show after a short delay, flip at the screen edges, and can be pinned to stay open and copied from.
    Duration and delta to the previous event of the kind are always present.
  - Built: every tooltip of the context shows after `TOOLTIP_DELAY_S` (0.2 s, `theme::install_tooltip_delay`);
    tooltips are cards (`eventfull_timeline::card`, TL-144).
  - Open: pinning and copying, and the duration and delta to the previous event of the kind.
  - Seen in: vis-timeline, Trace Compass, Ellisys. *expected*
  - Refs: TL-35, TL-14.
- 💡 **TL-56 timing-violations**
  - An expected period with tolerance, or a timeout, per kind, optionally learned from the data.
  - Late, early and missing events are marked (a missing one as a gap marker), counted in the error overview (AX-10)
    and reachable with "next violation". The rule behind TL-33.
  - Seen in: Ellisys, SavvyCAN's sniffer. *differentiator*
- 💡 **TL-57 hide-boring**
  - Fields and events the decoder marks as boring (a valid CRC, reserved bits, polls and empty packets) are hidden by
    default and shown automatically when they are wrong.
  - Seen in: Ellisys. *delight*
  - Refs: needs CORE-59.
- 💡 **TL-58 alternate-axes**
  - Switch the whole view between device time, host receive time and plain event order with equal spacing.
  - Seen in: rerun, Foxglove, SavvyCAN, SystemView. *differentiator*
  - Refs: needs CORE-58.
- 🚧 **TL-59 themes-and-accessibility**
  - Palettes for colour-blind users, UI scale, a black-and-white mode for print, the overview window and selection
    readable in both themes, high-DPI.
  - Built: `eventfull_timeline::theme` holds one `Theme` with a light and a dark value per colour token, the sizes, and
    JetBrains Mono NL and IBM Plex Sans bundled (`src/theme/`). Text inks reach 4.5:1 on bg and surface.
    `Theme::text_scaled` scales the four text sizes for an app's text size setting.
  - Tested: `eventfull_timeline` `tests/ui/theme.rs`.
  - Open: colour-blind and print palettes.
  - Seen in: Surfer's Petroff themes, GTKWave; the Pro Tools overview is unreadable in dark mode. *expected*
- 📋 **TL-60 smooth-feel**
  - Animated zoom and reveal, so the eye keeps its place.
  - While new data is computed, the last result is drawn stretched and a small "still computing" mark shows.
  - A drag needs a few pixels before it starts. Handles have distinct hit zones, cursors and hover states.
  - Seen in: Perfetto, Tracy, Sonic Visualiser; Audacity's manual warns about its own ambiguous label handles.
    *expected*
- 💡 **TL-61 export-view-image**
  - The timeline as an image, for a report or a bug.
  - Seen in: Trace Compass PNG, Wireshark graphs, PCAN Plotter; rerun #2305. *delight*
- 💡 **TL-62 log-text-details**
  - Several saved searches at once, each with its own colour; the matched text highlighted inside the line; a severity
    threshold filter.
  - A thin marker lane of log messages on a track, with two-way hover to the log table.
  - Seen in: Chipmunk, lnav, klogg, Tracy messages. *expected*
  - Refs: details for TL-39 and TL-28.
- ✅ **TL-63 ui-gallery**
  - `eventfull_gallery`: a native window to look at the UI elements live instead of at snapshots, opened by
    `eventfull-scenarios` (`just scenarios`, SCN-2).
  - A left list of pages, each registered by itself with `inventory` (`PageEntry`), one per element variant with its
    story (TL-115).
  - A top bar of switches every page honours: light or dark, time across or down, UI zoom (100, 125, 150, 200 % of the
    display's native scale, from the first frame, pixels per point beside it), text size. It shows the build badge
    (`ve_basics::build_info_label`).
  - Frame times: last, median and worst of the last 240 frame intervals and CPU times, refreshed 10 times a second
    (`frames.rs`), with a switch to repaint continuously.
  - Switches, page and window size are kept between runs (eframe storage).
  - Where: `crates/eventfull_gallery/src/` (`gallery.rs`, `registry.rs`, `frames.rs`, `pages/`).
  - Tested: `pages/theme.rs` unit tests (the 1 px grid and checkerboard at fractional scales), `tests/it/pages.rs`,
    `tests/it/snapshots.rs`.
- ✅ **TL-64 ruler-level-flip**
  - The ruler's labelled wall level follows from the scale and the room only, never from where the window sits. So it
    holds while panning a short ruler, where 500 ms and 1 s flipped.
  - The scale is the span over the length. The label sample is the longest label of windows across the boundaries of
    every rung up to `CROSSING_SPANS_MAX` (20) spans, at boundaries of no longer rung. The windows sit near both ends of
    the clock's ticks, where growing counts (hours since a free origin, years) are widest.
  - `RulerLayout::wall_level` names the level.
  - Where: `eventfull_view/src/ruler/mod.rs` (`label_level`).
  - Tested: `eventfull_view` `tests/it/ruler.rs` `the_labelled_level_holds_while_panning`,
    `the_labelled_level_holds_anywhere_on_the_clock`.
- 🐛 **TL-65 event-lane-cost**
  - An event lane's first frame on a new reader misses its 2 ms budget for 2000 points. That happens between about
    100 and 2000 items a point: cold 2.8 ms at 100, 12 ms at 500, 47 ms at 2000. Warm frames take 0.4 to 0.8 ms.
  - Cold, the store's segments read parses every chunk of the window (P2555#19nov-0709); the lane adds 0.1 to 0.3 ms to
    the store's read. The lane makes one segments read a frame and finds errors from the groups' flags.
  - Zoomed out, the store's overview segments read no chunk: whole blocks of `LEAF_ITEMS` or more. A chunk known from
    its directory alone is hatched as unknown and labelled "flags unread" or "?" (`Mark::flags_known`, `group_texts`).
    A count from chunks no read has checked is "unchecked" (`Mark::unread`, `Mark::checked`).
  - Bug: `eventfull_benchmarks event-lane` (120 M frames; build-1, 19 Nov 2026, store 0.12.30, load 4 to 7), cold
    windows of 100 to 2000 items a point. No `#[ignore]` test holds it.
  - Refs: TL-91 and TL-94 (from 4 items a point a lane reads the view's bins, their first build spread by a budget).
- ✅ **TL-66 gpu-lanes-measure**
  - `eventfull_benchmarks gpu-lanes` draws 1, 10 and 100 series and event lanes, and dense event scenes, through
    `eventfull_gpu`'s `GpuLanes` headless on ve_gpu's harness, one pixel a point. Texts go through egui's painter.
  - Per frame it times egui's frame, tessellation, uploads and prepare, and the encoded render pass, with GPU time from
    timestamps where the adapter has them. It counts bytes written, draw calls and shape instances. A case is the
    median of 60 frames after 5 warm ones.
  - Its first measurements (Radeon 890M, 19 Nov 2026) compared egui's shapes, one egui mesh and wgpu directly: 100
    series lanes took 478, 129 and 13 ms a frame. They led to the GPU lane bodies (TL-95).
  - Where: `eventfull_benchmarks/src/gpu_lanes/` (`scene.rs`: the cases, `Kind::Dense`).
  - Tested: `gpu_lanes::tests::a_frame_draws_every_kind_of_lane`.
  - Refs: tpm `prj/P2555-eventfull/design/wgpu-rows.md` (numbers, llvmpipe, the recommendation).
- ✅ **TL-67 value-map-parse-per-call**
  - `ValueMap::new` parses the axis' bounds to `f64` once (`ValueMap::bounds`), so `ValueMap::across`, called per
    column and sample, parses nothing: 1 ns a call instead of 91 ns.
  - Where: `eventfull_view/src/series/scale.rs`.
  - Tested: `series::scale::tests::across_parses_no_bounds`.
- ✅ **TL-68 debug-overlay**
  - A switchable overlay over event and series lanes shows what the store did to draw them. It comes from the store's
    explain (CORE-94) and the lane's own layout, never a read of its own. Both orientations.
  - It draws chunk lines, piece changes stronger, and the cell or column grid. A strip names the level that answered
    each cell or column: items, sums of 16 or 128, item tree, entry; series level and node group. A strip and wash
    mark unread, lost and damaged stretches.
  - No overlay text covers the lane's data. The lane's facts (layout time, parses, bytes read, pieces, kept bytes, cold
    or warm; chunks, stretches, levels) make a one-line readout strip beside the lane. The chunk and bands under the
    pointer give a hover readout (items, bytes, ratio, codec, place). Lines too dense to draw and lists cut short are
    counted in the facts.
  - `OverlaySettings` (off by default; boundaries, levels, timings and damage switch alone) is saved with the layout as
    `Layout::overlay` and switched by command `view.debug_overlay`.
  - Where: `eventfull_view::overlay` (`layout`, `events`, `series`, `hover`); `eventfull_timeline::overlay` (`paint`,
    `readout_strip`, `paint_readout`); gallery element Debug overlay (`pages/overlay.rs`): frame 2's event lane at
    several zooms, frame 4's phase currents zoomed out and in.
  - Tested: `eventfull_view` `tests/it/overlay.rs` (the overlay changes no read count of the lane, cold and warm, three
    zooms), `tests/it/commands.rs` `the_debug_overlay_is_a_layout_setting`; `eventfull_gpu` `tests/it/overlay.rs`
    (snapshots `overlay_{h,v}_{light,dark}`, `off_draws_nothing_and_reads_nothing`); gallery `tests/it/overlay.rs`.
  - Refs: TL-65 (seen with it: frame 2's whole-run lane parses all 21 chunks cold).
- ✅ **TL-69 self-perf-tracks**
  - eventfull's own performance is recorded as ordinary tracks and shown under the app's lanes on the same axis, so a
    hitch lines up with what the data did (`eventfull_selfperf`).
  - Producer: `SelfPerf::attach(&mut RunWriter, &Settings, host)` declares its clock and five tracks in a run the app
    lends it, with the regular calls (CORE-101), and keeps only their handles. It creates no run, writes no file and
    does not ask what kind of run it was lent. `close` seals and gives the handles back; the app finishes the run.
  - `tracks()` names the track ids; `counts()` the flushes, points, hitches, cut points, refused frames and writes.
  - Input: one `Frame` a frame to `SelfPerf::frame`: the UI pass's ticks, layout time, cache and group sums bytes,
    items ingested, the slowest lane.
  - Tracks, sampled and held on a 1 ms grid: `selfperf.frame` (UI pass, interval, layout, the recorder's own time),
    `selfperf.store` (read and parse time, CORE-95), `selfperf.memory` (resident, caches, group sums),
    `selfperf.ingest` (items a second). `selfperf.hitch` events mark a pass over budget or a late frame, naming the
    slowest lane.
  - Clock: the host clock (`HOST`, key 0x4057, 1 GHz, a tick a nanosecond of `CLOCK_MONOTONIC`), read through the
    `Host` port. `SystemHost` serves an app, `ManualHost` tests, where the same frames give the same run bytes.
  - Bounds: warm frames allocate nothing. One call fills at most `Settings::frame_points_max` points, the rest counted
    as cut; frames out of order are counted and left out. A write the store refuses is counted and stops the recorder.
  - Off by default: `SelfPerf::off()`, no run lent, declares and counts nothing. The gallery's Self-performance switch
    makes a run in memory (CORE-98) bounded by the `self_perf_bound_mib` setting, 32 MiB by default, a new one each
    time it goes on. It shows what the run holds of the bound and what was dropped; the Live page follows its chain.
  - Where: `crates/eventfull_selfperf/src/` (`lib.rs`, `tracks.rs`, `host.rs`, `memory.rs`).
  - Tested: `eventfull_selfperf` `tests/it/record.rs`, the gallery's `tests/it/live.rs`; bench `eventfull_benchmarks
    selfperf`, numbers in its README.
  - Refs: tpm P2555#19nov-1515.
- ✅ **TL-70 point-columns-vanish**
  - An envelope column a point long always fills at least one pixel, so a flat stretch shows its band, not only its
    mean line.
  - ve_gpu's `Batch::columns` folds the columns of one pixel into one band column, at least a pixel high about its
    middle and reaching to the next.
  - Where: `eventfull_gpu/src/series.rs` (`envelope`); ve_gpu `batch/columns.rs` (`fold`).
  - Tested: `eventfull_gpu` snapshots `frame4_cursor_h_light`, `frame4_off_range_h_light`; ve_gpu
    `a_band_spans_the_mapped_values_in_whole_pixels`.
- ✅ **TL-72 cut-text-tooltips**
  - A text drawn shorter than it is shows its full form on hover. Painters fit texts with `cut::fit` and answer each
    cut text as a `Cut`; `cut::show` gives each a tooltip and gives its shown text to assistive technology.
  - Cut: a ruler head's clock name, a second clock's name and relation (`ruler::paint_clock_head`), a lane head's name,
    an event label the lane's edge cuts. Vertical heads are as wide as the ruler, so names there are cut. A ruler
    head's time is never cut (TL-47).
  - Where: `eventfull_timeline/src/cut.rs`, `ruler.rs`, `events.rs`.
  - Tested: gallery `tests/it/cut.rs` `every_cut_text_on_the_rulers_shows_its_full_form` (every ruler page).
- ✅ **TL-73 dead-ruler-switch**
  - Only `ruler::show_head` and `ruler::show_head_follow`, which take the style to set, draw the A B C switch;
    `paint_head` draws none. So an app cannot draw a switch that does nothing.
  - The gallery's lane pages keep the style their switch picks.
  - Tested: gallery `tests/it/cut.rs` `a_lane_page_switch_picks_the_ruler_style`.
- ✅ **TL-74 hatch-per-renderer**
  - A hatch covers whole pixels, so a GPU (RADV) and the CPU rasteriser draw it alike and event lane snapshots match on
    every PC.
  - `draw::hatch` draws ve_gpu's `Hatch`: lines at 45 degrees every 4 points, in bands of whole pixels a pixel wide for
    each point. Its phase comes from the whole glyph (`hatch_anchor`), so a glyph the lane's edge cuts keeps its hatch
    on a pan.
  - A hatched group's own lines rise (`Slant::Rising`); unknown (unread, past the read bound) falls across them
    (`Slant::Falling`).
  - Where: `eventfull_gpu/src/draw.rs`; ve_gpu `Batch::hatch`.
  - Tested: `eventfull_gpu` `draw::tests::a_hatch_anchor_moves_with_its_glyph`; the event lane snapshots of
    `eventfull_gpu/tests/snapshots`.
- ✅ **TL-75 snapshots-per-host**
  - Snapshot tests render on a CPU rasteriser only, so they pass alike on every PC. A GPU (RADV) rounds blending and
    edge coverage otherwise: `frame4_series_h_light`, `_h_dark` and `frame2_unread_flags_h_dark`, `_v_dark` differed.
  - `eventfull_headless::cpu_harness` and `gpu_harness` take llvmpipe first, else another CPU adapter such as
    lavapipe, and fail without one. llvmpipe and lavapipe draw every snapshot alike.
  - `.config/nextest.toml` sets `LIBGL_ALWAYS_SOFTWARE=1` for the rendering crates' tests alone: `eventfull_timeline`,
    `eventfull_gpu`, `eventfull_gallery`, `eventfull_book_shots`, `eventfull_scenarios_ui`.
  - Where: `crates/eventfull_headless/src/lib.rs`.
- ✅ **TL-76 overlay-styles**
  - The debug overlay (TL-68) has three styles, `OverlayStyle` in `OverlaySettings`: facts, layout and memory. Saved
    with the layout, set by command `view.debug_overlay_style`. The facts stay in the readout in every style.
  - Layout, chunk band: under the lane on its time axis, a box per chunk, or per chunks starting in one point merged
    and counted, with the pieces over it. A box is filled by its mean bytes over the track's largest chunk, so its
    height does not move with pan and zoom. RAM, disk and damaged are filled, unread outlined.
  - Layout, pyramid band: a lane per summary level, coarsest on top; tree levels with one block in view fold into one
    lane. A box per block is filled by the share held, merged boxes dotted, a bar when read this frame. The level that
    answered is marked and two lanes thick.
  - Memory: the running total of bytes held along the lane, against a fixed scale of the track's held bytes.
  - Names and scales sit in the lane's head, the legend in the readout strip; hovering a box gives its numbers. Each
    part switches alone (`chunks`, `pieces`, `pyramid`, `memory`).
  - Built from the explain (CORE-96) at a column a point and the lane's own reads (`EventLane::read`, series read
    stamps), never a read of its own. Boxes sit on whole points; a block the lane cannot place is counted in its
    caption. Both orientations.
  - Where: `eventfull_view::overlay::LaneBands` (`overlay/lane.rs`); `eventfull_timeline::overlay` (`split_lane`,
    `paint_lane`, `paint_lane_head`, `lane_hover`), sizes `Sizes::overlay_*_px`, colour `Colors::held`. Gallery element
    Debug overlay: style and part switches, bands under each lane.
  - Tested: `eventfull_view` `tests/it/overlay_styles.rs` (exact boxes, levels, states, memory against the reads'
    counters; a run of 1 200 000 frames covered whole with merged boxes counted; the answering tree level on its own
    lane; fill stable across zooms; no read in any style; a one point pan moves the bands one point),
    `tests/it/commands.rs` `the_debug_overlay_style_is_a_layout_setting`; `eventfull_gpu` `tests/it/overlay.rs`
    (snapshots `overlay_{layout,memory}_{h,v}_{light,dark}` with the long run,
    `lane_hover_reads_the_box_under_the_pointer`); gallery `tests/it/overlay.rs`
    `the_styles_switch_and_the_bands_follow_pans_and_zooms`.
- ✅ **TL-77 ruler-head-cuts**
  - A ruler head cuts a text only where it is wider than the cell (`HeadPlan` in `ruler.rs`: one room and one font for
    the cut and the painter). A clock name that does not fit beside the switch sends the switch to the foot.
  - `ruler::head_need` is the head's least length along the axis for its texts: its name, the head's time (TL-47) and
    the longest prefix the clock's labels leave out. Past the head's time it does not change on a pan or zoom.
  - The gallery's heads grow to it (`panel::HeadFit`): 140 to 320 pt across (200 on the ruler page), 40 (64) to 120 pt
    down. A vertical head is as wide as its ruler and cuts what is wider.
  - Captions are clipped to their cell, so a wrapped one never covers a head's hover.
  - Tested: gallery `tests/it/cut.rs` `no_ruler_head_cuts_a_text_that_fits` (every ruler page, style, size,
    orientation, window and zoom).
- ✅ **TL-78 dropped-stretch-lanes**
  - Event and series lanes over a run kept in memory mark what its bound dropped (CORE-98). `EventLane::dropped` and
    `SeriesLane::dropped` are a `DroppedMark`: from the axis' start to the start of the last item dropped
    (`Dropped::last_tick_dropped`), with the number of items dropped.
  - Its end is open, as that item may run past its start: the stripe fades out over its last `DROPPED_OPEN_END_PX` (8)
    points, unhatched. Time the run still holds is never marked, also for a track whose items were all dropped.
  - It is drawn hatched on the stripe colour across the lane, named "N dropped" where the text fits, never as empty or
    zero.
  - The marks come from `ChainReader::dropped` and `EventReads::dropped`, so any lane over any memory run shows them;
    the gallery's Live page uses them.
  - Where: `eventfull_view/src/dropped.rs`; `eventfull_gpu/src/events.rs` (`dropped`); `eventfull_timeline`
    `events::dropped_text`.
  - Tested: `eventfull_view` `tests/it/dropped.rs`, `eventfull_gpu` `tests/it/dropped.rs` (pixels; a quiet track wholly
    dropped), on `eventfull_samples` `LiveSeries::in_memory` and `second_without_events`.
- ✅ **TL-79 book-shots**
  - The ww_tape book's data figures are eventfull screenshots, so they never drift from how eventfull looks
    (`eventfull_book_shots`).
  - example_drive records the drive's hour at full rate; `ChainReader::from_bytes` reads its pieces as ww_tape wrote
    them. Each shot stacks panels of a compact ruler over the `mode`, `can0` and `phase_a` lanes, drawn by the
    timeline's painters and `eventfull_gpu`. Shots are 880 points wide at two pixels a point, in the light and the
    dark theme.
  - Shots: `drive-hour`, `fault` (40 ms and 6 ms up to minute 52) and `summary-zoom` (the hour, the second before the
    trip, 4 ms at the peak). `rf-minute` draws the RF capture's `iq` at 1/100 of its rate (`rf.rs`), I and Q apart
    (TL-82): the minute, 200 ms and 3 ms around the burst at 7.3 s. Windows leave each label room to show whole.
  - They render on the CPU rasteriser (`eventfull_headless::gpu_harness`) as lossless PNG at best compression.
    `just book-shots` writes them and `shots/manifest.toml` (the ww_tape commit of Cargo.lock) to
    `crates/eventfull_book_shots/shots/`; ww_tape's book copies them.
  - Tested: `tests/it/shots.rs`: each shot renders twice to equal bytes, under 400 KB, and within 60 pixels of the
    committed shot; the manifest names the ww_tape commit built.
  - Open: the log and temp lanes (CORE-109, TL-39), autorange on a log axis (TL-45), damage once lanes show lost data
    (TL-81).
- ✅ **TL-80 flags-unread-without-flags**
  - A group read from chunk directory entries alone, on a track whose definition has no flags, has its flags known, so
    it is neither hatched nor labelled "flags unread". Such tapes come from a writer that keeps no item tree, as
    example_drive's `can0`.
  - `Segment::Entries` carries `flags`: 0 where the definition has none, None only where the track carries flags
    (`EventReads::with_flags`).
  - Where: `eventfull_store/src/read/segments.rs`.
  - Tested: `eventfull_store` `tests/it/segments.rs` `entries_of_a_track_without_flags_have_them_known`.
- 📋 **TL-81 lost-data-in-lanes**
  - Event and series lanes mark stretches whose chunks are lost or damaged, as a reader sees a damaged tape (ww_tape's
    damage page: a flipped bit loses a second of `phase_a`).
  - Open: only the debug overlay (TL-68) shows lost and damaged washes. The book's damage shot waits for it (TL-79).
- ✅ **TL-82 complex-series-lanes**
  - A series lane draws a complex element (`ComplexI16`, `ComplexF32`) as two values per channel, I and Q, in lanes of
    their own by default (`Channels::Auto`), named `I` and `Q`.
  - Zoomed out it draws from the per-component minimum, maximum and sum the summaries keep, zoomed in from the samples.
    `SeriesTrack::channels` counts the values.
  - Where: `eventfull_view/src/series/read.rs` (`node_values`), `series/mod.rs`.
  - Tested: `eventfull_view` `tests/it/complex.rs`.
- ✅ **TL-83 band-column-moire**
  - An envelope's band covers every pixel once at any scale. So it shows no stripes where the store's columns lie 0.5
    to 1 point apart; partial-alpha columns overlapping in turn drew light stripes every 13 to 26 points.
  - ve_gpu's `Batch::columns` folds the columns in one pixel into one band column of whole pixels, each reaching to
    the next one's pixel.
  - Where: `eventfull_gpu/src/series.rs` (`envelope`); ve_gpu `batch/columns.rs` (`fold`).
  - Tested: ve_gpu `a_band_spans_the_mapped_values_in_whole_pixels`; `eventfull_gpu` snapshots
    `frame4_cursor_h_light_2x`, `frame4_series_v_dark_2x`.
- ✅ **TL-84 envelope-edge-lines**
  - An envelope's band has its extremes drawn as lines, 1 point wide at 0.8 of the channel's colour (`EDGE_PX`,
    `EDGE_ALPHA`). A short burst one column wide stands out of the band as a spike, not a faint hairline (the book's
    `rf-minute` shot: five 2 ms bursts in a minute).
  - Where: `eventfull_gpu/src/series.rs` (`envelope`, ve_gpu `ColumnStyle::edge`).
  - Tested: ve_gpu `edges_and_mean_follow_the_columns`; book shot `rf-minute`.
- 🚧 **TL-85 window-arrangement**
  - The window's parts with time across (frame 1) or down (frame v01), one arrangement for both orientations.
  - Layout: `eventfull_view::arrange::arrange` places the window's parts in screen points from its top left (`Area`).
    The parts: the overview strip and its head cell, the ruler and its head, the marker column (marker lane across),
    lane heads, lane bodies and the readout bar.
  - Across: the header column (232, 170 or 128 points by width) left of the rows. Down: the ruler (160, 150 or 76
    points by style) and the marker column sit on the left, the overview down the right edge. The head band sits over
    the columns: group tier 22, track tier 54, or 66 over a lane with a value axis.
  - Slots: every lane, group lane and clock comb in order across (`Slot`), scrolled across and held to the content
    (`Scroll`), with the counts past either edge for the "+N lanes" chips. Across, every group has its row. Down, the
    outermost groups sit on the group tier over their columns and a folded group is a 30 point column. A lane group on
    a clock without a map starts with its comb (TL-23). Lanes of default size grow to fill the window across, at most
    `GROW_MAX` (4) times (TL-147).
  - Settings in `Layout::arrangement` (`WindowSettings`): orientation (S1, `Orientation` a wire type), the overview
    down the side or on top (S11), the marker column by width, names or numbers (S12). The narrow ruler (S3,
    `NarrowRuler`) is the app's: compact under 900 points when set.
  - Input: `Arrangement::hit` names the part, slot or group head under a point. `arrange::wheel` maps the wheel to the
    lanes across or to time, its axes turned with the window (TL-119). `arrange::readout` gives the readout bar's
    fields (cursor, selection, its extent and rate, the host's own), dropped by priority to the bar's length. The
    view's width is the width button at its right end (TL-139).
  - Painter: `eventfull_timeline::window::show` paints the chrome over an arrangement and takes the frame's input.
    The overview's head cell holds the name and the orientation switch (TL-146); the ruler has its A B C head. Then
    the marker column, group and lane heads, cursor and selection across the lanes, and the overview strip with the
    window's box. Last the readout bar, the "+N lanes" chips and the scroll bar.
  - Lanes come from the host through `LaneContent` (`head`, `bodies`, `body`, `overview`), so packet lanes (E14) and
    list mode (E16) fill the same slots. Sizes come from the theme (`window::sizes`).
  - Gallery: page Window (group Assembly) shows frame v01's window over the CAN and phase samples, turned by its
    overview head's switch or the gallery's, with switches for S3, S11 and S12.
  - Tested: `eventfull_view` `tests/it/arrange.rs`; `eventfull_timeline` `tests/ui/window.rs`; `eventfull_gallery`
    `tests/it/window.rs`; `eventfull_gpu` `tests/it/window.rs`, snapshots `v01_window_{wide,narrow}_{light,dark}` and
    `frame1_window_wide_{light,dark}` with event and series lanes.
  - Open (E7): the readout's item counts and selected item. The marker lane's content: a click places a marker, a
    drag moves it; until then the lane takes no room without a marker (TL-146). The overview's content (TL-51). Inner
    open groups' heads with time down (TL-86).
  - Refs: tpm P2555#18nov-1722, element E13 and the arrangement part of E7.
- 📋 **TL-86 vertical-inner-group-heads**
  - With time down, an open group inside another has a head of its own, as stacked tiers or a prefix in the track
    tier.
  - Open: today its columns sit under the outer group's tier (`eventfull_view/src/arrange/place.rs`). Nested group
    heads come with nested lanes and path groups (E8).
- ✅ **TL-87 lane-layout-allocs**
  - A warm frame's lane layout and its store reads allocate nothing, at every zoom and in both orientations.
  - Store: a chain reader keeps the chunks its reads parse in a `ChunkCache`, keyed by run, chain, files, piece and
    offset. So the readers of one run share one parsed copy, a decoder's and the UI's. Readers a store opens use the
    store's cache (`StoreOptions::chunk_cache_bytes`). A hit allocates nothing (`read/kept.rs`).
  - The process' cache (`ChunkCache::process`) serves `RunReader::open`, readers of a run kept in memory, and readers
    of pieces of no known run under a place of their own. Its budget is `CHUNK_CACHE_BYTES_DEFAULT` (64 MiB) until
    `set_budget`. A limit drops only the cache's copies, never a run's data.
  - `EventReads` keeps no parsed chunks or budget of its own: its chunks go to its reader's `ChunkCache`, whose least
    recently used go first past its budget. Residency's RAM is what the cache keeps; `EventReads::without_cache` reads
    with none.
  - A verify and a strict check read the backing and keep nothing. Pieces given as bytes (`PieceBytes`) are parsed in
    place, not copied. `ChainReader::visit_samples` decodes each chunk's part into the caller's buffer.
  - `eventfull_view::Texts` holds a lane's texts in one buffer kept across frames.
  - Series lane: `series::layout_into` refills a kept `SeriesLane`. Columns, points and ticks are flat lists named by
    ranges, texts in its `Texts`, the layout's buffers in a private scratch. The store reads into kept values
    (`series_columns_into`, `series_visit_into`).
  - The store's grid stays the largest power of two at or under a point's samples, from sample 0. The layout folds the
    grid's neighbouring columns whose middles fall in one point into one (`read::Columns`): min of mins, max of maxes,
    the mean of all their samples. Column sums are taken in stored steps and scaled once per scale, so a pan by whole
    points moves no column and no mean.
  - Event lane: `events::layout_into` lays a lane out again into the `EventLane` it keeps, its room kept: bars and texts
    in lane-owned buffers (`EventLane::bins`, `EventLane::text`). The decoder writes into `Texts`; the store's segment
    walk and scans hold their buffers in place.
  - Where: `eventfull_store/src/live.rs` (`ChunkCache`), `read/kept.rs`; `eventfull_view/src/texts.rs`, `series/`,
    `events/`.
  - Tested: `eventfull_view` `tests/it/event_allocs.rs`, `tests/it/series_allocs.rs`; benches `event-lane` (120 M
    events), `series-lane` (10 h of 3 channels at 48 kHz).
  - Open: a run kept in memory copies a chunk's block once per parse until ww_tape freezes closed pieces
    (`TODO(TL-87)` in `eventfull_store/src/sources.rs`, P2646#23nov-1608).
  - Refs: tpm P2555#23nov-2000; TL-88 (what egui's painting still allocates).
- 📋 **TL-89 summary-blocks-in-cache**
  - Decoded series summary blocks are kept in the store's `ChunkCache` too, one budget for every decoded block.
  - Open: they are kept per chain reader, up to `SERIES_BLOCKS_KEPT` (32 MiB) each, outside the `ChunkCache`
    (`SeriesBlocks` in `eventfull_store/src/read/series_summaries.rs`). So the RAM of many runs read at once grows by
    32 MiB a chain reader, while parsed chunks share one budget.
  - Refs: tpm P2555#24nov-1211.
- ✅ **TL-90 decoders-by-item-type**
  - What a lane shows of an item comes from a decoder registered for its type (`eventfull_view::decode`).
  - `Decoders` keys decoders by `ItemType`: the crate and the type path a track's `TypeRef` names, not its bundle's
    ApiHash. So a store an older build wrote, whose tracks name an older bundle, decodes too (by wire_weaver's
    evolution rules).
  - An app's `Decoder` gives an item's labels longest first (`labels`), its colour category from the payload (TL-40),
    its tooltip lines, and whether its items read as packets.
  - No decoder: the type's fields by name, decoded by `ww_self`'s dynamic decoder (W1). The bundle is the one the run
    carries (`Decoders::for_track_in`), else one given to `Decoders::add_bundle` with the track's hash, else the newest
    given of the type's crate. Else UTF-8 text, else hex.
  - `LaneDecoder` reads payloads in place by ordinal: `look` for `EventLaneInput`, `category`, and `tooltip` over an
    item or a group's first `TOOLTIP_ITEMS_MAX` (16) items. `Send + Sync`; a warm call allocates nothing, except the
    fields fallback, which builds a value tree per call.
  - Where: `eventfull_view/src/decode/` (`mod.rs`, `lane.rs`, `fields.rs`, `fallback.rs`; `media.rs` for packet
    tracks' items).
  - Tested: `eventfull_view` `tests/it/decode.rs`, `src/decode/tests.rs`.
  - Open: the store keeps a run's bundle hashes, not their bytes, so the host passes the bundles it knows (TL-93).
  - Refs: tpm P2555#14nov-2105d.
- ✅ **TL-91 view-bin-cache**
  - The view cache of bins of an events track, part 2 of the rendering design: `eventfull_view::events::BinCache`.
  - Bins of count, flags OR, first and last start, latest end and ordinals, on a global grid of the view's clock. Level
    `shift` has bins of `2^shift` ticks, levels a factor of two apart; a frame takes the level of 2 to 4 bins a point
    (`level_shift`). Kept sparse in tiles of `TILE_BINS` (256) bins, built only for what a frame asks.
  - A tile is built from the nearest finer level kept (joined, the parts it lacks from the store), else from the store.
    Items are walked under `WALK_BELOW_ITEMS_PER_BIN` (8192) a bin (`with_walk_below`), else a lower bound and
    `EventReads::node` per bin holding items, which still decodes the bin's two end leaf blocks. Every bin is exact
    whatever built it.
  - Tiles unused past the timeout (`TIMEOUT_DEFAULT`, 10 s) go at `set_now` (time from the host); at most `TILES_MAX`
    (4096) are kept, the request being served never cut. New items drop the tiles reaching past the last sealed item's
    start (`EventReads::open_first`), dropped first items the tiles holding them. Another track or clock, or `clear`,
    empties the cache.
  - `events::layout_into(reads, input, Some(&mut cache), lane)` reads a window of at least `BINS_FROM_ITEMS_PER_PX` (4)
    items a point from the bins, within `BINS_REACH_PX` (512) points past each edge. Sparser windows, and any store
    error, read the store's segments.
  - A frame keeps the level of 2 to 4 bins a point and reads the level of 1 to 2, joined from it and kept too.
    Neighbouring bins without errors join in one histogram bar and one cell, as the merge would join them. A warm frame
    over kept bins allocates nothing.
  - On `eventfull_benchmarks view-bins` (build-1 at load 18, 24 Nov 2026): 100 lanes of 2000 points over a 10 M event
    track at full zoom-out, labels on, one thread. A warm frame takes 11.2 ms median, within 16.7 ms, allocating
    nothing; from the store's segments 43 ms. A pan by a tenth of the window builds no tile, 15 ms.
  - Where: `eventfull_view/src/events/bins.rs`, `events/labels.rs` (each text measured once).
  - Tested: `eventfull_view` `tests/it/bins.rs` against a naive model of counts, flags and extents per bin, for every
    source; pan reuse, timeout, growth of a live run, a lane from bins against one from the store. Bench `view-bins`.
  - Refs: tpm P2555 `time-storage.md`, E7 widget-on-store; TL-94 (the first build).
- ✅ **TL-92 widget-on-store**
  - `eventfull_timeline::widget::Timeline` draws a store in the window (TL-85): it keeps the track catalogue
    (CORE-111) and lays out the visible lanes on a worker thread, two draw lists taking turns, while a frame draws the
    last one finished.
  - Lanes are rebuilt only when the catalogue's version or the layout moves; the scroll keeps the first lane in view
    by its track. A warm pan allocates nothing on the worker. The first frame's bin build runs under a budget per list
    (TL-94).
  - Lane bodies go to a `SurfaceProvider` (`surface.rs`; on the GPU, TL-95); texts over them stay on egui's painter.
    The worker measures labels from its own glyph widths, never waiting on egui's context lock (`widget/glyphs.rs`).
  - Items are decoded by `Timeline::set_decoders` (TL-90): labels through the lane's `look`, a lone item's colour
    category, tooltip lines; each track's decoder is chosen once per epoch. Event lanes read from a `BinCache` per
    track kept on the worker across epochs (TL-91).
  - Hover: the nearest mark within `HOVER_REACH_PX` (3 points) lists its first `TOOLTIP_ITEMS_MAX` (16) items in a
    tooltip, read on the worker. The hovered mark is its lane's focus (`Surface::focus`): the provider veils the lane
    outside it, and its other labels fade (`surface::dimmed`).
  - A lane group on a clock without a map to the view's (TL-23) is laid out on its own axis: the view's span and its
    offset from the run's start (`Frame::run`), counted from the group's first item (`widget/worker.rs`, `own_axes`).
    Its comb row draws that clock's own time (`ruler::own_comb`); its head names the clock.
  - A series of a run being written is read from the run's files as far as they hold them and followed in place at
    each change (`widget/reads.rs`, CORE-113). A track whose chain changed takes its new samples; one whose chain was
    read again whole is opened again.
  - Input is the window's (TL-119): drag scrubs the cursor, middle-drag pans, right-drag zooms, double-click fits the
    run.
  - Measured (`eventfull_benchmarks widget`, gpd-omarchy, load 2.3, 24 Nov 2026), p95 of a pan frame, UI and worker:
    a 10 M event track 0.24 and 0.08 ms; a 10 h series, 3 channels at 48 kHz, 0.27 and 0.62 ms; 100 tracks of 100 k
    events, all visible, 2.70 and 5.12 ms.
  - Measured first builds: 10 M events 113 ms over 22 frames, 100 tracks 1.29 s over 35 frames, the series' first
    list 2.68 s (TL-98). UI frames allocate 1.3k to 8.9k a frame (egui's tessellation); the worker's warm list
    allocates nothing.
  - Where: `eventfull_timeline/src/widget/` (`mod.rs`, `worker.rs`, `reads.rs`, `glyphs.rs`).
  - Tested: `eventfull_timeline` `tests/ui/widget.rs`; bench `eventfull_benchmarks widget`.
- 📋 **TL-93 bundles-from-the-run**
  - `ChainReader` gives the bytes of a run's `Describe::Bundle` records by hash, so `Decoders` reads the types of any
    run, not only those whose bundle the host has (TL-90).
  - Open: `Described` keeps only the bundles' hashes (`Described::bundles`), and no reader hands their bytes to
    `Decoders::for_track_in`.
- ✅ **TL-94 bins-first-build**
  - A `BinCache` takes a build budget (`set_budget`), in items walked and bins searched at `SEARCH_BIN_COST`. So a
    lane's first frame over a 10 M event track does not wait for bins built from every item, about 190 ms a lane.
  - A tile is built whole once started, and none is started past the budget. A lane whose tiles are not all built draws
    the store's segments and says `EventLane::bins_pending`.
  - The widget's worker shares one budget over a list's lanes (`TimelineOptions::bin_build_cost`,
    `BIN_BUILD_COST_PER_LIST`, 200 000) and lays the request out again while a lane is pending; `settled` waits for it.
  - Where: `eventfull_view/src/events/bins.rs`; `eventfull_timeline/src/widget/worker.rs`.
  - Tested: `eventfull_view` `tests/it/bins.rs` `a_budget_spreads_the_first_build_over_layouts`; `eventfull_timeline`
    `tests/ui/widget.rs` `a_small_bin_budget_builds_over_several_lists`.
- ✅ **TL-95 gpu-lane-bodies**
  - Lane bodies are drawn on the GPU only, through wgpu: `eventfull_gpu::GpuLanes`, the `SurfaceProvider` on
    vhrd_egui's `ve_gpu::Batch`, one batch a provider frame and one paint callback.
  - An event lane's glyphs are rects, segments, diamonds, hatches and a gradient for a dropped stretch's open end
    (`events.rs`). A series lane's envelopes are range columns mapped to points on the CPU, so a log axis draws as a
    linear one does; traces and dashed lines are segments, rings rounded rects (`series.rs`).
  - Texts stay with `eventfull_timeline`'s egui painters (`events::paint_texts`, `series::paint_over`), drawn after the
    bodies. `surface::paint_lane` draws a lane on its own (gallery, book shots).
  - Without a wgpu render state (eframe's glow) `GpuLanes::new` refuses with `NoWgpu`, and the gallery says so. A warm
    frame allocates nothing in the provider.
  - Where: `crates/eventfull_gpu/src/` (`lib.rs`, `events.rs`, `series.rs`, `packets.rs`, `draw.rs`).
  - Tested: `eventfull_gpu` `tests/it/allocs.rs`; lane-body snapshots on llvmpipe through
    `eventfull_headless::gpu_harness`. Against the egui pictures: frame 2 within tolerance, frame 1 within 0.6 % of
    pixels past 8 levels, frame 4 up to 2.3 % at 1x and 3.9 % at 2x, nearly all the 2 point rings on samples.
  - Refs: P2555#23nov-2029.
- ✅ **TL-96 envelope-edges-hairline**
  - An envelope's edges are a stroke of `EDGE_PX` (1 point) at any scale, drawn as egui draws a line, through ve_gpu's
    column edges of a width; before, they were a one-pixel hairline, half as thick at 2 pixels a point.
  - Where: `crates/eventfull_gpu/src/series.rs`.
  - Tested: snapshots `*_2x` and the book shots.
  - Refs: vhrd_egui GPU-7.
- ✅ **TL-97 overlay-lane-painting**
  - `Timeline` draws an overlay lane's layers (TRK-18) in its one rect. Each layer is a `Surface` of its own with its
    `surface::Layer`, more instances in the same paint callback; only the host draws the zero lines and the cursor's
    line.
  - A lane with a series draws every track over the whole lane: series as channels in colours past the layers under
    them, on the union range of their value type (`Extents::merge`). A second type gets its own range with its scale at
    the lane's far edge; event tracks draw as bands (`eventfull_gpu` `events::bands`).
  - Event tracks alone get a row each, never interleaved.
  - The head lists a chip per track with its value at the cursor (a series' first two channels, an event track's items
    there). A click makes a chip's track the one hover reads (`Timeline::active_layer`, `set_active_layer`). Cursor
    values of series layers stack under each other's. A warm pan allocates nothing on the worker.
  - Where: `eventfull_timeline/src/widget/layers.rs`.
  - Tested: `eventfull_timeline` `tests/ui/widget.rs` (rows, bands, shared and own ranges, chips, warm pan),
    `eventfull_gpu` `lib.rs` (bands, zero line).
  - Open: layers pinned to another run (TRK-19).
  - Refs: LP-6 of P2555 lane placement.
- 🚧 **TL-98 series-first-list**
  - The widget's first draw list over a 10 h series (3 i16 channels at 48 kHz) at full zoom-out
    (`eventfull_benchmarks widget`, `CASE=series`); the lane stays empty until it is done.
  - Summary blocks hold up to `RunOptions::summary_block_bytes` (`SUMMARY_BLOCK_BYTES_DEFAULT`, 64 KiB;
    `eventfull_store/src/write.rs`): 11 286 index entries an hour of samples, where 2 KiB blocks made 360 035.
  - A closed run's definitions are kept with the store's opened runs (`parts.rs`, `RunIndex::described`), two chain
    opens a list. 10 h on gpd-omarchy: first list 2.68 s, pan worker p95 1.16 ms.
  - Open: 88% of what is left (4 h, build-1) is `ChainReader::series_timeline` reading every chunk's head for its grid,
    one read a chunk (10 000 at 10 h). Index entries carry no grid or scale. Waits for ww_tape to mark in an index
    entry where a grid starts; then the timeline comes from the index at open.
  - Refs: tpm P2646#24nov-1210.
- ✅ **TL-99 packet-rows**
  - With time down, an events track's items draw as packet rows, and a selected row opens an inspector card (element
    E14, frame v02).
  - Decoding: `Decoder::packet` fills a kept `decode::Packet`: direction, id, length, name or note, fields with unit,
    bit range and raw value, and the data range shown raw. `Decoder::packets` says a track's items read as packets.
    Without one, the fields fallback gives the type's name and its top-level fields; text and hex give the length, the
    text and the bytes.
  - Layout: `eventfull_view::packets::layout_into` reads, merges and bins as an event lane does. The row rule merges
    starts under `ROW_PX` (16 points) apart, counted from each start (S8, `RowRule::Line`); the glyph rule
    (`RowRule::Glyph`) leaves a crowded row without texts.
  - A row: tick, Δ, direction, id, length, decoded line cut to its room, raw bytes (8, then `… +N B`). Parts drop by
    width: raw under `RAW_FROM_PX` (520), fields under 240, Δ under 200, length under 160.
  - A group: band, bracket, a density bar per 2 points, count, ids with counts read from its first 32 items, warnings,
    `over` its length when tall; items on one tick say so. Errors are rows and groups of their own on top; a normal row
    under one shows no texts. A warm layout allocates nothing.
  - Card: under the selected row, over the rows below (S9's default); over the row at the lane's foot. Header with the
    exact time, a line per field (name, value, unit, bits, raw), the bit diagram of up to 16 data bytes coloured by
    field with each byte's hex, else hex lines of 16 bytes with offsets.
  - Settings: `LaneDef::look` (auto: packets with time down where the decoder gives them; glyphs; packets) and
    `LaneDef::rows` (S8).
  - Drawing: bodies on the GPU (`surface::Body::Packets`, `eventfull_gpu/src/packets.rs`), texts and the card on egui's
    painter (`eventfull_timeline/src/packets.rs`). The widget gives a packet lane a 384 point column
    (`PACKET_COLUMN_PX`); a click selects a row, a second click lets go (`Timeline::selected`); hover reads the row.
  - Gallery page "Packet rows" (`pages/packets.rs`); the samples' CAN decoders are in `eventfull_sample_decoders`.
  - Measured (`eventfull_benchmarks widget`, 10 M frame CAN track, a 384 x 960 point column): worker p95 0.23 ms at
    full zoom-out, 0.27 ms in a 10 s window, 0.32 ms in a 5 ms one, against 2 ms; UI p95 0.21 ms.
  - Where: `eventfull_view/src/packets/`, `eventfull_view/src/decode/packet.rs`.
  - Tested: `eventfull_view` `tests/it/packets.rs`, `eventfull_gpu` `tests/it/packets.rs` (snapshots `v02_zooms_*`,
    `v02_card_*`), `eventfull_timeline` `tests/ui/widget.rs` (rows, selection, warm pan without allocations),
    `eventfull_gallery` `tests/it/packets.rs`; bench `eventfull_benchmarks widget`.
  - Open: the focus veil is not drawn on packet lanes (`eventfull_gpu` `packets::draw` takes no focus). S9's
    time-stretched inspector is TL-100.
  - Refs: tpm P2555#18nov-1722b.
- 📋 **TL-100 time-stretched-inspector**
  - S9's alternative card for a selected packet row: the time axis stretched open under the row, so the card takes
    room in time instead of lying over the rows below.
  - Refs: TL-99.
- ✅ **TL-101 media-contracts**
  - The decoders' contracts, so a crate that decodes or shows pictures needs neither the store nor the view. no_std,
    pure Rust, builds for wasm32. Ticks count the source's media clock, 1 ns.
  - `eventfull_picture`: `Picture`, `PixelFormat` (I420, NV12, `Gray`, `Rgb`, `Rgba`), `Matrix` (BT.601, BT.709,
    BT.2020), `FrameRef`, `FrameIndex`, `FixedRate`. `VideoRead` gives frames of a span, every frame or per slot of a
    `FrameRate`, in the source's planes or scaled; `frame_at` is the frame-exact seek. `VideoInfo`, `HwDecode`.
  - `eventfull_sound`: `Sound` (interleaved f32, checked), `SoundShape`, `AudioInfo`. `SoundRead` streams a span's
    sound resampled to a shape (`SoundStream`) and reads samples by index at the stream's own rate, silent outside the
    sound.
  - Where: `crates/eventfull_picture/src/` (`picture.rs`, `index.rs`, `read.rs`), `crates/eventfull_sound/src/`
    (`sound.rs`, `read.rs`).
  - Tested: `eventfull_picture` `tests/it/` (a `VideoRead` over generated frames), `eventfull_sound` `tests/it/` (a
    `SoundRead` over a ramp), `eventfull_gpu` `tests/it/pictures.rs`.
  - Refs: decoders plan piece 1, P2555#30nov-2129.
- ✅ **TL-102 ffmpeg-reader**
  - `eventfull_ffmpeg`, the one crate linking FFmpeg (`ffmpeg-next`, system libraries), behind the media contracts. No
    `ffmpeg-next` type in its API.
  - `VideoReader` implements `VideoRead`: a seek to the keyframe before a span, stepping back further where the index
    points past it. A read from the start of an MPEG-TS or MPEG-PS file seeks to its first byte; a seek past the last
    keyframe that decodes nothing steps back again.
  - Frames: every one or one per slot of a rate; the decoder's I420 or NV12, or scaled to I420, NV12, gray, RGB or RGBA
    through the filter graph with each frame's matrix and range. Lent without a copy (`Frames::next_frame`) or as
    pictures, one `Arc` per frame.
  - Hardware decode on VA-API or CUDA (`hw.rs`) with a fallback, also where the device fails as it starts; frames
    copied to memory. `devices()` lists a device only where it decodes a probe clip (TL-110).
  - `SoundReader` implements `SoundRead`: resampled with a pre-roll, silence over gaps and outside the sound.
    `probe()`, `runtime()`; feature `synth`, a synthetic recording for tests and benches.
  - Where: `crates/eventfull_ffmpeg/src/` (`source.rs`, `video/`, `sound/`, `hw.rs`).
  - Tested: `eventfull_ffmpeg` `tests/it/` (`read.rs`, `contracts.rs`: frame-exact seek by stamped index, rates,
    scaling, the tone's phase over any span, a jump, VA-API against the CPU). Bench `eventfull_benchmarks media-read`
    (1080p60 H.264, per device).
  - Open: decode on Windows is TL-103.
  - Refs: decoders plan piece 2, P2555#30nov-2129b; writers TL-105, frame index TL-109.
- 📋 **TL-103 windows-decode**
  - Hardware decode on Windows: D3D11VA in `eventfull_ffmpeg`'s `hw.rs` (NVDEC through CUDA as on Linux), a
    cross-build check with a pinned prebuilt FFmpeg, a run on a Windows PC.
  - `HwDecode::D3d11va` opens no device until then (`TODO(TL-103)` in `hw.rs`).
  - Refs: decoders plan piece 9.
- 🚧 **TL-104 media-player**
  - `eventfull_player`, pure Rust, generic over `VideoRead` and `SoundRead`: a picture reader, a sound reader and a
    thumbnail reader on threads, bounded queues ahead of the playhead (`PlayerSettings`, each limit a named
    constant).
  - The clock: the sound the device heard, from its own record (`AudioOut::heard`, TL-118). Else the wall clock times
    the speed: muted, no sound, a lost device, a speed other than 1.
  - Seek and scrub by generation. A scrub while paused shows a stand-in at once (`OnScreen::stand_in`): the fast
    video's picture where it covers the tick, else the keyframe before it.
  - The exact frame decodes once the playhead stood still `scrub_settle_ms` (120 ms) on the wall clock, so a drag
    decodes only stand-ins and the frame where it stops. `Player::settles_in` tells the host when to repaint; the frame
    view swaps a stand-in for the frame's own picture (`FrameSource::full_picture`).
  - The J/K/L ladder: muted above 1, keyframes only above `FAST_ABOVE` (a fast video there: TL-129), reverse by group
    of pictures.
  - `PlayerFrames` is the `FrameSource` (frame on screen, thumbnails); `Player::drive` puts the view's playhead
    (`PlaySource::Host`). A variable-rate source plays on TL-109's scanned index; the extent and the readers follow an
    index that grows.
  - Where: `crates/eventfull_player/src/` (`player.rs`, `readers.rs`, `audio.rs`, `frames.rs`, `settings.rs`,
    `fake.rs`).
  - Tested: `eventfull_player` `tests/it/` (`play.rs`, `synth.rs`, `fast.rs`; generated sources and `FakeAudioOut` on
    a manual clock). The picture stays within one frame of the sound heard through play, pause, seek, scrub, every
    speed, mute, a lost device and the end; no thread outlives the player; FFmpeg's synthetic recording plays
    frame-exact by stamp.
  - Open: reverse and fast play measured on a real recording.
  - Refs: decoders plan piece 6, P2555#30nov-2130c; real device TL-106, gallery media page TL-107, TL-122.
- ✅ **TL-105 ffmpeg-write**
  - One read of a file into many outputs: `eventfull_ffmpeg::Pump` reads a file once, packets to `PacketSink`s, frames
    decoded on a device or the CPU to `FrameSink`s, with a cancel flag. `Pumped` says where the video and sound end and
    where the video was decoded.
  - Sinks: `Remux` (streams copied), `VideoEncoder` (an encoder by name with options, a size, every frame or a rate, a
    GOP), `ImageWriter` (JPEG of keyframes or every frame, named by ms), `RawVideo` (frames of a shape at a step),
    `RawSound` (f32 or s16), `SoundEncoder` (FLAC or any encoder by name).
  - At a rate, slot `i` holds the frame on screen at `i / rate` from tick 0; sound starts at tick 0, silence over gaps.
  - `FilterGraph` runs a `-vf` spec over frames, times kept; `Filtered` is a sink behind a graph. No `ffmpeg-next` type
    in the API.
  - Where: `crates/eventfull_ffmpeg/src/` (`pump/`, `sinks/`, `filter.rs`).
  - Tested: `eventfull_ffmpeg` `tests/it/write.rs` (five proxies of the synth recording in one pump, read back:
    counts, sizes, scene levels, the tone; a jump, each audio format, 96 kHz, cancel, a filter graph, VA-API against
    the CPU byte for byte).
  - Refs: decoders plan piece 3, P2555#30nov-2130.
- 🚧 **TL-106 audio-out**
  - `eventfull_audio_out::CpalOut` implements the player's `AudioOut` on cpal: ALSA on Linux (PipeWire through its ALSA
    plugin), WASAPI, CoreAudio.
  - It opens the default device or one by id (`output_devices`) at the device's own rate and channels. Samples go out as
    f32 where the device takes it, else converted.
  - The play position puts each callback's buffer and its playback timestamp on a line of frames heard over time. Each
    callback nudges the line, a jump restarts it, and it never goes back. Silence the feed did not fill is not counted.
  - A lost or changed device, a stream error, or no callback for `STALL_MAX_S` (2 s) is an `AudioFault`. Starting waits
    at most `START_WAIT_MAX` (5 s). The stream lives on its own thread.
  - Where: `eventfull_audio_out/src/device.rs`, `src/position.rs`.
  - Tested: `src/position.rs` unit tests (sound heard per generation, latency, jitter, jumps, silence, stalls on a given
    clock); `tests/it/device.rs` `the_synth_tone_plays_on_the_default_device_as_the_clock` (the synth tone through the
    player: the device is the clock and keeps the wall's pace within 30 ms; skipped with a note on a PC without a
    device); played from the gallery's Media page (TL-107).
  - Open: a run on Windows and on a Mac (piece 9 of the decoders plan).
  - Refs: P2555#30nov-2130d (piece 7 of the decoders plan).
- 🚧 **TL-107 gallery-media-page**
  - The gallery's Media page plays a file with sound. A path field and Open, a file dropped on the window, or
    `EVENTFULL_GALLERY_MEDIA` at start opens it. There is no file picker: eframe has none without a new native
    dependency.
  - It decodes through `eventfull_ffmpeg` (VA-API, else the CPU) and plays with `eventfull_player` on
    `eventfull_audio_out::CpalOut`. Without a sound device it plays silent with a note.
  - The frame view and the picture lane's thumbnails come from `PlayerFrames`. The timeline shows the playhead
    `Player::drive` puts there: Space, J, K, L, follow, mute.
  - A click or a drag on the picture strip seeks or scrubs.
  - Where: `eventfull_gallery/src/pages/media.rs`.
  - Tested: `eventfull_gallery/tests/it/media.rs` on the synthetic recording with `FakeAudioOut`:
    `the_playhead_follows_the_sound_the_player_hears`, `a_click_on_the_media_lane_seeks_and_the_frame_follows`,
    `a_file_that_is_not_media_says_so`. By hand, the ignored `plays_a_long_recording_on_this_pcs_device`: a 1 h 720p25
    H.264 file on PipeWire on gpd-omarchy, VA-API, picture and playhead in step, a click seeking.
  - Open: the frame view and the thumbnails checked by eye. Variable-rate files play on the stream's average rate: the
    page does not scan them into TL-109's index. No lane of the file's own tracks beside the strip.
  - Refs: P2555#30nov-2130e (piece 8 of the decoders plan).
- ✅ **TL-108 still-images**
  - `eventfull_image` decodes stills without FFmpeg, in pure Rust, and builds for wasm32. It uses `image` with `png` and
    `jpeg` only; zune-jpeg decodes.
  - `decode_picture` gives PNG or JPEG bytes as gray, RGB or RGBA; JPEG colour is BT.601 full range.
  - `Stills` is a `VideoRead` for a file or a folder's PNG and JPEG files in name order, each shown for a `hold`. Stills
    decode on demand and are kept; `FrameShape::Scaled` scales and converts to every `PixelFormat`.
  - `encode_jpeg(picture, quality)` encodes gray, RGB and RGBA (alpha dropped) in memory, as zyablik's face crops need.
  - `GpuPictures` draws gray, RGB (uploaded as RGBA) and RGBA with alpha.
  - Where: `eventfull_image/src/` (`decode.rs`, `stills.rs`, `shape.rs`, `encode.rs`); `eventfull_gpu/src/pictures/`.
  - Tested: eventfull_image `tests/it/` (PNG and JPEG decode, JPEG round trip within 12 per channel, a folder read by
    span, rate and shape); eventfull_gpu `tests/it/pictures.rs` (colours read back; a PNG and a JPEG in the frame view).
  - Refs: P2555#30nov-2130g (piece 10 of the decoders plan).
- ✅ **TL-109 frame-index**
  - `eventfull_ffmpeg::FrameScan` builds a video's frame index from its packets without decoding: each frame's start,
    keyframe flag and byte offset, in presentation order.
  - A frame is final once a packet decoded later has a decode time past its start, else after `REORDER_FRAMES_MAX` (32)
    frames.
  - `ScannedIndex` answers `FrameIndex` while the scan fills it. For a file still being written, `read_on` meets the
    end, opens the file again, seeks back to the last packet read and goes on. `finish` completes the index;
    `scan(path)` indexes a closed file.
  - `FrameIndex` lives in `eventfull_picture` beside `FrameList` and `IndexedFrame`, the item of a frame index track
    (`eventfull_core::media::Frame` plus its tick). The player takes any `FrameIndex`.
  - Where: `eventfull_ffmpeg/src/index.rs`, `eventfull_picture/src/index.rs`.
  - Tested: eventfull_ffmpeg `tests/it/index.rs` (a variable-rate recording in MP4 and MKV against its decoded frames'
    starts, spans and keyframe flags; a jump; MPEG-TS and MKV indexed while they grow, equal to the whole file's index);
    eventfull_player `tests/it/synth.rs` (a variable-rate recording frame-exact on its scanned index); bench
    `eventfull_benchmarks frame-index` (a 4 h 720p variable-rate MP4, 648000 frames: 3.3 s on gpd-omarchy).
  - Open: the index as a store track (piece 15, P2555#13nov-1920d); the gallery's Media page scanning the files it opens
    (TL-107).
  - Refs: P2555#30nov-2130b (piece 5 of the decoders plan).
- ✅ **TL-110 vaapi-decode-probe**
  - A GPU decoder that opens but does not decode is not offered and not kept.
  - The case: VA-API's V4L2 request driver for Apple's AVD (Asahi Linux on an M1) decodes a file from its start. It
    fails ("cannot decode into the already-exported surface layout", `Input/output error`) at the first picture of a
    fresh decode from a later keyframe. That takes an H.264 stream with B-frames and container-held headers: every seek,
    and a file cut at such a keyframe.
  - `devices()` encodes a 16-frame clip with libx264 (B-frames, headers apart). A device counts only where its decode
    from the second keyframe gives the CPU's pictures; without libx264 no GPU counts.
  - A `VideoReader` whose device fails before its first frame reopens on its fallback and starts the read again. A
    `Pump` whose device fails within its first 64 packets decodes them again on the fallback, frames already given
    dropped.
  - Either reports it once as a `Fallback` (`VideoReader::take_fallback`, `Pumped::fallback`). A device that has given
    frames fails as before, with no retry.
  - Where: `eventfull_ffmpeg/src/video/probe.rs`, `src/video/mod.rs`, `src/pump/mod.rs`.
  - Tested: eventfull_ffmpeg `tests/it/read.rs` and `tests/it/write.rs` (a reader at a later keyframe, a pump of a cut
    file: on the M1 both fall back with the CPU's frames; elsewhere nothing falls back).
- ✅ **TL-111 ffmpeg-render**
  - What a clip's render needs comes from one read of a file.
  - `Pump::run_ranges` reads ranges in their order, each sought to the keyframe before it, further back where the index
    points past it. It gives the frame sinks the ranges back to back on an output clock from tick 0.
  - The first frame of a range is the one on screen at its start, given from there. A frame across the end is given to
    the end. Sound is cut to the sample, on the range's grid of samples.
  - `SoundGraph` runs FFmpeg's sound filters from an `-af` spec on the media clock; `Filtered::with_sound` puts one
    before a sink. `SoundEdit` resamples the sound to a shape and lets a closure change its samples (a mute, a tone)
    before the sink behind it.
  - `Mux` writes encoded video and sound into one file, the sound held until the first video frame (at most 10 s).
    `VideoEncoder` and `SoundEncoder` share the encoders with it.
  - Where: `eventfull_ffmpeg/src/pump/mod.rs`, `src/filter.rs`, `src/sinks/` (`filtered.rs`, `edit.rs`, `mux.rs`).
  - Tested: eventfull_ffmpeg `tests/it/render.rs` (three ranges of a stamped recording with B-frames: stamps, times and
    sample counts exact; sound only; a sound graph muting 1 s to 2 s; an edit's silence exact to the sample; a mux of
    two ranges read back: stamps in order, the tone).
  - Open: hardware encode through VA-API (frames uploaded to the device).
- 📋 **TL-112 user-items-other-clocks**
  - The timeline does not draw or edit user items anchored on a clock other than the view's reference clock. The time
    axis converts only its own clock.
  - Where: `eventfull_timeline/src/widget/edit.rs` `place_on`.
  - Open: the clock maps the lanes use, applied to user items.
- ✅ **TL-113 ffmpeg-threads**
  - `VideoOptions::threads` (`DecodeThreads`) sets the CPU decoder's threads: frame threads, slice threads or both, a
    count or one a core. One by default (`DecodeThreads::ONE`); a GPU's decoder takes none, and the fallback keeps the
    setting.
  - `Threaded` runs a frame sink on a thread of its own behind a bounded queue. A frame goes to it by a new reference to
    the decoder's buffers (`share.rs`), never copied. The sink's error or panic comes back to the pump.
  - `Pumped::decode_threads` reports what the decoder ran.
  - Measured (`eventfull_benchmarks media-read`, a 180 s 1080p60 H.264 file, 14 cores): 464 fps on one thread, 1822 fps
    on one a core (3.9x).
  - Where: `eventfull_ffmpeg/src/video/mod.rs`, `src/sinks/threaded.rs`, `src/share.rs`.
  - Tested: eventfull_ffmpeg `tests/it/write.rs` (zyablik's five proxies of a recording with B-frames byte for byte the
    same on 4, 3 frame, 3 slice and one-a-core threads, and with every sink threaded behind queues of 1 and 8; a
    threaded sink's error and panic reach the pump).
- ✅ **TL-114 ffmpeg-codec-name**
  - `VideoReader::codec` names the stream's codec as FFmpeg does (`h264`, `hevc`, `av1`), so a caller can key what it
    learns about a decoder by codec.
  - Where: `eventfull_ffmpeg/src/video/mod.rs`.
  - Tested: eventfull_ffmpeg `tests/it/read.rs`.
- ✅ **TL-115 gallery-stories**
  - Every gallery page shows one element variant alone, under a story for an engineer new to eventfull: the problem,
    what the page sets up, what to try, how the element solves it (`Story` on `PageEntry`, drawn by `gallery.rs`).
  - The list nests group, element, then its pages simplest first (`PageEntry::order`). Ruler: a page per rung, the
    extreme clocks a page each (`pages/ruler/pages.rs`); event lane, series lane, packet rows and debug overlay: a page
    per panel; theme: swatches, fonts, pixel grid.
  - A page shows only the knobs its element takes. The text switch (1x, 1.15x default, 1.3x, 1.5x, kept as a
    percentage) scales egui's text styles and the theme's four text sizes (`Theme::text_scaled`).
  - Tested: `eventfull_gallery` `tests/it/pages.rs` (`every_page_tells_its_story`), `tests/it/snapshots.rs` (every
    page but Live a kittest snapshot below the switches).
- 🐛 **TL-116 fixed-card-line-pitch**
  - The packet card's field and hex lines are a fixed 17 and 18 points apart, whatever the theme's label size. The
    pitch should come from the theme's label size.
  - Where: `eventfull_view/src/packets/card.rs` (`FIELD_LINE_PX`, `HEX_LINE_PX`).
  - Bug: at the gallery's 1.3x and 1.5x text the card's lines overlap. No ignored test yet.
- ✅ **TL-117 comb-pans-as-one**
  - A pan by part of a pixel moves a ruler's comb by the same whole device pixels: ruler lines round relative to a
    point fixed to time (`TimeAxis::pan_anchor`) on the device pixel grid (`eventfull_timeline::frame::PixelGrid`), not
    each to its own nearest point.
  - Ruler hairlines are whole device pixels wide, 1 px up to 1.99x (`PixelGrid::width`).
  - Tested: `eventfull_timeline` `tests/ui/ruler.rs` (`a_sub_pixel_pan_moves_the_comb_as_one` at 1x and 1.25x,
    `ticks_are_whole_pixels_at_every_zoom`).
- ✅ **TL-118 one-sound-clock-record**
  - The player's clock on a sound device is the sound heard, read from the device's one record (`AudioOut::heard`,
    `Heard`). It is counted per feed generation from the `Taken` that `SoundFeed::fill` returns.
  - The playhead is the furthest sample of the generation heard. A device clock that steps back or stalls holds it; a
    jump ahead moves it.
  - Where: `eventfull_player/src/audio.rs`, `src/player.rs`.
  - Tested: eventfull_player `tests/it/play.rs` `a_buffer_the_device_took_but_did_not_book_moves_no_clock`,
    `a_device_clock_that_steps_back_or_stalls_holds_the_playhead` (`FakeAudioOut::take`, `book`, `set_latency`);
    eventfull_audio_out `src/position.rs` (generations), `tests/it/device.rs` 20 runs in a row under a build.
- ✅ **TL-119 window-pointer-input**
  - The window's pointer works as in a video editor, one table for both orientations (`eventfull_timeline::window`'s
    module docs; frame v10's table in tpm P2555 `design/ui-prototype.md`).
  - Wheel: over the lanes, the ruler, the marker column or the heads, a wheel turned up or down moves what it scrolls
    up or down. A wheel turned sideways moves it sideways (`arrange::wheel`, `Wheel::orientation`). Time across: up
    and down scroll the lanes, sideways scrolls time. Time down: up and down scroll time, sideways scrolls the lane
    columns.
  - Shift moves either `FAST_WHEEL` (5) times as far (TL-145). Ctrl+wheel and pinch zoom about the pointer. A delta
    both ways goes the larger way only.
  - Cursor: a primary drag on the lanes, the ruler or the marker column moves the cursor continuously (a scrub), as
    does a click on the ruler. A drag from within 4 points of the cursor's line keeps its distance, and the pointer
    turns to a resize arrow over the line. Each move is `CursorBy::Pointer`, so a host's player seeks with it;
    `ViewState::scrub` lets follow go of the window, as a pan does (IX-14).
  - Pan: a middle-drag on the lanes or the ruler, or the wheel along time. Right-drag zooms and a double-click fits the
    run. A plain drag's meaning as a setting is IX-11.
  - The "+N lanes ⌄" ("+N lanes ›" with time down) chip is a button: a click scrolls a page on, the first lane the far
    edge cuts at the near edge (`Arrangement::page_on`). Hover outlines it and its tooltip says what it does. Its twin
    at the near edge brings back the lanes scrolled past (`Arrangement::page_back`, TL-138).
  - The scroll bar takes a drag on a 12 point strip along the lanes' edge and thickens while hovered.
  - Where: `eventfull_view/src/arrange/mod.rs` (`wheel`, `Wheel`, `page_on`), `eventfull_timeline/src/window/`.
  - Tested: `eventfull_timeline` `tests/ui/window.rs` (wheel and Shift in both orientations, scrub, line grab,
    middle-drag, chips, scroll bar through the widget); `eventfull_view` `tests/it/arrange.rs` (the wheel table in both
    orientations, a page on and back).
- ✅ **TL-120 packets-out**
  - `Pump::open_source` demuxes a `MediaSource`: a file or a byte stream (a pipe, or `MediaSource::segments` fed one
    segment after another).
  - A `SourcePacket` gives pts and dts as the file has them and on the media clock, its duration, side data and its
    stream's `StreamParams`. Its `FrameType` is `Idr` from the H.264 or HEVC units; `I`, `P`, `B` from FFmpeg's parser;
    else `Unknown`, `Sound` or `Other`.
  - `StreamParams` holds codec, extradata, time base, picture or sound shape and colour as plain data.
    `PacketSink::stream` gets them before a stream's first packet and again where they change, a picture size from a new
    SPS included.
  - Caller sinks: `VideoEncoder`, `SoundEncoder` and `ImageWriter` hand `EncodedStream` parameters and `EncodedPacket`s,
    each with its frame's start on the media clock, to a `PacketOut`. `RawVideo` hands `RawFrame`s to a `FrameOut`;
    `RawSound` hands numbered samples and silence to a `SampleOut`.
  - The file sinks are their default outs: `EncodedFile`, `JpegFiles`, `RawVideoFile`, `RawSoundFile`. A `PacketOut`
    chooses where the codec's setup goes (`Setup`). `VideoEncoderOptions::restart` opens a fresh encoder at every
    multiple of a length on the media clock.
  - `Pump::run_from` reads a span from the IDR picture at or before its start to a `SpanEnd` another thread may move.
    `FrameSink::span` tells each sink the span and takes how far it needs video. A restarting encoder encodes the
    stretches starting in its span whole; `Pumped::until` says where the read stopped.
  - Sound is placed on a grid of samples from tick 0, with 1.25 s of preroll and 0.25 s of postroll. A fresh resampler
    starts at the start of its period, so spans joined anywhere write what one `run` writes.
  - Where: `eventfull_ffmpeg/src/pump/` (`packets.rs`, `from.rs`), `src/feed.rs`, `src/params.rs`, `src/sinks/`
    (`out.rs`).
  - Tested: eventfull_ffmpeg `tests/it/packets.rs` (the same packets and parameters from a file, a pipe and segments;
    IDR and recovery-point keyframes in MPEG-TS and MP4; a size change between two parts fed as segments);
    `tests/it/outs.rs` (one pump into file and caller sinks, the same bytes); `tests/it/from.rs` (spans joined at IDR
    pictures in MPEG-TS at 48 kHz and anywhere in MP4 at 44.1 kHz equal one read: thumbnails, every frame, 16 kHz sound
    bit for bit, a restarting x264's packets; an end moved during a read, also behind what was given).
  - Refs: P2555#1dec-0820c (piece E3 of zyablik's media on tape).
- ✅ **TL-121 packet-source**
  - A `PacketSource` gives packets in decode order with their streams' `StreamParams`, seeks through its own index and
    says when it is still being written.
  - `MediaSource::Packets` opens `Pump`, `VideoReader` and `SoundReader` over one as over a file, hardware decode and
    fallback included. The pump follows a growing source; the readers read it to its current end.
  - `PacketBytes` wraps any owner of the padded bytes in a read-only FFmpeg buffer, with no copy. An owner is a slice of
    a ww_tape `MappedTape` with its hold, or an `Arc<[u8]>`. The decoder takes a reference, frame threads keep the owner
    alive, the last reference drops it.
  - Parameters become FFmpeg's codec parameters (`params_in.rs`); a change of them drains the decoder and opens it
    again.
  - `MemoryPackets` keeps a pump's packets as a `PacketSink` and gives them back as a `MemorySource`.
  - Where: `eventfull_ffmpeg/src/packet_source.rs`, `src/held.rs`, `src/params_in.rs`, `src/memory.rs`.
  - Tested: eventfull_ffmpeg `tests/it/held.rs` (the file's frames bit for bit and its sound from MPEG-TS and MP4, also
    on NVDEC on alma-1b's GTX 1080 Ti; no packet's bytes allocated again on the way to a 4-thread decoder; a seek from
    the keyframe the index names; a source waited for while written; a size change between two parts); `src/held.rs`
    unit tests (padding, in place, owner dropped once); eventfull_player `tests/it/synth.rs` (held packets play
    frame-exact against their sound).
  - Open: VA-API decode from held packets not checked (no device on alma-1b).
  - Refs: P2555#1dec-0821 (piece E4 of zyablik's media on tape); the packet track and its `PacketSource` over
    `MappedTape`: TL-124.
- 🐛 **TL-122 player-before-first-frame**
  - The player shows no frame at tick 0 of an MPEG-TS file whose sound starts 21 ms before its first picture.
  - Bug: `Player::on_screen` is `None` until the clock reaches that picture. Seen with eventfull_player
    `tests/it/synth.rs` on a `.ts` recording; no ignored test reproduces it yet.
- ✅ **TL-123 mux-from-packets**
  - `PacketMux::create` writes a container's header from `StreamParams`, a stream copy. Codec tags a container does not
    take are reset, as FFmpeg's stream copy does.
  - `PacketMux::packet` takes a `HeldPacket` and hands its `PacketBytes` to the muxer by reference. The muxer's own
    bitstream filters convert Annex B and ADTS where MP4 needs it and back.
  - Decode timestamps that go back, or a pts before its dts, are refused with `PacketsError::Timestamps` naming the
    packet and stream. A change of setup goes into MPEG-TS as new extradata side data; MP4 refuses it
    (`PacketsError::Changed`).
  - `PacketMux::copy` reads a `PacketSource` from the keyframe at or before `from` to `to`: the packets shown before
    `to` and the references they need. It waits while the source grows. With `CopyStart::Zero`, `from` is the file's 0
    and MP4's edit list plays from the frame on screen there.
  - `Remux` writes through it; `zyablik export source` uses it.
  - Where: `eventfull_ffmpeg/src/sinks/packet_mux.rs`, `src/sinks/remux.rs`.
  - Tested: eventfull_ffmpeg `tests/it/mux.rs` (a file's packets into MP4 and MPEG-TS demux to the same packets, bytes
    and times, and ffprobe reads both; MPEG-TS into MP4 and back keeps times, frame types and frames; a span plays
    frame-exact in MP4 and from its keyframe in MPEG-TS; a source written in batches followed to its end; timestamps
    going back refused by packet; a size change into MPEG-TS and refused by MP4; no Rust-side copy of packet bytes,
    FFmpeg holding several by reference).
  - Refs: P2555#1dec-0821b (piece E5 of zyablik's media on tape).
- ✅ **TL-124 packet-track**
  - Crate `eventfull_packets` keeps a stream's packets on tape, decoded in place; the store never links FFmpeg.
  - A packet track is an events track in a stream file of its own, window 0, an `eventfull_core::Packet` per item. Its
    start is the decode tick, its frame id the stream and its presentation tick (`Packet::frame`). Its bytes are padded
    for FFmpeg.
  - The stream's setup (`StreamSetup`: parameters and origin) rides on a writer's first packet and where parameters
    change. Each packet names the item carrying its setup and the IDR picture its group starts at.
  - A video stream's keys track, in the project file, holds a `Key` per keyframe at its presentation tick.
    `PacketWriter` pushes a key only once its packet's chunk is sealed.
  - Writing: `PacketTape` writes a pump's streams, `EncodedTape` an encoder's packets.
  - Reading: `TapePackets` is a run's packet tracks as a `PacketSource` in decode order across them, each packet a
    `PacketBytes` over the mapped stream file. A seek goes through the keys to the IDR picture at or before a tick. A
    run is followed while written, in the process or by a store open to read.
  - `Keys` merges the run's and its backfill run's keys minus cuts; `find_frame` resolves a frame id.
  - Recovery: `Recovered` makes the two files agree after a stop. Keys past the packets kept are cut (`Call::Cut`,
    frontier the keys recorded then; `ProjectState::removed_late` for the backfill run's). A resumed writer pushes the
    keys of kept keyframes the keys track lost.
  - eventfull_view decodes `Packet` and `Key` items by default (`decode/media.rs`): `IDR 12.3 kB`, coloured by frame
    type, timestamps, group and setup in the tooltip.
  - Where: `eventfull_packets/src/` (`defs.rs`, `write.rs`, `read.rs`, `keys.rs`, `source.rs`, `recover.rs`);
    `eventfull_core/src/media.rs`; `eventfull_view/src/decode/media.rs`.
  - Tested: eventfull_packets `tests/it/` (the demuxer's packets back from MPEG-TS and MP4, the file's frames and sound
    decoded from the tape, keys resolving every frame id, seeks at IDR pictures, packets in the mapped file, followed in
    the process and from a store open to read, resumed after a close and a stop equal to one write, keys agreeing with
    the packets kept for a cut at every block boundary of both files, an encoder's packets); eventfull_view
    `tests/it/media.rs`.
  - Refs: P2555#1dec-0821c (piece E6 of zyablik's media on tape).
- ✅ **TL-125 packet-frame-index**
  - `eventfull_packets::TapeFrames` reads a video packet track's frame index on demand from its keys: a `FrameIndex` for
    the player.
  - The index is the one a scan of every packet gives, as zyablik's frame indexing has it. Each frame is held by its
    presentation tick until a later packet decodes after it, or more than 32 are held (`REORDER_FRAMES_MAX`). A packet
    without a frame is skipped; a frame not after the last placed is left out.
  - `PacketWriter` runs that placement as it writes. It gives a key an ordinal (`Key::ordinal`, core wire `w1.2`) where
    a placement started afresh at its packet agrees with the whole one.
  - A probe runs beside the writer's placement until both hold the same frames from the key's tick on. Past 1024 packets
    (`PROBE_PACKETS_MAX`), at a gap, or at `PacketWriter::finish` without an answer, the key gets none. A key is pushed
    once its probe's packets are sealed, so a stop never keeps an ordinal the kept packets do not give.
  - `TapeFrames` reads the frames between two such keys alone, keeping a few groups. It reads the frames after the last
    key once, and on while the run is written (`refresh`, `follow`).
  - `Recovered` replays from the last key with an ordinal, which gives the lost keys theirs and the resumed writer its
    placement. A track whose first packets were dropped counts from its first packet kept.
  - A frame's duration takes the time base of the setup in force; zyablik's scan takes 1/30 s for every packet without
    the setup. Only the last frame's span shows the difference.
  - Measured (`eventfull_benchmarks packet-index`, gpd-omarchy, page cache warm): one hour at 60 fps, 216000 packets of
    4096 bytes (915 MB), an IDR picture every 2 s. The scan of every packet takes 2149 ms, which a seek waits for up to
    its tick. On demand: open 3.4 ms, to the first frame 3.2 ms, to a seek at the middle 2.7 ms. A seek reading its
    group takes 76 us, in a kept group 0.4 us.
  - Where: `eventfull_packets/src/frames/`, `src/place.rs`.
  - Tested: eventfull_packets `tests/it/frames.rs` against `synth::scan`, the scan as zyablik has it (clean and faulty
    streams: no frame, late, a tick twice, held past 32, crossing a key, leading a key; an MPEG-TS recording on tape; a
    run followed while written, by `refresh` and by the thread; a writer stopped and resumed); `place.rs` unit tests;
    bench `packet-index`.
  - Refs: P2555#2dec-0540.
- ✅ **TL-126 synth-closed-gop**
  - The synthetic recording's encoder closes every GOP by default, so every keyframe of an MP4 or Matroska recording
    with B-frames is an IDR picture. Open-GOP recovery points let only the file's first frame start a decode.
  - `H264Shape::closed_gop` sets `codec::Flags::CLOSED_GOP`, combined with `GLOBAL_HEADER` in one `set_flags` call,
    which overwrites rather than ORs.
  - `synth::WriteOptions::closed_gop` (default `true`) carries it to `Recording`'s writer; `false` keeps the open-GOP
    shape for callers that want it.
  - Where: `eventfull_ffmpeg/src/video/probe.rs`, `src/synth.rs`.
  - Tested: eventfull_ffmpeg `tests/it/packets.rs` `closed_gop_keeps_an_idr_at_every_keyframe_of_an_mp4_file`
    (`closed_gop: false` keeps the recovery points); `tests/it/from.rs`
    `a_span_from_a_middle_idr_picture_writes_what_one_read_writes`; eventfull_packets `tests/it/round_trip.rs` (the keys
    track lists an IDR at every GOP of an MP4 recording, and a seek to each lands on it).
  - Refs: P2555#2dec-0723.
- ✅ **TL-127 tape-seek-cost**
  - A seek of a run's packet tracks costs no look at the store where nothing changed for them.
  - `TapePackets` keeps each video lane's `Keys`, read at the first seek. A seek looks at the store again only where its
    subscription shows a change of its tracks, a run or the project.
  - A change of a keys track reads only the keys added since (`Keys::read_on`). A run's or the project's change, which
    may be a cut, reads them whole at the next seek. `TapeFrames::refresh` reads on the same way, so a followed capture
    reads each key once.
  - Measured (`eventfull_benchmarks packet-seek`, alma-1b): a seek to its first packet on a closed run at 60 fps, an IDR
    picture every 2 s. One hour (1800 keys): median 122 us, from 4334 us. Six hours (10800 keys): 178 us, from 10117 us.
  - Where: `eventfull_packets/src/source.rs`, `src/keys.rs`.
  - Tested: eventfull_packets `tests/it/follow.rs` (keys read on at each of two stops of a written run equal the keys
    read whole; seeks while it grows and after its close land where a seek of the closed run lands).
  - Refs: P2644#1dec-0821c.
- ✅ **TL-128 series-look**
  - A host names a series track's channels for numbers that carry none of their own. It also gives their unit, how they
    share the lane and their value scale.
  - A `SeriesLook` per track label comes from the host's function in `Decoders::set_series_looks`. The widget's worker
    applies it to `SeriesLaneInput` (`unit`, `names`, `channels`, `value`).
  - A lane of one channel is named by it, and the value at the cursor starts with it (`low -31.7 dB`).
  - Where: `eventfull_view/src/series/mod.rs`, `src/decode/mod.rs`.
  - Tested: eventfull_view `tests/it/series.rs` `channel_names_name_lanes_and_cursor_values`.
  - Refs: P2644#2dec-1403.
- ✅ **TL-129 player-fast-video**
  - Above 2 times the player shows every frame of a fast video: a low-rate proxy of the same picture on the same clock.
    Fast play then moves on evenly, where the source alone shows one keyframe per stride.
  - `FastVideo` comes in `PlayerInput`, or later through `Player::give_fast`, in place of an earlier one. It reads on a
    reader thread of its own (`ReaderKind::Fast`), forward and in reverse by group of pictures.
  - Each of its pictures stands for the source's frames its own frame spans (`OnScreen::last`, `OnScreen::stands_for`),
    so `PlayerFrames` answers the frame view with it.
  - Past the fast video's frames the player shows the source's keyframes, and moves back to the fast video where the
    playhead crosses into it. At 1 and 2 times, on a seek and once paused it shows the source.
  - The threshold is `PlayerSettings::fast_above`.
  - Where: `eventfull_player/src/player.rs`, `src/readers.rs`, `src/shared.rs`.
  - Tested: eventfull_player `tests/it/fast.rs` (every fast frame on screen at 4 and 8 times forward and back, standing
    for the clock's frame; the source at 1 and 2 times; keyframes past the fast video's end and the fast video again on
    the way back; the source's frame once paused and at the start; a fast video given later takes over and one given
    after it replaces it, the earlier reader ending).
  - Refs: P2644#2dec-1403.
- 🚧 **TL-130 picture-lane-keys**
  - A picture lane never reads on the UI's thread, and zoomed out it tiles by keys.
  - `FrameIndex` answers from memory: `poll_frame`, `poll_ordinal_at`, and its keys (`KeyRef`: frame 0 and the keyframes
    it places without a read; `keys_len`, `poll_key`, `poll_key_at`).
  - `TapeFrames` answers them from its anchors, kept groups (1280, least recently used dropped) and tail. A group they
    miss goes to its reader thread (`start_reader`, a ready callback after each read, joined on drop). The blocking
    calls read with a file of their own outside the index's lock.
  - `FrameSource` gives its `index()`; `PictureLane` asks only the `poll_` calls. Zoomed out to a key or more a tile, it
    tiles at every 2^n-th key, placed from the keys; else by frames. Tiles whose frames are being read are counted
    (`reading`).
  - `FrameView` holds its picture while the cursor's frame is read; `Player::extent` is taken from memory.
  - Measured (`eventfull_benchmarks picture-lane`, build-1, page cache warm): four hours at 60 fps, an IDR picture every
    2 s, a 1500-point lane, an index opened anew. A window of 4 s by frames: first layout 31.8 us, then 2.5 us; its 5
    groups read in 3.6 ms. 600 s by keys: 8.4 us cold, 0.8 us warm. The whole video: 7.8 us and 1.0 us, no group read.
  - Where: `eventfull_picture/src/index.rs`, `eventfull_packets/src/frames/`, `eventfull_view/src/frames/` (`lane.rs`,
    `view.rs`).
  - Tested: eventfull_view `tests/it/frames.rs` (a source whose blocking calls panic still lays out; key tiles keep
    their place under a pan; once read, the frames as from memory); eventfull_packets `tests/it/frames.rs` (the poll
    calls read nothing; the reader reads what they miss).
  - Open: the window on a long broadcast a job is writing: playback without stalls and under 1 GB (P2644#2dec-1402).
  - Refs: P2644#2dec-1402.
- ✅ **TL-131 series-hover**
  - A tooltip over a series lane gives the time under the pointer and each channel's value there, written as the
    cursor's. Each value is exact with its unit, after the channel's name; both samples show where the pointer falls
    between two.
  - The worker lays out the lane under the pointer with `SeriesLaneInput::hover`, the pointer's tick of the view's
    clock. `SeriesLane::hover` holds the value; `Timeline::pointed_values` hands it to a host.
  - Where: `eventfull_view/src/series/mod.rs`, `eventfull_timeline/src/widget/mod.rs`.
  - Tested: eventfull_view `tests/it/series.rs` `the_value_at_the_pointer_is_the_cursor_s_there`; eventfull_timeline
    `tests/ui/widget.rs` `hovering_a_series_shows_each_channel_s_value` (the tooltip's lines in the window).
  - Refs: P2644#2dec-1403.
- 🚧 **TL-132 zoom-cost**
  - A zoom step on a 4.4 h, 60 fps broadcast shows its picture lane in about 0.1 s.
  - A picture lane whose frame step reaches a key tiles by keys. A keyframe tile decodes its keyframe alone
    (`VideoRead::keyframe_at`).
  - The tiles of one group of pictures decode from one seek (`VideoRead::frames_at`), the player's thumbnail reader
    batching them. An exact read skips the non-reference frames it never shows.
  - `Timeline::lane_times` gives each lane's layout time to a host's benchmark.
  - Where: `eventfull_view/src/frames/lane.rs`, `eventfull_picture/src/read.rs`, `eventfull_ffmpeg/src/video/`,
    `eventfull_player/src/readers.rs`.
  - Tested: eventfull_view `tests/it/frames.rs` `tiles_whose_frame_step_reaches_a_key_stand_for_keys`; eventfull_ffmpeg
    `tests/it/read.rs` `a_keyframe_reads_alone_and_ticks_of_a_group_read_from_one_seek`; eventfull_player
    `tests/it/play.rs` `thumbnails_of_a_group_decode_in_one_read_and_a_keyframe_alone`; eventfull_timeline
    `tests/ui/widget.rs` `the_list_drawn_times_each_lane`.
  - Open: a packet lane of the whole broadcast takes 7 s to build its bins. Tiles of single frames, at spans under 10 s,
    take 0.7 s.
  - Refs: P2644#2dec-2002b.
- ✅ **TL-133 event-layers**
  - An events lane draws and counts the items of every current layer of its track. A track written a run per chunk shows
    every chunk's items, not only the newest layer's run.
  - Each stretch of ticks a run owns (`TimelineTrack::coverage`) is an `EventLayer`: that run's reads and the ordinals
    of its items starting there. Ordinals number on from one layer to the next (`eventfull_view::events::EventLayers`).
  - `events::layout_layers_into` and `packets::layout_layers_into` lay a lane out over the layers, each layer's cells
    and segments apart, so a group never crosses a layer's edge. Hover, `LaneDecoder` and the packet card read through
    the same numbering.
  - Each layer has a cache of bins, the layers spending one budget. A layer showing part of its run reads the store's
    segments.
  - A layer of a run being written is taken again after each change, and a put ends the worker's epoch, so a new layer
    shows. A track no put shows is its run alone.
  - Where: `eventfull_view/src/events/layers.rs`, `eventfull_timeline/src/widget/layers.rs`.
  - Tested: eventfull_view `tests/it/event_layers.rs` (every chunk run's items from bins and from segments, ordinals on
    across a chunk's edge, a layer cut short draws its own items, warm frames allocate nothing); eventfull_timeline
    `tests/ui/widget.rs` `a_track_of_chunk_runs_draws_every_runs_items`.
  - Refs: P2644#2dec-1512.
- ✅ **TL-134 lane-notes**
  - Resting the pointer on a lane's name shows what its host says of the track. `Timeline::set_lane_notes` takes
    `LaneNotes`, a function of the track's facts, called only while that head is hovered.
  - The tooltip gives the track's name, kind and item type, then the note's first line (`LaneNote`, TL-143).
  - Each head of a track lane is a widget named by the track for assistive tools; `Timeline::head_rect` gives where it
    was drawn.
  - Where: `eventfull_timeline/src/widget/heads.rs`.
  - Tested: eventfull_timeline `tests/ui/widget.rs` `a_lane_s_name_shows_the_host_s_note` (a note shows on its head,
    none on a track without one, none off the heads).
  - Refs: P2644#2dec-2042c.
- ✅ **TL-135 lane-resize**
  - A drag on a lane's lower edge in the heads sets its size across the time axis in whole points from 16 to 800
    (`LANE_ACROSS_MIN_PX`, `LANE_ACROSS_MAX_PX`). With time down it is the column's right edge; each way keeps its own
    size (TL-147).
  - A double-click on the edge gives the lane back its default size.
  - `TimelineResponse::resized` reports each change as a `LaneResize`, `done` on release, so a host keeps the size it
    ends at.
  - The edge grabs 3 points either side and shows the resize pointer.
  - Where: `eventfull_timeline/src/widget/heads.rs`.
  - Tested: eventfull_timeline `tests/ui/widget.rs` `a_drag_on_a_lane_s_lower_edge_sets_its_size` (the layout, the lane
    on screen and the reports; the reset).
  - Refs: P2644#2dec-2042d.
- 🚧 **TL-136 pan-cost**
  - A pan of the timeline settles a frame after the last move wherever its lanes show few items a point.
  - Below a leaf block of the item tree, a lane's cell is cut in two where the block is sparse (under
    `BINS_FROM_ITEMS_PER_PX`). The cut falls where its halves stand apart by more than a merge reaches. A sparse track
    zoomed in then reads about the items it shows, not the 2048 of a leaf block and their chunks. A burst stays one
    group.
  - On a 4.4 h broadcast with every lane in view, a pan at spans of 15 s to 8 min settles in 18 to 54 ms. It took 120 to
    330 ms before.
  - Where: `eventfull_view/src/events/cells.rs`.
  - Tested: eventfull_view `tests/it/events.rs` `a_sparse_track_zoomed_in_reads_about_what_it_shows`,
    `a_pan_never_changes_a_glyph_or_its_label`, `frame2_zooms_around_the_error`.
  - Open: at spans of 15 min to 2 h a pan still takes 0.2 to 0.7 s. A keyframe or packet track's times come only from
    chunk bodies that hold its payloads, more than the 64 MiB chunk cache keeps.
  - Refs: P2644#2dec-2245.
- ✅ **TL-137 lane-name-fit**
  - A lane's name ends in `…` at the head's edge, or before a series lane's value axis texts. It never runs under them
    or past the head.
  - Where: `eventfull_timeline/src/widget/mod.rs` `elide`, `eventfull_timeline/src/series.rs` `value_axis_room`.
  - Tested: eventfull_timeline `widget::elide_tests`.
- ✅ **TL-138 lanes-behind**
  - The window shows a chip at each edge across with lanes past it. "+N lanes ⌃" at the top of the heads counts the
    lanes scrolled past. "+N lanes ⌄" at the bottom counts those still to come. With time down they read "‹ +N lanes"
    and "+N lanes ›".
  - A click scrolls a page that way, the lane the edge cut coming in whole (`Arrangement::page_back`, `page_on`).
  - The UI says lanes, never rows or columns: a track is the data, a lane its drawn strip.
  - Where: `eventfull_view/src/arrange/mod.rs`, `eventfull_timeline/src/window/`.
  - Tested: eventfull_view `tests/it/arrange.rs`
    `a_page_back_ends_with_the_last_lane_the_near_edge_cuts_and_stops_at_the_start`; eventfull_timeline
    `tests/ui/window.rs` `the_near_chip_brings_back_the_lanes_scrolled_past` (both orientations); gallery page Lanes
    past both edges.
  - Refs: P2555#3dec-1011.
- ✅ **TL-139 view-width**
  - A button at the readout bar's right end shows the window's width ("150 ms ⌃"). A click lists the standard widths, 1
    µs to a week (`eventfull_view::VIEW_WIDTHS`).
  - Picking one zooms to it about the cursor where the window shows it, else about its middle (`ViewState::set_span_s`).
    Follow keeps the window through it.
  - A width outside the view's limits is listed disabled, its tooltip naming the limit (`ViewState::shows_span`).
  - The readout bar has no "view" field: the button shows the width. `eventfull_timeline::window::open_width_menu` opens
    the menu for a key or a host.
  - Where: `eventfull_view/src/width.rs`, `eventfull_timeline/src/window/width.rs`.
  - Tested: eventfull_view `tests/it/window.rs` `a_standard_width_zooms_about_the_cursor_else_the_middle`;
    eventfull_timeline `tests/ui/window.rs` `the_width_button_lists_standard_widths_and_zooms_about_the_cursor`,
    `a_width_the_view_does_not_show_is_listed_disabled_with_the_reason`; gallery page Standard view widths.
  - Refs: P2555#3dec-1011b.
- ✅ **TL-140 timeline-follow**
  - Follow keeps the cursor at a set place on screen as playback or live data moves. `Follow::Place` is the default;
    `Follow::Page` turns pages.
  - The window's ruler head has a follow button after the A B C switch. It shows off, on (filled), or let go (accent
    outline) after the person's pan or drag. A click turns follow on, off, or takes the view back
    (`ruler::show_head_follow`, `FollowButton`).
  - A triangle handle on the ruler's edge at the lanes marks the place, a fraction of the window
    (`Transport::follow_place`, default the middle). A drag along the ruler moves it and shows a dashed line across the
    lanes.
  - The host says which time to follow: the playhead through `ViewState::drive` while playing, or its own time through
    `ViewState::follow_to`, playing or not. Its own time may be live data's newest tick.
  - A zoom (`zoom_about_px`, `zoom`) and the width menu (TL-139) keep follow; while follow moves the window, they zoom
    about the handle. Any pan or scrub of the person lets go while follow is on, paused too.
  - Where: `eventfull_view/src/transport.rs`, `src/state.rs`; `eventfull_timeline/src/ruler.rs`, `src/window/follow.rs`.
  - Tested: eventfull_view `tests/it/transport.rs` `follow_turns_pages_or_holds_the_playhead_at_its_place`,
    `the_follow_place_stops_at_the_edges_and_refuses_nan`,
    `a_hosts_follow_time_moves_the_window_playing_or_not_until_a_pan_lets_go`; eventfull_timeline
    `tests/ui/transport.rs` `the_follow_button_turns_follow_off_and_takes_the_view_back_after_a_pan`,
    `a_drag_on_the_handle_moves_where_follow_holds_the_cursor`, `a_zoom_keeps_follow_about_the_handle`; gallery page
    Following the playhead.
  - Refs: P2555#3dec-1010, Q170.
- ✅ **TL-141 offsets-from-play-start**
  - While the transport plays, offsets that count from the cursor (S26's default) count from where play began. The
    offset comb then holds still under the moving playhead instead of sliding a page per span.
  - `ViewState::played_from` is the cursor when play started or the person last put it, none while paused. A seek while
    playing starts it again; a speed change keeps it.
  - The timeline passes it as `RulerInput::played_from`; the layout's `reference` is then `Reference::PlayStart` and the
    head reads "offset from play start". A pinned reference and the window start stay as set.
  - Where: `eventfull_view/src/state.rs`, `src/ruler/mod.rs`.
  - Tested: eventfull_view `tests/it/ruler.rs` `offsets_count_from_where_play_began_while_playing`,
    `tests/it/transport.rs` `the_view_keeps_where_play_began` (own clock and host playhead); eventfull_timeline
    `tests/ui/transport.rs` `the_offset_comb_holds_still_while_playing`.
  - Refs: P2644#3dec-1003b.
- ✅ **TL-142 packet-lane-time**
  - A packet lane draws each packet alone at its frame's presentation tick, so an IDR picture sits on its key in the
    keys lane. With B-frames it decodes frames before it shows them.
  - `Decoder::moves` and `Decoder::shown_at` say where an item shows when that is not its start.
    `EventLaneInput::shown_at` moves each item drawn alone there before labels are placed, keeping its length; groups
    stay where their items start.
  - The tooltip gives the presentation time first, the decode time under it. Stored items are unchanged.
  - The lane's menu, a secondary click on its name, switches to decode order: `LaneDef::time` (`ItemTime::Shown` or
    `Start`), saved in the layout (wire `w1.3`). It is disabled, saying why, on a lane whose items show at their start.
  - Packet rows with time down still draw at the decode tick.
  - Where: `eventfull_view/src/decode/media.rs`, `src/events/mod.rs`; `eventfull_timeline/src/widget/lane_menu.rs`.
  - Tested: eventfull_view `tests/it/media.rs` `packets_draw_at_their_presentation_ticks`; eventfull_timeline
    `tests/ui/widget.rs` `a_packet_sits_on_its_key_and_the_menu_draws_decode_order`; gallery page Packets on one clock
    (over `SampleStore::with_video`).
  - Refs: P2555#3dec-1028.
- ✅ **TL-143 lane-info**
  - An i button at the end of each lane's name opens a window with its track's full definition. It lists kind and item
    type, label, dimensions, id and number.
  - It also shows clock, rate, a series' period, scale and unit; items or samples, their first and last ticks, size on
    disk and chunks. Then each run with its state, items and span; the shown run's producer, commit and inputs; the
    host's note and what wrote the run.
  - The widget's worker writes an `eventfull_view::sheet::Sheet` for each open window: `track_sheet` over `RunFigures`
    and the chunk directory's sizes, reading nothing a lane does not. `eventfull_timeline::card::sheet` draws it. A
    window first opens beside its button.
  - `LaneNotes` gives a `LaneNote`: `text`, whose first line shows on the name, and `written_by` rows for the window.
    The name's tooltip stays compact: name, kind and item type, the note's first line.
  - API: `Timeline::toggle_info`, `info_open`, `info_button`, `sheet`.
  - Where: `eventfull_view/src/sheet.rs`, `eventfull_timeline/src/widget/info.rs`, `src/card.rs`.
  - Tested: eventfull_timeline `tests/ui/widget.rs` `the_i_button_opens_the_track_s_definition`,
    `a_lane_s_name_shows_the_host_s_note`; gallery page Lane info.
  - Refs: P2555#3dec-1028b.
- ✅ **TL-144 rich-tooltips**
  - Every tooltip and the info window draw as one card. A title carries its colour swatch and the item's number, a line
    its time. Rows of name and value follow in groups under headings.
  - Names are dimmed, values in mono with their units dimmer. A swatch of a category's colour or a size bar may stand
    beside a value.
  - `eventfull_view::card` holds the shared shape: `Row`, `Mark`, `Size`, `size_fill_permille` (a step per doubling up
    to 16 MiB). `Tooltip` gains `title`, `heading` and `row(..).unit(..).mark(..)` in its kept buffer, so a warm hover
    still allocates nothing. `Sheet` rows are `SheetRow`s.
  - `eventfull_timeline::card` draws them: `Card`, `items` (an item's card; a group's count and a row per item),
    `values` (a series lane), `summary` (a lane's name), `sheet`.
  - Packets read as `IDR frame` with Frame (type, size in kB with a bar, keyframe), Stamps and Stream groups. Keys,
    field decoders and the text and hex fallbacks give titles. The samples' CAN frames give the message, Frame and
    Signals with units.
  - Where: `eventfull_view/src/card.rs`, `src/decode/tooltip.rs`; `eventfull_timeline/src/card.rs`.
  - Tested: eventfull_view `tests/it/media.rs` `a_packet_track_reads_as_frame_types_and_sizes`,
    `decode::tests::tooltip_rows_carry_headings_units_and_marks`; eventfull_timeline `tests/ui/widget.rs`
    `a_hovered_packet_shows_its_card`; gallery page Item tooltips (each example as plain lines and as the card).
  - Refs: P2555#3dec-1028c.
- ✅ **TL-145 shift-fast-wheel**
  - Holding Shift makes the wheel scroll the lanes or pan time five times as far, on the axis it was turned on, in both
    orientations.
  - egui folds a Shift-held wheel into its x delta. The window keeps the axis of the last raw wheel event and turns the
    delta back (`window::unshifted`).
  - `arrange::Wheel::fast` and `FAST_WHEEL` scale it. The controls table in `window/mod.rs` and the Window gallery page
    say so.
  - Where: `eventfull_view/src/arrange/mod.rs`, `eventfull_timeline/src/window/mod.rs`.
  - Tested: eventfull_view `tests/it/arrange.rs` `the_wheel_scrolls_lanes_and_sideways_scrolls_time`,
    `the_wheels_axes_turn_with_the_window_when_time_runs_down`; eventfull_timeline `tests/ui/window.rs`
    `shift_keeps_the_wheels_axis_and_moves_five_times_as_far`.
  - Refs: P2555#3dec-1301b.
- ✅ **TL-146 viewer-layout**
  - The window has no toolbar row. The overview's head cell holds the name "eventfull" and the orientation switch,
    beside the strip on the top row (`arrange::Arrangement::overview_head`, `Hit::OverviewHead`; `window/chrome.rs`
    `brand`).
  - Where the overview runs down the side (`overview_down`), the head stacks over the strip, which starts beside the
    lanes.
  - The project's title or source, such as zyablik's broadcast URL, is the name's tooltip.
  - The overview's window box takes a drag: inside it pans, either end moves that end of the window (a zoom about the
    other). A click beside it centres the window there (`window/overview.rs`, `OVERVIEW_LABEL`).
  - The marker lane or column takes no room while no marker exists (`arrange::Input::markers`).
  - `theme::install_tooltip_delay` sets a context's tooltip delay to `TOOLTIP_DELAY_S`, 0.2 s; the gallery installs it.
  - Where: `eventfull_view/src/arrange/`; `eventfull_timeline/src/window/` (`chrome.rs`, `overview.rs`),
    `src/theme/mod.rs`.
  - Tested: eventfull_view `tests/it/arrange.rs` (`without_a_marker_the_marker_lane_and_column_take_no_room` and the
    frames' parts); eventfull_timeline `tests/ui/window.rs`
    `the_overview_box_pans_on_a_drag_and_zooms_on_a_drag_of_either_end`,
    `time_running_down_the_overview_box_drags_along_its_height`,
    `the_name_shares_the_overviews_row_and_its_tooltip_shows_the_title_soon`,
    `without_a_marker_the_ruler_sits_right_under_the_overview`; gallery page Before the first marker.
  - Open: the marker lane's content (E7).
  - Refs: P2555#3dec-1259.
- ✅ **TL-147 lane-sizes-per-orientation**
  - A lane keeps one size for time across and one for time down, each with its own default, and lanes of default size
    fill the window.
  - `LaneDef::down_px` (wire `w1.4`) sits beside `across_px`, read and set through `LaneDef::size_px` and `set_size_px`
    by the layout's orientation. `lanes::build` takes the one for the way time runs.
  - A drag on a lane's edge sets only that way's size; `LaneResize::orientation` tells the host which. zyablik keeps
    both under `zyablik.lanes`.
  - The defaults stay per orientation: rows 32 or 72 points, columns 110 or 384. `LaneSize::grows` marks a default size.
    The arrangement grows such lanes alike into the room left across, up to `arrange::GROW_MAX` (4) times and to whole
    points (`Placed::grow`).
  - Where: `eventfull_view/src/layout.rs`, `src/arrange/place.rs`; `eventfull_timeline/src/widget/heads.rs`.
  - Tested: eventfull_view `tests/it/arrange.rs` `lanes_of_default_size_grow_to_fill_the_window_across`,
    `tests/it/layout.rs` round trip; eventfull_timeline `tests/ui/widget.rs`
    `a_lane_keeps_its_size_for_each_way_time_runs`; gallery page Lane sizes per orientation.
  - Refs: P2555#3dec-1259b.
- ✅ **TL-149 vertical-text**
  - With time down, a packet row's decoded line wraps over the lines free before the next item instead of ending in "…"
    on one line.
  - It breaks after a field, else at a space, else on a char (`packets/text.rs` `wrap`). It takes at most
    `WRAP_LINES_MAX` (8) lines past its first, kept clear of the next mark's line and of error rows
    (`Placing::free_lines`). Only its last line is cut.
  - Its first line keeps its place after the length; further lines start under the id, past Δ and the direction
    (`Row::more`, `more_at`, `last_line`). A row with a second line free shows its fields even where the column alone
    would drop them (below `FIELDS_FROM_PX`).
  - Error rows wrap too, up to the next mark of either pass. A warning or error row's fill, the selected outline and the
    hit test cover every line; the card goes under the last.
  - Event lanes' labels are unchanged: they choose among their decoder's shorter labels and never cut.
  - Where: `eventfull_view/src/packets/` (`mod.rs`, `text.rs`), `eventfull_timeline/src/packets.rs`.
  - Tested: eventfull_view `tests/it/packets.rs` `a_row_wraps_its_line_until_the_next_item`,
    `packets::text::tests::a_text_wraps_after_fields_then_spaces_then_chars`; eventfull_gpu `v02_*` snapshots; gallery
    page Text wrapped to the next row.
  - Refs: P2555#3dec-1301.

## Interaction (`IX`)

Three independent reports of the survey said the same thing first: the list covered what to draw and almost
nothing of how the user works with it. There was no cursor, no selection and no view navigation. This area is
that model; the new viewer starts here.

- 🚧 **IX-1 cursor-and-skimmer**
  - Two cursors. A parked cursor stays where the user clicked and is the reference instant for every side view
    (table, register viewer, gauges).
  - A skimmer is a thin full-height line that follows the pointer with no click. It shows its time and the live delta
    to the parked cursor: a measurement for free. Side views preview it and revert when the pointer leaves; it can be
    switched off.
  - The parked cursor is built: a click on a lane or the ruler puts it, a drag scrubs it (TL-119), and linked views
    and the host share it through `ViewContext` (API-1).
  - Where: `eventfull_view/src/state.rs`, `context.rs`; `eventfull_timeline/src/window/mod.rs`.
  - Tested: `eventfull_timeline` `tests/ui/window.rs`
    (`a_drag_on_the_ruler_or_the_lanes_moves_the_cursor_and_the_player_hears`), `eventfull_view` `tests/it/context.rs`.
  - Open: the skimmer, its time and delta, side views previewing it.
  - Seen in: Final Cut Pro skimming; Vivado, Tracy, DSView for the cursor. *expected* for the cursor, *differentiator*
    for the pair.
- 🚧 **IX-2 selection-model**
  - Three separate things: the hovered event, the selected events, and a time selection (a span, optionally limited
    to some tracks).
  - Click selects an event, drag on the background selects time, Shift extends either, Esc clears. One key turns the
    selected event into a time selection with its bounds. "Select all of the same kind" and "select what happened on
    every track at this instant".
  - Everything else consumes it: zoom, measure, statistics, export, filter, annotate.
  - The model is built: `Selection` holds items and a range, the hover is apart (`ViewState::hover`), and linked views
    share both. `select.clear` clears it, `view.zoom_to_selection` fits it, the readout bar shows the range (IX-3).
  - Where: `eventfull_view/src/state.rs`, `context.rs`, `command.rs`.
  - Tested: `eventfull_view` `tests/it/context.rs`, `tests/it/commands.rs`.
  - Open: selecting by click or drag in the widget (a click selects only a packet row or a user item), Shift to
    extend, an item to a range, select by kind or by instant, a range limited to some tracks.
  - Seen in: Perfetto, Trace Compass, Ableton, Pro Tools, Sonic Visualiser, Blender. *expected*
- 🚧 **IX-3 selection-readout**
  - A fixed info bar: cursor time, selection start, end, duration and 1/duration as a frequency, the visible span. The
    fields are editable ("select exactly 10 ms", go to a time).
  - A details panel gives, per track and kind in the selection, count, rate, total and mean duration, and min / avg /
    max and delta for numeric tracks, plus the raw events as a list.
  - Every analysis view can be scoped to the selection or to the window.
  - The bar is built: `arrange::readout` gives the cursor, the selection's ends, its Δ and rate and the host's own
    fields, dropped by priority to fit. The width button shows the visible span (TL-139).
  - Where: `eventfull_view/src/arrange/readout.rs`, `eventfull_timeline/src/window/chrome.rs`.
  - Tested: `eventfull_view` `tests/it/arrange.rs` (`readout_fields_drop_by_priority_to_fit`).
  - Open: editable fields, the details panel, analysis views scoped to the selection.
  - Seen in: Perfetto, Chrome, Ellisys, Audition, Audacity, Praat, Otii, Joulescope. *expected*
  - Refs: CORE-23, CORE-41 (the engine).
- 📋 **IX-4 measure-cursors**
  - Cursor pairs with a readout of delta time, frequency and the event count per track between them. Several pairs,
    pinned so they stay visible, between any two events on any tracks; a typed delta; on analog tracks also delta value
    and slope.
  - A throwaway variant: drag from A to B and read it, pin to keep it as an annotation.
  - The "measurements" word of TL-24. A slow marker workflow is the top Saleae complaint.
  - The selection's Δ and rate on the readout bar (IX-3) is the only measurement today.
  - Seen in: PulseView, Saleae, DSView, Vivado, GTKWave, Ellisys, Sonic Visualiser, Tracy, Simulink. *expected*
- 📋 **IX-5 hover-measurement**
  - Pointing at an event shows, with no click, its duration, the gap to the previous and next one of its kind and the
    local rate.
  - Click, move, click gives the distance between events on two tracks, with a live count of what lies between.
  - Seen in: DSView's hover, counter and edge-distance tools. *expected*
- 🚧 **IX-6 snapping**
  - The cursor, selection edges, measure ends and marker drags snap, within about 6-8 px, to event starts and ends on
    the track under the pointer, then to markers, then to visible grid lines, from visible tracks only.
  - A full-height guide and a badge name the target ("CAN1 #48211 end"). A mark on the cursor says whether it is
    locked to an edge or free, and one modifier inverts snapping for the gesture.
  - The snapped position doesn't shift by a pixel between zoom levels.
  - Built for user item drags: a move, a resize or a new span snaps to the nearest edge of the event lanes' marks and
    the user items drawn, within `SNAP_PX` (6 points), the earlier tick of two as near (`Snap`).
  - Where: `eventfull_view/src/edit/snap.rs`, `eventfull_timeline/src/widget/edit.rs`.
  - Tested: `eventfull_view` `tests/it/edit.rs` (`snapping_to_item_edges`), `eventfull_timeline` `tests/ui/edit.rs`
    (`a_drag_snaps_to_an_item_edge`).
  - Open: snapping the cursor, selection edges and measure ends; markers and grid lines as targets; the guide, badge
    and lock mark; the inverting modifier.
  - Seen in: Vivado, Sonic Visualiser, Reaper, Ableton, Premiere; Perfetto #154 and Saleae users ask for it.
    *expected*
- 📋 **IX-7 edge-stepping**
  - Tab moves the cursor to the next event edge on the focused track, Shift+Tab extends the time selection to it: two
    keys select "this frame to the next" and the readout shows the exact delta.
  - With several tracks focused it goes to the nearest edge on any of them. `.` and `,` step on any visible track; a
    repeat count.
  - A small previous / next button sits at each end of a lane for the next event that is off screen.
  - Steps by item exist as view commands (`nav.next_item`, `nav.previous_item`, `nav.next_error`,
    `nav.previous_error`, IX-12); edges, focused tracks and Tab do not.
  - Seen in: Pro Tools tab-to-transient, Vivado, Saleae, Perfetto, Trace Compass, GTKWave. *differentiator*
  - Refs: TL-27 (its jumps).
- 🚧 **IX-8 zoom-gestures**
  - Zoom to a dragged range, to the selection, fit everything, fit one event or group on double-click, centre on the
    cursor, and one key that toggles between fit and the previous view.
  - After a range zoom, fit to the activity inside it, so a small blip takes one try.
  - What stays fixed is a rule: the pointer for wheel and pinch, the cursor for keys, the live edge while following.
    Fast or inertial scrolling can't run away; vertical zoom of a track has its own modifier.
  - Built: Ctrl+wheel and pinch zoom about the pointer, a right-drag zooms about where it began, a double-click on a
    lane fits the run (TL-119). The width menu zooms about the cursor (TL-139); a zoom while following keeps the
    follow handle (TL-140).
  - Commands: `view.fit_all`, `view.zoom_to_selection`, `view.zoom_in`, `view.zoom_out` (about the middle),
    `view.go_to` (centres on a tick).
  - Where: `eventfull_timeline/src/window/mod.rs`, `eventfull_view/src/state.rs`, `command.rs`.
  - Tested: `eventfull_timeline` `tests/ui/widget.rs` (`a_right_drag_zooms_and_a_double_click_fits_the_run`),
    `tests/ui/window.rs`; `eventfull_view` `tests/it/commands.rs`.
  - Open: zoom to a dragged range, fit one event on double-click, the fit and previous toggle, fit to activity,
    vertical zoom, the zoom commands' keys in the widget.
  - Seen in: GTKWave, DSView, Saleae, Ableton, Logic, Premiere, Unity, Ardour's zoom focus. *expected*
- 📋 **IX-9 view-history**
  - Back and forward through views like a browser (Alt+Left / Alt+Right): time window, vertical scroll, optionally
    track heights.
  - Pushed on discrete jumps (fit, zoom to selection, go to, search hit, step into), not on every wheel tick.
  - A breadcrumb for step-ins; hold a key to peek at a marker or hit and release to come back.
  - Seen in: Ableton, Logic, Cubase, Vampir, Chrome breadcrumbs, DSView, Wireshark's selection history.
    *differentiator*
- 📋 **IX-10 keyboard-map**
  - A full map that works without the mouse: W / S zoom and A / D pan, F fit selection, 0 fit all, + / - zoom, arrows
    for events and lanes, Ctrl+F find with Enter / Shift+Enter.
  - `?` shows the keys; every button's tooltip names its key.
  - So far the widget binds the transport keys (Space, J, K, L) and the edit keys (`EDIT_COMMANDS`). The view commands
    carry default keys (`CommandSpec::key`: W, S, Home, Z, N, E), which the widget does not bind.
  - Seen in: Perfetto, Chrome, Tracy, Trace Compass, Speedscope (W A S D). *expected*
- 📋 **IX-11 input-mapping**
  - (context, button, modifiers, gesture) maps to a command through a table the host app can replace: what a plain
    drag does (pan or select), what the wheel does (zoom or scroll).
  - Presets for people arriving from Saleae, Perfetto, Wireshark or a DAW; pinch and two-finger pan always work.
  - The tools disagree on every convention, so it has to be a setting.
  - So far keys only: a host rebinds the edit keys (`EditKeys`, `Timeline::set_edit_keys`) and turns the transport
    keys off (`Timeline::set_transport_keys`). The pointer's table is fixed (TL-119).
  - Seen in: Reaper's mouse modifiers, Chrome's classic and modern navigation. *differentiator*
- 🚧 **IX-12 command-registry**
  - Everything the widget can do is a named command with an id and arguments ("zoom to selection", "next error", "go
    to 100 ns", "pin tracks matching ...").
  - The host lists them in a palette, binds keys, chains macros, runs a set at start-up, and drives the view from a
    script or another tool. The kittest suite (TL-11) drives commands, not pixels.
  - View commands by stable id with typed arguments (`Command`, `CommandArg`), listed in `COMMANDS`, run by `apply`
    against a `CommandEnv`. Each has a description and a default key (`CommandSpec::description`, `key`); the host
    owns the key map (IX-11).
  - Groups: `view.*` (fit, zoom, go to, pin, debug overlay), `nav.*` (next and previous item or error,
    `CommandEnv::step_error`), `select.clear`, `lanes.*` (pin matching, unpin, hide, show, fold, unfold),
    `transport.*` (IX-15).
  - Layout commands undo and redo through `CommandHistory` (`layout.undo`, `layout.redo`, `HISTORY_MAX` 100); the
    window and the reference clock stay. Edit commands are a second table, `EDIT_COMMANDS` (`edit.*`).
  - Where: `eventfull_view/src/command.rs`, `edit/keys.rs`.
  - Tested: `eventfull_view` `tests/it/commands.rs`, `tests/it/transport.rs` (`transport_commands_run_on_the_view`).
  - Open: a `CommandEnv` over a store, the view commands' keys in the widget (it binds only the transport and edit
    keys), the palette, macros, a start-up set, remote control.
  - Seen in: Perfetto commands and macros, Reaper's action list, Surfer's command prompt and remote control; an
    automation API was Saleae's top request. *differentiator*
  - Refs: P2555#18nov-0936.
- 💡 **IX-13 ruler-as-control**
  - Dragging on the ruler scrolls horizontally and zooms vertically in one gesture, anchored where it was pressed;
    double-click fits the selection, or everything; the cursor shape says so.
  - One band of the ruler navigates, another holds markers and range selection.
  - Today a drag on the ruler scrubs the cursor and a click puts it (TL-119); the follow handle sits on its edge
    (TL-140).
  - Seen in: Ableton, Bitwig. *differentiator*
- 🚧 **IX-14 follow-mode**
  - Live capture has three explicit states: follow (the "now" line pinned at about 85 % of the width), fit, and free.
  - Zooming keeps following and changes the span. Any pan leaves follow at once and visibly; a click or End
    re-attaches; it never resumes on its own. The view moving under the user is the most hated behaviour in every
    family surveyed.
  - Smooth or page scrolling; markers and selections stay put while data streams; typing a comment freezes the view.
  - Like a scope, a trigger (CORE-43) can drive the view: always show the latest match, or once and then stop.
  - Built (TL-140): the host's live time, through `ViewState::follow_to`, stays at a place a ruler handle sets
    (`Follow::Place`, default the middle) or turns a page (`Follow::Page`). A zoom keeps follow. A pan or scrub lets
    go (`Transport::is_detached`), shown on the follow button, until a click on it or play takes the view back.
  - Where: `eventfull_view/src/transport.rs`, `state.rs`; `eventfull_timeline/src/window/follow.rs`, `ruler.rs`.
  - Tested: `eventfull_view` `tests/it/transport.rs`
    (`a_hosts_follow_time_moves_the_window_playing_or_not_until_a_pan_lets_go`); `eventfull_timeline`
    `tests/ui/transport.rs` (`the_follow_button_turns_follow_off_and_takes_the_view_back_after_a_pan`).
  - Open: the fit state, End to re-attach, freezing while typing, a trigger driving the view.
  - Seen in: Ableton, Sonic Visualiser, Tracy, SystemView, Foxglove, PulseView, vis-timeline `rollingMode`.
    *expected*
- 🚧 **IX-15 replay-transport**
  - The cursor plays through recorded time so tables, gauges and the register viewer animate: play, pause, J / K / L
    speed ladder forward and back.
  - Also: step by event or by time, loop the selection, stop when a condition is met, and an event-paced mode
    (constant events per second), since real-time replay of a ten-minute idle gap is useless; a hands-free auto-pan.
  - Different from TL-29, which hides data.
  - Built: `Transport` in `ViewState`, advanced by `ViewState::advance`. The playhead is the cursor, moved by a
    `PlayClock` times the speed and stopped at the run's ends.
  - Space, J, K and L (ladder 1, 2, 4, 8 times, each way, `SPEED_MAX`) are commands `transport.*` and keys of
    `Timeline`. Follow turns pages (`Follow::Page`) or holds the playhead at a place (`Follow::Place`, TL-140).
  - Follow keeps through a zoom and lets go on a pan or drag until play starts or the follow button takes the view
    back. Linked views see the playhead through the context.
  - Where: `eventfull_view/src/transport.rs`, `state.rs`; `eventfull_timeline/src/widget/transport.rs`.
  - Tested: `eventfull_view` `tests/it/transport.rs`, `eventfull_timeline` `tests/ui/transport.rs`; gallery page
    Transport.
  - Open: stepping, looping the selection, stop conditions, event-paced play.
  - Seen in: every video editor, Foxglove, rerun, SavvyCAN, Tektronix Wave Inspector. *differentiator*
  - Refs: CORE-55.
- 💡 **IX-16 focus-on-kind**
  - Click a CAN id or a log module to lock focus: its events go to full contrast on all tracks, in the overview and in
    the table, everything else fades, and the jump keys walk only those; Esc clears.
  - Hovering any event outlines all of its kind at once.
  - Sticky form of TL-28.
  - Seen in: League of Legends Pro View, Tracy, Unreal Insights. *differentiator*
- 📋 **IX-17 hidden-state-indicators**
  - Whenever something is hidden or altered (a filter, solo, shy lanes, focus, collapsed gaps, a timeshift, a
    rollback), a badge sits on the control that undoes it, with a count ("12 of 40 tracks").
  - One popover lists everything that is hidden, with a reset each.
  - An analysis tool that hides data silently loses trust.
  - Seen in: Final Cut, Unreal, Tracy's reminder icons. *expected*
- 💡 **IX-18 range-arithmetic**
  - Keys on the time selection: shift it by its own length (step a periodic signal window by window with the
    statistics following), double or halve it, select between two adjacent markers.
  - Seen in: Ableton's loop brace. *delight*
- 💡 **IX-19 multi-range-selection**
  - Several time ranges at once, to compare their statistics, export only those or view them with the gaps removed.
  - Per-track rectangular areas independent of the time selection.
  - Seen in: Sonic Visualiser, ocenaudio, Reaper razor edits. *delight*
- 💡 **IX-20 gesture-overlay**
  - A drag with the middle button is a gesture, shown as an overlay of directions: left or right zooms to the span,
    up-left fits, up-right zooms out, down goes to the start or end.
  - Today a middle-drag pans time (TL-119).
  - Seen in: Surfer. *delight*
- ✅ **IX-21 host-playhead**
  - The host's player owns time and drives the playhead (an app's audio position), for replay with sound and video:
    `PlaySource::Host`.
  - The host calls `ViewState::drive` each frame. It plays, pauses or changes speed by `ViewState::transport` when
    `TimelineResponse::transport_changed` says a key changed it, and seeks on `cursor_moved` by `CursorBy::Pointer`.
  - Follow works as on the own clock.
  - Where: `eventfull_view/src/transport.rs`, `state.rs`; `eventfull_timeline/src/widget/transport.rs`.
  - Tested: `eventfull_timeline` `tests/ui/transport.rs` (`the_host_drives_the_playhead_and_hears_of_clicks`),
    `eventfull_view` `tests/it/transport.rs` (`the_host_drives_the_playhead_and_follow_keeps_it_in_view`).

## Tracks and layout (`TRK`)

- 📋 **TRK-1 header-switches**
  - Per track: solo (show only these, click adds with Ctrl), mute (dim to a thin strip, and leave out of search, jumps
    and statistics), shy with one global "hide shy" toggle.
  - Lock (offset and height can't be dragged), pin (stays at the top while the rest scrolls, in an area with its own
    scrollbar), rename with F2.
  - Pin and hide exist in the layout (`LaneDef::pinned`, `hidden`) and as commands (`lanes.pin_matching`,
    `lanes.unpin_all`, `lanes.hide`, `lanes.show`). Pinned lanes lead their lane group, without a scroll area of their
    own; the lane menu (TL-142) has no switches yet.
  - Seen in: After Effects, Unreal Sequencer, Unity, Perfetto, Cubase. *expected*
  - Refs: TL-17 (extends it).
- 🚧 **TRK-2 value-at-cursor**
  - The header column shows each track's value at the cursor: the last event at or before it, muted when it is not an
    exact sample, updating while the cursor is dragged, with copy.
  - Reading thirty tracks at one instant without hovering each.
  - Built for series: a series lane draws each channel's value at the cursor, the sample there or between two
    (`series::CursorValue`). An overlay lane's chips give each layer's value at the cursor, or an events layer's item
    count.
  - Where: `eventfull_view/src/series/cursor.rs`, `eventfull_timeline/src/widget/layers.rs`.
  - Tested: `eventfull_view` `tests/it/series.rs` (`the_value_at_the_cursor_is_a_sample_or_between_two`,
    `the_cursor_value_holds_over_random_windows`).
  - Open: event tracks' last event at or before the cursor (`EventReads::last_at_or_before`, CORE-55), a column for
    every track, the muted inexact value, copy.
  - Seen in: GTKWave, Surfer, Foxglove, Simulink, asammdf. *expected*
- 📋 **TRK-3 track-finder-and-filter**
  - A fuzzy finder to jump to a track, a filter box (several words, each a substring), chips ("has errors", "has events
    in view").
  - Tracks with nothing to show at this zoom are hidden automatically.
  - Today `lanes.pin_matching` pins lanes whose path contains a text.
  - Seen in: Perfetto, Blender, Unreal, Tracy, Trace Compass, Tracealyzer. *expected*
  - Refs: IX-17.
- 💡 **TRK-4 visibility-rules**
  - One-click rules for which tracks show: with events in the selection, with data at the cursor, with errors in view;
    assignable to keys.
  - With sixty tracks and a 2 ms window this is how one sees what happened.
  - Seen in: Cubase / Nuendo visibility agents. *differentiator*
- 📋 **TRK-5 height-presets**
  - Stepped heights where each step is a defined layout: micro (a density or tick strip, never nothing), small (one
    line), medium (decoded labels), large (labels and bytes, or a plot).
  - A modifier applies a change to all or to the selected tracks, also when dragging a border; fit all tracks to the
    window; reset all.
  - So far: a producer hints a size class (`TrackHints::size`, `SizeClass`) and the theme has the sizes
    (`lane_micro_px` to `lane_large_px`), but the widget sizes a lane by its kind. A drag on a lane's edge sets its
    size, a double-click resets it (TL-135); lanes of default size fill the window (TL-147).
  - Seen in: Pro Tools, Ableton; coarse heights and no reset are standing Ableton complaints. *expected*
  - Refs: TL-16 (answers it).
- 💡 **TRK-6 zoom-toggle**
  - One key makes the selection fill the window in time and its tracks fill it in height with the detailed layout.
  - The same key restores exactly what was there.
  - Seen in: Pro Tools. *delight*
- 💡 **TRK-7 split-by-key**
  - One click splits a track into lanes by a key (CAN id, I2C address, log level, module, direction) and merges them
    back, without touching the storage.
  - One lane can be focused while the rest shrink to tick strips; colour follows the key.
  - RockFace TL-7 is one case of it.
  - Seen in: Final Cut roles and lanes, Ellisys "by master", Foxglove dynamic series, SavvyCAN. *differentiator*
- 🚧 **TRK-8 nested-lanes**
  - A track shows parent and child events (CORE-53) as lanes inside the lane, its height following the depth, with a
    depth limit control. Folded, the parent keeps the error flags of its children.
  - A compound item (a transaction, a repeating sequence of CORE-7, an "N similar" group of CORE-38, a virtual event
    of CORE-47) expands in place into child lanes, or is stepped into.
  - Stepped into, the view fits it, shows only the tracks that take part, and a breadcrumb leads back
    (`capture > boot #3 > I2C init`).
  - A layer selector shows all layers or one. Decoder chains show as child lanes that fold.
  - Built: a child track (relation `parent`) nests in its parent's lane (TRK-17). `Layout::nest_max` (default
    `NEST_DEFAULT` 4) limits the levels; deeper ones fold into the deepest shown lane's `Fold`, which lists them.
  - Where: `eventfull_view/src/lanes.rs`, `layout.rs`.
  - Tested: `eventfull_view` `tests/it/placement.rs` (`child_levels_past_nest_max_fold_into_the_deepest_shown`).
  - Open: a depth control in the widget, a folded lane's children's error flags drawn, compound items expanded or
    stepped into, the breadcrumb, the layer selector.
  - Seen in: Tracy, Chrome, Ellisys, Total Phase, PulseView and DSView decoder stacks, compound clips. *expected* for
    protocol work
- 💡 **TRK-9 field-sub-lanes**
  - A frame track opens into one sub-lane per decoded field, each a state or value strip.
  - One key shows only the fields whose value changes in the window or selection.
  - The general form of TL-31's sub-track columns.
  - Seen in: After Effects twirl-down and its "show what changed" key. *differentiator*
- 🚧 **TRK-10 layers-in-a-lane**
  - A lane holds layers that share time and each have their own vertical scale: the raw signal, the frames decoded
    from it, error instants from a checker, a derived value, a user annotation layer. One is active, each can be
    hidden.
  - A small closed set of generic layer kinds: instants, time values (points, stems, curve), regions, boxes (a time by
    value rectangle), text. Each imports and exports CSV, so an external script can annotate a capture.
  - A slider blends two renderings of the same data.
  - Built as overlay lanes (TRK-18, TL-97): layers of other tracks over a host, at most two value scales
    (`SCALES_MAX`), the active one picked by a click on its chip. User items draw over the lanes (API-5).
  - Open: the generic layer kinds, CSV import and export, the blend slider, hiding a layer in place.
  - Seen in: Sonic Visualiser, iZotope RX, Audacity multi-view. *differentiator*
  - Refs: TL-20, TL-24, TL-28, TL-33 and TL-39, which it would unify.
- 📋 **TRK-11 group-summary-lane**
  - A collapsed group shows a merged strip of its children: activity, density, the worst flag, so collapsing never
    hides an error.
  - Middle-click on a label zooms to the extent of its contents.
  - The lane model lists what a summary needs (`Entry::Group::members`, `Fold::hidden`); the widget draws no summary.
  - Seen in: Blender's summary lane, SystemView's unified lane, Tracealyzer, Tracy. *expected*
  - Refs: TL-19.
- 🚧 **TRK-12 lane-housekeeping**
  - Dividers with labels, blank and comment lanes, multi-select of lanes by drag, select by regex, sort, a colour per
    lane and a colour cycle, cut / copy / paste of lanes, a resizable label column.
  - Undo / redo of layout changes, separate from view history.
  - Built: layout undo and redo (`CommandHistory`, `layout.undo`, `layout.redo`), apart from the window.
  - Where: `eventfull_view/src/command.rs`.
  - Tested: `eventfull_view` `tests/it/commands.rs` (`layout_commands_undo_and_redo`).
  - Open: dividers, blank and comment lanes, multi-select by drag, select by regex, sort, lane colours, cut / copy /
    paste of lanes, a resizable label column.
  - Seen in: Surfer, GTKWave, Vivado; losing drag multi-select is a Saleae Logic 2 complaint. *expected*
- 💡 **TRK-13 track-manager**
  - The track table (TBL-2) with show / hide cells to click or sweep, a text filter, double-click scrolls the track
    into view, selection mirrored with the timeline, lanes dragged to reorder.
  - Seen in: Reaper track manager, Cubase visibility tab. *expected* at 30+ tracks
- 💡 **TRK-14 track-versions**
  - One lane holds alternatives, switched in place: run 1, 2, 3 of a test, or the same bytes under other decoder
    settings (baud rate, endianness, DBC version).
  - Switching one switches all lanes to the version with the same id.
  - Seen in: Cubase track versions, Final Cut auditions. *delight*
- 📋 **TRK-15 time-shift-gestures**
  - Ctrl+drag shifts one track in time; releasing the modifier first cancels. Keys nudge.
  - Pick an event on each of two tracks and "align these" computes the offset; two pairs give a linear correction for
    drift; auto-align by correlating event patterns.
  - The applied offset is a badge on the header with a reset, shown on each event. Tracks that move together carry a
    group badge.
  - The store side exists: a manual map segment between two clocks (`PutMapSegment`, `DropMapSegment`).
  - Seen in: GTKWave, Wireshark time shift, DaVinci Resolve auto-align, asammdf, Audacity sync-lock. *expected*
  - Refs: CORE-28, TL-23 (the UI of both).
- 📋 **TRK-16 value-formats-and-maps**
  - Per track, without code: hex, decimal, signed, binary, ASCII, fixed point with N bits.
  - A value to name map from a text file, with an optional colour.
  - A translator in an external process or a wasm module.
  - Beside the decoders by item type of TL-90.
  - Seen in: GTKWave, Surfer, Saleae's radix. *expected*
- ✅ **TRK-17 lane-placement-rules**
  - Lanes are placed by the layout, then producer hints, then relations, then the path, then the id.
  - A child (`parent`) nests in its parent's lane; a derived track (`source`) hangs under its source, children first.
    Derived tracks group by the path they do not share with their source.
  - Guards: a target hidden, absent or on another lane group places by path; a cycle breaks at its lowest id. Pinned
    lanes, `LaneDef::detach`, hint `ByPath` and a user group without the target place by the layout or path.
  - `GroupKey::Under` folds a lane's subtree. `Layout::nest_max` cuts child levels into the deepest shown lane's
    `Fold`. `TrackInfo::from(&TrackFacts)` takes relations and hints.
  - An `Over` hint whose layer is refused places like `Beside` (TRK-18).
  - Where: `eventfull_view/src/lanes.rs`.
  - Tested: `eventfull_view` `tests/it/placement.rs`.
  - Refs: LP-3 of P2555 lane placement.
- ✅ **TRK-18 overlay-lanes**
  - A lane draws layers of other tracks over its host track, or the host in another run. `Entry::Track::over` lists
    them bottom first; a layer's track gets no lane.
  - `Layout::overlays` (`OverlayDef`, `LayerRef` with an optional pinned run) replaces whole what `Over` hints give a
    host.
  - A layer is refused, and keeps its lane, when hidden, on another lane group, already in an overlay, past
    `LAYERS_MAX` (8) or of a third value type (`SCALES_MAX` 2, by `TrackFacts::values`).
  - `add_layer` and `remove_layer` write only what differs from the hints; `LayoutOwned::drop_gone` drops overlays of
    gone tracks. Painting the layers is TL-97.
  - Where: `eventfull_view/src/lanes.rs`, `layout.rs`.
  - Tested: `eventfull_view` `tests/it/overlays.rs`.
  - Refs: LP-4 of P2555 lane placement.
- 📋 **TRK-19 pinned-run-layers**
  - A layer pinned to a run other than its track's current one (`LayerRef::run`), "run 3 over run 5" of one signal, is
    read in that run.
  - Today such a layer shows a grey chip and is not drawn (TL-97, `Part::drawn`).
  - Open: reading a layer in its pinned run. The worker reads tracks by the catalogue's facts, one run per track, and
    its lanes key by track.
  - Where: `eventfull_timeline/src/widget/layers.rs`, `worker.rs`.

## Markers and annotations (`MRK`)

TL-24 and TL-25 are the one-line origin of this area; these items say what they have to be.

- 🚧 **MRK-1 marker-objects**
  - A marker is a point or a range with a colour, a name, a note and a type (with its icon).
  - `M` drops one at the cursor, also during a live capture: the name field opens inline and typing never pauses the
    capture. With a selection the same key makes a range; Alt-drag splits a point into a range.
  - The duration is always shown and can be typed.
  - The rule for where it lands is explicit: on the hovered or selected event if there is one, otherwise on the
    timeline.
  - Built (API-5): `Marker` with `MarkerKind` Note, Bookmark, Issue and Flag. `M` (Bookmark), Shift+M (Note) and F
    (Flag) land on the selected range, else the hovered item, else the cursor (`edit::Target`).
  - The name field opens in place, text selected. Alt-drag on a lane drags out a new span; a flag draws as a pennant,
    the kinds by colour.
  - Where: `eventfull_core/src/user.rs`, `eventfull_view/src/edit/`, `eventfull_timeline/src/widget/edit.rs`.
  - Tested: `eventfull_view` `tests/it/edit.rs`, `eventfull_timeline` `tests/ui/edit.rs`
    (`a_marker_named_moved_deleted_and_each_undone`).
  - Open: Alt-drag splitting a point, the duration shown and typed, kind icons, a key for Issue, a live capture test.
  - Seen in: Premiere, DaVinci Resolve, After Effects, Audacity, Ableton; hidden duration and markers on the wrong
    target are their complaints. *expected*
- 📋 **MRK-2 quick-marker-slots**
  - Shift+1..9 sets a numbered marker at the cursor, 1..9 jumps to it.
  - A small window shows the time differences between all markers and the cursor.
  - So far the marker column draws the host's numbered point markers (`window::Marker::number`, `Frame::markers`).
  - Seen in: Surfer, GTKWave's named markers, After Effects; single-key markers are what Saleae Logic 1 users miss
    most. *expected*
- 📋 **MRK-3 marker-lanes**
  - Several named lanes under the ruler ("my notes", "test steps" written by the test script, "triggers", "decoder
    errors"), each hideable, one of them the target for new markers.
  - A range marker is also a zoom target and an export range; a lane can be filled by a query.
  - So far one marker lane under the ruler shows the host's point markers. With time down it is a column of names or
    numbers by width (`MarkerColumn`). User markers (MRK-1) draw over the lanes instead.
  - Seen in: Pro Tools marker rulers, Cubase cycle markers, WaveLab typed markers, Grafana annotation queries, Trace
    Compass marker axis. *differentiator*
- 📋 **MRK-4 marker-manager**
  - A table of all markers: number, name, start, end, length, colour, tags. A click jumps (or only selects).
  - Filter by text, colour or tag; batch recolour and delete.
  - Export as CSV or Markdown with timestamps, the report of a debugging session, and import, so markers travel with a
    capture. Plain export stays even if sync is added later.
  - Seen in: Reaper, Pro Tools, Nuendo, Premiere, Resolve's edit index. *expected*
- 💡 **MRK-5 comment-threads**
  - A comment has an author, a time, replies and a resolved state; `#tags` in the text become filters.
  - Arrows and boxes belong to a comment and are drawn only while it is focused, which also settles the overlay
    collisions of TL-24. A range comment zooms to its range.
  - For captures passed between people.
  - Seen in: Frame.io. *differentiator*
- 🚧 **MRK-6 time-references**
  - Set t = 0 at a marker, an event or the trigger, by right-click; several references at once; times left of zero are
    negative.
  - A second, floating ruler shows time from the reference while the absolute ruler stays.
  - In the table, time columns as delta to the previous event, to the previous visible one, to the previous of the
    same kind, and to the reference, with a precision setting.
  - References aren't hidden by a filter and are saved with the capture.
  - Built: the ruler's offset scale counts from a pinned tick (`OffsetReference::Pinned`, set by
    `ViewState::set_offset_reference`), else from the cursor or the window start (S26).
  - Where: `eventfull_view/src/ruler/mod.rs`.
  - Tested: `eventfull_view` `tests/it/ruler.rs` (`offsets_reference_is_a_setting`).
  - Open: setting it by right-click on a marker, event or trigger, several references, the table's delta columns,
    saving them with the capture.
  - Seen in: Wireshark time references, Vivado's floating ruler, Saleae, SystemView, CanKing; Wireshark loses them on
    close. *expected*
  - Refs: TL-22 (extends it).
- 🚧 **MRK-7 annotation-anchors**
  - An annotation is anchored to an event (and survives a timeshift, a clock-domain shift or a backfill), to a time, to
    a track, time and value, or to one field of an event. It defaults to the event when dropped on one.
  - Zoomed out it collapses to a pin. It can carry attachments (text, a file, a URL); the capture has notes of its own.
  - Built: `Anchor` sits on the clock of the thing pointed at, so a better clock map moves it. It names a track, an
    exact item while its run exists, and a field path; with the run gone it resolves by clock and track.
  - An edit by key lands on the hovered item (`edit::Target::anchor`). User items live in the project file as entries
    (CORE-121), so they travel with the data.
  - Where: `eventfull_core/src/user.rs`, `eventfull_view/src/edit/mod.rs`.
  - Tested: `eventfull_view` `tests/it/edit.rs` (`flags_notes_labels_and_grades_land_on_the_target`).
  - Open: an anchor on a value, the pin when zoomed out, attachments, the capture's own notes.
  - Seen in: LeCroy markers, Keysight bookmarks; Tracy's sidecar gets lost when a trace is passed on, Chrome saves
    them in the file; PicoScope users asked for years for notes that stay with the data. *expected*
- 💡 **MRK-8 tagging-panel**
  - User events (TL-25) from a panel of named buttons with hotkeys ("glitch seen", "button pressed", "motor stalled"),
    each with a lead and a lag time, because people react after the fact.
  - The results land on a track per tag, and a matrix counts tags against tracks or kinds.
  - Feeds CORE-44.
  - Seen in: Hudl Sportscode, Dartfish. *differentiator*
- 💡 **MRK-9 saved-views**
  - A numbered slot stores the view of a finding: time range, which tracks show and at what height, optionally the
    selection and the filter. A checkbox per property lets a layout be recalled without moving in time.
  - "Bus-off at T+12.4 s, only CAN1 and the power rail, zoomed to 2 ms" is one key, and it travels with the capture.
  - Named `Layouts` (API-2) already hold a window, lanes and heights each; slots, keys and per-property recall do not
    exist.
  - Seen in: Pro Tools memory locations, Reaper screensets, Ardour, Tracy annotations. *differentiator*
- 💡 **MRK-10 chapters**
  - The capture is cut into chapters from structure the apps already find (a device reset, connect and disconnect, a
    power state, a test step, a trigger hit) and from manual chapter markers.
  - The overview is segmented, the current chapter is named in the header, keys go to the previous and next.
  - Seen in: YouTube and Twitch chapters. *differentiator*
- 💡 **MRK-11 aligned-boundaries**
  - On annotation and state lanes, a small handle where the cursor crosses each lane inserts a boundary at exactly
    that time.
  - Boundaries at the same time on several lanes drag together.
  - Seen in: Praat, Audacity. *delight*
- 📋 **MRK-12 trigger-markers**
  - Each trigger hit is a fixed line that can't be moved, with a key to jump to it, an automatic jump when a capture
    ends, and the trigger as a choice for t = 0.
  - Widget side of CORE-43.
  - Seen in: PulseView, Saleae. *expected*
- 💡 **MRK-13 saved-searches**
  - A search saved under a name is a live collection that fills itself, listed with the markers and shown as its own
    track (CORE-47).
  - A flag put on a kind shows on every instance of it, in every view.
  - Seen in: DaVinci Resolve smart bins and flags. *differentiator*

## Analysis (`AX`)

- 📋 **AX-1 instance-table**
  - One row per event of a kind, with its duration, the gap to the previous one and its fields.
  - Sort by any column, so the one late frame in a million is at the top; a double-click zooms to it.
  - TBL-1 sorts by time only; CORE-41 has aggregates only.
  - Seen in: PicoScope DeepMeasure, Tracealyzer. *differentiator*
- 📋 **AX-2 distribution-histogram**
  - The distribution of the duration or the inter-arrival time of a kind: mean, median, standard deviation, P75 to
    P99.9, log axes, bars as count or as total time.
  - Dragging across part of it highlights those events on the timeline and filters the list; hovering an event on
    the timeline pulses its bin; groups overlay.
  - Uses: the jitter of a periodic CAN message, the slowest 0.1 % of responses.
  - Seen in: Tracy's find-zone histogram, LeCroy ScanHisto. *differentiator*
- 💡 **AX-3 unusual-search**
  - A search by measurement with statistical filters: the rarest events, beyond the mean by 1, 3 or 5 sigma.
  - All hits drawn on top of each other, aligned.
  - It keeps scanning a live capture, with an action on a find.
  - Seen in: LeCroy WaveScan. *differentiator*
- 💡 **AX-4 outlier-explanation**
  - Select the odd events, and every field's value distribution inside the selection is charted against the rest,
    ranked by how much they differ: "all of them have DLC = 3", "all come after id 0x2A0".
  - A click on a value adds a filter. A concrete, cheap form of CORE-44.
  - Seen in: Honeycomb BubbleUp. *delight*
- 💡 **AX-5 intervals-from-event-pairs**
  - Declare "from event A to event B, matched on a field" once and get labelled intervals, nestable and saved with
    the layout.
  - They give time-in-state statistics and a graph of transitions. They serve as a selection, a scope (AX-12) and a
    histogram input (AX-2).
  - The simple form of CORE-45 to CORE-47.
  - Seen in: WPA regions of interest, Tracealyzer intervals and state machines. *differentiator*
- 💡 **AX-6 measurement-as-track**
  - One click plots a measure of a kind against time as a track on the same axis: its period, its rate, a field.
  - In general a row is a filter plus a function (count, sum, min, max, avg, load) per interval, with a moving
    average. A click on the plot selects the event.
  - Extends CORE-41.
  - Seen in: Wireshark I/O graphs, Tracealyzer, scope trend plots. *differentiator*
- 💡 **AX-7 series-transforms**
  - A small fixed set of transforms that covers most needs without a scripting language: delta, time delta,
    derivative, integral, moving average, scale and offset.
  - A regex with a capture group over log text becomes a live numeric track.
  - The cheap part of CORE-37.
  - Seen in: Foxglove, PlotJuggler, asammdf, Chipmunk. *expected*
- 💡 **AX-8 threshold-to-state**
  - A state or event track derived from a numeric one by a threshold, or by two levels for hysteresis.
  - The bands are shaded on the source, and the result is usable by decoders. For CORE-45.
  - Seen in: PulseView's analog to logic conversion. *differentiator*
- 💡 **AX-9 compare-captures**
  - A good run against a bad run: two captures stacked or as ghost tracks, aligned on a chosen event, cursors linked.
  - A diff list (missing or extra events, differing payloads, timing beyond a tolerance) whose entries reveal on
    click, and overlaid histograms.
  - The most upvoted open request in Perfetto (#2780) and one of Saleae's most requested; no engineering tool does it
    well.
  - Seen in: DaVinci Resolve, Tracy, Vampir, Foxglove, Sonic Visualiser, Otii. *differentiator*
- 📋 **AX-10 error-overview**
  - All warnings and errors (CORE-57) grouped by severity and by kind, with counts and a text filter; a click jumps
    to each.
  - One indicator shows the worst severity in the capture.
  - A kind known to be benign can be muted: a summary is where to start looking, not a verdict.
  - Seen in: Wireshark expert info, Ellisys. *expected*
- 📋 **AX-11 search-ui**
  - A find bar with "n of m" and next and previous. Search highlights and dims without hiding; filter hides; one
    click flips between them, keeping position and selection ("what was just before this").
  - A split layout: everything above, the matches below.
  - The filter field shows valid or invalid while typing and completes field names. A right-click on a value builds
    a filter; `-term` excludes.
  - Filters can be saved as buttons; a search can be promoted to a filter and its hits to markers. Hits are ticks on
    the ruler and the overview.
  - A trigger and a search share one definition. The UI of CORE-24, CORE-43 and CORE-46.
  - Seen in: Wireshark, Total Phase LiveSearch and LiveFilter, klogg, Ellisys, Trace Compass, Tektronix Wave
    Inspector; Saleae's string-only search draws complaints. *expected*
- 📋 **AX-12 analysis-scopes**
  - Search, statistics, export and decoders all accept "between marker A and B" or the selection.
  - Each analysis window can hold its own time limit, drawn as a striped region in its colour while that window is
    open, with draggable edges and "limit to view".
  - Seen in: Tracy time-range limits, DSView decoder regions; Tracy #729. *differentiator*
- 💡 **AX-13 query-to-track**
  - A query result becomes a track in one step: time, duration and name make events; time and value make a counter.
  - "Pivot on" a column makes one track per distinct value. With CORE-25 and CORE-47.
  - Seen in: Perfetto debug tracks. *differentiator*
- 💡 **AX-14 reference-diff**
  - Compare an event bit by bit with a reference event of its kind, a fixed one or the previous: newly set and newly
    cleared bits coloured.
  - "Notch" stops highlighting the bits that changed in a learning window, so pressing a button on the device shows
    only the bits it affects.
  - The comparison primitive belongs here, the grid view in the app.
  - Seen in: SavvyCAN flow view and sniffer. *delight*
- 💡 **AX-15 selection-compare**
  - Selections saved under names and compared side by side in a statistics table the user sets up. With IX-3.
  - Seen in: Otii, Joulescope. *differentiator*

## Widget API (`API`)

- 🚧 **API-1 view-context**
  - A small shared object (cursor, hovered item, selection, visible window) that several timeline views, the table,
    plots and the app's own widgets read and write. Views sharing it are linked both ways.
  - A view can be pinned to keep its own range: a zoomed-out context over a zoomed-in detail, or two captures side
    by side. Stacked views align their time axes to the pixel.
  - Model: `ViewContext` (`Shared`: cursor, `Hover`, `Selection`, window; one clock, versioned) and `ViewState`
    (`link`, `set_pinned`, `sync`). A pinned view keeps its window and shares cursor, hover and selection.
  - After the store drops items from memory, the host calls `ViewContext::retain_items` or
    `ViewState::retain_items`. It drops the selected and hovered `ItemRef`s it refuses (`Selection::retain`).
  - Widget: `Timeline::show` first syncs the view with its context, so a cursor another view or the host set shows.
    A cursor the widget moves (a click, the playhead) reaches every linked view.
  - Where: `eventfull_view/src/context.rs`, `state.rs`; `eventfull_timeline/src/widget/mod.rs`; gallery page
    `eventfull_gallery/src/pages/view_model.rs`.
  - Tested: `eventfull_view/tests/it/context.rs`; kittest `eventfull_timeline/tests/ui/transport.rs`.
  - Open: the widget's hover and selection through the context (its packet-row selection is its own
    `Timeline::selected`); stacked views aligned to the pixel; a table and plots on the context.
  - Seen in: CANoe, Ellisys "all views are linked", Trace Compass, Grafana shared crosshair, uPlot sync keys,
    Praat's Group button, Surfer viewports. *expected*
  - Refs: P2555#14nov-2105d, P2555#18nov-0935b.
- 🚧 **API-2 view-state**
  - One serialisable value holds the layout: lanes and their order, heights, groups, pinned and hidden lanes,
    formats, colour rules, time mode, markers, selections, zoom.
  - The apps save it beside a capture (loaded when the capture opens) or inside it, keep several named layouts, and
    can pick one automatically from what a capture contains.
  - Built: `Layout` and named `Layouts` as wire_weaver types. A layout holds the reference clock, the saved window,
    lanes by track id, user groups, folded groups, overlays (`OverlayDef`), `depth_max`, `nest_max`, the ruler style,
    the debug overlay and the window's arrangement.
  - A lane (`LaneDef`) holds its size across (`across_px`, `down_px`), hidden, pinned, detach, channels (S5), group
    glyph, range rule, count scale, value scale, look, row rule and item time.
  - `ViewState::to_layout` and `apply_layout` save and restore the exact window. `LayoutOwned::drop_gone` drops the
    lanes, group members and overlays of tracks that will not return.
  - The reference clock is saved as `ClockRef` (key, origin, label): a restarted boot clock still matches by origin
    and label, and its saved window, ticks of the old boot, is not shown. A user group across clocks has a header
    per lane group, keyed by `GroupKey::User { name, clock }`.
  - Saved data on wire `w1.4` (CORE-135): `VERSION` in the manifest, `BUNDLE` and `API_HASH` made by `build.rs` from
    the source; `just lint` checks its evolution.
  - Where: `eventfull_view/src/layout.rs`, `state.rs`, `build.rs`.
  - Tested: `eventfull_view/tests/it/layout.rs` (round trips); `tests/it/evolution.rs`
    (`version_and_bundle_follow_the_source`).
  - Open: formats, colour rules, markers and selections in the layout; picking a layout by content.
  - Seen in: PulseView `.pvs`, Surfer, GTKWave `.gtkw`, Wireshark profiles, rerun blueprints, Perfetto workspaces;
    Tracy #712 and Ableton users complain that layout is not kept. *expected*
  - Refs: P2555#18nov-0936b.
- 🚧 **API-3 navigation-and-events**
  - Calls the host can make: set the window, fit, focus an event, move to a time (animated), limits for panning and
    for the visible span, the visible items, what is under the pointer.
  - Events the host receives: window changing and changed, selection, hover in and out, click, double-click, context
    menu, cursor moved, marker changed.
  - Calls built: `ViewState::set_cursor`, `set_window`, `fit`, `focus`, `go_to`, `drive`, `visible`. Span limits
    come from `ViewSettings` (`span_min_s`, `span_max_s`).
  - Events built in `TimelineResponse`: `click` (`Click`: tick and track), `cursor_moved` (`CursorMove`: where to,
    by `CursorBy::Pointer`, `Playhead` or `Linked`), `transport_changed`, `hovered` (the track under the pointer),
    `window.hover` (the `Hit` under the pointer), `edit`, `resized`.
  - Where: `eventfull_view/src/state.rs`, `transport.rs`; `eventfull_timeline/src/widget/mod.rs`, `transport.rs`;
    gallery page `eventfull_gallery/src/pages/transport.rs`.
  - Tested: kittest `eventfull_timeline/tests/ui/transport.rs`.
  - Open: animated moves; window and selection events; hover in and out, double-click and context menu events;
    marker changes; the visible items as a call.
  - Seen in: vis-timeline, uPlot. *expected*
- 🚧 **API-4 stable-references**
  - An event reference that survives a reload, not an index into a view's list.
  - A short string for a view (window, layout, selection) that the host turns into a link or pastes into a bug
    report.
  - Built: `ItemRef` (run, track, ordinal) is stable while its run exists. A read names an item by `ItemName`:
    `Sealed` with an `ItemRef`, or `Provisional` while its chunk is open; `Store::resolve` asks again (CORE-73).
  - Where: `eventfull_core/src/ids.rs`, `eventfull_store/src/item_name.rs`.
  - Open: the short string for a view and its parsing back.
  - Seen in: Perfetto deep links; Perfetto #525 and #2551 ask for more. *differentiator*
- ✅ **API-5 editable-user-items**
  - User items (markers, user events, replay ranges) that can be moved and resized, with callbacks that veto or
    adjust, snapping, and background ranges as a public primitive.
  - Intents: `EditIntent` turns an edit into an op. Move, Resize and Delete carry the `ItemVersion` (the op that last
    put the item) they were read at; a stale or gone item is refused.
  - Project side (CORE-125): `ProjectFile::item_version`, the undo stack, and the `CallHook` that vetoes or adjusts.
  - Editor: `Editor` runs each edit through `Store::call_made_as` under its actor, so the hook sees it and undo and
    redo are that actor's stack (`Store::undo_as`, `redo_as`).
  - Edits: markers, notes, flags, labels, grades (`Grade`), renames and other replaces, moves, resizes, deletes,
    drawings, and `based_on` copies of derived items (Q5). A `Drawing` is a stroke, rectangle, ellipse or arrow on a
    row or a picture track.
  - Gestures and keys: `Gesture` turns a drag into an intent; `Snap` snaps it to item edges within `SNAP_PX`.
    `EditKeys` binds keys to `EditCommand`s, a host's own as `EditCommand::Host` (a review's decisions).
  - Conflicts: an edit of an item another actor changed is `Conflict::Edited`, with both versions to pick. An edit of
    one taken away is `Conflict::Deleted`, naming who, with a revert (`ProjectModel::item_gone_by`).
  - Widget: `Timeline::set_editor` draws the user items over the lanes and takes drags, tools, the edit keys and the
    name field in place. It shows a card per conflict. `TimelineResponse::edit` says what happened;
    `Timeline::edit` runs a host's edit; `paint_on_picture` draws a picture track's drawings in a host's frame view.
  - Where: `eventfull_view/src/intent.rs`, `eventfull_view/src/edit/`; `eventfull_timeline/src/widget/edit.rs`.
  - Tested: `eventfull_view/tests/it/edit.rs`; kittest `eventfull_timeline/tests/ui/edit.rs` (each edit and its undo,
    a drawing, a snap, a conflict pick, a revert, an agent's op through the store shown in a running view).
  - Open: an agent's op from a CLI (none yet, P2555#14nov-2106); items on other clocks (TL-112); background ranges.
  - Seen in: vis-timeline. *differentiator*
  - Refs: P2555#18nov-0935c.

## Scenarios (`SCN`)

One app, `eventfull-scenarios`, is eventfull's demo, benchmark and end-to-end test runner. A scenario is a story in
steps; the same steps run in a window or headless with a report. Plan: tpm P2555 `design/scenarios.md`.

- ✅ **SCN-1 scenario-frame**
  - A `Scenario` has steps (`StepInfo`), one call per step, and a `Stage` (its store, a span, notes).
    `ScenarioEntry` registers it with inventory; `entries` and `find` list and look up.
  - `Setup` gives a seed, a `Size` (`test`, `bench`, `full`) and a scratch directory per run. `StepCtx` records
    metrics and checks.
  - `run` takes the steps in order and times each, wall and CPU. A failed step stops the run; a failed check does
    not.
  - `Worker` runs the steps on a thread: `Command`s in, `Event`s out, both channels bounded (`COMMANDS_MAX`,
    `EVENTS_MAX`).
  - A run gives the tables `<name>.steps`, `<name>.metrics` and `<name>.checks` of `ww_tape_bench_report`
    (`ScenarioRun::tables`).
  - Where: `crates/eventfull_scenario/`.
  - Tested: `eventfull_scenario/tests/it/main.rs`.
- ✅ **SCN-2 scenarios-window**
  - `eventfull_scenarios_ui`: the Scenarios page in `eventfull_gallery`'s frame, whose element pages share the
    window.
  - Scenario, size and seed pickers; a change restarts the run. Step, Run all and Reset, disabled with the reason.
  - Each step shows its state, time and failed checks, its metrics on hover. The stage's notes and its store in the
    timeline widget sit beside.
  - Where: `crates/eventfull_scenarios_ui/src/page.rs`.
  - Tested: `eventfull_scenarios_ui/tests/it/main.rs` (`project_layers_runs_in_the_window`,
    `crash_recovery_runs_in_the_window`).
- ✅ **SCN-3 scenarios-cli**
  - `eventfull-scenarios-run` (`eventfull_scenarios_run`) runs headless and links no egui, so a CI build skips the
    GUI stack: `list` and `[SCENARIO...] [--size] [--seed] [--scratch] [--json FILE] [--color]`.
  - It prints the machine, the build and each table as Markdown (ww_tape_bench's `Bench`). It exits non-zero on a
    failed step or check.
  - `eventfull-scenarios` (`eventfull_scenarios_app`) is the window: `[SCENARIO] [--size] [--seed] [--scratch]
    [--color]` opens it running that scenario.
  - Both take their arguments from `eventfull_scenarios_args` (`OptionsArgs`, `chosen`). Completion offers scenario
    names with their titles; `--version` names the commit.
  - Where: `just scenarios-run`, `just scenarios`.
  - Tested: `eventfull_scenarios_run/tests/it/main.rs`, `eventfull_scenarios_app/tests/it/main.rs`.
- ✅ **SCN-4 project-layers**
  - A project with a closed run; a rerun of part of the phase put over it as a result layer.
  - The layer is undone and redone, then undone and redone many times, timed. A second open of the file to read
    finds it again.
  - Where: `eventfull_scenarios/src/project_layers.rs`.
  - Tested: `eventfull_scenarios/tests/it/main.rs` (`every_scenario_passes_at_test_size`,
    `a_run_repeats_its_metrics`).
- ✅ **SCN-5 crash-recovery**
  - A project with a closed run and a run being written, flushed, its writer left open.
  - The file's bytes are cut at seeded random points (half in the open run's bytes), and each cut is opened.
  - Checks: the closed run is whole in every cut past it; the open run's items are a prefix of those written; more
    bytes never give fewer items. Metrics: open time p50 and max.
  - Reports the items lost with the whole file: the open chunk, which no live log carries at 1 kHz (848 of 50 000 at
    bench size).
  - Where: `eventfull_scenarios/src/crash_recovery.rs`.
  - Tested: `eventfull_scenarios/tests/it/main.rs` (`every_scenario_passes_at_test_size`).
- 📋 **SCN-6 live-follow**
  - A capture up to 10 Gbit/s written live, a reader in another process at frame rate.
  - Reports each side's rate, lag and drops.
  - Refs: P2555#15nov-1306b.
- 📋 **SCN-7 motor-zoom**
  - An hour of three phase currents at 48 kHz zoomed in octaves from the hour to samples.
  - Reports layout time per zoom, cold and warm.
  - Refs: P2555#30nov-1913.
- 📋 **SCN-8 picture-grid**
  - A picture track beside events, scrubbed and zoomed to thumbnails. After TL-38.
  - Refs: P2555#30nov-1913d.
- 📋 **SCN-9 bus-scale**
  - 100 CAN tracks of up to 100M frames, panned and zoomed at full zoom-out.
  - Taken from the `widget` and `view-bins` benches of `eventfull_benchmarks`.
  - Refs: P2555#30nov-1913b.
- 📋 **SCN-10 report-upload**
  - The headless report sent to a results server.
  - Refs: P2555#30nov-1913f.
- 📋 **SCN-11 headless-frames**
  - The scenario page drawn headless after each step, with UI and worker time per frame as metrics.
  - Done by the window binary, so `eventfull-scenarios-run` stays without egui.
  - Refs: P2555#30nov-1913c.
- 📋 **SCN-12 store-read-benches**
  - `eventfull_benchmarks`' store and read benches moved into scenarios. Codec and SIMD microbenchmarks stay there.
  - Refs: P2555#30nov-2040.
- 📋 **SCN-13 lane-render-benches**
  - `eventfull_benchmarks`' lane benches moved into scenarios: layout headless, painting through SCN-11.
  - Refs: P2555#30nov-2040b.

## Build and CI (`BUILD`)

- ✅ **BUILD-1 test-and-ci-foundation**
  - `justfile`: `default` lists the recipes. `test` runs `test-all` (`cargo nextest run`, the doctests,
    `fuzz-smoke`); `test --changed` runs only the changed crates and their dependents (`changedtests`).
  - `lint` checks only: `cargo fmt --check`, `cargo clippy -D warnings`, `spl check`, the evolution check of saved
    data (`eventfull_evolution`), and main's `api_snapshots/` left unchanged. `api-save` saves the snapshots.
  - Other recipes: `snapshots`, `book-shots`, `fuzz-store-ops`, `scenarios`, `scenarios-run`. `jobs=N` caps build and
    test parallelism.
  - `install` is a deploy-profile build; libraries are not installed anywhere. `deploy` refuses on local changes,
    then `pull --ff-only`, build, test.
  - `Cargo.toml`: `split-debuginfo = "unpacked"` in `[profile.dev]` (test inherits it); `[profile.deploy]` is
    release plus incremental.
  - Where: `justfile`, `Cargo.toml`, `spirit_level.toml`, `.config/nextest.toml`.
- 🚧 **BUILD-2 ci-workflow**
  - `.github/workflows/ci.yml`: one Linux job running `just lint` and `just test`, with Mesa lavapipe as the software
    renderer.
  - It is `workflow_dispatch` only: there is no paid GitHub plan to run Actions on this private repo. The checks run
    locally through `just lint` and `just test`, a superset of the workflow.
  - Never run on GitHub, so untested there. To enable it, add `push` and `pull_request` triggers.
  - Open: the job installs no FFmpeg or ALSA development files and no pinned nightly or cargo-fuzz for
    `fuzz-smoke`, which `just lint` and `just test` need now.
- 🚧 **BUILD-3 core-test-depth**
  - Property tests of segmentation and range queries against a naive model.
  - Criterion benches on millions of events, with a regression check.
  - Built: `segments_match_a_naive_model` (segments over any windows and ranges, live and finished) and the store
    operations against a naive model (CORE-129).
  - Tested: `eventfull_store/tests/it/segments.rs`; `eventfull_store_ops/tests/it/model.rs`.
  - Open: benches with a regression check; the benches in `eventfull_benchmarks` and the scenarios report numbers
    only.
  - Refs: P2555#13oct-1537e.
- 📋 **BUILD-4 cd-and-downstream-check**
  - Rustdoc built and checked.
  - A check that IOWeaver and RockFace still build against this repo's `main`.
  - Tagged releases already come from the `release: x.y.z` commits (`v0.55.0`).
  - Refs: P2555#13oct-1537f.
- ✅ **BUILD-5 synthetic-workloads**
  - `eventfull_datagen`: seeded generators of event and span tracks: bursty traffic, jittered and exact periods with
    gaps, video frames, sparse events, back-to-back, gapped and nested spans, small tracks.
  - CAN traffic with ids, data, warnings and errors, frame 2's run among it (`can.rs`). Frame 4's phase currents at
    48 kHz and microphone level as `i16` stretches (`series.rs`). Synthetic I420 video frames (`video.rs`).
  - `eventfull_samples` writes each run once into a cache every process shares, renamed into place whole and opened
    read-only.
  - The cache key covers the generator, its parameters, `GENERATION` and the version; the folder is also named by
    `writer_print`, a small run's bytes as the linked store writes them. A ww_tape format change so gets fresh runs.
  - Another version's folder is removed only after a day unused (`LAST_USED` mark, `GENERATION_STALE_S`).
  - Where: `crates/eventfull_datagen/src/`; `crates/eventfull_samples/src/cache.rs`.
  - Tested: `eventfull_datagen/tests/it/main.rs`; `eventfull_samples/tests/it/cache.rs`.
  - Refs: P2555 time-storage bench.
- ✅ **BUILD-6 time-storage-benchmarks**
  - `eventfull_benchmarks`, the bench behind `design/time-storage.md`: candidate start-tick codecs with every
    operation timed, live append, SIMD bit layouts, per-pixel lane rendering.
  - Codecs: raw, base plus fixed width, frame of reference and linear frame of reference, delta and delta-of-delta
    bit-packing and varints, Elias-Fano (`codec.rs`).
  - Hand-written AVX-512 kernels (8-lane and 16-lane interleaved, horizontal with VBMI and VBMI2) unpack and decode
    to i64 ticks for widths 0 to 32. Run-time feature detection picks them, with a scalar fallback.
  - Hand-written AVX2 kernels do the same for the horizontal layout, with pshufb byte gathers and vpsrlvd shifts.
  - On aarch64, `simd` also times hand-written NEON kernels of both layouts (unpack and decode, widths 1 to 32), each
    checked against the scalar decode.
  - Where: `crates/eventfull_benchmarks/src/` (`codec.rs`, `simd.rs`, `simd_avx512.rs`, `simd_avx2.rs`,
    `simd_neon.rs`, `render.rs`).
  - Tested: unit tests check every codec, layout and renderer.
  - Refs: tpm P2555 `design/time-storage.md`.

## Event table (`TBL`)

A second view of the same tracks: events as rows. The prototype's `eventfull_table` crate was an empty stub and
was dropped (see below); IOWeaver plans this view as VIEW-6 on egui_tabular. Whether it becomes a crate here or
stays in the apps is open; what it needs from `eventfull_core` is tracked here either way.

- 📋 **TBL-1 event-table-view**
  - Events as a growing table with filters, sorting and search results.
  - Table decoders: per track, the number of columns and the type of each. Getters into a variant give a standard
    cell UI for standard types, a user UI function for a custom type.
  - Several track types in one table: common columns as usual, the rest in a one-cell representation (standard, or
    a custom single-cell UI). Three modes: common plus single cell, single cell only, regular only.
  - Colour follows the tracks, the flags, the source track or the kind, or is set by hand.
  - Filters by standard column type, and a custom filter a track type provides. Click-and-filter-out (N#73) and
    separate views of only the filtered events (N#92).
  - Sort by time, up or down; stick to the end for live data (an open range).
  - Buttons to go backwards and forwards (the list is in TL-27); a click on a row jumps on the timeline.
  - "Races": vertical lines in a tool column showing relations between rows. A planned `races()` gives the races and
    their spans, `get_race_info()` per row the race id.
  - Striping every n rows (N#63). A comment or colour on one event or on all of a kind (N#78). Flag and count chosen
    events with given data, or a range of it, in a small custom table.
  - Source: IOWeaver VIEW-6, N#64, for CAN and rePort, launch; journal 1 Jun 2024.
- 📋 **TBL-2 track-overview-table**
  - A table and tree of the tracks: sizes, counts, whether there are errors, whether a track is being saved to disk
    after some time or limit, a blink when new events arrive.
  - The relations: which data comes from where, through which decoders and hardware.
  - `TrackFacts` (`eventfull_store/src/catalogue.rs`) has each track's kind, clock and relations; `EventReads::len`
    and `count` have the counts.
  - Source: IOWeaver VIEW-9, N#148, for CAN and rePort.
- 📋 **TBL-3 table-timeline-link**
  - The link works both ways: a row selects and reveals on the timeline; a selection on the timeline scrolls the
    table to its row; hovering either highlights the other; a "follow the view" toggle.
  - The cursor is a line between two rows that moves down the list. A time selection highlights every row inside
    it, and selected rows highlight their span.
  - Tabs for events, markers, tracks and search results in one panel.
  - A virtualised table keeps a truthful scrollbar and Home and End. Through API-1.
  - Seen in: Saleae, DSView, Otii's log sync, Tektronix, Final Cut's timeline index, CANoe. *expected*
- 📋 **TBL-4 fixed-position-table**
  - A mode with one row per kind, updated in place, that expands into decoded fields.
  - Values that rose and fell are coloured and fade; "notch" hides the bits that keep changing.
  - What CAN users open first.
  - Seen in: CANoe and CanKing fixed position, SavvyCAN sniffer. *expected*
- 📋 **TBL-5 terminal-view**
  - A byte stream as text, in time order across sources, with no row cap, where every character jumps to its event.
  - Seen in: Saleae's terminal, which has none of the three; users ask for each. *expected*
- 💡 **TBL-6 field-drag**
  - Drag a field out of a decoded event: onto the table it becomes a column, onto a plot a series, onto the track
    list a state or value track, onto the filter box a condition.
  - A path syntax with slices and filters addresses the field. Needs CORE-59.
  - Seen in: Ellisys, Foxglove message paths, CANoe, asammdf. *differentiator*

## Survey of other timelines (13 Oct 2026)

Five families of tools were read for what this list lacked: logic analyzers, scopes and waveform viewers; tracing
and profiling; bus, automotive, robotics and log tools; audio workstations; video, animation and other timelines.
The items it produced are IX-1..20, TRK-1..16, MRK-1..13, AX-1..15, API-1..5, TL-42..62, TBL-3..6 and
CORE-52..61, each naming the tools it was seen in.

What the reports rest on: the Tracy, SEGGER SystemView and Vampir manuals, the Ellisys feature tour and the CANoe
slides were read in full; most other tools through their documentation pages and forum or issue threads; some
only from search snippets. Not reached: Verdi, SimVision, Questa, Instruments beyond a snippet, Superluminal,
Orbit, the Digilent WaveForms, Nordic PPK2 and Otii manuals, Adobe's help pages, most of the Blender manual.
Details of Premiere, After Effects and Blender gestures come from memory of those tools. Before building an item,
check the named tool again: exact keys in particular were not always confirmed. The full reports, with a link
per finding and the exact gestures, are kept with the project's research notes, not in this repo.

Three findings came back from three or more families independently and lead the list:

- there is no cursor, no selection and no view navigation (IX-1, IX-2, IX-8, IX-9);
- views don't share state (API-1), and the layout can't be saved (API-2);
- nobody in the engineering tools compares two captures well, and users of Perfetto and Saleae ask for it more
  than for anything else (AX-9).

### What users hate in other timelines

Rules for the new viewer, each from complaints found in the survey:

- **The view never moves on its own.** A pan leaves follow mode and it stays left until the user returns; nothing
  snaps back to the cursor on a click or a stop (Premiere, Studio One, Logic, Resolve threads). IX-14.
- **Zoom keeps what the user is looking at.** The pointer for the wheel, the cursor for keys, never the screen
  centre by surprise; no runaway on fast scrolling; time-only zoom doesn't drag the value axis along (Premiere
  24.4, Saleae, Cubase, Wireshark). IX-8.
- **No modes for navigation.** A zoom tool that has to be picked loses to the wheel, the ruler and keys; a plain
  click always means the same thing (Pro Tools' zoom tool, blade tools). Tools stay for annotation only.
- **Nothing is hidden silently.** Filters, hidden tracks, collapsed gaps and shifted clocks all show a badge and
  a way back (Cubase's "find tracks", Final Cut, Tracy). IX-17.
- **Nothing moves or merges without being asked.** Gap collapse, lanes and auto-align are explicit, marked and
  one click to undo (the Final Cut magnetic timeline costs editors their sync).
- **Process after capture, not before.** A filter or decoder option that must be chosen before capturing and
  can't be changed later is a trap; data shows up while it arrives (Saleae's glitch filter and its live lag).
  CORE-61.
- **Filtering never loses data or place.** One click shows what was around a hit (Total Phase, klogg). AX-11.
- **State survives closing the file.** Time references, markers, layout, track heights (Wireshark, Ableton,
  Tracy). API-2, MRK-7.
- **Markers are fast.** One key to drop, one to jump, readouts that stay, the same Esc and Del everywhere,
  panning allowed while placing (Saleae Logic 2 against Logic 1). MRK-1, MRK-2, IX-4.
- **Side panels show together** when there is room, not one at a time (Saleae).
- **Truncated text is always readable somewhere**, and an annotation stays on its data when zooming (Perfetto
  #142, PicoScope). TL-43, MRK-7.
- **Lane order is stable and the user's** (Perfetto #378, #555, #764; here TL-13).
- **Handles are unambiguous and drags have a threshold** (Audacity's label handles, Sonic Visualiser's drag
  resistance). TL-60.
- **Don't simplify until capability is lost**, and keep a plain export next to any sync (Descript, Frame.io V4).
- **A summary is a starting point, not a verdict**: severities can be muted per kind, and the first matching
  colour rule is shown by name (Wireshark). AX-10, TL-53.

## Where the collected items come from

On 13 Oct 2026 everything about the event storage and the timeline widget was collected here from the consumers'
trackers, which had carried it since before the split. Each collected item names its source:

- **IOWeaver `XX-n`**: [io_weaver](https://github.com/vhrdtech/io_weaver) `FEATURES.md`; **N#n**: its Notion
  tracker (tpm `prj/P2482-ioweaver/notion-tracker.md`; N#36 is the "Track / Timeline View" page, N#66 the
  "Real time data structures" item).
- **RockFace `XX-n`**: rockface `FEATURES.md`; **RF N#n** / **RF NB#n**: its Notion features and bugs (tpm
  `prj/P2536-rockface/notion-tracker.md`).
- **EF sub-tracker**, **Roadmap v2**, **P2555 backlog**: tpm `prj/P2555-eventfull/notion-tracker.md` and
  `notes.md`; **tpm P2555 `#id`**: a task in tpm `prj/P2555-eventfull/tasks.md`.
- **journal 1 Jun 2024**: `~/sync/db/Journals/2024/2024_06_01.md`, the first list of event-view and timeline
  ideas ("can weaver").

A second pass the same day read the whole IOWeaver tracker (144 features), not only its Timeline section, and
added what sits on the storage without being a timeline feature: search, triggers, statistics, import / export
and the event table. The Notion workspace itself was exported and curated on 3 Oct 2026 without keeping a raw
copy (tpm `notion-import.md`), so a page that isn't in those snapshots is not here either; the "DB bookmarks" that
N#36 points to for compression modes are one such gap.

The apps' own files still list these items. This file holds the item to update; the app's line should become a
pointer to it.

### Related items that stay in the apps

They use the timeline but know a protocol, a device or an app's UI, so they are not tracked here:

- Protocol decoders and what they put on tracks: IOWeaver DEC-1 (decoding core; its "yield before rendering"
  needs nothing from this repo yet), DEC-2 (I2C, CAN); RockFace TL-1 (target state, probe, RTT, defmt tracks), TL-2
  (defmt timestamps and timeshift), TL-7 (split the defmt track), TL-8 (tracks per MCU).
- Reset detection: IOWeaver TL-6; RockFace TL-3, TL-5, TL-6, TL-11.
- Other views fed from tracks: count view (IOWeaver VIEW-3, N#42), bus load (VIEW-5, N#98), register viewer
  (VIEW-7, N#29), widget grid, gauges and LEDs (N#41, N#99-N#102, N#134), hex and ASCII viewers (VIEW-11, VIEW-12),
  rerun for 3D data and pictures (N#51). The event table and the track overview are tracked here as TBL-1 and
  TBL-2, the plot as TL-20.
- Search and analysis: the engines are here (CORE-24, CORE-41, CORE-43, CORE-46, CORE-47, CORE-38); the app keeps
  what knows a protocol, such as register extractors for I2C, DBC for CAN (N#109) and the UI around them.
- Recording and replay: IOWeaver DEV-17 (recorded-but-not-pulled data on the timeline), TX-7 (replay onto the
  timeline).

### Consumer notes

- RockFace still takes both crates by path from `../io_weaver/crates/eventfull_*`, which no longer exist there
  since the split; it has to move to the git dependency on this repo (rockface `Cargo.toml`, seen 13 Oct 2026).
- IOWeaver `windows/mdf_importer.rs` calls `Timeline::try_push_track`, which this repo doesn't have (`Timeline` is
  removed, CORE-5), so that file may be stale; IOWeaver FILE-2 tracks the panic there.

## Dropped and superseded

- ❌ **CORE-11 pre-existing-clippy-warnings**: a one-off clippy cleanup of the removed legacy crate (`track.rs`,
  `Track::sink_blocking`); `just lint` runs clippy with `-D warnings`.
- ❌ **CORE-65 tape-provisions-swap**: a ww_tape format migration; sticky records and `TapeReader::describe_set` are
  gone. Superseded by CORE-74 and CORE-121; the ALP default for floats is in CORE-19.
- ❌ **CORE-26 dynamic-segmentation**: segmentation no longer has fixed windows (`enable_segmentation` is gone);
  `EventReads::segments` takes any window with no levels kept (CORE-4).
- ❌ **CORE-67 run-gc**: the store journal, gc, holds and `store.lock` went with the project file (CORE-121);
  `Store::delete_run` hides a run, `Store::restore_run` shows it again, `Store::compact` removes hidden runs' bytes
  (CORE-134).
- ❌ **CORE-39 arrow-storage**: the storage went its own way on ww_tape's tape format; nothing uses Arrow. Replaced by
  CORE-19 and CORE-121 (runs in one project file).
- ❌ **TL-71 series-envelope-mesh**: the egui mesh of quads and strips (`series::Band`, `series::quad`, `series::strip`)
  left with the egui painters; replaced by GPU lane bodies (TL-95): `eventfull_gpu/src/series.rs` over ve_gpu
  `Batch::columns`.
- ❌ **TL-88 egui-lane-body-painters**: lane bodies drawn as egui shapes and tessellated by egui go with drawing them on
  the GPU directly (P2555#23nov-2029); their per-frame allocations (the hatch's bands, meshes grown without a reserve,
  the tessellator's output) are left as they are until then.
- ❌ **CORE-1 Track**: removed with `eventfull_legacy`; events tracks of the store (CORE-19). Host-time pushes:
  P2555#20nov-0714.
- ❌ **CORE-2 Track queries**: removed with `eventfull_legacy`; `EventReads` by range and ordinal, `ItemRef`.
- ❌ **CORE-3 Track mutation**: removed with `eventfull_legacy`. Growing spans: P2555#20nov-0714b; timeshift as a map
  segment (P2555#14nov-2105).
- ❌ **CORE-8 Event generator**: removed with `eventfull_legacy`; `eventfull_datagen` and `eventfull_samples`.
- ❌ **CORE-9 Ty and BinaryFormat**: removed with `eventfull_legacy`; item types are wire_weaver types (CORE-63).
- ❌ **CORE-10 Instant/Duration**: removed with `eventfull_legacy`; `eventfull_time` (CORE-62).
- ❌ **CORE-18 fill-track generator**: removed with `eventfull_legacy` and the tests that used it.
- ❌ **CORE-12 Count with saturating_add**: `TrackStats` is gone with `eventfull_legacy`.
- ❌ **CORE-13 Lazy stats**: `TrackStats` is gone with `eventfull_legacy`.
- ❌ **CORE-14 timeshift and active_ranges**: both gone with `eventfull_legacy`; capture state is P2555#20nov-0714c.
- ❌ **CORE-40 events-vanish-briefly**: the legacy `Track` it was seen on is removed; recheck once RockFace runs on the
  store (P2555#20nov-0744).
- ❌ **TL-1 TimelineView**: the legacy widget is removed with `eventfull_legacy`; the assembled widget over the store is
  widget-on-store (P2555#14nov-2105d).
- ❌ **TL-2 Pluggable per-protocol rendering**: removed with the legacy widget; decoders keyed by item type are TL-90.
- ❌ **TL-3 Hover and tooltips for event groups**: removed with the legacy widget; item and group tooltips are named on
  widget-on-store.
- ❌ **TL-4 User-type-id based decoders**: removed with the legacy widget; decoders by item type are TL-90.
- ❌ **TL-5 Skip painting tracks outside the visible rect**: legacy widget removed.
- ❌ **TL-6 Un-hardcode lane height**: legacy widget removed; lanes have their own size (eventfull_view lanes).
- ❌ **TL-7 Grid line spacing overflow**: the legacy grid is removed; the ruler (TL-47) replaces it.
- ❌ **TL-8 f16/f64 in the float renderer**: legacy plot removed; series lanes (TL-45).
- ❌ **TL-9 Delta events as a directional marker**: legacy widget removed; instant glyphs (TL-44).
- ❌ **TL-12 double-click-reset-dead**: legacy widget removed; double-click fits is named on widget-on-store.
- ❌ **TL-14 stacked-group-tooltips**: legacy widget removed; tooltips are named on widget-on-store.
- ❌ **TL-36 bottom-track-hidden**: legacy widget removed; a scroll area reaching the bottom lane is named on
  widget-on-store.

- ❌ **CORE-5 SharedTrack / Timeline**: superseded by the store (`eventfull_store`, CORE-19). The `Arc<RwLock<Track>>`
  wrapper and `Timeline`, a synced map of tracks shared between a producer task and the UI, are removed with tokio from
  `eventfull_legacy`; a `Track` is plain data its owner shares, and `TimelineView::ui` takes `&Track`s.
- ❌ **CORE-6 TrackSink / dispatcher**: superseded by the store (`eventfull_store`, CORE-19). The channel-based handle
  that submitted events to a `SharedTrack` from another thread through a tokio dispatcher task is removed.
- ❌ **CORE-16 `recv_many` for the dispatcher channel**: the dispatcher is gone (CORE-6).
- ❌ **CORE-17 start-from-ignored**: the async `event_generator` loop that ignored `Settings::start_from` is removed;
  `Generator` (CORE-8) starts at `start_from`.

- ❌ **CORE-21 runtime-user-types**: superseded by CORE-63. Item types are wire_weaver types from API bundles, named by a
  `TypeRef` (bundle hash, crate version, type path), so a file carries its own types.

- ❌ **eventfull_table**: a `cargo new --lib` stub (unimplemented, commented out of the old repo's own workspace) from
  the pre-IOWeaver prototype, reachable in git history (`crates/eventfull_table` at the `cde206f` graft point) but not
  carried forward as a current crate.
- 💡 **basic_timeline_view example**: the pre-IOWeaver prototype's `examples/basic_timeline_view` (`eframe` demo app)
  targets the removed `Timeline`/`TimelineView` API. Reachable in git history at the same graft point; porting it
  forward to a current example is an idea, not scheduled.
