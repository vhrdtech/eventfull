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
- **Entries** are grouped by area and sorted by ID. Each is a heading line (status, ID, slug), then at most four
  bullets: what it does, `Where:` (files, task refs), `Tested:` (test files and names), `Open:` (what is missing);
  a 🐛 adds `Bug:`. Details and history go to the CHANGELOG and the design docs, not here.
- When finishing work, update the entry in the same commit: mark it ✅ and name the code and tests. Don't delete done
  entries. Entries that turn out obsolete go to [Dropped and superseded](#dropped-and-superseded) with a one-line
  reason.
- A bug you find but don't fix gets an entry (🐛 on the feature, or a new item) with what triggers it.
- Small code-level gaps stay as `TODO` comments; only those that limit users or block a feature get an item.
- Entries from the [survey of other tools](#survey-of-other-timelines-13-oct-2026) and the
  [consumers' trackers](#where-the-collected-items-come-from) name their source in git history before 3 Dec 2026.

## Crates

| Crate | Role |
|---|---|
| `eventfull_core` | The contract as wire_weaver types: track identity, runs and run records, the `Project` calls, user items, media refs. No I/O. |
| `eventfull_time` | Clocks with exact rates and resolutions, ticks, spans, periods, clock maps with error bounds, epochs and axis anchors. no_std with alloc, builds for WASM. |
| `eventfull_picture` | The picture contract of decoders: pictures in checked planes (I420, NV12, gray, RGB, RGBA), YUV colour, a frame index, `VideoRead`. no_std, builds for WASM. |
| `eventfull_sound` | The sound contract of decoders: interleaved sound buffers, their shape, audio stream info, `SoundRead`. no_std, builds for WASM. |
| `eventfull_ffmpeg` | FFmpeg behind the media contracts (native, the one crate linking it): `VideoRead` and `SoundRead` over any file, frames and sound of any range, hardware decode on VA-API and CUDA, a probe. |
| `eventfull_image` | Still pictures: PNG and JPEG decoded to pictures, a still or a folder of stills as a `VideoRead`, JPEG encoding. Pure Rust, builds for WASM. |
| `eventfull_symphonia` | Sound files: WAV and FLAC read through symphonia as a `SoundRead` and as raw blocks; `Reshape` reads any `SoundRead` at any rate and channels. Pure Rust, builds for WASM. |
| `eventfull_packets` | Media packets on tape: the packet track, its writer, its reader, its keyframe index and its frame index. |
| `eventfull_packets_ffmpeg` | FFmpeg over the packet track: a pump's and an encoder's packets onto it, and its mapped file as FFmpeg's packet source. |
| `eventfull_player` | A media player: decode ahead on threads, the sound device as the clock, seek, scrub, J/K/L speeds, reverse. |
| `eventfull_audio_in` | The audio input contract as wire_weaver types: formats as the device gives them, probes, device state, blocks with device position and flags, events, refusals; the capture ring; what a recording keeps of its source and blocks. No I/O. |
| `eventfull_audio_record` | The audio input recorder: a capture stream's samples, block times and events onto a store run, as the device gave them, and read back. |
| `eventfull_camera_in` | The camera input contract: cameras, formats, controls, frames with their times, events, refusals; a fake camera. No I/O. |
| `eventfull_camera_v4l2` | Cameras on Linux through Video4Linux behind that contract; `eventfull_v4l2_sys` its `unsafe` calls, `eventfull_sysfs` its reads of sysfs. |
| `eventfull_audio_wasapi` | WASAPI exclusive capture on Windows behind the audio input contract: probes format by format, device state, an MMCSS capture thread. |
| `eventfull_audio_out` | Sound out for the player through cpal: the device's play position as the player's clock, a lost device. |
| `eventfull_store` | Runs in one project file (or in memory) through ww_tape, high-rate tracks in stream files of their own: written deterministically, read back by range, followed by another process, recovered after a crash, salvaged after damage. |
| `eventfull_locations` | Storage locations of an app's projects over several drives: markers, online state, free space, the new-projects target, discovery at mount points, a finder by project id. |
| `eventfull_module_api` | What a module (a separate program that serves a contract) says about itself: shape, contracts, settings groups, needs, checked before use. no_std, builds for WASM. |
| `eventfull_module` | The kit of a module's author: a contract served on standard input and output, the shape file. |
| `eventfull_module_host` | The host of modules: finds, allows, confines, starts and ends them, merges their settings. Settings and shapes build for WASM. |
| `eventfull_module_trial_api`, `eventfull_module_trial` | Tests only: a small contract, an honest and a hostile module of it. |
| `eventfull_module_kit`, `eventfull_module_client`, `eventfull_program_testkit` | What the kits, the clients and the tests of every contract share. |
| `eventfull_step_module`, `eventfull_reader_module` | The kits of the authors of steps and readers: a work as one async function. Build for WASM. |
| `eventfull_table_host`, `eventfull_table_client`, `eventfull_table_program` | The app's side of steps and readers (builds for WASM), those that are programs, and their `main`. |
| `eventfull_table_testkit`, `eventfull_table_trial` | Tests only: the check every module of steps or readers passes, honest and hostile modules. |
| `eventfull_dataset_blocks` | Tables of `eventfull_dataset` as steps and readers send them, and back. Builds for WASM. |
| `eventfull_export_api` | The contract of the export modules: formats, requests, blocks of tables, samples, CAN frames and levels, the bytes given back. no_std, builds for WASM. |
| `eventfull_export_module` | The kit of an export format: `Format`, `Writer`, `Files`, the shared settings, exact values as text; checks every request and block. |
| `eventfull_dataset` | Tables whose rows are no times, and grids: columns with a unit and a role, conditions, reads of a range, an every-nth or a peak-keeping selection. Builds for WASM. |
| `eventfull_dataset_view` | What a table or a grid looks like without egui: plots of any column against any other, maps and cuts, families, limits. Builds for WASM. |
| `eventfull_curve` | Steps on a curve of numbers: spikes, baseline, smoothing, ripple, normalising, cutting, resampling, finding bands and fitting them with errors. no_std, builds for WASM. |
| `eventfull_feed_api` | The contract of a block feed: attach with positions and limits, frames of definitions, blocks, gaps, marks and ends. no_std, builds for WASM. |
| `eventfull_feed` | Both ends of a block feed without I/O or clock: sender, checking receiver, readers and writers for authors, a carrier in memory for tests. Builds for WASM. |
| `eventfull_feed_store` | Joins a block feed to a store: tracks of a run as a source, a run as a sink. |
| `eventfull_async` | Runtime-neutral futures and streams over a store: wait for changes and for items without blocking a thread. |
| `eventfull_view` | The view model without egui: view state, a shared view context, the saved layout, lanes, commands and edit intents. |
| `eventfull_marks_api` | The contract of a window with whoever answers it about a project: asks, pages, stamps, news, the messages of a link, every limit. no_std, builds for WASM. |
| `eventfull_source` | A project as a window sees it, wherever it lies: the trait `ViewSource`, `FarSource` over a link, pages joined and checked, an app's own edits over the answers. Builds for WASM. |
| `eventfull_home` | An open project that answers windows: asks to pages, `Home` for windows over links with a grant each, the source of a window in the same program. Builds for WASM. |
| `eventfull_source_testkit` | Tests only: what every `ViewSource` promises, as tests over a made-up project. |
| `eventfull_query` | Typed questions over a project or a single tape, with answers that serialise: tracks, runs, what a result was made from, why it is stale, items, figures. No egui, builds for WASM. |
| `eventfull_query_mcp` | Those questions as MCP tools for agents, over any byte stream: replies of a bounded size, texts of a file marked as data. |
| `eventfull_project_args` | The command line of `ef`, a type per command with the question it asks, live completion. |
| `eventfull_project_cli` | Binary `ef`: the questions from a terminal as tables or JSON, `check`, and the MCP server (not published). |
| `eventfull_datagen` | Seeded synthetic workloads (bursty traffic, jittered and exact periods, frames, sparse events, spans) for tests, demos and benches. No dependencies. |
| `eventfull_samples` | Seeded sample runs written to a store, cached once per process, for tests, the gallery and benches. |
| `eventfull_sample_decoders` | Decoders of the samples' tracks: CAN frames as labels, colour categories and packets; generated video as a frame source. |
| `eventfull_selfperf` | eventfull's own frame times, store read times, memory and ingest rate recorded as tracks of a run. |
| `eventfull_evolution` | The wire_weaver evolution check of the saved data, and the save of its snapshots at a release. |
| `eventfull_coverage` | Binary `eventfull-coverage`: line coverage of an lcov file per crate, as a Markdown table (not published). |
| `eventfull_store_ops` | Tests only: a store's operations as data, a naive model, a check of a memory and a file store against it; the fuzz corpus. |
| `eventfull_testalloc` | Tests only: a counting global allocator, per thread. |
| `eventfull_film_trial` | Tests only: damaged and cut films, and the body of their fuzz target. |
| `eventfull_export_video` | Frames and sound as an MP4 film, written as it grows, and single frames read back. |
| `eventfull_testfork` | Tests only (unix): a child forked and held at a chosen point, to force the races a fork opens. |
| `eventfull_benchmarks` | Benchmarks of time codecs, live append, store reads and lane rendering, with allocations per frame (binary, not published). |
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
  - `EventReads::segments` groups items too close to tell apart into nested aligned blocks, so lanes draw bounded
    segments; `ChunkChecks::Overview` reads no chunk (CORE-81).
  - Where: `eventfull_store/src/read/segments.rs`.
  - Tested: `eventfull_store/tests/it/segments.rs` (proptest against a naive model, cases S1 to S12).
- ✅ **CORE-7 repeating-sequences**
  - `RepeatFinder` finds repeated runs in a track's items, batch and live alike; held payload bounded by
    `history_bytes_max`.
  - Where: `eventfull_store/src/repeating.rs`.
  - Tested: unit tests in `repeating.rs` (R1 to R10); `eventfull_store/tests/it/repeating.rs`; bench `repeating`.
  - Open: writing the result as a derived unsaved run (waits for RS3).
- ✅ **CORE-15 repeats-compare-flags**
  - `RepeatOptions::compare_flags` makes items' flags part of a repeat's match; off by default.
  - Where: `eventfull_store/src/repeating.rs`.
  - Tested: `repeating.rs` unit tests `repeat_flags_in_or_out_of_the_key`, `repeat_flags_propagated_when_asked`.
- ✅ **CORE-19 save-load-file-format**
  - Runs are saved as ww_tape piece chains in a project file and stream files (CORE-121); `ChainReader` and `RunReader`
    read them, `ReadMode::Salvage` past damage.
  - A sector lost anywhere but in the file's first lets the project be read. An index or a close that doesn't read loses
    nothing: a scan finds its blocks, and `EntriesLost::indexes` tells of it. The first sector names the project, so
    without it an open is refused (`NotAProject`). An open to write goes on past the lost end of an older writer
    (CORE-273).
  - A reopened run goes on after the last item written, also when that one is damaged: a tree block, an index page or
    the run's close names the end. Where none does, the reopen is refused (`RunRefused::EndLost`), and the run still
    reads.
  - Blank bytes at a file's end held records that never reached the disk: a state's value before them is told as unsure
    (`whole` is false) until the next writer cuts them off.
  - Entries lost at the very end of the file look as after a crash: no damage is told, and their places are taken again.
    Of those lost before a later close or index, no place is given again: the next entry passes over as many as the lost
    bytes could hold.
  - Where: `eventfull_store/src/write/mod.rs`, `layout.rs`, `read/mod.rs`, `gaps.rs`, `project/next_item.rs`.
  - Tested: `tests/it/cut.rs`, `salvage.rs`, `determinism.rs`, `round_trip.rs`, `lost_sector.rs` (each sector of a
    project's files lost in turn).
- 🚧 **CORE-20 track-compression**
  - A series track's sample codec is chosen per track (`RunWriter::add_series_track`); default delta or ALP, raw in a
    stream file.
  - Where: `eventfull_store/src/series.rs` (`default_codec`).
  - Open: float XOR; a live XOR-diff for analog tracks.
- 📋 **CORE-22 per-record-metadata**
  - A metadata column of a declared width per events track, such as the decoded message type.
  - Open: the column; items carry only 32-bit `flags` and relation values (`EventsWriter::push_related`).
- 📋 **CORE-23 aggregate-operators**
  - One aggregate operator (min, max, average, sum, count) over any track and time range.
  - Open: the operator; `EventReads::count` and `SeriesReads::summaries` cover parts.
- 📋 **CORE-24 query-filter**
  - A generic filter operator of expressions with a query language on top; first use: search by number, exact or in a
    range.
  - Open: all of it, filtered-only views and click-to-filter-out included; sequences are CORE-46.
- 📋 **CORE-25 sql-query**
  - SQL queries over the store.
- 🚧 **CORE-27 sub-ns-timebase**
  - Each track counts ticks of its own exact-rate `Clock` (CORE-62), 1 ps included; a run defines several
    (`RunWriter::add_clock`).
  - An edge of a 1 ps or 1 fs clock has an exact place on a 1 ns clock: `Moment` (CORE-62). The view's cursor, selection, snaps and jumps hold it (TL-396). Lanes of digital signals draw on it (TL-394).
  - A view that ends past a clock's last tick (2 h 34 min at 1 fs) reads up to that tick (`ClockMap::pieces`, `image`).
  - Open: tracks across epochs (`EpochChain`, `WideTick`) for captures past an i64 of ticks (about 106 days at 1 ps).
- 🚧 **CORE-28 clock-domains**
  - Clocks, maps with error bounds and manual map segments relate clock domains (CORE-62, CORE-125); `Tracks::has_path`
    finds a join.
  - A manual segment may be one-way (an edit of a source); core wire w3.2. A map track holds an estimated map as
    `MapItem`s, its pair in the dimensions (`eventfull_core/src/map_track.rs`).
  - `Store::clock_graph` takes per pair the map track, else the runs' maps (a differing one is a conflict), with the
    manual segments in force. The pairs form a forest: a map closing a loop is left out and named, a manual one
    refused. A route composes the path's maps and reports them; a one-way map is walked forward only.
  - A manual segment from a tick on shifts a track's tail without rewriting an item (legacy `Track::timeshift`).
  - Where: `eventfull_store/src/clock_graph.rs`, `map_track.rs`. Tested: `eventfull_store/tests/it/clock_maps.rs`.
  - Each run's data goes through that run's own maps first (CORE-235).
  - `MapFit` fits pairs of ticks seen on both clocks (a capture's frames and their arrival) into continuous segments
    within an error bound, the nominal rate kept where the pairs allow; a producer pushes them to a map track.
    Where: `eventfull_time/src/map/fit.rs`. Tested: its unit tests; `eventfull_packets/tests/it/host_map.rs`.
  - Where: `eventfull_store/src/catalogue/mod.rs`, `timeline.rs`; eventfull_view `ruler/clock.rs`; TL-23 the widget side.
  - A series lane draws through a map from its clock to the axis' (`SeriesLaneInput::map`), each piece by its own
    segment, a replay twice (`eventfull_view/src/series/through.rs`, tested in `tests/it/series_through.rs`).
  - Event and state lanes draw through a two-way map to the axis' clock (`EventLaneInput::map`); an item in a gap of
    the map is not drawn (`eventfull_view/src/lane_map.rs` `Place`, tested in `tests/it/events_through.rs`).
  - `TimelineTrack::items_through` reads a track by a range of another clock through a route: each item's mapped
    times and error bound, an item from a gap counted (`eventfull_store/src/through.rs`, tested in `tests/it/through.rs`).
  - Two hosts' runs, each on its clock mapped to the reference, on one axis: `eventfull_samples::hosts`, the gallery's
    "Two hosts' clocks" page, `eventfull_timeline/tests/ui/hosts.rs`.
  - Open: event lanes through a one-way map (`EventLaneError::OneWay`); hover, jump and selection on another clock
    (TL-23); stretch-to-fit with a warning; clock sync over CAN.
- 🚧 **CORE-29 wall-clock-timestamps**
  - The wall clock is a `Clock` with `ClockOrigin::UnixEpoch`; a jump is a new map segment, a backward step a gap
    (CORE-62).
  - Open: a writer noticing and reporting a jump; RockFace's move off `Instant` (its BUG-5 drift is likely the same).
- 📋 **CORE-30 track-clear-rewind**
  - Clear all tracks and rewind to 0, keeping the last run when one is running.
- 📋 **CORE-31 track-error-notes**
  - A place on a track for errors about the track, not one event: a decoder output that failed to serialize, a bad
    import row.
- 🚧 **CORE-32 timing-instrumentation**
  - Self-performance tracks record UI pass, layout, store read and parse time and ingest rate (TL-69, CORE-95).
  - The store marks its own operations with `logweaver_marks`, off until a filter selects them; the trace panel shows them
    (TL-382). No mark names a file: a piece is its number.
  - At `info`: `store.project.open`, `store.project.entries`, `store.run.open` and `store.run.further` (stream files opened), `store.clocks.name`; of another PC's bytes
    `store.remote.wait` (offset, bytes, whether they came), `store.remote.ask`, `store.remote.came`.
  - At `debug`: `store.read` (piece, offset, bytes), `store.parse` (items), `store.index.page`, `store.seal` (track, items,
    bytes; a grid's without bytes), `store.seal.wait`, `store.log.write`, `store.lock.wait` (10 us or longer, the lock's
    name), `store.cache.miss`, `store.files.miss`, `store.residency`. At `trace`: `store.cache.hit`, `store.files.hit`.
  - Cost at the store's own places: at most 2 ns while no filter selects a mark, 40 to 75 ns recorded; a lock that is free
    costs nothing. A read of a store whose marks are off costs 4 ns more, as its thread is kept silent for the file below.
  - Gauges: `store.cache.bytes`, `store.cache.hits`, a value for each store and one for the readers without a store.
  - Open: the trace panel shows no gauges until logweaver's writer keeps them (its CAP-6).
  - `ProjectOptions::marks` turns a store's marks off, for the store that holds the trace. `store.remote.came` stays: the
    thread that brings the bytes serves every store of its folder.
  - Where: `eventfull_store/src/marks.rs`, `src/sync.rs`, `src/read_times.rs`; `eventfull_remote_store/src/file.rs`.
  - Tested: `eventfull_store` `tests/it/marks.rs`, `src/sync.rs`; `eventfull_remote_store` `tests/it/marks.rs`.
  - Open: a writer's ingest time is not recorded, only benched (`store-live`, `blocking`); feeds TL-34.
- 💡 **CORE-33 contiguous-array-iteration**
  - Reads return contiguous arrays for vectorized processing, with a speed comparison.
  - Open: event reads give one item at a time (`EventReads::times`); series reads already give runs (`SamplesRead`).
- ✅ **CORE-34 parallel-segment-inject**
  - `RunWriter` hands out one writer per track (`EventsWriter`, `SeriesWriter`), each sealing chunks on its own thread.
  - Where: `eventfull_store/src/write/mod.rs`.
- 🚧 **CORE-35 bit-tracks**
  - A series of `bool` samples is stored 8 per byte (ww_tape `Element::Bool`).
  - Open: the series lane refuses a `Bool` series (`SeriesLaneError::Element`, eventfull_view `series/mod.rs`); 2-bit
    values.
- ✅ **CORE-36 periodic-data-tracks**
  - `SeriesWriter` takes fixed-rate frames in batches (`push_samples`, `push_flagged`), seals 1 MiB chunks, feeds
    summaries.
  - Where: `eventfull_store/src/series_writer.rs`, `series.rs`; wire_weaver STD-133.
  - Tested: `tests/it/fixed_rate.rs`; bench `series-ingest`.
  - Open: no direct I/O, no sync off the writing thread; sealed chunks not handed to live readers in place.
- 💡 **CORE-37 expression-tracks**
  - A math expression producing a track from another, compiled to wasm, a JIT-able script language or Python.
- 💡 **CORE-38 event-compacter**
  - Group similar events: the first few, "… N similar", then the latest; recognise polling and keep-alive loops.
  - Open: wiring `RepeatFinder` (CORE-7) to a view (IOWeaver ANA-1).
- 📋 **CORE-41 kind-statistics**
  - Per kind of event (CAN id, protocol id, I2C address): totals since a mark, recent count, neighbours' times,
    frequency; builds on CORE-23.
- 💡 **CORE-42 time-density-index**
  - An index of times and the event count around each.
  - Open: what it adds over segmentation (CORE-4) and block summaries (CORE-81), which already count per window.
- 📋 **CORE-43 triggers**
  - Trigger on a count of events within a window, and on a sequence of events.
- 💡 **CORE-44 causality-analysis**
  - "Probably caused by / causes" with a confidence, learned from user events (TL-25) marked positive and negative.
- 🚧 **CORE-45 state-tracks**
  - State transitions are an events track with `TrackRepeat::State`, read with `ChainReader::state_at` (CORE-74); the
    timeline draws them as coloured bands (TL-46).
  - Open: the state decoder that reads input signals, such as power rails, as a state.
- 📋 **CORE-46 structural-search**
  - Search for a sequence of events across tracks; extractors that know a protocol come from the app, the engine is
    here.
  - Open: a strict syntax covering all cases, as expressions or function calls.
- 📋 **CORE-47 virtual-events**
  - Events from configurable conditions or a structural search (CORE-46), written to a track to view on the timeline.
- 🚧 **CORE-48 late-events-backfill**
  - An item before its track's newest final item goes to the run's backfill run; the timeline reads both as one layer
    (CORE-70).
  - Where: `eventfull_store/src/write/mod.rs`; CORE-71, CORE-85.
  - Open: the app side: reload after a lost connection, SD card pulls, ranges not pulled yet (TL-26).
- ✅ **CORE-222 export-base**
  - A `Source` gives a track in blocks, `Exporter` takes them to a module (CORE-230) and its bytes to files off the UI
    thread: progress, stop, no half file, typed errors, a preview of the first rows. The module's answers are checked.
    Values are exact: integers, decimals, ratios and ticks never pass through a float. What a format cannot hold it
    names before, as a `Loss`. Not recorded differs from empty and from 0.
    Formats: CSV, tab-separated text, XLSX with the facts on a second sheet. `SamplesTable` shows samples as a table,
    `GridTable` a grid as a row for each step and place. A workbook refuses more rows than its sheets hold before the start.
  - Where: `crates/modules/eventfull_export_host`, `crates/modules/eventfull_export_text`, `crates/modules/eventfull_export_xlsx`; their tests'
    tables and samples in `crates/fixtures/eventfull_export_testkit`.
  - Tested: `eventfull_export_text/tests/it/`, `eventfull_export_xlsx/tests/it/`.
- ✅ **CORE-226 export-json**
  - A table as one JSON object: title, facts, columns, and a line per row. Whole numbers digit for digit, written in
    pieces.
  - Where: `crates/modules/eventfull_export_json`.
  - Tested: `eventfull_export_json/tests/it/`, read back by serde_json.
- ✅ **CORE-227 export-sound**
  - Samples as WAV (RF64 past 4 GiB, `bext`, `LIST INFO`) and FLAC (Vorbis comments), in the type they were recorded in.
  - Frames missing are silence, told before with how many.
  - Where: `crates/modules/eventfull_export_sound`.
  - Tested: `eventfull_export_sound/tests/it/`, read back by symphonia.
- 📋 **CORE-228 export-parquet**
  - A table as typed Parquet columns with units and dates, Snappy, without arrow.
  - Waits for a release of the crate `parquet` without chrono, which is unmaintained (RUSTSEC-2026-0543).
- ✅ **CORE-229 export-npy**
  - Samples as an `.npz` archive that `numpy.load` opens: the samples, the rate, the gaps and the facts. A grid, such as a
    spectrogram, as an array of time and frequency with the places of both axes.
  - A table as an array a column. A missing value is NaN in floats; other columns say it in an array `NAME_missing`.
  - Where: `crates/modules/eventfull_export_npy`.
  - Tested: `eventfull_export_npy/tests/it/`, read back by another parser.
- ✅ **CORE-244 export-arrow**
  - Samples or events as an Arrow IPC file, not compressed, so Polars, pandas and DuckDB can map it into memory.
  - Stored numbers stay as they are, with the scale and unit in the field's metadata; 24 bits are in 32.
  - Runs stand apart: a column says the run, no batch holds two, and runs with other columns are refused. A gap is a jump of
    the frame's number, and the footer lists it.
  - Batches have at most 65,536 rows. The metadata names the runs, their devices, clocks and facts.
  - Where: `crates/modules/eventfull_export_arrow`; its README lists the metadata.
  - Tested: `eventfull_export_arrow/tests/it/`, read back by the reader of the arrow crates.
- ✅ **CORE-230 export-modules**
  - One contract for every export format, in the app or in a program of its own: `check` names files and losses, `begin`,
    `write` a block, `finish`, `take`, `cancel`. A module answers with bytes; the app alone touches files.
    A track is a table, samples, CAN frames, levels or a grid over time and one more axis, with exact numbers.
    `Formats::read` takes untrusted bytes. A format says how it is previewed (its text, a table, sound, arrays, or not at
    all), and `check` answers what the files will be: length, shape, type, size.
    An author writes `Format` and `Writer`; the kit checks each request and block before they see it.
  - `eventfull_export_program::run` makes a program of a module. `ExportProgram` starts one the person allowed and is an
    `ExportModule` like one built in; a call past the limit ends it, and the error holds how it ended.
  - Where: `eventfull_export_api/src/`, its limits in `limits.rs`; the kit in `eventfull_export_module/src/`;
    `eventfull_export_program/`, `eventfull_export_client/`.
  - Tested: `eventfull_export_api/tests/it/`, `eventfull_export_testkit/tests/it/`; `check_module` of the testkit, which
    every format passes: all kinds and bounds, wrong blocks, a stop at each step. `check_program` does the same over a
    program's input and output. `eventfull_export_trial/tests/it/`: started, confined, stuck, in a panic.
- ✅ **CORE-231 export-can**
  - Frames of one or more CAN buses as a candump log, as Vector's ASC and as pcapng for Wireshark, merged by time.
  - Where: `crates/modules/eventfull_export_can`.
  - Tested: `eventfull_export_can/tests/it/`, each format read back.
- ✅ **CORE-232 export-vcd**
  - Levels of digital signals as a value change dump for GTKWave, Surfer and PulseView. Not recorded is `x`, and the last
    time of the file is the end of the span.
  - Up to 1024 signals, as many as a track of levels has in the export contract.
  - A bank of digital signals (CORE-284) is the format `vcd-signals` over recorded blocks (`ShapeKind::SignalBlocks`): its
    scopes, vectors, `x` and `z`; `L`, `H`, `W`, `U` and `-` as the nearest of the four, named in the losses.
  - A run aborted or cut by a crash exports what came, then `x`, and the losses say why.
  - One bank per export. Names of values, types of signals and other kinds of scopes are not written, and are named so.
  - Where: `crates/modules/eventfull_export_vcd`.
  - Tested: `eventfull_export_vcd/tests/it/`.
- ✅ **CORE-233 export-mf4**
  - Tables, samples and CAN frames in one ASAM MDF 4 file, typed, with units and times; a program of its own.
  - Where: `crates/modules/eventfull_export_mf4`.
  - Tested: `eventfull_export_mf4/tests/it/`, read back by `mdf4-rs`.
- 📋 **CORE-49 import-export-formats**
  - Export tracks to CSV, XLS, JSON, RON and Matlab; import VCD and others; generic parts of IOWeaver's importers move
    here.
- ✅ **CORE-50 bucket-downsampling**
  - `ChainReader::series_summaries` reads min, mean, max nodes per level; `series_columns` folds them into exact nested
    columns.
  - Where: `eventfull_store/src/read/series_summaries.rs`, `read/series_columns.rs`.
  - Tested: `tests/it/fixed_rate.rs`, `tests/it/series_verdicts.rs`
    (`float_columns_fold_infinities_and_nan_as_the_nodes_hold_them`); bench `series-sweep`.
- ✅ **CORE-51 sync-track**
  - Synchronous store API: live chunks (`LiveTrack`), `LiveRun::snapshot`, `Store::subscribe`, a live log; other
    processes follow.
  - Where: `eventfull_store/src/live.rs`, `notify.rs`, `livelog.rs`; recovery is CORE-121, `Store::memory` CORE-126.
  - Tested: `tests/it/live.rs`, `follow.rs`, `livelog.rs`, `procs.rs` (two processes); bench `store-live`.
- 🚧 **CORE-52 event-links**
  - Typed links between events on any track: relations declared per track (ww_tape `RelationDef`), read by
    `Relations::value` and `find`.
  - Where: `eventfull_store/src/read/relations.rs`, `relations.rs`; written by CORE-53.
  - Tested: `tests/it/relations.rs`.
  - Open: following a valued link to another run's item in one call; arrows between linked events (TL-52).
- ✅ **CORE-53 parent-child-events**
  - `EventsWriter::push_related` stores one u64 per relation; `Relations::find`, `children`, `parent_item` look up by
    value.
  - Where: `eventfull_store/src/events.rs`, `read/relations.rs`; `Store::context_at` (CORE-87); relations design R3-2.
  - Tested: `tests/it/relations.rs`; bench `relations`.
  - Open: drawing as nested lanes (TRK-8).
- 🚧 **CORE-54 bucket-representative**
  - Zoomed-out groups (`Segment::Group`) carry count, first start, latest end and flags OR, in nesting `2^k` blocks
    (CORE-4).
  - Where: eventfull_timeline `widget/list/mod.rs`.
  - Open: a representative item per segment (longest or most severe) and its rate; drawn by TL-42.
- ✅ **CORE-55 last-at-or-before**
  - `EventReads::last_at_or_before` gives a track's last event at or before a time (CORE-77); feeds TRK-2 and IX-15.
  - Where: `eventfull_store/src/read/events/mod.rs`.
  - Tested: `tests/it/event_reads.rs` (against a naive model).
- 🚧 **CORE-56 retention-ring-buffer**
  - Keeps the last N bytes of a memory project (`MemoryBound`); dropped stretches recorded (`Dropped`) and drawn.
  - Where: `eventfull_store/src/project/memory.rs`, `live.rs`; pruning CORE-133, compaction CORE-134.
  - Tested: `tests/it/memory.rs`, `gaps.rs`, `prune.rs`, `compact.rs`; eventfull_view `tests/it/dropped.rs`.
  - A run in memory keeps its last minutes by a call after each write (CORE-255).
  - Open: a bound by time in a project of several runs; retention in a project file; the trigger window (CORE-43); capture ranges (TL-26).
- 🚧 **CORE-57 severity-model**
  - A track's `FlagTable` (eventfull_view `events/mod.rs`) names flag bits with a `Severity` (`Normal`, `Warning`,
    `Error`).
  - Open: a note severity, groups (checksum, malformed), counts and muting per kind; AX-10 uses it.
- 💡 **CORE-58 several-timestamps-per-event**
  - One event holds device time, host receive time and a sequence index, any of them driving the axis (TL-58).
  - Open: per-item times; an item has one start and end, and maps (CORE-28) relate whole clocks.
- 💡 **CORE-59 decoder-field-schema**
  - Decoders describe events: field paths (TBL-6), a kind key, labels long to short (TL-43), a "boring" mark (TL-57).
  - Where: eventfull_view `decode/` (`Decoder` per item type, TL-90).
  - Open: field paths, a kind key, the boring mark.
- 💡 **CORE-60 capture-filter**
  - Drop events on ingest by a filter; low priority, since tools advise keeping everything and filtering the view.
- 💡 **CORE-61 view-time-duration-filter**
  - Hide events shorter than a minimum on one track, at query time, adjustable after the capture.
- ✅ **CORE-62 time-types**
  - Crate `eventfull_time`: `Clock`, `Tick`, `TickSpan`, `Period`, `ClockMap` with exact inverse and composition,
    `EpochChain`, `AxisAnchor`; no_std, wasm32.
  - One-way maps (`ClockMap::one_way`) map several source ranges onto one and convert forward only; `ClockMap::pieces`
    gives the source ranges over a target span, `Mapped::order` orders two points within their error bounds (CORE-28).
  - `Moment`: an exact point between ticks, a tick and a fraction. `MapSegment::map_moment`, `ClockMap::convert_moment` and
    their way back refuse what the map lacks and tell where they rounded; `ExactTicks` is the difference of two.
  - Where: `crates/model/eventfull_time/src/`; wire forms under feature `shrink_wrap` (`wire.rs`, wire `w1.2`, CORE-135).
  - `MomentDef` is the wire form of a `Moment`, with one encoding for equal moments; a bad fraction does not decode.
  - Tested: `eventfull_time/tests/it/` (`map_props.rs`, `moments.rs`, `wire.rs`, `exact_positions.rs`, `drift.rs`), `map/tests.rs`.
- ✅ **CORE-63 core-contract**
  - `eventfull_core` holds wire_weaver types only, no I/O: `TrackId`, `RunRecord`, `RunId`, the `Project` trait,
    `UserItem`s, media and hints types.
  - Where: `crates/model/eventfull_core/src/`; saved data on wire `w2.0` (CORE-135), snapshots by `eventfull_evolution`.
  - Tested: `eventfull_core/tests/it/round_trip.rs`, `evolution.rs`.
- 🚧 **CORE-64 run-single-file**
  - The project file holds every run's events tracks and slow series; `SeriesChain::Shared` puts any series there
    (CORE-69).
  - Open: aligned series chunks in the project file; conversions between a stream file's track and the project file.
  - Refs: time-storage Q43.
- ✅ **CORE-66 run-pointers**
  - `Store::put` shows a run over some tracks as their newest layer; `set_current` puts it whole, `withdraw` takes a put
    back.
  - Where: `eventfull_store/src/store.rs` (`check_put`, `read_checked`); CORE-119, CORE-121.
  - Tested: `tests/it/runs.rs`, `tests/it/timeline.rs` (`a_put_on_another_clock_is_refused`).
- ✅ **CORE-68 store-track-handles**
  - A write handle per track (`EventsWriter`, `SeriesWriter`) from `RunWriter::add_events_track`, `add_series_track`;
    threads write tracks at once.
  - Where: `eventfull_store/src/events.rs`, `series_writer.rs`, `write/mod.rs`, `live.rs`, `describe.rs`.
  - Tested: `tests/it/handles.rs`, `tests/it/determinism.rs`; bench `store-live`.
- ✅ **CORE-69 slow-series-shared-chain**
  - A series goes into the project file unless it asks for a stream file of its own (`SeriesChain::Own`), as a
    producer that needs one does (SDR, video). `SeriesChain::Auto` and `RunOptions::own_chain_bytes_per_s` (a
    declared-rate threshold that picked `Own` for it) are dropped: one project file unless a producer asks (owner,
    20 Dec 2026, breaking).
  - Where: `eventfull_store/src/series_writer.rs`, `write/mod.rs`.
  - Tested: `tests/it/handles.rs`, `tests/it/series.rs`.
- ✅ **CORE-70 timeline-layers-merge**
  - `Store::timeline` merges every track's put layers on read; a `Cursor` hands out `Batch`es and `Hole`s.
  - Where: `eventfull_store/src/timeline.rs`, `merge.rs`, `parts.rs`, `lineage.rs`; series by CORE-116.
  - Tested: `tests/it/timeline.rs` (property tests against naive models).
- ✅ **CORE-71 backfill-any-order**
  - A run's late items go to one backfill run whose chunks may overlap; reads merge them in order within
    `StoreOptions::read_alloc_bytes_max`.
  - `Store::straighten` writes a closed run and its backfill run as one ordered run; origin tracks map ordinals.
  - Where: `eventfull_store/src/merge.rs`, `parts.rs`, `straighten.rs`, `origin.rs`, `events.rs`.
  - Tested: `tests/it/timeline.rs`, `tests/it/straighten.rs`; bench `store-overlap`.
- ✅ **CORE-278 late-items-read-in-place**
  - `Store::read_joined` reads an events track of a run with its late items in place, in the timeline's order: by start, the run's
    own item before a late one of the same start. An item keeps the run and number it has.
  - Late items lie in the order they came, so their times are read once into an index of at most 28 bytes an item, its sums
    aside. No payload is read. `Store::late` reads a few chunks a call, those in view first, and counts the rest.
  - `Late` says what is not joined: items still to be read, chunks that do not read, a backfill run that is gone, too many.
  - Limits: `LATE_ITEMS_MAX` (4 Mi) a track; `StoreOptions::late_index_bytes_max` (256 MiB) for all tracks read together.
    Tracks no reader holds go first. Past a limit no late item is joined; `Store::straighten` writes the run in order.
  - Zoomed out, a late item joins the group of the run it falls into, or groups with its neighbours on a grid of ticks: no
    summary of the run is cut anew. A track without late items is read as before.
  - A state or keyed track keeps a late put in its run, read by tick. A series refuses a late stretch: its producer gets the
    error, and nothing of it is stored or counted. So does a signal bank (CORE-284) a change before its last one or its
    `advance`. A dataset's ticks are its rows, written in order: none comes late.
  - Lanes (TL-388), the table (AX-1), counts (AX-37), charts (AX-44), questions about a run (QRY-1) and producers (CORE-279)
    read this way; exports read the timeline (CORE-222), which has late items.
  - Over another PC (CORE-247) places come from the item tree and the index of late items: no chunk of the run is read for
    them. A leaf block whose times are not here counts the late items in it. One that reaches past its block is a group of
    one whose places are all those it may have; `JoinedReads::unplaced` names it. The late items' own times are asked for
    in one request for every backfill run, 64 chunks a turn while some are in view, then 1,024.
  - Where: `eventfull_store/src/read/joined/`, `near.rs` for another PC.
  - Tested: `tests/it/joined.rs`; property test over `eventfull_store_ops` against the timeline's read; bench `late-items`.
- ✅ **CORE-279 producers-take-late-items**
  - A producer over an events track that is closed reads its late items in place: rate, histogram and filter are exact.
  - Over a track still written, the filter copies a late item on as it comes; past the result's own window it is a late item
    there. Rate and histogram do not go back: they count what they leave out (`EventsProducer::late_left`) and note it on the
    result's track. Made again over the closed track, they are whole.
  - The run cursor and the feed count late items and do not send them, as before (FEED-4, FEED-5).
  - Where: `eventfull_follow/src/late.rs` (`LateInput`).
  - Tested: `eventfull_filter/tests/it/main.rs`, `eventfull_rate/tests/it/producer.rs`, `eventfull_histogram/tests/it/main.rs`.
- 📋 **CORE-280 late-items-amend-a-result**
  - A result made while its input was written will be amended by a run of its own over the windows late items fall into, put
    over the result there. The first result stays as it was written.
  - Until then a result that leaves late items out says how many (CORE-279), and a run over the closed input is exact.
- ✅ **CORE-72 store-on-ww-tape-writer**
  - eventfull_store writes through ww_tape: the project file by one `TapeMux` (CORE-121), each stream file as a
    `PieceChain`.
  - Where: `eventfull_store/src/chain.rs`, `project/resume.rs` (recovery at open).
  - Tested: `tests/it/recover.rs`, `tests/it/chains.rs`.
- ✅ **CORE-73 provisional-item-names**
  - An open item gets a `ProvisionalItem`, a sealed one an `ItemRef`; `Store::resolve` finds a provisional again.
  - Where: `eventfull_store/src/item_name.rs`.
  - Tested: `tests/it/timeline.rs` (`an_open_item_is_provisional_until_sealed_and_resolves_after_a_reorder`).
- ✅ **CORE-74 tape-format-1**
  - eventfull_store on ww_tape format 1: definitions go before the data that needs them; state tracks
    (`TrackRepeat::State`).
  - Where: `eventfull_store/src/chain.rs`, `read/mod.rs`.
  - Tested: `tests/it/chains.rs`, `tests/it/recover.rs`.
- 🐛 **CORE-75 live-hammer-append-slower**
  - `eventfull_benchmarks store-live`: one writer's append time against v0.12.1.
  - Bug: one writer without a reader appends at 130 to 162 ns, against 107 to 109 on v0.12.1. No ignored test.
  - Open: measure again at a lower load.
- ✅ **CORE-76 series-chunk-grids**
  - Each series chunk's head carries its `SeriesGrid`; `ChainReader::series_timeline` builds grids from heads alone.
  - Where: `eventfull_store/src/series_writer.rs`, `read/mod.rs`; ww_tape TAPE-3.
  - Tested: `tests/it/series.rs`, `tests/it/fixed_rate.rs`.
- ✅ **CORE-77 packed-event-reads**
  - `EventReads` queries an events track on its packed chunk bytes: lower bound, get, counts, scan, summary nodes.
  - Where: `eventfull_store/src/read/events/mod.rs`, `read/event_tree.rs`.
  - Tested: `tests/it/event_reads.rs`, `read/events/tests.rs`; bench `event-reads`.
- ✅ **CORE-79 store-read-path**
  - `ChunkCache` of `ParsedChunk`s, the chunk directory, one chunk check, and a `VerdictTable` per project file behind
    every read.
  - Where: `eventfull_store/src/read/chunk.rs`, `read/directory.rs`, `read/check.rs`, `verdicts.rs`.
  - Tested: `tests/it/damage.rs`, `tests/it/verdicts.rs`, `tests/it/series_verdicts.rs`; benches `read-path`,
    `series-read`.
  - `SeriesReads::verify` counts as checked a chunk of its range that its own timeline fails (TL-98 builds it first).
  - Open: no parsed cache on `ChainReader` for a closed run; mid-chunk payloads looked up item by item.
- ✅ **CORE-80 residency-read**
  - `EventReads::residency` and `SeriesReads::residency` give per column the chunks in RAM, on disk, unread or bad.
  - Where: `eventfull_store/src/read/residency.rs`.
  - Tested: `tests/it/residency.rs`, `tests/it/series_verdicts.rs` (`series_residency_shows_what_reads_found`).
- ✅ **CORE-81 segments-from-summaries**
  - `EventReads::segments` answers zoomed out from block summaries, reading no chunk; cuts nest across windows.
  - Where: `eventfull_store/src/read/segments.rs`, `read/pyramid.rs`, `read/chunk.rs`.
  - Tested: `tests/it/segments.rs`, `read/events/tests.rs`, `live.rs` (`the_cache_counts_block_sums`,
    `an_overview_of_a_reopened_run_gives_open_items_reaching_in`), and a seed of `eventfull_store_ops`.
- ✅ **CORE-82 open-chunk-reparse-check**
  - The open items' read path is inlined again (`ItemsIter::next`, `open_item`), back near v0.12.17's per-item cost.
  - Where: `eventfull_store/src/read/events/mod.rs`; bench `read-path`.
- ✅ **CORE-83 relation-contract**
  - eventfull_core's relation types: `InputCheckpoint` (`OpenRead`, `RangeHashed`), `LineageOff`, `RunRecord::aliases`.
  - Where: `eventfull_core`; store side CORE-85, CORE-87.
  - Tested: `eventfull_core/tests/it/round_trip.rs` (`input_checkpoints`, `a_run_record_reads_across_its_aliases`).
  - Open: late notices, a store runtime type (R3).
- ✅ **CORE-84 fork-held-locks**
  - A forked child holds no project lock: ww_tape_fs locks by the kernel's lock on the open file (CORE-121).
  - Tested: `tests/it/recover.rs` (`a_child_forked_without_exec_holds_no_project_lock`, `a_project_has_no_lock_file`).
- ✅ **CORE-85 final-items**
  - An open item is final once W later items exist (`EventsOptions::window`); earlier starts go to the backfill run.
  - Where: `eventfull_store/src/events.rs`, `live.rs`; `relations-format.md` (*The stable prefix*).
  - Tested: `tests/it/window.rs`, `tests/it/live.rs`.
- ✅ **CORE-86 count-over-lost-chunk**
  - `EventReads::count` gives lost chunks' ordinals apart from held items, and damage past the last chunk as
    `tail_damage`.
  - Where: `eventfull_store/src/read/directory.rs` (`gaps_in`), `ChainReader::lost_tail`.
  - Tested: `read::events::tests` (`a_lost_chunk_is_never_a_smaller_count`), `tests/it/salvage.rs`,
    `tests/it/recover.rs`.
- ✅ **CORE-87 input-lineage**
  - `RunWriter::open_input` gives an `InputReader`; the run writes `InputCheckpoint`s to `LINEAGE_TRACK` and
    `Store::verify_lineage` checks them.
  - Where: `eventfull_store/src/input.rs`, `write/mod.rs`, `claims.rs`, `checkpoints.rs`; `relations-format.md`.
  - Tested: `tests/it/input.rs`, `tests/it/claims.rs`, `tests/it/checkpoints.rs`; bench `inputs`.
- ✅ **CORE-88 index-only-late-refusal**
  - A track with `RelationValues::IndexOnly` is refused when added (`DescribeError::RelationNotBuilt`).
  - Where: `eventfull_store/src/describe.rs` (`check_alone`).
  - Tested: `tests/it/relations.rs` (`a_relation_not_built_yet_is_refused_when_its_track_is_added`).
- ✅ **CORE-89 follower-lost-tail**
  - A followed run's count gives damage after a track's last chunk as `tail_damage`, as a file reader does.
  - Where: `eventfull_store/src/follow.rs`.
  - Tested: `tests/it/follow.rs` (`a_followers_count_says_the_damage_after_a_lost_last_chunk`).
- ✅ **CORE-90 collected-source-forgotten**
  - A checkpoint whose source the project held reads `Absent::Gone`, never `Unresolved`.
  - Where: `eventfull_store/src/store.rs` (`not_here`).
  - Tested: `tests/it/checkpoints.rs` (`a_source_of_another_project_is_unresolved`,
    `a_deleted_source_is_still_checked`).
  - Open: no test of a source whose bytes a compact removed.
- ✅ **CORE-91 group-sums-apart**
  - Sums of 128-item blocks are kept apart from chunk bodies under `StoreOptions::group_sums_bytes_max`; cuts read no
    body.
  - Where: `eventfull_store/src/read/group_sums.rs`.
  - Tested: `read::group_sums::tests`, `tests/it/live.rs`, `tests/it/verdicts.rs`; bench `read-path` `sweep`.
- 🚧 **CORE-92 async-handles**
  - Reader half: `Subscription::poll_changed` and `poll_items`; `eventfull_async` wraps them as futures and a stream.
  - Where: `eventfull_store/src/notify.rs`, `crates/store/eventfull_async/`.
  - Tested: `eventfull_async` `tests/it`, `store::tests`, `notify::tests`; bench `blocking`.
  - Open: the writer half with `try_push`; a cursor stream.
- ✅ **CORE-93 hub-raise-per-subscriber**
  - A hub raise while every subscriber's flag is up costs one atomic load: the hub counts clear flags.
  - Where: `eventfull_store/src/notify.rs`.
  - Tested: `notify::tests` (`a_raise_with_every_flag_raised_visits_no_subscriber`); bench `blocking`.
- ✅ **CORE-94 read-explain**
  - `EventReads::explain` and `SeriesReads::explain` list a range's chunks, states and stretches for the debug overlay
    (TL-68).
  - Where: `eventfull_store/src/read/explain.rs`; grouping CORE-96.
  - Tested: `tests/it/explain.rs`, `tests/it/series_verdicts.rs` (`a_series_explain_lists_chunks_and_summary_blocks`).
- ✅ **CORE-95 read-time-counters**
  - `count_read_times(clock)` sums the time reads spend in piece file reads and parses; off by default (TL-69).
    The marks `store.read` and `store.parse` (CORE-32) span the same work, in the same place.
  - Where: `eventfull_store/src/read_times.rs`.
  - Tested: `read_times.rs` unit tests, `tests/it/read_times.rs`.
- ✅ **CORE-96 explain-levels-memory**
  - The explain groups chunks per column (`ChunkGroup`), lists summary `levels` and bytes held, for TL-76.
  - Where: `eventfull_store/src/read/explain.rs`, `read/events/explain.rs`, `read/series_reads.rs`.
  - Tested: `tests/it/explain.rs` (`an_explain_gives_the_summary_levels_and_the_bytes_held`), `series_verdicts.rs`.
- ✅ **CORE-97 chain-refresh**
  - `ChainReader::refresh` follows a chain still being written, in place; cost does not grow with the run.
  - Where: `eventfull_store/src/read/refresh.rs`, `sources.rs`.
  - Tested: `tests/it/refresh.rs`, eventfull_view `tests/it/follow.rs`, `read::directory::tests`.
- ✅ **CORE-98 memory-run**
  - A run in a memory project bounded by bytes (`MemoryBound`), oldest pieces dropped, for self-performance (TL-69).
  - Each piece carries the definitions at its head once; no near copies (ww_tape's TRACK-12), which guard a file's sectors,
    until a spill (CORE-198).
  - A state track's values go with their pieces; the one in force where the held ones begin stays, one per key.
  - Where: `eventfull_store/src/project/memory.rs`, `sink.rs`, `sources.rs` (`MemoryChain`), `write/mod.rs`; CORE-126.
  - Tested: `tests/it/memory.rs`, `tests/it/memory_bound.rs`, `tests/it/refresh.rs`, `read::held::tests`.
  - Open: CORE-99, CORE-100.
- 🐛 **CORE-99 memory-run-piece-entries**
  - A run in memory grows by about 0.7 KB per piece dropped, past its bound.
  - Bug: ww_tape's `PieceChain` keeps a `ChainPiece` per finished piece and cannot let it go. No ignored test.
  - Where: `eventfull_store/src/project/memory.rs`.
- ✅ **CORE-256 memory-pieces-off-the-heap**
  - ww_tape maps the blocks of 2 MiB of a memory piece outside the allocator's heap (its WRITE-5), so what a piece leaves
    unused takes no memory and a dropped piece gives all of its memory back.
  - Measured with the bench `live-stream`, 6 h of 1080p50 into a store of 512 MiB: 551 MiB. On glibc's heap it was 943.
  - Past that it grows about 1 MiB an hour (CORE-99).
  - Where: ww_tape `src/sink/extent.rs`; `eventfull_store/src/project/memory.rs`.
- 📋 **CORE-100 memory-run-cut-cost**
  - A refresh of a memory run will cost tens of microseconds at a cut or drop, not hundreds.
  - Open: ww_tape opening a piece without its definitions or by hash; frees off the follow.
- ✅ **CORE-101 producer-joins-run**
  - A producer adds tracks to another part's run: `RunWriter::clock_number`, `next_track_number`, `SeriesWriter::gap`
    (TL-69).
  - Tested: `tests/it/handles.rs` (`a_producer_finds_a_clock_and_a_free_track_number`), `tests/it/series.rs`.
- ✅ **CORE-103 memory-run-quiet-definitions**
  - A fresh open of a memory run keeps the definition of a track whose chunks were all dropped (ww_tape TRACK-5).
  - Tested: `tests/it/memory.rs` `a_track_wholly_dropped_keeps_its_definition`.
- 🚧 **CORE-104 run-facts**
  - What is said about a run after its record goes as `Entry` records (CORE-117) on its `FACTS_TRACK`.
  - Where: `eventfull_core/src/entry.rs`; `eventfull_store/src/project/mod.rs`, `write/mod.rs`.
  - A result that read all of its input is stale once the input keeps more items than when the result closed
    (`Stale::Grew`): never while the result is still written, nor because the input is still open or closes later.
  - A run being written shows itself, put or not, so a result over it is not `Stale::NoPointer`.
  - A range read on another clock than the track counts now is compared where the clock graph's route places it
    (`lineage.rs` `placed_read`): a later take with a clock of its own leaves older results current.
  - The result's close notes the count per input track (`StoreNote::ReadUpTo`; `store.rs` `StoreWriter::end_as`,
    `lineage.rs` `reads_now`). A run without the note (an older file, a recovered run) is judged by the order of the
    closes: in one project by its entries, else by this process (`store.rs` `Inner::read_whole`, `Session`).
  - Limit: items sealed between a producer's last read and its close count as read.
  - Tested: `tests/it/stale_reads.rs`, `timeline.rs`, `unsaved.rs`.
  - Open: `InputRead::last_close` is never written, so runs of two projects do not compare across opens.
- ✅ **CORE-105 no-finished-state**
  - A run is only closed (`RunWriter::close(CloseAs)`), never finished; `Store::reopen` and `reopen_in` write on.
  - A run being reopened or pruned is shown closed until its writer registers, and kept from a second reopen, a prune,
    a compact and a delete.
  - Where: `eventfull_store/src/write/mod.rs`, `project/resume.rs`, `store.rs`.
  - Tested: `tests/it/reopen.rs`, `runs.rs`, `follow.rs`; `store.rs` (`shown_closed`).
- 🐛 **CORE-106 reopened-series-codec**
  - A reopened series in the shared chain takes `default_codec`, not its chunks' codec.
  - Bug: `series_writer.rs` `SeriesTrack::reopened`. No ignored test.
  - Open: the last chunk's codec from the chain reader.
- ✅ **CORE-107 delete-reopen-race**
  - Delete and reopen are entries of one project file, applied in order; `Store::delete_run` hides, `compact` removes
    (CORE-134).
  - Where: `eventfull_core/src/model.rs` (`delete_run`), `eventfull_store/src/project/mod.rs`.
  - Tested: eventfull_core `tests/it/model.rs`.
- ✅ **CORE-108 idle-poll-cost**
  - A store open to read follows its one project file (`ProjectFollower`); kept run readers check a counter `Stamp`, not
    files.
  - Where: `eventfull_store/src/follow.rs`, `parts.rs`.
- 📋 **CORE-109 records-blocks-as-events**
  - An events track written in records blocks, not chunks (a slow track), will read as events through `event_reads`.
  - Where: `eventfull_store/src/livelog.rs` (`LogReader::record`), `read/mod.rs` (`ChainReader`).
  - Open: such a track gives no items; the book's drive-hour shot leaves `log` and `temp` out until it lands (TL-79,
    TL-39).
- ✅ **CORE-110 lone-tape-prefix**
  - `ChainReader` in `ReadMode::Prefix` reads a lone tape without a piece head as a chain of one piece; other headless
    pieces read only in Salvage.
  - Where: `eventfull_store/src/read/mod.rs` (`is_lone`).
  - Tested: `tests/it/lone.rs`.
- ✅ **CORE-111 track-catalogue**
  - A run being written shows its tracks without a put; one begun with `RunOptions::kept_back` shows none until a put.
  - `Catalogue` gives `TrackFacts` per track a view shows (label, path, dimensions, clock, kind, relations, hints), from
    the newest defining layer.
  - A lane's name says what tells it from others of its label: a result has the input's own dimension, `(file=ice.wav)`, and
    the input's key only where nothing else differs.
  - Where: `eventfull_store/src/catalogue/mod.rs`.
  - Tested: `tests/it/catalogue.rs`.
- ✅ **CORE-112 producer-hints**
  - `RunWriter::hint` gives a track `TrackHints` (place, shown, size class) before it is added, written as a
    `HintedTrack` describe item; read by `TrackFacts::hints`.
  - Where: `eventfull_core/src/hints.rs`, `eventfull_store/src/describe.rs`.
  - Tested: `tests/it/catalogue.rs`, `round_trip.rs`.
- ✅ **CORE-113 live-series-changes**
  - A series track written in this process has a version (`LiveRun::series_changed`); `Store::subscribe` reports it as
    `Change::Track`.
  - Where: `eventfull_store/src/live.rs`, `series_writer.rs`.
  - Tested: `tests/it/store.rs` `a_subscriber_sees_a_series_seal`.
- ✅ **CORE-114 series-only-run-clock**
  - A closed run of series alone lists its tracks in the catalogue: `Store::described` takes each series' clock from its
    chain.
  - Tested: `tests/it/catalogue.rs` `a_closed_run_of_one_series_shows_it`.
- ✅ **CORE-116 series-layers-merge**
  - `TimelineTrack::series_merge` merges a series track's layers on read (`LayerStretch`, seams, holes); the view and
    widget draw over it.
  - Where: `eventfull_store/src/timeline_series.rs`; eventfull_view `SeriesTrack::open_merged`; `lane/reads/mod.rs`.
  - Tested: `tests/it/timeline_series.rs`, eventfull_view `tests/it/series_layers.rs`, eventfull_timeline
    `a_rerun_layer_draws_over_its_ticks`.
- ✅ **CORE-117 core-project**
  - The `Project` trait: one method per change, each call held in an `Entry`; `ProjectModel` applies calls and gives
    inverses.
  - Where: `eventfull_core/src/lib.rs`, `entry.rs`, `project.rs` (`Refusal`), `model.rs`; `RunDescribe` in
    `describe.rs`.
  - Tested: `eventfull_core/tests/it/entries.rs`, `model.rs` (any calls, then one and its inverse, give the state
    before).
- ✅ **CORE-119 put-layers**
  - `ProjectModel::layers` gives a track's layers from puts, concurrent puts marked; pins above every put (CORE-125).
  - Where: `eventfull_core/src/layers/mod.rs`; `eventfull_store/src/store.rs`, `timeline.rs`, `catalogue.rs`, `lineage.rs`.
  - Tested: `eventfull_core/tests/it/layers.rs`.
- ✅ **CORE-120 owner-reads**
  - `ChainReader::open_as` with `TrackOwner::Of(owner)` reads one owner's tracks of a shared chain; `Piece` and
    `Entries` read the rest.
  - Where: `eventfull_store/src/describe.rs`, `read/mod.rs`.
  - Tested: `eventfull_store/tests/it/owners.rs`.
- ✅ **CORE-121 project-file**
  - A project is one file `<name>.wwt` written by one `TapeMux` (`ProjectFile`): entries, runs, recovery, reopen, follow
    by readers.
  - `RunFile`: a run alone in a project; `RunFile::open` opens the project, or creates it, and begins the next run.
  - Where: `eventfull_store/src/project/`, `write/mod.rs`, `follow.rs`, `layout.rs`.
  - Tested: `project/tests.rs`; `tests/it/project.rs`, `recover.rs`, `reopen.rs`, `follow.rs`, `procs.rs`, `run_file.rs`.
  - Open: CORE-122, CORE-123, CORE-132.
- 📋 **CORE-122 recovery-relation-breaks**
  - A recovery at `ProjectFile::open` will accept or refuse a damaged chunk's relation break the live log continues.
  - Where: `eventfull_store/src/project/resume.rs`.
  - Open: the refusal at open; the `relation_break` flag on the recovered chunk.
- 🐛 **CORE-123 follow-past-damage**
  - A store open to read stops following at the first bad block; `Store::follow_damage` names the rest of the file.
  - Where: `eventfull_store/src/follow.rs`.
  - Bug: ww_tape_fs's `ChainFollower` waits at such a block for good. Ignored test: `tests/it/follow.rs`
    `damage_in_a_finished_chunk_is_passed_and_the_rest_read`.
  - Open: a `ChainFollower` that steps over a bad block a later good block follows.
- ✅ **CORE-124 store-undo**
  - `Store::undo_entry` and `Store::redo_entry` undo or redo a named entry and raise subscribers; the actor's stack is
    CORE-125.
  - Where: `eventfull_store/src/store.rs`.
  - Tested: `tests/it/store.rs` `an_undone_put_goes_and_a_redo_brings_it_back`.
- ✅ **CORE-125 user-layer**
  - Markers, labels, pins and map segments as `Project` calls; undo, redo and revert one stack; `CallHook` vets calls.
  - Where: `eventfull_core/src/model.rs`, `layers/mod.rs`; `eventfull_store/src/project/hook.rs`.
  - Tested: `eventfull_core/tests/it/undo.rs`, `eventfull_store/tests/it/user_layer.rs`, `timeline.rs`
    `a_pin_shows_its_run_over_the_puts`.
  - Open: the widget's edits, drawings, conflicts in place and `based_on` copies are API-5.
- ✅ **CORE-126 store-memory**
  - `Store::memory(options, MemoryBound)` is a store over a memory project; all but recovery and other processes work as
    in a file.
  - Where: `eventfull_store/src/store.rs`, `sources.rs` (`ProjectPieces`), `origin.rs`.
  - Tested: `store.rs`, `runs.rs`, `timeline.rs` and others on both backings (`on_both!`);
    `memory::the_bound_counts_the_pieces_of_a_backfill_run`.
  - Kept whole and moved to a project file while written: CORE-180; one that drops, too: CORE-191.
- ✅ **CORE-127 reopened-backfill-read**
  - A reopened run reads its backfill run's items while written, before a late item takes the backfill run again
    (CORE-129).
  - Where: `eventfull_store/src/timeline.rs` (`add_backfills_after`).
  - Tested: `reopen::a_reopened_run_reads_its_backfill_run_before_its_next_late_item`.
- ✅ **CORE-128 backfill-track-numbers**
  - A late item of a reopened run reaches its backfill run under the backfill run's own track and clock numbers
    (CORE-129).
  - Where: `eventfull_store/src/write/mod.rs` (`Shared::backfill_track`).
  - Tested: `reopen::late_items_of_a_reopened_run_reach_its_backfill_run_under_its_numbers`.
- ✅ **CORE-129 store-model-test**
  - `eventfull_store_ops`: store operations as data, checked against a naive model on a memory and a file store
    (`check`).
  - Where: `crates/fixtures/eventfull_store_ops/` (`ops.rs`, `model.rs`, `drive.rs`); `fuzz/` target `store-ops`.
  - Tested: proptest `tests/it/model.rs`; `tests/it/seeds.rs`; `just fuzz-store-ops`, `just fuzz-smoke`.
- ✅ **CORE-130 live-series**
  - A series' open frames are read in the writer's process (`RunSnapshot::series`, `OpenSeries`,
    `ChainReader::set_open_series`).
  - Where: `eventfull_store/src/open_series.rs`.
  - Tested: `tests/it/live_series.rs` on both backings; `store::a_subscriber_sees_a_series_seal`.
- ✅ **CORE-131 events-own-file**
  - An events track in its own stream file (`EventsChain::Own`, `OwnEvents`), payloads 4 KiB-aligned and raw for
    in-place reads.
  - Where: `eventfull_store/src/events.rs`, `write/mod.rs`, `read/sealed.rs` (`SealedEnd`), `follow.rs` (`StreamFollow`).
  - Tested: `tests/it/events_stream.rs`.
- 🐛 **CORE-132 follow-series**
  - A store open to read shows no series track of a run another process writes, until the run closes.
  - Where: `eventfull_store/src/follow.rs`.
  - Bug: the follower's `RunSnapshot` holds events tracks only: `RunFollow::snapshot` leaves `series` empty.
  - Tested: `eventfull_timeline/tests/ui/grid_follow.rs` (`a_growing_grid_draws_each_batch_in_a_store_reading_its_file`, ignored).
- ✅ **CORE-133 prune-track**
  - `Store::prune_track` removes one closed track's stream file and keeps its head; items read as a named hole.
  - A stream file with a damaged index is refused (`RunRefused::NotWhole`) and stays: only a scan of the payloads, which
    a head doesn't have, finds its chunks.
  - Where: `eventfull_store/src/head.rs` (`TrackHead`), `sources.rs` (`ProjectPieces::Head`).
  - Tested: `tests/it/prune.rs`.
- ✅ **CORE-134 project-compact**
  - `Store::compact` removes every hidden run's bytes by copying the project file over itself; reports `Compacted`.
  - It also writes the indexes that don't read again (`Compacted::repaired`), with no run to remove too. Damage that
    may have held data or a put refuses it.
  - The second copy of a definition lies 4 KiB or more behind the first in the copy too, so no lost sector takes both.
  - Where: `eventfull_store/src/compact.rs`, `project/compact.rs`, `layout.rs` (`compact_part`).
  - Tested: `tests/it/compact.rs`.
- ✅ **CORE-135 saved-format-w1**
  - Saved types on stable wire_weaver lines (w1 to w4); `eventfull-evolution check` in `just lint`; each piece states its wire (CORE-155).
  - A release saves the snapshots of its version before its commit and tag: `perch release` runs `just release-files`,
    so the tagged tree builds as a git dependency (eventfull_core embeds its version's snapshot). Open: perch's side,
    P2619#18dec-1402.
  - Where: `crates/apps/eventfull_evolution/`; AGENTS.md *Saved formats*, *Versions*.
  - Tested: `eventfull_core/tests/it/evolution.rs`; `eventfull_evolution/tests/it/main.rs`
    (`each_crate_of_saved_data_holds_the_snapshot_of_its_version`).
- ✅ **CORE-157 memory-only-tracks**
  - `SeriesChain::Memory`: a series track of the run kept in memory beside the project file, never written to it, no
    entry naming it. Read as any track of its run, live and after the close; shown wherever its run is put.
  - One bound covers every such track (`ProjectFile::set_memory_tracks_bound`, 256 MiB at first): past it the oldest
    finished pieces are dropped and the track reads from its first piece held. A memory project keeps the track in its
    pieces.
  - Its chunks hold 64 KiB of values at most (`MEMORY_CHUNK_BYTES_MAX`), whatever the run's chunk bytes: the bound
    counts a track as it is written and drops it in small steps.
  - Where: `eventfull_store/src/project/memory_tracks.rs`; `write/mod.rs` (`add_memory_track`); `series_writer.rs`;
    `read/mod.rs` (`RunReader::memory`); `eventfull_core/src/layers/mod.rs` (`run_layers`).
  - Tested: `eventfull_store/tests/it/memory_tracks.rs`; `project/memory_tracks.rs` unit test.
- ✅ **CORE-136 track-gaps**
  - A `Gap` entry says a track recorded nothing over a stretch (`EventsWriter::gap`, `PacketWriter::gap`); timeline
    shows a hole.
  - A state track's gap lasts until its next write (`EventsWriter::gap_from`): a read inside says the state is unknown
    (`StateAt::unknown_since`).
  - Where: `eventfull_core/src/entry.rs` (`Call::Gap`, `Call::GapFrom`); `eventfull_store/src/timeline.rs`, `events.rs`,
    `read/state_puts.rs`; `eventfull_packets/src/write.rs`, `reader.rs`.
  - Tested: `eventfull_store/tests/it/gaps.rs`, `state_gaps.rs`; `eventfull_packets_ffmpeg/tests/it/gap.rs`.
- ✅ **CORE-137 retaken-track-entry**
  - A recovery or reopen names a track defined before a kill without its `TracksAdded` entry, so a put over it is
    accepted.
  - Where: `eventfull_store/src/project/resume.rs` (`name_tracks`).
  - Tested: `tests/it/recover.rs` `a_track_defined_before_a_kill_without_its_entry_is_named_by_the_recovery`.
- ✅ **CORE-138 aborted-last-close**
  - A run's aborted and recovered marks follow its last close (`RunState::aborted`, `recovered`); a `Reopened` entry
    clears both.
  - Where: `eventfull_core/src/model.rs`.
  - Tested: `tests/it/reopen.rs` (`a_reopened_run_closed_cleanly_takes_a_put`), eventfull_core `tests/it/model.rs`.
- ✅ **CORE-139 head-project-id**
  - `ProjectFile::read_id` reads a project file's id from its start alone, no lock: the first piece's head by its own
    length, and at most `HEAD_BYTES_MAX` after it. Every open asks it first.
  - A head has a row of 96 bytes for each track of the pieces before it, so that a project trimmed after some 700 tracks
    starts with more than 64 KiB. One said to be above `PIECE_HEAD_BYTES_MAX` is `Refused::PieceHeadAboveMax`.
  - Where: `eventfull_store/src/project/mod.rs` (`head_project`, `head_bytes`).
  - Tested: `tests/it/read_id.rs`, `tests/it/long_heads.rs`.
- ✅ **CORE-140 follow-open-cost**
  - A store open to read follows from the newest checkpoint and takes what lies before from a shared project file index.
  - Where: `eventfull_store/src/read/project_index/`; benches `store-open-file`, `store-open-runs`, `store-open`;
    CHANGELOG CORE-140.
  - Open: an open to write is CORE-142.
- ✅ **CORE-141 follow-memory**
  - What a store open to read keeps while followed stays bounded: growing chunk lists (`Held`), closed runs let go.
  - Where: `eventfull_store/src/read/held.rs`, `read/project_index/`, `follow.rs`.
  - Tested: `tests/it/follow.rs` (`a_reader_of_a_short_run_holds_little`,
    `a_catalogue_of_many_closed_runs_keeps_little_per_run`).
- ✅ **CORE-142 write-open-cost**
  - An open to write takes over only the last piece's blocks.
  - A project file holds one piece: it is cut only at the index policy's state entries
    (`IndexPolicy::state_entries_max`), when asked (`ProjectFile::cut`), or by `ProjectOptions::cut`, off by default.
    A long unattended recording sets a size there, so an open after a stopped writer replays the last piece alone.
  - Where: `eventfull_store/src/project/mod.rs` (`ProjectOptions::cut`); bench `store-open-write`.
  - Tested: `tests/it/project.rs` (`an_open_closes_the_piece_a_stopped_writer_left`,
    `a_project_is_not_cut_by_size_by_default`, `a_project_of_more_than_256_mib_is_one_piece`,
    `a_stopped_writer_of_a_cut_project_leaves_one_piece`).
- ✅ **CORE-143 series-chunk-seams**
  - Abutting series runs join (`LayerStretch::joins`); `TimelineTrack::series_merge` marks a seam only where a layer
    cuts a run.
  - Where: `eventfull_store/src/timeline_series.rs`.
  - Tested: eventfull_view `tests/it/series_layers.rs` `chunk_runs_join_with_no_seam`, eventfull_timeline
    `tests/ui/widget.rs` `a_series_of_chunk_runs_draws_no_seam`.
- ✅ **CORE-144 compact-follower-flake**
  - A compact follower test failed under load: `no entry found for key` at `hidden_removed`. Fixed by CORE-145.
  - Tested: `tests/it/compact.rs` `a_follower_in_another_process_follows_a_compact`.
- ✅ **CORE-145 followed-state-race**
  - A store open to read shows the project's state only after a whole refresh, so every run it names is readable.
  - Where: `eventfull_store/src/store.rs`, `follow.rs` (refresh).
  - Tested: `store::tests::a_followed_state_shows_only_runs_the_store_holds`;
    `compact::a_follower_in_another_process_follows_a_compact` (CORE-144).
- ✅ **CORE-281 replaced-while-read**
  - A project file or stream file replaced while a follower or a `Measure` reads it (a compact) is read anew from the new
    file, in the same call at most `ANEW_MAX` times. A refresh always ends: ww_tape_fs tells an error once.
  - No block is taken before its path is seen to name still the file that the follow began with.
    A folder, which no compact replaces, is looked at before the first block of each piece file (CORE-295).
  - After a read that failed (a drive pulled out for a moment) the next refresh reads on at the same block, whatever the
    error: the follower of ww_tape_fs loses none.
  - Where: `eventfull_store/src/walk.rs` (`ChainWalk`), `follow.rs`, `measure.rs`, `store.rs` (`let_replaced_go`).
  - Tested: `tests/it/swapped.rs` (the file replaced at every ask of a read, every ask failing once), `walk.rs`.
- ✅ **CORE-146 refresh-growth**
  - What a store open to read keeps stays flat as a writer appends runs; the process keeps only the newest file index.
  - Where: `eventfull_store/src/read/project_index/`, `follow.rs`.
  - Tested: `read::project_index::tests::the_index_of_a_grown_file_takes_the_place_of_the_older`,
    `follow::a_catalogue_refreshed_while_runs_are_appended_stays_flat`.
- ✅ **CORE-147 run-defs-once**
  - A run keeps one copy of its definitions; `TrackOwner::Of` passes other runs' definitions (`Described::others`
    empty).
  - Where: `eventfull_store/src/describe.rs`, `follow.rs`.
  - Tested: `follow::a_catalogue_refreshed_while_runs_are_appended_stays_flat`.
- ✅ **CORE-148 record-before-began**
  - A run's describe items, its record among them, go into the project file before its `Began` entry.
  - Where: `eventfull_store/src/project/mod.rs` (`ProjectInner::begin`).
  - Tested: `eventfull_store/tests/it/recover.rs`
    `a_project_of_many_runs_killed_at_every_block_keeps_every_whole_entry`; `eventfull_packets_ffmpeg/tests/it/recover.rs`.
- ✅ **CORE-149 times-apart**
  - A read of item times takes no payload: chunks of 128 KiB or more give their head and time columns alone, from the
    times the `ChunkCache` keeps apart (32 MiB budget) or a checked prefix of the block (ww_tape READ-9).
  - Where: `eventfull_store/src/read/events/timed.rs` (`ChunkTimes`), `ChunkCache::times_budget_bytes`,
    `StoreOptions::chunk_times_bytes`.
  - Tested: `eventfull_store/tests/it/times_apart.rs` (bytes fetched, both budgets, rotten segments, strict checks).
- ✅ **CORE-150 tape-layout-change**
  - eventfull_store on ww_tape's TAPE-7, TAPE-8 and TAPE-9 layout; an older chain is refused (`Refused::OtherLayout`).
  - Where: `eventfull_store/src/read/mod.rs`; `ChainReader::verify_pieces`; CHANGELOG up to 0.13 names it CORE-81.
  - Tested: `tests/it/salvage.rs` (`a_salvage_takes_neither_of_two_chunks_of_one_seq`), `tests/it/straighten.rs`.
  - Open: no test of the old-layout refusal (fixture `tests/fixtures/v0_12_17` unused); salvage dedup by first item
    only.
- ✅ **CORE-151 unchecked-label**
  - A times-only read records `Verdict::TimesIntact`; a whole chunk's segment takes the flags of its kept sums. Groups
    over unchecked chunks draw as any, the card says "unchecked"; "flags unread" is hatched only where flags are drawn.
  - Where: `eventfull_store/src/verdicts.rs`, `read/events/timed.rs`, `read/segments.rs` (`unit`); `eventfull_view`
    `Mark::unknown`, `FlagTable::draws_flags`; `eventfull_timeline/src/card/mod.rs`; gallery page.
  - Tested: store `times_apart::a_times_read_leaves_no_chunk_unread`,
    `verdicts::a_whole_chunk_carries_the_flags_of_its_kept_sums`; view `a_count_from_unchecked_chunks_is_drawn_as_any`;
    card `a_group_card_says_how_far_it_was_read`; gallery snapshot `page_groups_over_unchecked_chunks.png`.
- ✅ **CORE-152 freed-inode-verdicts** (bug, fixed)
  - A project directory made on the inode of a removed one (ext4 and XFS hand it out again at once) took the removed
    directory's verdict table, and its snapshot reads were refused with `EntriesDiffer`. The table's key now holds the
    directory's birth time beside its device and inode.
  - Where: `eventfull_store/src/verdicts.rs` (`RootKey`).
  - Tested: `verdicts::a_root_on_a_freed_inode_is_another_root`; on ext4 (CI) the store's snapshot tests, eight of
    which failed before.
- ✅ **CORE-153 live-edge**
  - A run's writer says how far it has written every track, per clock (`RunWriter::cover_to`): the run's live edge.
    It only moves on and raises subscribers when it moves; `Store::covered` and `LiveRun::covered` read it.
  - Readers hold each track's newest sample up to it (TRK-2); a live view puts its cursor there.
  - Where: `eventfull_store/src/live.rs`, `write/mod.rs`, `store.rs`.
  - Tested: `store::a_run_s_live_edge_is_what_its_writer_said` on both backings.
  - Open: a run another process writes has none: the follower reads no live edge.
- ✅ **CORE-154 stored-type-wire**
  - Every track and typed item of eventfull_core's types states its wire version (`type_ref`, `type_ref_owned`);
    ww_tape 0.20.0 refuses a stored type on `w0` or stating none. The self-perf hitch items are a foreign format.
  - Where: `eventfull_core/src/lib.rs`; `eventfull_selfperf/src/tracks.rs` (`HITCH_FORMAT`).
  - Tested: `eventfull_core/tests/it/round_trip.rs` `type_ref_names_this_schema`.
- ✅ **CORE-155 wire-check-on-read**
  - One mechanism for a file's wire: readers check the wire each eventfull_core track and typed item states with
    ww_tape's `check_read`, and refuse a newer revision too (`Refused::WireLine`, naming crate and both versions).
    The `FileFormat` item and type are gone; core and view moved to wire `w3.0` for it.
  - A tape's producer states ww_tape's own line: w2.0 and older read, a newer major line is refused by its line
    (`Refused::WireLine` of crate `ww_tape`), from a piece head or a definition.
    Core moved to wire `w4.0` and view to `w5.0` with it: typed items and dimensions are ww_tape's w2 line.
  - Where: `eventfull_store/src/describe.rs` (`own_wire`, `wire_refusal`, `tape_line_refusal`), `read/mod.rs`
    (`read_err`), `project/mod.rs` (`head_project`), `error.rs`.
  - Tested: `eventfull_store/tests/it/format.rs` (`a_tape_of_a_newer_ww_tape_line_is_refused_by_its_line`), `read_id.rs`,
    `read/mod.rs` unit test.
- ✅ **CORE-158 older-format-refused**
  - A project file of ww_tape format 1 is refused as `Refused::OtherFormat { version: 1 }` by every open, `read_id`,
    `read_state` and a run read, never as `NotAProject` or an empty read.
  - Where: `eventfull_store/src/project/mod.rs` (`head_project`), `read/mod.rs` (`read_err`, `ChainReader::open_as`).
  - Tested: `eventfull_store/tests/it/format.rs` (`a_file_of_ww_tape_format_1_is_refused_as_of_another_format`).
- ✅ **CORE-159 store-on-base**
  - An overlay: a project resting on a base project, opened to read, holding only what its own runs write.
    `Store::open_on`, `Store::open_read_on`, `ProjectFile::create_on` and `open_on`; its `Create` names the base
    (`Create.base`, core wire `w4.3`), and an open on another base or none is refused (`Refused::Base`).
  - Its model starts from the base's (`ProjectModel::over`): the base's runs, puts and items beneath, its own puts
    newer than all of them, so a rerun hides the base over the whole span it is put over, also where it holds no item.
    A base run is read from the base's files; a call on a base run's facts track is refused (`WrittenElsewhere`); undo
    and redo take back its own entries only; a compact removes its own hidden runs only. Nothing of the base is written.
  - Since CORE-160 the base is the bottom band of the run references: found as a referenced project when not given,
    any depth beneath it (an overlay of an overlay), and a put of a base run's span allowed.
  - Where: `eventfull_core/src/refs.rs`, `entry.rs` (`Create`); `eventfull_store/src/references.rs`, `store.rs`
    (`open_on`, `open_run_as_found`), `project/mod.rs` (`create_on`, `open_with`, `check_base`).
  - Tested: `eventfull_store/tests/it/overlay.rs`.
- ✅ **CORE-160 run-references**
  - A project shows runs of other projects without copying them: `Reference { project, path, whole }` (core wire
    `w4.4`), `Store::refer`, `relink_reference`, `dereference`. Whole: the project's view lies beneath this one's own.
    For puts: `Store::put_from(project, run, ...)` (`Put.from`) puts one run of it. Data is read from the referenced
    file (`Store::source`); a call that changes a foreign run's data is refused (`WrittenElsewhere`).
  - Found at open, at any depth: the recorded path, the host's `Finder`, then a search by project id in the folders
    known (`references.rs`). Each project is opened once per open, read only. A cycle, more than `references_max`, or
    a project not found refuse the open, naming it and every place looked (`StoreError::Reference`);
    `MissingReferences::Listed` opens it with its layers marked missing.
  - Shown: `Store::references` (each one, where found, its depth), `referenced` (one project alone), `stack` (each
    layer with its source: shown by, held in, via, missing, hidden by).
  - Self-contain: `Store::self_contain` copies each referenced project, at any depth, beside the project under
    `<name>.files/refs/<project id>.wwt` with its entries and the runs the view takes from it, checked track by track
    by hash against its source, then named by an `Absorb` entry; opens look there first, a run a copy lacks is refused
    (`NotCopied`). `Store::transfer(to)` copies the project and only what the new place doesn't find, refusing a
    project found there with other entries or data (`Diverged`), relinking the rest (`contain.rs`, `read/digest.rs`).
  - Flatten into one file: CORE-161, later.
  - The timeline's badge and layers opener: TL-204 ✅.
  - Where: `eventfull_core/src/refs.rs`, `layers/mod.rs`, `entry.rs` (`Reference`, `Dereference`, `Absorb`);
    `eventfull_store/src/references.rs`, `contain.rs`, `project/mod.rs` (`Resolve`, `offer_noted`, `copies_named`),
    `store.rs` (`put_from`).
  - Tested: `eventfull_store/tests/it/references.rs`, `contain.rs`, `overlay.rs`.
- 📋 **CORE-161 flatten-one-file** (later, not needed soon)
  - Make one project file out of one or more: the runs a project shows from its references (CORE-160) relayed into
    its own `.wwt`, each block renumbered to its chain (`ww_tape::set_track`), clocks by key with their maps and epoch
    links, and the referenced projects' entries kept so each layer can still be shown alone. Checked by track hash.
  - Why: self-contain (CORE-160) keeps copies beside the project under `.files/refs/`; a project handed on as one
    file needs them inside it.
  - Where: `eventfull_store/src/project/compact.rs` (the copy it shares), `references.rs`.
- ✅ **CORE-162 drawing-lasso-values**
  - A drawing may be a lasso (`Shape::Lasso`, a closed outline) and, on a series lane's row, name the values its y
    runs between (`Drawing::values`, `ValueSpan`), so it stays on its values when the lane's range changes (core wire
    `w4.5`). A selection shape saved with a comment is such drawings (TL-207).
  - Where: `eventfull_core/src/user.rs`.
  - Tested: `eventfull_core/tests/it/round_trip.rs` (`user_log`).
- ✅ **CORE-163 keyed-state-tracks**
  - A run's events track defined with `repeat: TrackRepeat::Keyed` is a keyed state track: `EventsWriter::put_key`
    puts a key's value, `delete_key` deletes it; `push` is refused there, and `put_key` on any other track
    (`Refused::WrongKind`). Each call waits for the mux, so a refusal is typed at the call and writes nothing
    (`Refused::Keyed`: a key past `STATE_KEY_LEN_MAX`, a `KeyId` collision with a live key, a carry past the index
    policy's state entries or kept bytes, `CarryTooLong`).
  - Keys that fill the carry leave no room for the entry of the run's close: the close is refused and the run stays whole. It
    closes at a later open once keys are deleted; a memory project has no later open.
  - Readers: `ChainReader::keys_at` (every key of a prefix in force at a tick) and `key_at` (one key), each with
    `whole`. A key's put in force is its newest at or before the tick, as `state_at` picks; only the newest put of
    each key is read, found by the `KeyId` of its index entry. Each cut carries every live key, so a piece whose
    earlier pieces are gone (a memory run's bound) names every live key and no deleted one; `whole` is false when the
    first piece held doesn't carry them (`TrackStart::keys_carried`).
  - Blocks of keyed puts (`BlockKind::KeyedPuts`) are walked, listed, filed by owner and followed as blocks of state
    records. A lane draws a keyed track as a state track, its items the raw keyed items.
  - Why: logweaver's callsite definitions are one keyed track (key: callsite id), so each kept piece names every mark.
  - Where: `eventfull_store/src/events.rs` (`put_key`, `delete_key`), `project/run.rs` (`TrackOut::put_key`),
    `read/keyed.rs`, `read/state_puts.rs` (`Put::key`), `error.rs` (`KeyedRefused`).
  - Tested: `eventfull_store/tests/it/keyed.rs`.
- ✅ **CORE-164 project-piece-files**
  - A project kept in a folder (`ProjectOptions::layout`, `ProjectLayout::Pieces`): each piece a file of its own
    named by seq and label, the folder opened by its path. `ProjectOptions::label` names the first piece,
    `ProjectFile::cut_labelled` cuts and names the pieces from then on; `ProjectFile::trim` removes the oldest pieces
    on the caller's call, through the mux (ww_tape MUX-6); the store never removes one by itself. `ProjectFile::pieces` lists seq, path, bytes, label and when each piece starts
    and ends (CORE-167). A labelled cut or a trim in one file, a compact or a copy in piece files are refused
    (`Refused::Layout`).
  - The state is carried as the project's slots (CORE-165), so a folder whose first pieces are trimmed opens to write
    and to read, its runs listed and their tracks read as cut at the head. A trim writes a `Prune` entry naming the
    closed runs whose entries and files are all gone (core wire `w4.6`); they drop out of the model and its slots. A
    `Prune` made by a caller is refused (`Refused::OwnApi`).
  - Readers let trimmed pieces go: a run read as its piece files are now reads as cut at the head; a follower in
    another process lets them go at its next refresh, and one opened after a trim starts from the slots.
  - A trim killed part way leaves a prefix of the trimmed files removed; the folder opens and reads, and a trim again
    removes the rest.
  - A failed delete of a piece file (a read-only folder) is no refusal: `Trimmed::left` names the seqs, paths and
    error (ww_tape WRITE-20). The project writes on, `pieces` lists the files, and the next trim deletes them.
  - Why: logweaver keeps a bounded history of a long capture in piece files (CAP-22).
  - Where: `eventfull_store/src/project/pieces.rs` (`trim`, `runs_trimmed`), `sources.rs` (`FolderChain`), `live.rs`
    (`FolderPieces`), `sink.rs` (labels), `follow.rs` (`let_trimmed_go`, `seed`); `eventfull_core/src/model.rs`
    (`prune`).
  - Tested: `eventfull_store/tests/it/piece_files.rs`; `eventfull_core/tests/it/slots.rs`
    (`a_prune_takes_a_closed_run_out_with_its_slots`).
- ✅ **CORE-165 project-state-slots**
  - The project's model is kept on a keyed state track of its own: a slot per run's status, per track's layers (pages
    of a run's tracks, a track of its own when pruned or gapped), per marker, thread and the rest, put after each entry
    as it changes them, the head slot last. ww_tape carries every live key at each cut.
  - An open reads the newest slots before the newest piece holding entries and applies only the entries after them; a
    folder is read from that piece on. A piece opened alone shows the project as of its start. Pieces that carry no
    whole slots where the entries held start are refused (`Refused::StateNotHeld`).
  - A trim first looks whether the pieces left hold the state whole, and cuts once more when they don't. Where that
    doesn't help it is refused (`Refused::StateNotHeld`), nothing removed.
  - Undo stops at the snapshot in a folder: an undo, redo or revert of an entry before it is refused with
    `Missing::BeforeSnapshot`. A project in one file holds every entry and reads those before (CORE-248).
  - Entries state their place, so an open to write says which are missing (`EntriesLost::missing`), and takes the
    state from the slots at the end (`from_slots`), which a poorer model would overwrite. A cut that already lost calls
    is not seen by an open: it reads the newest piece only.
  - A store open to read says the same (`ProjectFile::lost`) and shows the same state, at its open and after a refresh
    that meets a gap or damage; it writes nothing. Its first refresh reads the entries a second time for it: 20 to 30 ms
    for a 2 to 5 MB file of 250 to 520 runs in one piece. A follower refuses (`StateNotHeld`) only where the first
    piece was trimmed and no slots before the entry are held.
  - Bench (`eventfull_benchmarks project-open`, gpd-omarchy, release; n entries, a cut, 1000 entries, a cut, 100
    more): `read_state` 0.49, 0.45 and 0.28 ms for n = 1k, 10k, 100k; an open to write 0.58 to 0.94 ms once the pieces
    before the newest are trimmed.
  - Open: an open to write with every piece held is 2.9, 17 and 265 ms: ww_tape's chain resume reads each closed
    piece's index (P2646#12dec-2213).
  - Where: `eventfull_core/src/slots.rs`, `carry.rs`; `eventfull_store/src/project/state.rs`, `project/mod.rs`
    (`newest_entries`, `read_model`, `read_lost`), `follow.rs` (`look_for_lost`).
  - Tested: `eventfull_core/tests/it/slots.rs`, `eventfull_store/tests/it/piece_files.rs`,
    `eventfull_store/tests/it/state_kills.rs` (kills at any byte, cuts, closes and trims beside a list of the states),
    `eventfull_store/tests/it/unlisted_blocks.rs`, `eventfull_store/src/project/tests.rs`,
    `eventfull_store/tests/it/follow.rs` (`a_run_whose_first_entry_is_lost_is_followed_with_every_item`).
- 🐛 **CORE-166 reopened-hidden-run-undo**
  - A `Reopened` of a hidden run makes the inverse of its `RestoreRun`, a `DeleteRun`, refused as `Refusal::Open`, so
    the restore can't be undone while the run is open.
  - Where: `eventfull_core/src/model.rs` (`restore_run`'s inverse).
- ✅ **CORE-167 dated-project-pieces**
  - Each cut of a project (`ProjectFile::cut`, `cut_labelled`) writes a `PieceCut` entry naming the label in force,
    the first entry of the piece it starts (core wire `w4.7`). Its wall time is the piece's start
    (`PieceListed::first_wall`). A piece ends where the next dated one starts; the newest at the project's clock now in an open to write, at its
    newest entry else. A `PieceCut` made by a caller is refused (`Refused::OwnApi`).
  - The project's entries take their wall time from `ProjectOptions::wall`: the system's clock by default, 0 by
    `deterministic()`, or the caller's (`WallClock::Source`, a `WallSource`). A recovery's writer takes it too.
  - `ProjectFile::wall_of` tells the wall time of one entry, by its `EntryRef`.
  - A piece the mux cuts by size or age has no cut entry: it starts at its earliest entry, None when it holds none.
  - Why: logweaver's keep by age (CAP-22) dates every piece, also in tests with a clock they set.
  - Where: `eventfull_core/src/entry.rs` (`PieceCut`); `eventfull_store/src/project/mod.rs` (`cut`),
    `project/pieces.rs` (`list`), `write/mod.rs` (`WallClock`, `WallSource`).
  - Tested: `eventfull_store/tests/it/piece_files.rs` (`a_project_cut_under_a_set_clock_dates_each_piece`),
    `user_layer.rs` (`the_wall_time_of_an_entry_reads_back_over_a_reopen`).
- ✅ **CORE-168 attach-project-files**
  - `Store::attach(path)` shows another writer's project file, a capture tool's run file or a node's copy: a
    reference (CORE-160) and a put of each run over every track it holds; `Store::detach` takes the puts and the
    reference back, the file kept. A run the file begins later is put with `put_from`.
  - Found as references are, also by id in the project's `<name>.files/`. `Reference.extents` (core wire `w4.8`)
    records each run's span per clock, so a missing file's holes end there instead of covering every tick.
  - `Store::refresh_references` reads on in every referenced project at any depth, a copy a copier appends to as a
    file its writer appends to: a torn last block waits, a stalled copy reads as a writer not written on yet.
  - The core's file slots (`Attach`, `Detach`, `Relink`) are not used by it: references are the one mechanism.
  - Where: `eventfull_store/src/attach.rs`, `references.rs` (`refer_with`, the `.files/` search), `timeline.rs`
    (`RunAt::recorded`); `eventfull_core/src/entry.rs` (`RunExtent`), `refs.rs` (`recorded_extents`).
  - Tested: `eventfull_store/tests/it/attach.rs`.
- ✅ **CORE-169 measure-for-copy**
  - `Measure::measure` gives the byte end per file of a growing project that no writer's resume takes back: the
    project file or each piece file, then each stream file (`Measured`, `FileEnd`: closed, damaged, replaced). A
    copier copies the stream files first, then the project file. Closed files are let go; at most `open_max` open.
  - Why: remote-run (P2555#3dec-2007) copies a node's files byte for byte instead of a stream end of its own.
  - Where: `eventfull_store/src/measure.rs`.
  - Tested: `eventfull_store/tests/it/attach.rs` (`a_measure_only_grows_...`, the copier tests).
- ✅ **CORE-170 public-track-digest**
  - `Store::track_digest(run, track)` and `RunReader::track_digest` give a `TrackHash` of a track's content.
  - Two runs of the same items in the same chunks digest alike, whatever their run ids or piece cuts. Any differing
    item changes it. Each chunk is read and hashed once; the writer's stated hash is not trusted. Self-contain uses it.
  - Why: remote-run (P2555#14dec-0119) proves a node's decoded proxy equals the home's.
  - Where: `eventfull_store/src/read/digest.rs`, `read/mod.rs`, `store.rs`.
  - Tested: `eventfull_store/tests/it/digest.rs`.
- ✅ **CORE-171 copy-chosen-runs**
  - `Store::copy_runs(project, runs, to)` copies a project, this one or one it references, with every entry and the
    data of the named closed runs alone, as self-contain lays a copy: each run checked by its track digests. The
    store's own project is copied with its writer held. An open run, or one whose data the project lacks, is refused.
  - Why: remote-run (P2644#3dec-2007) hands another PC the runs a leased unit reads.
  - Where: `eventfull_store/src/contain.rs`, `project/compact.rs`.
  - Tested: `eventfull_store/tests/it/contain.rs` (`a_copy_of_chosen_runs_reads_them_alone_elsewhere`).
- ✅ **CORE-172 run-covers-parts**
  - `RunRecord::covers_parts` (core wire `w4.9`): a run over several separate ranges names them, `covers` their hull.
    Parts are sorted, apart and never instants; `RunRecordOwned::covers_gaps` checks them (`CoversPartsRefused`), at
    most `COVERS_PARTS_MAX`. A record that breaks the rules is refused at begin (`RunRefused::CoversParts`).
  - The timeline takes the ticks between the parts as the run's gaps: a layer below shows through, else they read as
    holes (`HoleWhy::Gap`). A record read from a file whose parts break the rules makes the layer `Unreadable`.
  - A reader that knows only `covers` takes the hull. A ranged put still reaches its range past `covers`.
  - Why: zyablik's `broadcast run --over-videos` (P2644#15dec-2133) runs one whole-broadcast pass over many moments.
  - Where: `eventfull_core/src/run.rs`; `eventfull_store/src/timeline.rs` (`RunAt::gaps_on`), `write/mod.rs` (`run_id_of`).
  - Tested: `eventfull_store/tests/it/covers_parts.rs`; `eventfull_core/tests/it/round_trip.rs`
    (`a_run_record_reads_across_its_covered_parts`, `covered_parts_follow_their_rules`).
- ✅ **CORE-173 backfill-id-reencoded**
  - A run's id hashes `RunRecordOwned::id_bytes`: the record in its w4.8 shape, then each field appended since that
    is not at its default, tagged (`IdAppended`). A field appended at its default leaves every id as it was.
  - Why: ids are recomputed from records (a deterministic rerun, the backfill run of a run). Hashing the record's
    current encoding changed them whenever a field was appended, so a file written before kept backfill runs no
    lookup found. `aliases` changed ids this way once (`84b97220..` to `55ebbd7a..`); files from before it stay so.
  - A field appended to `RunRecord` adds a variant to `IdAppended`; `RunRecordIdBase` never changes.
  - Where: `eventfull_core/src/run.rs` (`id_bytes`), `eventfull_store/src/write/mod.rs` (`run_id`, `run_id_noted`).
  - Tested: `eventfull_store/tests/it/covers_parts.rs` (`a_file_written_before_covered_parts_finds_its_backfill_run`,
    over `tests/fixtures/w4_8_backfill`, written by the build before `covers_parts`);
    `eventfull_core/tests/it/round_trip.rs`.
- ✅ **CORE-174 grid-track-writer**
  - `RunWriter::add_grid_track` and `GridWriter<S>`: a series track with fixed axes (ww_tape FMT-15 grids), whole
    time steps pushed, tiles cut, encoded and summarised by the project's mux (`GridHandle`), in the project file only.
  - The handle parks with its run when dropped (`RunWriter::grid` takes it again); `seal`, `seal_all` and close
    complete its chunks. `gap` starts a new time grid. `add_series_track` refuses a def with axes, and back.
  - The tiles of a time step share the run's `chunk_bytes`, at least 64 steps a tile's chunk: a short read decodes
    about as much as a series chunk, however many tiles a step has.
  - Why: the spectrogram producer (AX-17) writes power spectra as a grid the heat-map lane draws (P2555#6dec-1723b).
  - Where: `eventfull_store/src/grid_writer.rs`, `write/mod.rs` (`Parked::Grid`), `project/run.rs` (`add_grid`).
  - Tested: `eventfull_store/tests/it/grid_tracks.rs` (`the_tiles_of_a_time_step_share_the_runs_chunk_bytes`).
- 📋 **CORE-175 reopened-grid-tracks**
  - A reopened run takes no more time steps on its grid tracks: resume skips them (`project/resume.rs`).
  - Plan: retake a grid's handle at its next time step, as series tracks are retaken.
- ✅ **CORE-176 grid-track-reads**
  - `ChainReader::grid_index`: a grid's chunks, space overview chunks and tile summary blocks, listed once per reader
    from each piece's index and kept until a refresh. `GridIndex` gives the shape, the time steps and their ticks.
  - `grid_cells` reads the cells of a box of tiles over a tick range, as written or at an overview level (min, max,
    mean); `grid_nodes` reads each tile's summary nodes at a level. Both find blocks by binary search per tile.
  - Grid tracks stay out of the chain's chunk and summary lists, which series reads key by first item: series reads
    refuse a grid (`WrongKind`). A grid block that doesn't read is counted in `GridVisit` and passed over.
  - Why: the heat-map lane (P2555#6dec-1723b) draws spectrograms from grid tracks (CORE-174).
  - Where: `eventfull_store/src/read/grid/mod.rs`, `describe.rs` (`lists_chunks`, `is_grid`).
  - Tested: `eventfull_store/tests/it/grid.rs` (several pieces, a tick range, overviews, tile summaries, a project run).
- 📋 **CORE-177 grid-chunk-verdicts**
  - Grid reads check no chunk against the verdict table and keep no decoded chunk in the chunk cache: both are keyed
    by a track's first item, which every tile of a time step shares.
  - Plan: key verdicts and cached chunks by tile as well, then read grids through them.
- ✅ **CORE-178 grid-live-follow**
  - A refresh that finds new blocks of a grid track names it changed (`Refreshed::tracks`); its index is listed again
    on the next ask. A timeline over the writer's store draws each batch a producer writes,
    sealed or not (CORE-206).
  - Where: `eventfull_store/src/read/refresh.rs` (`Added::grids`), `describe.rs` (`reads_grid`).
  - Tested: `eventfull_spectrogram/tests/it/main.rs` (`a_grid_being_written_is_followed_step_by_step`),
    `eventfull_timeline/tests/ui/grid_follow.rs`; sample `eventfull_samples::status::GrowingGrid`.
  - Open: a store open to read shows no grid of a run being written (CORE-132, the ignored test in `grid_follow.rs`);
    a refreshed piece's grid blocks are listed again whole, not added to the kept index.
- ✅ **CORE-179 undo-cut-slots**
  - An undo or a redo applies the inverse of the entry it names as its own entry: a cut made again is keyed by it.
    `changed_slots` names the slots of those calls too, so a writer putting only the changed slots keeps that cut.
  - Where: `eventfull_core/src/carry.rs` (`changed_slots`).
  - Tested: `eventfull_core/tests/it/slots.rs` (`a_redo_of_an_undone_cut_names_its_cut_among_the_changed_slots`);
    the slots proptests run on the workspace's fixed seed with no file of failures (BUILD-12).
- ✅ **CORE-180 store-spill**
  - `MemoryBound::keeping` keeps every piece of a memory store: past `warn_bytes` it shows warned (`MemoryHeld`), at
    `bytes_max` each data call is refused (`Refused::MemoryFull`) before the item enters a chunk; nothing is dropped.
  - `Store::spill(file)` moves such a store into a new project file while runs are written: the pieces are copied into it
    back to back, the one being written last, then the writer goes on in it and the memory copies go. Seqs stay,
    and a reader reads each piece at its place in the file, so readers read on. A second spill moves the file
    (CORE-192). One that finds no room changes nothing (CORE-271).
  - The file opens as the project (`Store::open`). `spilled_to` names it.
  - The pieces written after a spill are cut as a project file's (CORE-198).
  - Why: a session recorded in memory (Scopewright P2482) must never drop data, and must go to disk at a size or
    an idle time.
  - Where: `eventfull_store/src/spill.rs`, `spill_file.rs`, `project/spill.rs`, `sink.rs` (`MemTapes`), `sources.rs`
    (`MemoryChain`), `project/memory.rs` (`WhenFull`).
  - Tested: `tests/it/spill.rs`; `eventfull_store_ops` `Op::Spill` against the model (CORE-129).
- 📋 **CORE-182 transfer-open-runs**
  - `transfer` and `copy_runs` refuse a memory project, and open runs of any project: a one-file save of a session
    still recording is not possible. A spill (CORE-180) saves it into a project file instead.
  - Plan: copy the closed runs and the sealed part of open runs into the file, then switch the writer as a spill does.
- 🐛 **CORE-183 core-bundle-quantities**
  - Bug: `SNAPSHOT_BUNDLE` holds exact_units' `Fixed` as an opaque type, without its definition: a field of an
    `eventfull_core` item that is a quantity does not decode by fields (TL-90), and the item shows as hex. Burst items
    (AX-21) read through a registered decoder (`eventfull_view/src/decode/analysis.rs`) until the bundle carries it.
  - Tested: `eventfull_view/src/decode/tests.rs` (`a_core_items_quantities_decode_by_fields`, ignored).
- ✅ **CORE-184 evicted-hole**
  - Data a memory bound drops stays visible as deliberately missing: an `Evicted` entry of the run (core wire `w4.11`)
    names each track's stretch, the bound's bytes and, by its wall time, when. The run's state keeps them joined by
    bound (`RunState::evicted`, `TrackSlot::evicted`), so every later read names the hole.
  - A memory project's ring notes where each piece's chunks start; a drop writes one `Evicted` entry per run, the
    stretch up to the first item held. Memory-only tracks (CORE-157) keep theirs in the process, no entry naming them.
  - Reads: `HoleWhy::Evicted` holes over the dropped ticks, which the run's layer still owns, for events and series
    tracks; `Store::evicted` lists them.
  - Where: `eventfull_core/src/entry.rs` (`Evicted`, `Eviction`), `model.rs`, `carry.rs`;
    `eventfull_store/src/project/memory.rs` (`Ring`), `memory_tracks.rs`, `timeline.rs` (`RunAt::evicted_holes`).
  - Tested: `eventfull_core/tests/it/model.rs` (`evictions_join_by_bound`); `eventfull_store/tests/it/evicted.rs`,
    `memory.rs` (`a_drop_is_recorded_as_evicted_up_to_the_first_item_held`), `memory_tracks.rs`.
- ✅ **CORE-185 grid-rerun-own-chunks**
  - A run's grid index lists only its own track's blocks. Before, a rerun's grid (a spectrogram run again, the same
    track identity) also listed the earlier run's chunks and summaries from the shared pieces: its heat-map lane drew
    both runs' cells, past where the rerun had written, on time steps mapped through both runs' stretches.
  - Where: `eventfull_store/src/read/grid/mod.rs` (`GridIndex::number`, `list_piece`, `list_grids`).
  - Tested: `eventfull_store/tests/it/grid.rs` `a_rerun_grid_reads_its_own_chunks_alone`.
- 🐛 **CORE-186 core-bundle-per-piece**
  - Bug: every piece holds `SNAPSHOT_BUNDLE` twice, its record and ww_tape's first copy 4 KiB on: 2 x 63,322 bytes
    in 0.108, 126,644 of a 143,360-byte closed piece. Docs are 78% of it; without them it is 13,836 bytes.
  - Each new core type grows every piece by twice its bundle bytes: CORE-184's `Evicted` added 1,414 per copy (325
    without docs), a closed piece's 4 KiB close padding (ww_tape `PIECE_ALIGN`) by 0 or 4,096. Its data costs a track
    slot one byte at most.
  - 78,659 bytes a copy in 0.133.0, 15 KB more than in 0.132.0; 16,882 without docs.
  - Plan: embed the bundle without docs, which `own_snapshot!` of wire_weaver does not emit yet; the owner decides.
  - Tested: `eventfull_store/tests/it/piece_files.rs`
    (`each_piece_holds_the_core_bundle_twice_at_most_and_little_else`), `eventfull_core/tests/it/slots.rs`
    (`an_empty_eviction_adds_a_byte_at_most_to_a_track_slot`).
- 🚧 **CORE-188 unsaved-runs**
  - `RunOptions::storage`: `Storage::Unsaved { bytes_max }` keeps a run in a memory project of its own, nothing of it
    in the project file. The store reads it as any run (timeline, record, state); `Store::is_unsaved` marks it.
  - Bounds: the run's own (default 32 MiB, `Store::set_unsaved_bytes_max` while it runs) and every unsaved run's
    together (`StoreOptions::unsaved_bytes_max`, 256 MiB): past either the oldest whole pieces go, from the run begun
    first. What went is counted exactly per track (`UnsavedHeld::tracks`) and reads as `HoleWhy::Evicted` holes.
    `UnsavedHeld::near_limit` flags a run past `unsaved_warn_percent` (80) of its bound.
  - `Store::save_run` copies its pieces byte for byte into the project file `<name>.files/<run id>.run.wwt`, its
    writer goes on there, and the project references the file and puts the run as it was put: id, items and entry
    times stay.
    `Store::discard_run` and `StoreWriter::discard` drop it; a close of the store or a crash loses it.
  - A memory store spilled to a file (`Store::spill`, CORE-180) saves beside that file, as a store opened from it
    would; one not spilled refuses with `Refused::InMemory`.
  - A saved run may not read an unsaved one: begin and save refuse with `RunRefused::Unsaved` naming it.
  - A timeline marks its lanes (TL-238); a subscription hears a discard as a project change.
  - Each unsaved run's layers lie in a band of their own over the project's. A track's bands order by where they
    start on the timeline, an unranged one lowest, then by the order the runs were begun, never by run id.
  - Open: a save into the project file itself; a cursor's `RamLimit` gap (P2555#17nov-2210b); a second spill into
    another parent folder leaves the saved runs' folder behind, its references then not found.
  - Where: `eventfull_store/src/unsaved.rs`, `spill.rs` (`Store::home`), `project/unsaved.rs`,
    `project/shared_bound.rs`, `project/memory.rs`.
  - Tested: `eventfull_store/tests/it/unsaved.rs`; property tests and seeds in `eventfull_store_ops` (`unsaved.rs`,
    `seeds-unsaved/`), fuzz target `unsaved-ops` (`just fuzz-unsaved-ops`, smoke in `just test`).
- ✅ **CORE-191 spill-dropping-store**
  - `Store::spill` takes a memory store that drops its oldest pieces (`MemoryBound::dropping`) as well: it writes
    what was dropped as `Evicted` entries, keeps every piece from then on and moves to the file as CORE-180 does.
  - What was dropped stays an evicted hole (CORE-184) in the store and in the file, which opens as the project:
    a cut carries every live slot, so the first pieces are not needed. `MemoryHeld::dropped_bytes` keeps counting it.
  - A spill that fails leaves the store dropping as before.
  - Why: a session that drops its oldest data at its RAM limit (Scopewright P2482) can still be saved or spilled.
  - Where: `eventfull_store/src/project/spill.rs`, `project/memory.rs` (`Ring::bound`, `set_bound`), `spill.rs`.
  - Tested: `eventfull_store/tests/it/spill.rs` (`a_store_that_drops_spills_and_keeps_its_evicted_hole`,
    `a_dropping_store_whose_spill_failed_drops_on`); property test `eventfull_store_ops` `tests/it/dropping.rs`.
- ✅ **CORE-192 spill-move**
  - A spill of a store spilled before (a save of a spilled session) renames its file to the new name, made first so
    that no other file is replaced. Where the system refuses the rename (another file system), it copies the file
    into a new one without a cut, and the old file is the caller's to remove.
  - A reader made before the move reads on through its open file, or opens the file again under its new name.
  - Measured: a save of 1.08 GB spilled on ext4 took 2.38 s by copy, 16 to 34 ms by rename.
  - Where: `eventfull_store/src/spill_file.rs` (`SpillFile::rename`, `open_piece`), `project/spill.rs`.
  - Tested: `spill.rs` (`a_spill_whose_rename_fails_copies_the_project`), `tests/it/spill.rs`
    (`a_spill_on_one_file_system_renames_the_file_and_readers_read_on`).
- ✅ **CORE-196 layer-clocks**
  - The layers of one track may count different clocks where a two-way route of the project's clock graph joins
    each to the track's clock, the newest giving run's. Put accepts such a run or range (`RunRefused::OtherClock`
    only without a route); the timeline places each layer's range, items, gaps, extent and series stretches through
    the route, and a layer with no route stays `Missing::OtherClock`.
  - Placing: an item's start rounds down by its segment, its end up; a span maps to its image's hull. Reads in a
    range of the track's clock read the ticks of the layer's clock that map into it.
  - The graph is built per timeline and only for a track whose layers' clocks differ: a moved manual segment moves
    its layer alone on the next read.
  - Why: Scopewright (FILE-13) writes each sound file's run on a clock of its own, placed on the session's clock.
  - Where: `eventfull_store/src/placed.rs`, `timeline.rs` (`RunAt::route`, `Timeline::add_routes`), `parts.rs`
    (`Filter`), `timeline_series.rs` (`placed`), `store.rs` (`check_put`), `read/chunk.rs` (`ItemColumns::map_times`).
  - Tested: `eventfull_store/tests/it/layer_clocks.rs`.
- ✅ **CORE-197 join-pieces**
  - `Store::join_pieces(folder, to)` joins a project kept as a folder of piece files into one project file: each
    closed piece ends aligned and counts offsets from its start, so the pieces back to back are the file. The folder
    is opened and closed first, which closes a last piece left open; `to` is read back and its state compared.
  - `Store::join_into(to)` closes an open store of a folder and joins it; a run of its own still open refuses it.
  - The folder stays for the caller to remove. Its `<name>.files/` folder is the file's when `to` takes its name.
  - Why: projects saved as folders (Scopewright before P2482) convert to one file without a loss.
  - Where: `eventfull_store/src/join.rs`.
  - Tested: `eventfull_store/tests/it/join.rs`.
- ✅ **CORE-198 spill-cut-policy**
  - From a spill on, over a compact and a later spill, the writer cuts at `ProjectOptions::cut`, as that of a project file
    (CORE-142): one piece where no size is set, so the definitions are not repeated every megabyte.
  - `ProjectOptions::memory_cut_bytes` is the size of a piece in memory, until the spill, where it is not the file's. None: the
    file's, else the bound's. It never goes past the bound's.
  - Where: `eventfull_store/src/project/mod.rs` (`memory_chain_options`, `spilled_chain_options`), `project/spill.rs`,
    `project/compact.rs` (`moved_to_copy`); ww_tape's `TapeMux::set_cut_policy`, `set_near_policy`.
  - Tested: `eventfull_store/tests/it/spill_cuts.rs`, `src/spill.rs`; `eventfull_store_ops` cuts its memory store every 4 KiB.
  - From the spill on, the writer makes the second copy of each definition as in a project file, against a lost sector.
    In the piece begun in memory its next block brings them: that piece may never be cut, and the spill writes nothing itself.
  - As in a project file, no sector holds both records of a definition, however long it is. Typed items have one record.
  - Pieces ended in memory keep one copy, as readers hold places in them. A compact joins them, with the copies the next pieces
    bring. Where `ProjectOptions::cut` has a size, it may keep one as it is: a second copy, 64 KB for eventfull_core's bundle,
    could make the file larger (CORE-208).
  - Such a piece is as long as `memory_cut_bytes` lets it get. A lost sector may cost it a track or a clock; a lost bundle is
    read from the next piece.
  - Tested: `eventfull_store/tests/it/near_copies.rs`, each sector of a long piece lost in turn, against a file store.
- ✅ **CORE-199 refresh-extends-caches**
  - A refresh of a growing chain extends the reader's kept caches with what was added, not builds them again, so a
    live view's cost per frame stays flat as the track grows. `ChainReader::work` counts what each cache took.
  - `Refreshed::grown` names the tracks whose blocks only grew, each with the least first item added.
  - Series timelines: open frames lie over the timeline, the next ones replace them; each chunk is taken once.
  - A paged track's whole chunk list and summary lists take the new blocks in place; its pages are put in order once
    per piece paged to find its last chunk.
  - Grid indexes: a refresh hands the grid blocks it walked or listed to the kept index, which lists them on the next
    ask; a dropped first piece lets go of its blocks. Pieces stay unread past the walk.
  - Heat-map range: a lane keeps the means it folded and folds on from each tile's last chunk or node of a grid
    that grew; another summary level or a dropped front folds again.
  - State put orders: puts added after the last are placed into the kept orders, in shared segments, and the rows'
    clusters made again from the first one they may join. A put before the last, a truncate or a dropped front makes
    them again. The timeline's state part and a lane's reads take the order's segments, no copy.
  - Where: `eventfull_store/src/read/work.rs`, `read/series_timeline.rs` (`lift_open`), `read/refresh.rs` (`merge`),
    `read/chunk_list.rs` (`ChunkList::grew`, `last_chunk`), `read/grid/mod.rs` (`GridAdded`, `list_grid_on`),
    `read/state_puts.rs` (`StatePuts::reset`, `Order::extend`), `read/state_ordinals.rs` (`extend_clusters`),
    `eventfull_view/src/heatmap/mod.rs` (`RangeFold`).
  - Tested: `tests/it/live_series.rs` (`a_held_series_timeline_takes_only_the_chunks_a_refresh_added`),
    `tests/it/chunk_list.rs` (`a_refreshed_reader_lists_only_what_its_lists_grew_by`),
    `tests/it/grid.rs` (`a_held_grid_index_lists_only_the_blocks_a_refresh_added`), eventfull_view's
    `tests/it/heatmap_levels.rs` (`a_growing_grids_range_folds_only_the_chunks_it_grew_by`),
    `tests/it/state_ordinals.rs` (`a_refreshed_state_track_orders_only_the_puts_a_refresh_added`).
  - Cost: refresh and frame flat from 20 to 2000 rounds of a run growing a hundredfold (`eventfull_benchmarks`
    README, Refresh cost: `src/refresh_cost.rs`).
- ✅ **CORE-200 track-origin**
  - A run keeps where a track's items come from, beside the track's identity and not part of it: a device's serial,
    board and firmware, a file's name. The same track recorded from two boards stays one track, each run its own.
  - A `TrackOrigin` (`eventfull_core`, wire `w4.13`; eventfull_view `w5.23`) is a describe item of its run: at most `TRACK_ORIGIN_ROWS_MAX`
    rows of name and value; a run writer gives it with `RunWriter::origin` before or after the track is added, a
    later one replaces it: each carries a `revision` (wire `w4.14`, view `w5.24`) and the highest counts, as a tape lists typed
    items by hash, not in the order given. A reader finds it in `Described::track_origins` and `TrackFacts::origin`.
  - Shown in a lane's info window as an "Origin" group and in its head's tooltip in one line.
  - Where: `eventfull_store/src/describe.rs` (`add_track_origin`), `eventfull_view/src/inspect/words.rs` (`origin_line`),
    `eventfull_timeline/src/widget/heads.rs` (`note`); P2482#21dec-1910.
  - Tested: `eventfull_store/tests/it/catalogue.rs`, `eventfull_timeline/tests/ui/widget.rs`.
- 🐛 **CORE-202 memory-close-last-summaries**
  - A run closed in a project in memory leaves its last samples without summaries at every level (199 276 samples in
    chunks of 1 MiB: the last 620 with blocks of 2 KiB, 2 668 with those of 16), where a project file's covers them all. A
    zoomed-out read takes them raw.
  - Where: not found yet; a memory project's close of a series track (`eventfull_store/src/project/`).
  - Tested: ignored `tests/it/live_series.rs` `a_closed_run_in_memory_s_summaries_cover_its_last_samples`.

- ✅ **CORE-201 unsaved-moves**
  - `Store::take_unsaved` takes the finished unsaved runs (CORE-188) off a store, `Store::adopt_unsaved` holds them in
    another open of the project: its copy (`Store::transfer`) or the file its folder is joined into
    (`Store::join_into`). Each keeps its id, items, puts, counts and what its bound dropped; nothing is copied.
  - A run still written stays, as does one that reads it. A run the target holds, one that reads a run it lacks or a
    deleted one, and a store open to read refuse the adoption: the runs are lost, as at a close.
  - Adopted runs lie over the target's own unsaved ones and count into its bound for all of them.
  - `Store::close` takes `&self`: it ends the store and lets go of the file's lock while others still hold the store.
  - Why: an app saving a project under another name kept none of its unsaved results (Scopewright TL-278).
  - Where: `eventfull_store/src/unsaved.rs`, `store.rs` (`Store::close`), `project/shared_bound.rs`.
  - Tested: `eventfull_store/tests/it/unsaved_moves.rs`.
- ✅ **CORE-203 unsaved-put-heard**
  - A put of an unsaved run (CORE-188) is a `Change::Project` to every subscription, `version` as it was: a catalogue
    that looked between the run's begin and its put takes the new layer at once, not only when the run closes.
  - Where: `eventfull_store/src/store.rs` (`put_unchecked`), `unsaved.rs` (`Unsaved::moved`).
  - Tested: `eventfull_store/tests/it/unsaved.rs` (`a_put_of_a_run_still_written_is_heard`).
- ✅ **CORE-286 touched-tracks-told**
  - `Change::Project` names the tracks that the project's calls touched since the subscription's last look (`TouchedTracks`):
    a reader of a track that is not named has nothing to read again. None where only the version moved.
  - An entry touches the tracks of its puts, runs, cuts, holes, keep rules, kept stretches, pins and files, those its user items
    are on, were on or lead to, and the track whose id is in a path below `settings/`. Its undo and redo touch the same.
  - All are told for a clock map, a reference or a prune of runs, past `TOUCHED_TRACKS_MAX` (1024) tracks, and to a
    subscription more than `TOUCHED_ENTRIES_MAX` (4096) calls behind, or fewer where they name many tracks.
  - Cursors, the packet reader, the lanes, signal lanes and the storage page read again only for tracks of theirs; the catalogue
    skips changes of no track. Comments, source names and lineage still go by the project's version.
  - Why: an app's window read 8 kinds of whole small tracks again at every entry.
  - Where: `eventfull_core/src/touched.rs`, `eventfull_store/src/project/touched.rs`, `store.rs` (`Change`), `unsaved.rs`.
  - Tested: `eventfull_core/tests/it/touched.rs` (random calls against what the project says of each track),
    `eventfull_store/tests/it/touched.rs`, unit tests in `project/touched.rs`.
- ✅ **CORE-204 runs-share-piece**
  - Runs of one series track identity that lie in one closed piece, such as short takes of one sound card in memory,
    each read their own samples. The piece's index states stretches by track id alone, so they are taken only where
    one track has the id; else each run's timeline comes from its own entries and chunk heads.
  - Where: `eventfull_store/src/read/chunk_list.rs` (`paged_entries`).
  - Tested: `eventfull_store/tests/it/live_series.rs` (`runs_of_one_identity_in_a_closed_piece_read_their_own_samples`).
- ✅ **CORE-205 ended-runs-let-go**
  - A project kept open writes any number of runs one after another. The mux holds each run's describe items (run
    record, notes, manifest) for later pieces, 1024 at most; those of ended runs are let go, first ended first, when a
    new run needs their room. Only runs being written can fill it.
  - While there is room an ended run's items stay held, so a store that drops its oldest pieces keeps its run record.
  - Why: a six-hour capture that wrote a run per unit of work failed at the cap.
  - Where: `eventfull_store/src/project/held.rs`, `project/run.rs` (`ProjectRun::end`).
  - Tested: `eventfull_store/tests/it/runs.rs` (`a_store_kept_open_writes_more_runs_than_the_mux_holds_items`),
    `tests/it/spill.rs` (`a_run_ended_before_its_pieces_dropped_keeps_its_record_and_state`), `src/project/tests.rs`.
- ✅ **CORE-206 grid-open-steps**
  - A grid's time steps since its last seal are read in the writer's process as a series' open frames are: a pushed step
    is there at once, its cells and its space overviews, each step once. `Store::refresh_held` takes them; other
    processes read what is sealed. A writer holds at most 4 MiB open, then seals.
  - Where: `eventfull_store/src/grid_writer.rs`, `open_series.rs` (`Frames`), `read/grid/open.rs`.
  - Tested: `eventfull_store/tests/it/grid_tracks.rs` (`a_grids_open_time_steps_are_read_before_a_seal`).
- ✅ **CORE-207 state-check**
  - Whether a project's state holds every call its entries make. An index that lists no block of some entries hides
    them from an open, and the state written next lacks them for good while every later open says nothing.
  - Reads every block, no index asked, applies all entries from the project's first, and compares the result with the
    state in the file and the one an open reads: counts per kind of object, each call lacking with its place and wall
    time, each object that differs, calls made on the poorer state that a person must decide about.
  - Whole, damaged (repairable while the file holds every call), or not to be told: first pieces gone, entries damaged
    or of a newer eventfull, referenced projects not found. A compact is reported; a copy that leaves no note can't be.
  - An index that doesn't read makes the project damaged and repairable by a compact, no call lacking. Only bytes count as
    such that the lengths of indexes and closes fill, or where a later index lists no block, as puts lost beside them are
    in no count. The open tells of the same indexes, except where only pages are damaged that it leaves unread: lists of
    chunks, summaries and puts of states.
  - Counts damaged blocks of recorded data in the project file too, no one having read them, also those whose head reads;
    stream files are not read. A close lost alone counts among them, though no data went with it.
  - Takes no lock and writes nothing. 1.3 GB with 1000 runs: 2 s, 41 MB of memory.
  - Where: `eventfull_store/src/check/` (`scan.rs`, `replay.rs`), the command in `eventfull_project_cli`.
  - Tested: `eventfull_store/tests/it/check.rs`, `eventfull_project_cli/tests/it/`; `eventfull_store_ops` checks each
    file store it drove.
- 🚧 **CORE-235 clocks-of-each-run**
  - Every run of a project file reads its own clocks and maps, whatever other runs define under the same keys: after a
    reopen, a recovery, a compact, a cut and a copy too. A clock definition in the file names its run as owner.
  - Data without a map of its own takes the map of the run that began first, never one that a module gave (FEED-7).
    Runs with different maps are told as a conflict.
  - One key with two rates or origins is two clocks, not lined up. The run that began first keeps the key.
    In memory the others go by a name (`ClockNames`), which no module can change for a recording.
  - A saved thing names the key and a run that defines it, always (`ClockRef`); it is never another clock of the key. A key
    saved alone, by an older build, is the clock that goes by it now, not known while an earlier run does not read.
  - The first mark on a clock keeps its rate and origin in its entry (`Entry::clocks`), 40 bytes once a clock. So it stays
    known past a trim, a discard and a library let go, also where no track is on it. A trim or compact lets it go once
    the run is gone and nothing names it, an undo included.
  - A run keeps 4096 clocks at most (`KEPT_CLOCKS_MAX`), 16 times a module's: a mark on one more is refused
    (`Limit::KeptClocks`). A file that holds more opens with the first ones. `EntriesLost::kept_clocks` and the project's
    summary tell how many are left out. A run that a compact removes keeps no more either. The cost of making the names grows in line with the number of clocks.
  - A run taken again that defines such a key otherwise takes no new mark on it: `Refused::ClockDefinedAgain`.
  - An item of another project goes through `ClockNames::taken_item`, a clipboard through `Clipboard::taken`: each clock
    is put on a run here that agrees, a recording's only on a recording's, else told as unknown.
  - A layout keeps rate and origin of its clocks. In another project each finds one that agrees on key, rate and origin.
  - A run made of modules' runs alone counts as a module's. A module's run defines at most 256 clocks.
  - Open: a mark made after a reopen on a clock that only a closed run had, on no track, is saved by its key alone: a module
    can place it. An app's copy with one module among its inputs counts as a module's whole, a recording's clock in it too.
    A layout that a host holds in memory keeps the old names of its groups. A run made of a library's module is known
    as a module's only once it is shown. Each has an ignored test.
  - A host calls `LayoutOwned::save_clocks` before it writes a layout and `load_clocks` after it reads one. A comment or
    clip that goes to another process passes `ClockNames::saved_item`.
  - A file with such clocks states core wire `w4.18`: an older build refuses it (`Refused::WireLine`).
  - Runs of an older build share one clock per key and read as before. Such a run taken again gets clocks of its own for
    new tracks; its earlier tracks stay on the shared ones.
  - `ef check` names the older runs whose shared clock or map was defined differently again. The definition that was
    replaced stands in the file before the first track of the later run, while that piece is kept.
  - Not told apart: a run of an older build that corrected its own map while another run shared it.
  - Names are made again when the state of any run differs from the one they were made of (`RunNow`), never by a list of
    events; closed runs are read in one pass over the file's index. An open, a refresh, a close and a compact make them, so
    a view that draws finds them made: with 1000 runs, 0.1 ms a frame while a module defines clocks, 0.9 ms at worst.
  - Where: `eventfull_store/src/{describe,clock_graph}.rs`, `clock_names/`, `project/{run,resume,compact}.rs`,
    `check/shared.rs`; `eventfull_view/src/inspect/time/maps.rs`, `layout.rs`.
  - Tested: `eventfull_store/src/clock_names/anew.rs` (names kept against names made anew after random operations),
    `eventfull_store_ops` (`marks.rs`, `seeds-marks/`; fuzz target `mark-ops`, `just fuzz-mark-ops`),
    `eventfull_store/tests/it/{run_clocks,taken_marks,marks_attacked,module_maps,layer_clocks}.rs`,
    `eventfull_core/tests/it/kept_clocks.rs`, `eventfull_store/src/project/tests.rs`,
    `eventfull_feed_store/tests/it/{attack,plain_key}.rs`, `eventfull_view/tests/it/{clock_names,inspect_time,layout}.rs`, `eventfull_query/tests/it/facts.rs`.
- 🐛 **CORE-240 clock-names-after-trim**
  - After a trim the names may tell another set of clocks than the files, until the project is opened again. A run left by
    the trim keeps a clock whose definition went with the piece. A run begun again under a trimmed run's id lacks the
    clocks that the file still says of that one; only fixed ids (`RunOptions::nonce`) come twice.
  - No mark is affected: its clock is kept (CORE-235), and no clock is taken for another.
  - Ignored tests: `eventfull_store/src/clock_names/anew.rs` (`a_run_begun_again_after_a_trim_says_what_its_file_says`,
    `a_run_that_a_trim_leaves_says_what_its_files_say`).
- 🐛 **CORE-241 crafted-entries-cost**
  - One entry costs what it holds, not a product of its lists: `Compact`, `Keep`, `Evicted`, `EditItems` and undos. A
    chain of undos has at most 1024 (`UNDO_DEPTH_MAX`).
  - Open: many small entries of a crafted file still cost more than their bytes. The files eventfull writes have few of each.
    - An undo or a redo keeps a copy of what it applies, so entries of some 60 bytes each can take the memory of a large one.
    - Each entry goes over a list that earlier ones made: map segments of one clock pair, the pins at a `DeleteRun` or a
      `Prune`, the puts at an undone `Withdraw`, the gaps of a track, the undone edits of one item, a cut's keeps, and
      the whole state at a `Create` or a `Reference`.
  - Where: `eventfull_core/src/model.rs`, `stretches.rs`, `refs.rs`.
  - Tested: `eventfull_core/tests/it/{model,kept_clocks}.rs`, `eventfull_core/src/stretches.rs`.
- ✅ **CORE-208 compact-carries-every-definition**
  - A compact grew a file of several pieces at each piece boundary: the copy was cut wherever the old file was, and each cut
    repeated every definition. A file that began in memory has such a cut every few megabytes, and a compact could free less
    than it wrote.
  - The copy joins the pieces, and so do a self-contain, a transfer and `Store::copy_runs`. It keeps a cut where its piece has
    the size of `ProjectOptions::cut`, where the next piece may not fit or their index would need a checkpoint (some 9 000
    blocks), and before the newest piece where an opening starts from it (CORE-248). The piece after a cut carries the definitions the old one held, no more.
  - Copies of a definition against damage stay as the old file has them, none is added. Checkpoints of the index are not
    written: they shorten the scan after a crash, and the copy is closed before it is renamed. A closed file whose index is
    damaged is scanned whole.
  - Nothing else needs an old cut: entries are told by place and items by number, and labels and trims are of piece files.
  - 33.5 MB of noise that stays, cut at 1 MiB in memory, a run of 2^20 samples removed: 47.7 to 46.9 MB before, 47.7 to
    40.5 MB now.
  - Where: `eventfull_store/src/project/old_cuts.rs`, `project/compact.rs` (`copy`, `SlotPuts`, `Copies`).
  - Tested: `eventfull_store/tests/it/joined_pieces.rs`, `src/project/compact.rs`.
- ✅ **CORE-209 run-open-own-part**
  - Opening a run of a project file walks its own definitions, index entries and pages, however many runs the file holds.
  - A run of 16 tracks: 54 entries at 80 runs and at 640, about 80 µs; before, 95 µs and 270 µs.
  - Bundles and other shared items go to every reader, a clock and its maps to the run that owns it (CORE-235). A track number that changes owner within a file does
    too: the first run lets it go.
  - Not covered: a project kept as a folder of pieces, a memory project and pieces added while followed read whole indexes.
  - Where: `eventfull_store/src/read/project_index/` (`ByOwner`, `Filed::file_shared`), `read/work.rs` (`indexed`).
  - Tested: `eventfull_store/tests/it/project_index.rs`, unit tests of `read/project_index/`.
- ✅ **CORE-210 state-checked-rewrite**
  - A compact, self-contain or transfer first checks the state (CORE-207); one lacking calls is refused, nothing written.
  - A trim compares only the entries: calls the pieces hold and the state lacks refuse it.
  - A state that can't be told whole goes on, said in the result; `StoreOptions::unsure_state` refuses it.
  - Cost: 1.4 GB with 1000 runs, 1.1 s of a 66 s compact; 24 s read once from a busy disk.
  - Where: `eventfull_store/src/check/refuse.rs`, `project/compact.rs` (`state_whole`), `project/pieces.rs` (`trim_loses_no_call`).
  - Tested: `eventfull_store/tests/it/refuse.rs`, `eventfull_project_cli/tests/it/`.
- ✅ **CORE-211 read-by-wire-version**
  - A stored type is read by the bundle its file names, else by a known definition of its crate on the same wire line, at
    the file's revision or a later one: `reads_wire`, one rule for the field reader, `Decoders`, recordings and the store.
  - No wire, the design line, another line or a newer revision: only the exact bundle reads it. A newer revision's
    variant would shift the fields after it.
  - A field an older file may lack is absent (`StoredAt::holds`), never its default: a filter, rate or histogram does not
    count it, a lane does not show it. A default without `#[since]`, or in another crate's type, can't be told: absent too.
  - A stream track that names no item type follows the same rule by its path: `known_stream` (TL-93).
  - Registered decoders still match by crate and path alone.
  - Where: `eventfull_core/src/wire.rs`; `eventfull_field/src/known.rs`, `stream.rs`, `field/mod.rs`; `eventfull_view/src/decode/lacking/mod.rs`;
    `eventfull_audio_record/src/read.rs` (`is_type`); `eventfull_store/src/describe.rs` (`wire_refusal`).
  - Tested: `eventfull_core/tests/it/wire.rs`; `eventfull_field/src/field/tests.rs`; `eventfull_view/src/decode/lacking/tests.rs`;
    two revisions of one crate in `eventfull_datagen/src/bundled.rs`, `revised.rs`.
- ✅ **CORE-212 open-past-history**
  - A compact keeps, of the puts of a slot of the project's state, the newest of each piece it writes: a run removed
    cost an open some 18 puts for good. A file compacted by an earlier version gets this at its next compact.
  - A closed run takes no shared definition while a project opens to read (`RunFollow::settle`), and every reader of a
    file shares one copy of each API bundle.
  - Bench (`eventfull_benchmarks history`, release, busy PC): 1600 runs removed and compacted: state read 277 to 121 ms,
    an open to write 770 to 335 ms, the file 13.7 to 8.0 MB. 800 runs: a catalogue from nothing 2.1 s to 90 ms.
  - Open: an open still grows with the runs ever removed. Their entries (6 a run) are the project's history, replayed for
    undo and to find lost ones; each keeps a slot and its facts track's definition. ww_tape's resume reads each closed
    piece's index (P2646#12dec-2213). Less needs a new entry kind or file format.
  - A compact starts no new piece at its end: an undo of an entry before it would be refused (`Missing::BeforeSnapshot`).
  - Where: `eventfull_store/src/project/compact.rs` (`SlotPuts`), `project/state.rs` (`applied_at_end`), `follow.rs`,
    `read/project_index/` (`Bundles`).
  - Tested: `project/tests.rs` (`a_compact_keeps_the_newest_put_of_each_slot`), `tests/it/follow.rs`
    (`closed_runs_take_no_shared_definitions_as_a_project_opens_to_read`), unit tests of `read/project_index/`.
- ✅ **CORE-213 layers-near-linear**
  - A track's layers take steps near linear in its puts: each put asks its direct neighbours only, not every put it
    reaches. Bench (`history`, release): 400 puts 527 to 1.0 ms; 800 puts 1.4 ms.
  - Where: `eventfull_core/src/layers/put_order.rs`; `eventfull_store/src/timeline.rs` (`build`, `add_routes`).
  - Tested: `eventfull_core/tests/it/layers.rs` (`stacks_match_the_plain_reference`: any puts against the rule written
    plainly), `put_order.rs` (`steps_grow_with_the_puts_not_their_square`).
- ✅ **CORE-214 grid-bytes**
  - `RunReader::track_bytes` counts a grid's chunks, space overviews and summary blocks, its open steps in memory;
    `ChainReader::explain_grid` tells its blocks per column and level over its time steps. The lane's figures have one
    entry per run a grid is shown from, with its chunks.
  - Where: `eventfull_store/src/read/bytes.rs`, `read/grid/mod.rs` (`GridBytes`), `read/grid/explain.rs`;
    `eventfull_timeline/src/lane/reads/mod.rs` (`run_figures`).
  - A grid read keeps what it found of each block, per tile, as its verdict: a bad block stays bad for every reader. The
    explain gives a chunk's state by it and the steps under damaged blocks, an overview's and a summary's too.
  - Tested: `eventfull_store/tests/it/bytes.rs` (one and two axes, a rerun, live, damage found by a read); unit tests in
    `reads.rs`, `verdicts.rs` and `read/grid/explain.rs`.
- ✅ **CORE-215 kept-timeline**
  - A store keeps every track's layers, and the tracks built of closed runs alone, until its project, a memory-only track
    or an unsaved run changes. A track with a run still written is built for each timeline.
  - At most 4 sets of projects kept apart, their tracks bounded in bytes (CORE-291). A track goes when a run it reads changed,
    or the store closed it.
  - Where: `eventfull_store/src/kept_timeline.rs`, `opened_runs.rs` (`Readers`), `timeline.rs` (`is_settled`).
  - Tested: `store.rs` (`the_timeline_is_kept_until_the_project_changes`).
- ✅ **CORE-216 settings-type**
  - A derived run saves its settings' type: their bundle, with every definition in it, and the wire version. A file alone
    gives their names, texts and units. A file without them opens as before.
  - The settings are a typed item of the run too: a chain writes a bundle only with what names it.
  - The run names the producer's commit in a build that takes the crates by git, as a consumer's. A working tree's build
    names none: its files may be no commit's.
  - Where: `eventfull_follow/src/record.rs` (`record`, `ProducerCrate`, `COMMIT`), `eventfull_follow/build/commit.rs`;
    `eventfull_store/src/describe.rs` (`DescribeState::new`); `ww_api::source_bundle!()` in each producer crate.
  - Tested: `eventfull_view/tests/it/settings.rs` (every producer; a file without the type);
    `eventfull_follow/tests/it/record.rs`; `eventfull_store/src/describe.rs`.
- ✅ **CORE-217 storage-report**
  - `ChainReader::layout_spans` lists what a stretch of a chain's bytes is: each block's owner, kind, piece, items and
    ticks, and a chunk's bytes per column with the codec. The spans touch, so their lengths sum to the file's.
  - `ChainReader::fold_layout` counts a whole chain, a bounded step at a time: totals per owner and kind, and at most
    4096 buckets in file order. It goes on after a refresh of a live run.
  - `fold_layout_with` gives each span to the caller once, in file order. `GridIndex::cell_chunks` lists a grid's chunks
    by tile.
  - A chunk is read by its head alone. Not known without its payload: whether the payload is good, the bytes per field of
    an item, the decoded length.
  - Where: `eventfull_store/src/read/layout_report.rs`.
  - Tested: `eventfull_store/tests/it/layout_report.rs` (pieces, a live run, damage, a torn end, a grid, no payload read).
- ✅ **CORE-218 tracks-in-one-step**
  - `RunWriter::add_events_tracks` defines several event tracks at once: one entry in the project instead of one per
    track. A step with a refused track adds none.
  - Where: `eventfull_store/src/write/mod.rs`, `project/run.rs`, `events.rs`.
  - Tested: `eventfull_store/tests/it/run_file.rs`.
- ✅ **CORE-219 outlasts-the-process**
  - `Outlasts::Process` leaves a close to the system: no wait for the disk. The end of the process loses nothing. A power
    failure may take the newest runs, never those before.
  - It writes no near copies of short data (`COPY_FIRST_PROCESS`). A cut always waits for the disk, `ProjectFile::sync`
    does on request.
  - A run opened after others adds the same bytes after many runs as after few (ww_tape FMT-29).
  - Where: `eventfull_store/src/project/mod.rs` (`Outlasts`), `project/run_file.rs`.
  - Tested: `eventfull_store/tests/it/run_file.rs` (bytes over 150 runs; every page lost in turn).
- ✅ **CORE-220 newest-piece-alone**
  - `ProjectFile::piece_written` and an open to write read no data of the pieces before the newest.
  - A piece whose index lost a page reads by its blocks, up to the lost page. An open to write refuses it (`Refused::Hole`)
    and changes no byte; `StoreError::is_damaged_end` tells the caller to begin another project.
  - Where: `eventfull_store/src/project/pieces.rs`, `read/mod.rs` (`piece_found`).
  - Tested: `eventfull_store/tests/it/piece_files.rs`, `run_file.rs`.
- ✅ **CORE-221 add-bundle**
  - `RunWriter::add_bundle` gives an open run the definitions of types it did not know at its start, such as those of a
    device found while it is written. Readers in the process have them at once; the run's file and that of its late items
    hold them. A bundle of a hash held changes nothing.
  - What the application keeps with a run (`RunRecord::application`) keeps its bundle in the file, as the settings do.
  - A stored name without a module finds the only type of that name (`eventfull_field::find_stored`): a crate names a
    type it exports again at its root so. A name of two modules finds none.
  - Where: `eventfull_store/src/write/mod.rs`, `describe.rs`, `project/run.rs`; `eventfull_field/src/known.rs`.
  - Tested: `eventfull_store/tests/it/project.rs`; unit tests of `known.rs`.
- ✅ **CORE-224 memory-project-bytes**
  - `Store::write_file_bytes` writes a memory store as the bytes of one project file, those a spill writes, to any
    writer: a program without files, such as a page in a browser, saves by it. No piece is cut, so the undo of earlier
    calls stays; runs are written on meanwhile and are recovered when the bytes open.
  - `Store::from_file_bytes` makes a memory store of such bytes, written on as any other: the same project id, runs,
    puts, items and undo. Unclosed runs are recovered as by an open of the file.
  - The bytes are untrusted: payloads are checked as a file's, and no path they record is opened. Refused by name: more
    bytes than the bound, no project, a track in a stream file beside the file, a base or reference not found.
  - Where: `eventfull_store/src/file_bytes.rs`, `project/bytes.rs`; `spill_file.rs` (`copy_piece`), `project/resume.rs`
    (`recover_unclosed`).
  - Tested: `eventfull_store/tests/it/file_bytes.rs`.
- ✅ **CORE-225 cheap-open**
  - An open, to read or to write, reads each place of a project file once and in file order: near ones together, at least
    64 KiB at a time. The reads grow with the file's bytes, not with its closed runs: 9 for 100 runs, 50 for 800.
  - A block longer than 64 KiB is kept too while the open goes on. The bundle of the core's types is one since 0.133.0.
  - A project file that ends at its close is not walked: the open starts after the close, from the index. A damaged data
    block is then told by the first read that touches it, by name and place; the check (CORE-207) finds it unread.
  - A file still written, cut short or with bytes after its close starts at its newest checkpoint, else at its first block.
  - The index of each piece file is read once per process for all its readers, also in a folder and by
    `ChainReader::open_as`: 256 indexes at most, 64 MiB beyond the newest four.
  - A closed run opens from that index without a read. Its live log's records were read and checked with the index; an index
    page is read and checked once for all runs (`read/shared_pages.rs`, 32 MiB). One that doesn't read is told by every reader.
  - A run not closed reads its log records again: their items are in no chunk.
  - An open to write holds the project file, or a folder's newest piece, once its writer has the lock: ww_tape's resume and
    the read of the entries take the bytes from there (`held_open.rs`). A file the resume cuts is read anew.
  - 700 closed runs of 225 MB: opening and searching every run takes 4,464 reads, not 528,500; an open to write 1,049, not 22,853.
  - `ReadTimes` counts jumps too, and the reads of ww_tape's writer.
  - Open: the index of a file that grew is read whole again. A folder's older pieces are read by the resume a block at a time.
  - Where: `eventfull_store/src/file_hold.rs`, `held_open.rs`, `sources.rs`, `read/project_index/`, `follow.rs`.
  - Tested: `eventfull_store/tests/it/open_reads.rs`, `follow.rs`, `check.rs`.
- ✅ **CORE-246 store-files**
  - Every file of a store that is read is opened, looked at, listed, followed and mapped through `StoreFiles`. The file
    system is the default; `StoreOptions::files` and `OpenFiles::over` take others, for a project of another PC.
  - The projects a store references, their copies, stream files, piece files, the check and `Measure` go through the same files.
  - A project is written on the file system alone: `Store::open` and `Store::memory` over others are refused (`Refused::NotWritable`).
  - What the process keeps per file goes by `FileId`, so the files of two implementations are never confused.
  - An implementation puts its own cause into the `io::Error` it gives (CORE-247).
  - Open: `eventfull_query` asks the file system for the sizes it shows.
  - Where: `eventfull_store/src/files/mod.rs`, `sources.rs`; `eventfull_packets/src/read.rs`.
  - Tested: `eventfull_store/tests/it/store_files.rs`, `eventfull_packets_ffmpeg/tests/it/follow.rs`.
- ✅ **CORE-247 remote-store**
  - `RemoteStoreFiles` gives a store the files of a folder on another PC, kept in a block cache: `Store::open_read` opens,
    follows and maps a project there, the projects it references in the folder included.
  - A read waits for its bytes, for a time the caller sets. Inside `ReadView::read` it answers at once.
  - Bytes that are not here yet are `StoreError::NotHere` with their range, an error of the link is `StoreError::Link`.
    Neither is damage and neither is kept: the same read asks again.
  - A read inside `ReadWait::read` waits until it is called back: a player's seek does not sit behind it, and is told when
    a read lacks bytes. The wait is looked at every 20 ms.
  - A packet track brings about 2 s of packets, 8 MiB at most, after the chunk a player reads (`StoreFiles::bring_soon`).
  - An opening asks for the blocks an index names all at once (`StoreFile::bring_soon`), then reads them in file order.
  - A frame index reads a group again whose bytes were away, and answers from memory while a thread waits for others.
  - A file replaced at the other PC has another `FileId`, one that grows keeps its own.
  - `StoreFiles::arrivals` changes when bytes came; `StoreFiles::link_error` says why the other PC is not reached.
  - A crate of its own: the seam (CORE-246) needs nothing more, and `eventfull_store` takes no new dependency.
  - Where: `eventfull_remote_store`; `eventfull_store/src/read/together.rs`, `files/away.rs`, `view.rs`, `wait.rs`, `grown.rs`; `eventfull_packets/src/read.rs`.
  - Tested: `eventfull_remote_store/tests/it/`, `eventfull_packets/tests/it/remote.rs`, over another PC in memory.
  - The reader names the places of the index, summaries and chunk heads it needs in one request (`StoreFile::bring_exact`),
    and fetches those bytes alone. A copy or a player that reads on in order keeps the blocks of 256 KiB.
  - A read inside `ReadView::read` notes every place it lacks and asks for all of them together when it ends.
  - A link that takes one range a request gets near places joined: no more round trips than with blocks.
  - `StoreFile::is_here` says whether bytes are here and asks for nothing.
  - A view asks for a byte once for as long as it wants it; the mark `store.remote.ask` counts only what is newly asked.
    `ReadView::answered` moves when something the view lacked came, or the link or the list of files changed.
    Bytes that came while a view asked for them are told to the listeners once more, on a thread of its own (`teller.rs`).
    Where: `eventfull_remote_store/src/wants.rs`. Tested: `eventfull_remote_store/tests/it/asks.rs`.
  - Open: the checkpoints of a run still written each name the one before alone, so an opening walks them one by one:
    about 100 round trips for 1 GiB. Fewer need a checkpoint that names several older ones, an addition to the format.
  - Open: the follower of a reopened run waits for its earlier blocks on its own thread, up to the files' wait.
  - The blocks after a read are asked for only when it goes on where the last one ended: an opening reads the head of a file
    without the 8 MiB behind it. Inside `ReadView::read` a missing byte is `StoreError::Link` while the link is down.
  - An attachment's part that is away is not called damaged, and the same `BlobReader` gives it once it came.
  - Measured by the bench `remote-look`: bytes, requests and round trips of each step of a look at 1 GiB, eight tracks.
  - With `RUNS=` the bench looks at a gathered project of many runs over `LANES=` lanes. 1,070 runs, 130 lanes and 4 pieces, 1.27 GB:
    the opening fetches 8.8 MB in 26 round trips, the first lane 3.3 to 3.7 MB, all lanes 0.5 MB. Gathered by a build before the word
    that a piece holds all (CORE-248) it is 17.6 MB in 27, then 1.1 MB and 0.2 MB; before that 25.4 MB in 66.
  - Of the 8.8 MB, 3.7 are indexes, 2.5 definitions, 0.6 state, and 1.8 the heads and ends of the pieces. Most of the indexes, 2.6 MB,
    are the newest piece's entries of definitions: 120 bytes for each of the three times a definition is written there.
  - Open: fewer need an index that lists a definition once with the places of its copies, an addition to the format.
- ✅ **CORE-248 open-from-a-few-blocks**
  - A project in one file opens from its newest piece where that carries the whole state with every run closed: the
    entries, live logs and definitions of the pieces before are not read. Of those, an opening reads the index alone.
  - A gather says in the piece it makes that this holds every definition of the pieces before (`DefinitionsGathered`, core wire `w4.26`),
    where it does. An opening then leaves the older pieces' entries of definitions unread too. The word names its piece by id, so it
    counts nowhere else: with a piece after it, as in a copy, an opening reads the older entries as before. A compact drops it.
  - An older build passes over that word and reads the file as before. Where a definition of the newest piece doesn't read, the
    word is not taken: the older pieces give what is lost.
  - A gather puts one describe item for each closed run, the union of its items; those stay in the older pieces. They are kept
    apart where their records or clocks differ, a newer build wrote one, or the union is over 64 KiB (`project/one_describe.rs`).
  - Over a link it asks for the parts of the indexes it needs, of every piece at once: not where chunks and the older pieces'
    state slots lie (`read/project_index/index_ahead.rs`). Of the two copies of a definition it reads the last alone, and the
    other where that one is damaged. The slots come from the newest piece where it carries them all (`keys_at_in_order`).
  - The close of an open that wrote makes such a piece when that saves enough (a gather): it cuts, which carries the state's
    slots, and puts every definition in force beside them. `ProjectOptions::gather` says when: 32 MiB passed over since the
    last, and 4 times what it writes, so a file grows by a quarter at most. With a run open it does nothing.
  - `ProjectFile::gather_at` does it for a project nothing writes, `ProjectFile::gather` for an open one. Both say when
    nothing is gained and wait for no one. A project written before gains by either, or at its next close after a write.
  - Either also gathers a project whose newest piece an older build gathered, without that word: once, and then it has the word. A
    project of 400 short runs takes 1.7 MB to open, 2.2 MB before; below 100 runs nothing is saved. A close doesn't by itself.
  - The entries before stay in the file. The first undo, redo, revert or `call_of` that needs one reads them all, once. In a
    project open to read `undo_next` and `redo_next` read none: they say what the entries held give.
  - An undo of an entry from before the gather makes the next opening read the whole file, until the next close gathers again.
    When the writer dies before that close, a build without this feature shows the right state but names that undo as lost.
  - Damage in entries, definitions and live logs of closed runs before the newest piece is told by the first read that touches
    it and by the check (CORE-207), no longer by each opening. An opening that finds the newest piece not whole reads all.
  - A closed run may hold items in its live log alone: closed by its entries, or its recovery refused some. A gather reads
    each closed run's log and writes, for a run with nothing left in it, marks that say so. A run without these marks is
    opened by the whole file's index and shows every item. The items stay where they are, once, under their numbers.
  - A project with a log or definition that does not read is not gathered. A gather that fails at a close fails no close:
    `ProjectFile::close_told` and `Store::close_told` tell what it did. What the user wrote and could not be written does.
  - The entries are read with no lock held, on the thread that asks: 0.4 s for the project below. A failed read is
    remembered for questions, and tried again by a call.
  - `gather_at` finds the projects an overlay or a reference names as `Store::open` does, without a host's `Finder`.
  - A series chunk whose head does not read counts in its layer's reach by its index entry, in a run still written too.
  - A run's close defines the tracks of its stream files in the project file too, and a gather those of older runs: an
    opening knows their clocks and opens no stream file. These definitions have an owner of their own, not the run. A close
    writes them only in a file whose wire line knows owned clocks, so it shuts no older build out of a file by them.
  - A build of this wire line without this feature reads a gathered file as slowly as before, and
    takes a closed run of it up again. It passes over the definitions of stream tracks in the project file.
  - A 1.08 GB project of 1,001 closed runs, 10 stream files: an opening touches 90 blocks of 256 KiB, 23 MB, in one file.
    Before it was 3,034 blocks, 795 MB, in 11 files. Every run opened: 264 blocks, 69 MB. The gather writes 14 MB in 2.5 s.
  - The gathered piece holds each definition twice, and is to stay so: once carried by the cut, once put after it. No data follows in
    that piece, so no later use writes the second copy against a lost sector that the other pieces of a project file have.
    Eight imported sounds with 96 kB of type bundles: 214 kB of definitions there, 111 kB with one copy.
  - Open: a project with a run open is read whole.
  - Where: `eventfull_store/src/project/gather.rs`, `project/history.rs`, `project/stream_tracks.rs`,
    `project/one_describe.rs`, `project/told_logs.rs`, `read/project_index/tail.rs`, `follow.rs`;
    `eventfull_core/src/carry.rs` (`take_history`).
  - Tested: `eventfull_store/tests/it/gather.rs`, `gather_logs.rs`.
- ✅ **CORE-249 long-log-in-a-closed-piece**
  - Since v0.80.0 (8 Dec 2026) a reader takes the chunks of a closed piece after all of its live log. Two faults came of it,
    both where a cut closed the piece while its run was open and the writer then stopped. A piece not closed has neither.
  - Late items: fixed. A chunk dropped the items of the lowest starts from the log, those logged after it too, so a backfill
    run showed some items twice and others not at all, and a recovery kept it so. 21 late items were enough. Each logged item
    now keeps the place of its block, and a chunk drops only items logged before it. An open reads no block more for it.
  - A long log: fixed. A track that logged more than 131,072 items (`LOG_ITEMS_MAX`) in one piece counted as damaged, though
    its items were in chunks; those logged after the last chunk were not shown and not recovered. A log past the bound is now
    read again beside the chunks. Only more items than that in no chunk at all are damage, told with their track and count.
  - A run opened again: fixed. One closed by its entries alone may hold items in its log that no chunk has. The writer now
    takes them back and logs them again; before, new items took their numbers.
  - A run that an older build recovered: items whose numbers nobody took are shown again. Where others have their numbers,
    `ef check` lists the track, how many are lost, their starts, the numbers, and how many items show twice. It holds each
    chunk against the log, so without the log's records it tells nothing. Nothing repairs or renumbers them.
  - A compact is refused where it would remove such a run, unless `StoreOptions::lost_items` lets it. A trim removes them with
    their pieces. A gather gives such a run no mark, so an opening still reads its log. To know, a gather reads the chunks of
    runs recovered, aborted or opened again, once each; of other runs it reads none.
  - Where: `eventfull_store/src/livelog.rs` (`LogReader`), `read/refresh.rs` (`log_pages`), `read/mod.rs` (`index_piece`), `check/logged.rs`.
  - Tested: `eventfull_store/tests/it/late_items.rs`, `long_logs.rs`, `lost_items.rs`.
- ✅ **CORE-250 many-runs-without-freeze**
  - A run's reader takes the typed items of every run in its project file. Each is looked up by hash (`ItemPlaces`), no longer compared
    with all before it. A catalogue over 1,000 closed runs takes 0.8 s, before 6.2 s.
  - The timeline and small lanes read inside a `RunOpener`: a run not open yet is opened by a thread of the store, and the read ends at
    once with `StoreError::Opening`.
  - The first frame over 1,000 closed runs takes 0.10 to 0.26 s, before 0.35 to 0.56 s, measured in pairs on a busy PC. Over 20 runs it
    takes about the same, so the start of the test is most of it. The frames that take in opened runs take up to 0.07 s.
  - A small project, about 40 runs, opens on the thread that draws and is whole in its first frame. The limit counts work, not time, so a
    project is drawn the same way on every PC.
  - A run is opened once for each state of its files, shared by all readers, however its blocks come. An older state is never taken for
    the newer one. A run being written shows what it held until its newer state is open.
  - Runs in view come first. A lane says `loading` over the stretches of runs not open, and draws the others.
    `Timeline::settled` is false until every run it waits for has opened.
  - One thread for files of this PC, up to 8 for another PC, where each waits most of the time. They end when nothing is asked for, and a
    close or a drop of the store calls them back at their next block.
  - A panic while a run is opened is kept as the reason the run does not open: its stretches say that the run does not read.
  - A closed run of 43 tracks keeps 265 KB, before 300 KB: the maps of its definitions and of the catalogue's facts are built full.
  - The index of a file of this PC no longer keeps where a follow starts, with every definition in force there: a follow that finds the index already kept reads it again. That of a file of another PC keeps it, so a follow fetches no block more.
  - Open: while one run stays on its way, up to a third of the open runs is not told of, so their lanes wait for it (`Asker::take`).
  - Open: a track known only from runs that do not open has no lane, so nothing says why (`Catalogue::failed` lists the runs).
  - Open: each run's reader still clones and hashes the typed items of the whole file, about 0.7 us an item and run, on the thread.
    Decoding them once in the index, as bundles are, would share them, but `Described::items` would then become a method.
  - Where: `eventfull_store/src/opener.rs`, `describe/mod.rs`; `eventfull_timeline/src/lane/reads/mod.rs`, `widget/list/{mod,away}.rs`.
  - Tested: `eventfull_remote_store/tests/it/opener.rs`, kittests `eventfull_timeline/tests/ui/remote/mod.rs`.
- ✅ **CORE-251 first-lanes-from-few-blocks**
  - An event lane cuts its cells by where ranges of items start and end. `EventReads::node_extent` gives that: a chunk whose
    items are all in the range is taken from its index entry, which states its first start, last start and latest end. Only
    a chunk the range cuts is read. Flags, counts and items are read as before, for the window alone.
  - Before, a track of many small chunks without leaf nodes over them was read whole for its cells, each chunk a place of
    its own in the file. The lane laid out is the same: cells use no flag and no item.
  - A salvaging read takes no chunk from its entry. A chunk whose head says other than its entry is found by the first read
    of it, as one under a leaf node is.
  - A closed piece states a series track's stretches by id alone. A run's timeline now takes them where the rows of the
    id's pages state one track number, which the run takes, also where other runs of the project share the id. Where two
    runs' chunks of the id share a piece its stretches stay refused, and the timeline reads one chunk head a piece.
  - A 1.08 GB project of 1,001 closed runs, 10 minutes of it in 22 lanes: opening and first lanes touch 956 blocks of
    256 KiB, 250 MB, with 651 reads that wait. Before it was 1,898 blocks, 497 MB, 1,590 reads.
  - Open: its pieces hold chunks of up to 51 runs of one id, so the stretches gain nothing there: 197 blocks are chunk heads.
    Each opened run opens its stream files whole: 174 blocks. The video lane reads its chunks whole: 259 blocks.
  - A run closed whole states where its tracks end, in one more describe item of the run (`RunDescribe::ends`, core wire
    `w4.21`): each series track's stretches, and the items, ticks and file lengths of its tracks in stream files. Each
    track's writer notes them as it seals, so the close reads nothing. No entry for a track of more than 64 stretches,
    one written on after a reopen, a run aborted or recovered, and past 64 KiB a run.
  - A reader takes a series timeline in the project file from that entry and reads no chunk head. The entry is a hint,
    read as untrusted: its stretches must follow each other from the first item to the last, and every index entry of the
    track must lie in one stretch with the first and last tick its grid gives. Else the track is read by its chunks, as
    a track trimmed or written on since is. A salvaging read never takes it.
  - No index entry tells a stretch's scale. Each chunk's head is held to it at the chunk's first read; where they differ
    the entry is let go and no chunk fails for it. Until then a read that opens no chunk shows the stated scale.
  - The item states the wire older builds read. Tested against 57acb1090 (`w4.20`): it reads files with the item,
    writes a run, deletes one, compacts, cuts and trims; the new build then shows every run as that build did. The
    fixture `w4_21_ends` is such a file. That build keeps 326 bytes more a run, at 1,000 runs opened.
  - A gather that runs anyway states the series ends of runs closed before this, read once from their chunks: at most 16
    runs at a close, all in a gather asked for (`gather`, `gather_at`), which runs for them alone too (`project/ends.rs`).
    All are read before the first is stated: a file that grew has its index read again.
  - Open: the entries of tracks in stream files are written by a close only and not read yet: each opened run still
    opens its stream files.
  - Open: a typed item of a path a build does not know is kept by every open run of the file, so a new item type costs
    older builds its size times the runs. The ends went into the run's describe item for that.
  - Where: `eventfull_store/src/read/events/mod.rs` (`node_extent`), `read/chunk_list.rs` (`one_number`),
    `run_ends.rs`, `read/series_timeline.rs` (`stated_read`); `eventfull_core/src/ends.rs`; `eventfull_view/src/events/cells.rs`.
  - Tested: `eventfull_store/tests/it/extent.rs`, `shared_stretches.rs`, `run_ends.rs`, `src/read/events/extent_tests.rs`;
    `eventfull_view/tests/it/event_chunks.rs`.
- ✅ **CORE-255 drop-before-a-tick**
  - `Store::drop_before` drops what the oldest pieces of a memory store hold of a run before a tick, whatever room the
    bound leaves: a run that keeps the last minutes of a stream. Whole pieces go; one with an item of another run stops it.
  - `SealedChunk` reads one sealed chunk of an events track whole and lends its items' bytes (`ItemBytes`): held apart from
    the piece, they outlive its drop. A chunk dropped before is `StoreError::NoLongerHeld`.
  - `SealedChunk::of_chain` reads a chunk of a closed run so, where no file can be mapped (TL-124).
  - Where: `eventfull_store/src/spill.rs`, `project/memory.rs` (`Ring::drop_front`), `sealed_chunk.rs`.
  - Tested: `eventfull_store/tests/it/memory_bound.rs` (`what_is_before_a_tick_goes_on_request`,
    `a_chunk_taken_outlives_its_piece`).
- ✅ **CORE-252 small-tracks-together**
  - A track written live leaves a small chunk at every seal, each at another place of the project file. A whole read of
    it over a block cache then fetches a block for nearly each chunk: 2,859 blocks of 256 KiB for 631 kB of one track.
  - A gather writes the chunks of such events tracks of closed runs again, byte for byte, next to each other. They go
    into a piece of their own, cut before the gather's piece, so the newest piece an opening reads whole stays small.
  - A track is taken when a whole read touches at least 8 times the blocks its bytes fill and it holds at most 16 MiB;
    one gather writes at most an eighth of the file (`GatherOptions::scatter_min`, `together_track_max`, `together_part`).
  - A close looks at its 16 newest runs and reads and writes at most 64 MiB for them (`close_bytes_max`); the others
    wait for a later close. A gather asked for (`gather`, `gather_at`) looks at all runs and runs for such a track alone.
  - No saved type and no new wire: the index entries decide. Of two entries of a track that say the same but for their
    place, a reader takes the later in the chain. An entry that differs in anything stays behind the first, as before.
    A track written again in part, after a kill, reads right: part from each place. Each item is shown and counted once.
  - A chunk that fails at the place read is read at the other one. It is damaged only when both fail, also with a
    verdict kept from an earlier read. The read's damage names each bad block; a verify and `ef check` read both places.
  - A track with a chunk that is not the block its entry names stays as it lies, and no gather runs for it alone.
  - A compact after a deleted run leaves neither place of its chunks in the file.
  - An older build keeps the first entry, so it reads such a file as before. Tested against 57acb1090: it reads and
    checks the file, writes a run, deletes one and compacts; no byte of the removed run's chunks stays.
  - Measured on a made project, 181 MB: 2 h of keys sealed every 6 s, 150 kB of another track between two seals. Over
    `ww_tape_remote` the opening, the frame index and all keys fetch 181 MB before the gather and 1.3 MB, 5 blocks,
    after it: no block more than the opening alone.
  - Ten openings that each record 12 minutes and gather at their close leave 21 pieces, 20 of them with keys. The
    opening and all keys fetch 6.8 MB, 26 blocks, no block more than the opening alone. Where the keys stay as they lie,
    the opening fetches 5.5 MB, 21 blocks, one run's keys 23 MB and all keys the whole 184 MB.
  - Open: every opening reads the end of each piece, so each piece of chunks written again costs it part of a block:
    5 blocks over those ten openings, 26 against 21. A close that gathers writes 188 kB for it there: 26 kB of chunks,
    129 kB of definitions the writer repeats at any cut of a session that wrote. It counts in a file of many pieces.
  - Open: a file of many pieces with keys in each costs the index pages of the chunks as first written, about one
    block a piece; the page rows (`PageRow::kept`) could spare them.
  - Open: series tracks and tracks in stream files are not taken.
  - Where: `eventfull_store/src/project/together.rs`, `project/gather.rs`, `read/mod.rs` (`one_per_first_item`,
    `other_block`), `read/check.rs` (`Copy::Other`).
  - Tested: `eventfull_store/tests/it/together.rs`, `src/read/paged_dir.rs`; `eventfull_packets/tests/it/together.rs`.
- ✅ **CORE-253 reads-of-an-opening**
  - `ef reads PROJECT [--run RUN] [--block KIB]` opens the project, lists its tracks, opens one run, the one begun last without
    `--run`. It tells the blocks and bytes each step reads first: in the project file, in how many files beside it.
  - Then what they hold, by step, file and piece: whose bytes (a track, definitions, state, entries and logs, the index) and what they
    are (chunk, summary, records). A block with several kinds counts in the row of each. `--all` lists every row, `--json` for a program.
  - `NotedFiles` is the file system as the files of a store, which notes the bytes read. A mapped tape is not noted.
  - What a program reads to draw lanes is not counted. A project in a folder of pieces is refused.
  - Where: `eventfull_store/src/files/noted.rs`, `eventfull_query/src/reads.rs`, `eventfull_project_cli/src/reads.rs`.
  - Tested: `eventfull_project_cli/tests/it/asks.rs`.
- 🚧 **CORE-254 opening-without-stream-files**
  - The record of a run, its notes, its tracks and their clocks are read in the project file. The catalogue of all tracks opened every
    stream file for them: on a made project of 12 runs 25 files, 29 blocks of 256 KiB; now the 4 of an aborted run and of an older build's.
  - A stream file is left unopened when the project file defines its track with its clock and the bundle of its type (CORE-248), and the
    listing shows the file as long as the run's close states (CORE-251). Any other is read as before, each file for itself.
  - `Store::stated_end` gives the first and last item of a stream track of a closed run and their ticks, its file unread. None where
    nothing is stated, the run is being written, or the file is gone or of another length.
  - Another file of exactly the length stated is not told by the listing. The first read of the track finds it: the track shows as one
    that does not read, and gives none of its items.
  - Reading a track opens every stream file of its run. A run open for its definitions is opened further by the files left alone, nothing
    else read again, and counts as one opening (CORE-250). Until then its lane says that it is being opened, never that it has no data.
  - A run that fails to open further keeps what its definitions say; its lane is told once that the run does not read.
  - `Store::stream_chunks` lists a stream track's chunks with its own file opened alone, through the run the timelines share, however
    many tracks are asked for. A packet track is listed so. A timeline's first read of a track opens every stream file of its run.
  - Of a piece before the newest an opening leaves the index pages of entries and live logs unread, as it does the blocks they list.
    Damage in such a page shows once the whole index is read. A made log of 60 000 blocks: an opening reads at most 4 blocks, before 30.
  - A gather that is due writes the clock map tracks of all runs it looks at together, where an opening saves 4 blocks or more by it.
    None runs for them alone. Both places of a chunk are read when one fails (CORE-252).
  - A long file says each definition again and again. By the index an open reads the first of equal copies alone, beside the head of the piece,
    and every definition that took the place of another. A made stream file of 8 MB opens with 3 blocks, before 5.
  - Damage in another copy is no longer told by an open. A verify of the run's chains (`ChainReader::verify_pieces`) finds it, and
    `ef check` in the project file, whose every block it reads; it reads no stream file. Where the first copy does not read,
    the open says so and takes the next equal one, else the definition before.
  - A stream file of one long chunk holds each definition twice: any one lost sector takes no samples but those of its own chunk.
  - A gather states the end and file lengths of a stream track where no close did, as of an aborted run: from its stream file, which must
    be closed and whole. One at a close looks at 16 runs and about 64 stream files, one asked for at all; it writes nothing where it gains nothing. On the made project the catalogue then opens no stream file.
  - Where: `eventfull_store/src/read/mod.rs` (`OpenStreams`), `read/further.rs`, `read/known.rs`, `parts.rs` (`Need`), `opener.rs`,
    `store.rs` (`stated_end`, `open_further`).
  - Tested: `eventfull_store/tests/it/opening_blocks.rs`; over a link in `eventfull_timeline/tests/ui/remote/mod.rs`.
- ✅ **CORE-257 tracks-in-the-order-added**
  - A closed run lists its tracks in the order they were added, whatever file holds each: the same open for its definitions, opened
    further or whole, reopened, and after a gather. Since CORE-254 those in stream files came last, or first once the run was open whole.
  - A track in a stream file is defined in the project file as it is added, no longer at the close (CORE-248), so its number there lies
    between those of the tracks before and after it, also where its clock is linked to the others only later. One the project's
    writer refused then is tried again at the close and listed after the others. No saved type changed.
  - A file of an older build does not say it: its stream tracks come after the others, in the order of the numbers in their files. A
    gather and a reopen write that order down. So do memory-only tracks, which no file has.
  - A reopened run gives its tracks those numbers, so the number after the highest is free. The stream file keeps its own.
    A stream track and one in the project file with the same number refused the reopen before.
  - Every stream file of a live run also defines the live log's track, which keeps its own number. It was renumbered
    too at first, so a reopen of such a run was refused whenever a stream file's number differed from the run's.
  - Where: `eventfull_store/src/parts.rs` (`take_stream_defs`), `project/run.rs` (`define_streams`), `project/resume.rs`, `chain.rs`.
  - Tested: `eventfull_store/tests/it/track_order.rs`.
- 🐛 **CORE-258 state-not-carried-said-whole**
  - `ChainReader::state_at` over one piece read alone gives no item and `whole: true` where the cut before it had no room to carry
    the track's state. The piece's head says so (`TrackStart::not_carried`), which the store does not read.
  - Trigger: a `state_entries_max` of 48 entries in the ignored test `chains::a_piece_without_room_for_the_state_in_force_reads_alone`;
    the default is 4 Mi. A read of the whole project gives the right state.
- ✅ **CORE-260 closed-run-waits-for-its-files**
  - Over another PC a file shows its new length once its new bytes are here, each file at its own time. A store could learn from the
    project file that a run was closed while a stream file of the run, open already, still showed the length before.
  - The run was then opened without its last items and samples, and stayed so: its stamp was that of the closed run, so nothing opened it again.
  - A closed run is now opened once every stream file it reads shows all bytes listed of it (`StoreFiles::bring_grown`). Until then a read that
    does not wait gives `StoreError::NotHere`, and a `RunOpener` says that the run is being opened. Files of this PC do nothing for it.
  - Where: `eventfull_store/src/read/mod.rs` (`StreamFiles::chain`), `eventfull_remote_store/src/file.rs` (`bring_grown`).
  - Tested: `opener::a_closed_run_waits_for_the_last_bytes_of_its_stream_files` in `eventfull_remote_store/tests/it/`.
- ✅ **CORE-261 closed-run-short-from-a-lagging-list**
  - A list of files made while the run was closed can name the project file with the close and a stream file at its length before, or not
    at all. A run opened from such a list lacked its last items until the store was opened again, also once a newer list came.
  - The run's close states how long its stream files are (CORE-251), so an open tells a short one. Where nothing is stated, a stream file whose
    last piece is not closed counts as short. The open waits for no length: a file cut short for good opens with what is there.
  - The store looks at the files of its short runs once in each newer list, and reads no block for it. Once one changed, the run's stamp is
    another: the run is opened again, and what a timeline, a reader or a `RunOpener` keeps of the short one is of an older state.
    Subscribers hear `Change::Run`. Without a short run nothing is looked at, and a run that is whole is not opened again.
  - A file listed longer and still short is a change too: the run is opened again with what more there is. A list that names the same length changes nothing.
  - Files of this PC are not looked at again: they are not listed.
  - Where: `eventfull_store/src/short.rs`, `read/mod.rs` (`RunReader::short`), `timeline.rs` (`run_stamp`), `files/mod.rs` (`StoreFiles::listed`, `stat_all`).
  - Tested: `opener::a_closed_run_is_opened_again_once_its_stream_files_are_listed_whole` and the five tests after it in
    `eventfull_remote_store/tests/it/`; `remote::a_lane_drawn_from_a_lagging_list_is_whole_after_the_next_one` in `eventfull_timeline/tests/ui/`.
- ✅ **CORE-259 show-puts**
  - A run can be put without being shown: `Put::withheld`. `Call::ShowPuts` shows such puts, hides others, and edits items and paths,
    all or none, as one entry. An import of many runs so appears at once and is one step of undo.
  - A hidden put is withheld, not withdrawn: it keeps its tracks, range and place among the layers. The undo swaps what was shown
    and hidden and puts items and paths back; refused by a later edit of the same, or once a run it would show is deleted.
  - Refused, nothing changed: a put not withheld to show, one not shown to hide, one named twice, a deleted run, an item or path
    edit that alone would be refused, over 4096 of a kind. `DeleteRun` is refused only for a run that is shown.
  - `Store::prepare_put` makes a withheld put by an actor of the caller's, so it is on no person's undo list. The app builds the
    `ShowPuts` inside `Store::call_made_as`, from the project as it is then.
  - `Store::never_shown` finds the runs that no entry ever showed, in force or not: what an import that was cut off left. The caller
    tells an import's runs by a mark of its own, and asks before an import begins.
  - Saved, core wire `w4.22`: a withheld put has a state slot of its own, `SlotKey::Withheld` with `WithheldSlot`. Its field `hold`
    says why: `PutHold::Prepared` was never shown, `PutHold::Hidden` was. Without it a project opened from its slots could take an
    undone import, or a run a person had, for one that was cut off.
  - The slot of a shown put is as before, byte for byte. A project states `w4.22` only while it holds a withheld put or a
    `ShowPuts`; an older build reads every other project, and refuses this one by name (`Refused::WireLine`).
  - A damaged slot of a withheld put is told by `ef check` and never shows the put.
  - Where: `eventfull_core/src/{show,entry,slots,carry}.rs`, `eventfull_store/src/show.rs`, `check/replay.rs`.
  - Tested: `show_puts.rs` in `tests/it/` of both, with a child killed at each step of an import and a file cut at each block;
    `eventfull_store_ops` (`shows.rs`, `seeds-shows/`; fuzz target `show-ops`, `just fuzz-show-ops`).
- ✅ **CORE-262 compact-named-runs**
  - `Store::compact_runs(&[RunId])` removes the bytes of the runs named and of no other, with the steps of `Store::compact`
    (CORE-134). A run named is hidden, or closed with no put in force: that one is hidden in the same step, by an entry of the
    store's own actor that nobody's undo steps on. The rename commits both, so a kill leaves the project as it was or done.
  - Refused by name with nothing written: a run shown, pinned, named by a version of a path, being written, not closed, held by a
    reader, of another project, removed already or unknown, and all a compact refuses. A run and its backfill run are named
    together: one without the other is refused. A run named twice counts once; an empty list does nothing.
  - Every other hidden run keeps its bytes and is told in `Compacted::kept`. Attachments nothing needs go as with a compact.
  - `Store::bytes_of_compact_runs` tells beforehand what goes and the bytes, by the same rules. It is exact for stream files. For
    the project file it is a lower bound from the index: it leaves out blocks shared with other runs and older indexes, so
    many small runs in a file not yet closed may tell 0. Two refusals it can't give, as they need every block read: a state that is
    not whole and lost items.
  - With 1 000 runs it takes 20 to 80 ms, and 0.2 to 0.3 s the first time after a change, when the index is read again: ask it
    beside the thread that draws.
  - An undo or a redo that needs a run whose bytes a compact removed can never be made again. It held up every older step of the
    person before. Now it is stepped over, whatever kinds are asked for, and `UndoStep::stepped_over` names it.
  - It is worked out from the entry: the calls that take it back, and which run each of them shows, hides, restores or names. An
    entry of several runs, items and paths is stepped over whole. What waits on such an entry is lost with it: an older change of the
    same, and an entry that needs an item, a path or a put as only the lost one leaves it.
  - A step that still goes is offered: a cut of a removed run taken back, a withheld put of it withdrawn. An edit ends the
    redo of what was undone before it, also once it is undone and its own redo is lost: a compact offers no redo that there was not
    without it. Nothing is saved for it, so projects compacted by older builds, reopened ones and followers say the same.
  - The answer is kept until the next entry. 10 000 steps in a row, all lost, take 21 to 38 ms once; asked again it takes 50 ns.
  - Where: `eventfull_core/src/lost_steps.rs`; `eventfull_store/src/compact.rs`, `project/{compact,runs_to_remove,bytes_told}.rs`.
  - Tested: `lost_steps.rs` in `eventfull_core/tests/it/`, `compact_runs.rs` in `eventfull_store/tests/it/`; `eventfull_store_ops`
    (`Op::CompactRuns`, `ShowOp::CompactRun`; fuzz targets `store-ops`, `show-ops`).
- 🐛 **CORE-263 undo-held-up-by-what-changed-nothing**
  - Two entries hold up every older undo of a person, and no compact is needed for it. An `Unpin` of what is not pinned changes nothing
    and has no undo, yet the pin before it counts as changed since. A withheld put withdrawn while its run is hidden does not come
    back by an undo: the put of a hidden run is refused.
  - The random calls of `eventfull_core/tests/it/lost_steps.rs` leave both out.
- ✅ **CORE-264 compact-spilled-store**
  - `Store::compact`, `compact_runs` and `bytes_of_compact_runs` take a memory store spilled to a file (CORE-180), by the rules of
    CORE-134 and CORE-262. The store stays one in memory: it goes on writing, spilling and undoing, now in the copy.
  - The rename over the file is the commit: a kill leaves the file before or done, and `Store::open` takes either. The copy
    becomes a new set of pieces with places of its own. A reader opened before keeps the old set and the old file open.
  - Refused as `Refused::InMemory`: a store never spilled, and one with a piece left in memory. Unsaved runs and memory-only
    tracks are not in the file and stay as they are.
  - A store that dropped its oldest pieces before it spilled can't be told whole: `Compacted::unsure`, or refused by
    `UnsureState::Refuse`. A spill and a compact asked at once take turns.
  - Where: `eventfull_store/src/project/{compact,spill}.rs`, `spill_file.rs` (`adopt`, `hold_open`), `sink.rs` (`MemTapes`).
  - Tested: `tests/it/compact_spilled.rs`, `spill.rs` unit tests; `eventfull_store_ops` (`Op::Spill` before `Op::CompactRuns`).
- ✅ **CORE-265 compact-keeps-last-summary-blocks**
  - A series' or events track's last summary block, not full yet, waits in the writer for a cut or the close. A compact dropped
    that writer, so a run closed since the last cut had no summary over its last samples: some 1 700 of 100 000 seen.
  - The writer now ends its piece after the last refusal and before the copy, so the copy holds these blocks when its rename commits
    it. The piece after that end only repeats what is before it and is not copied. No undo step ends.
  - The writer resumed on the copy could not make them again: the copy joins pieces, so a run in two of them would get a second
    tree over the first, and a track written out of order would get one it never had.
  - `Compacted::project_bytes` counts these blocks among the bytes before.
  - Where: `eventfull_store/src/project/compact.rs` (`end_for_copy`), `old_cuts.rs` (`Source`).
  - Tested: `tests/it/compact_summaries.rs`.
- 🐛 **CORE-266 undo-after-redos-out-of-order**
  - Bug: an undo that is offered can be refused, and every older step waits behind it. Redos that step over a lost edit
    (CORE-262) bring edits back in another order than they were made, and undos go by the order they were made in.
  - Smallest case, one person, runs 1 to 3 closed: (a) `data/a` names run 2; (b) `data/a` names run 1; (c) run 2 is hidden;
    (d) `data/a` names run 3. Undo three times: d, c, b. A compact removes run 1, so the redo of b is lost.
  - Redo gives d, then c. The next undo is that of d, as the newest: it puts run 2 back at `data/a`, which c hides, and is
    refused as `Refusal::Hidden { run: 2 }`. An undo of c by its name goes, then d and a go too. Nothing is lost.
  - Likewise `Missing::Entry`: a new reply redone after a later edit of its comment, whose undo comes first and takes the reply along.
  - Open: whether undos go by the order of the redos where the two differ, which changes the order of undo.
  - Repro: ignored test `edits_redone_in_another_order_are_undone_again` in `eventfull_core/tests/it/lost_steps.rs`; the random
    test beside it leaves out this case alone (`is_redone_out_of_order`).
- ✅ **CORE-267 undo-without-its-bytes**
  - An undo could bring a comment back whose picture was gone, or on a clock nothing knew any more: a compact had let both go once
    no undo of that open needed them, and the next open reads the older entries again.
  - Such an undo or redo is stepped over and named in `UndoStep::stepped_over`, as one that needs a removed run (CORE-262), with
    what waits on it. One entry goes whole or not: a delete of several comments, one with a lost picture, is stepped over.
  - The state is asked, no list is kept: put the same bytes again, and the step is offered again. Bytes that a project beneath
    holds are not missing, nor is anything while a project beneath is not found.
  - An undo that names its edit still goes: whoever wants the comment without its picture gets it.
  - Where: `eventfull_core/src/{lost_steps,blobs,clocks}.rs`.
  - Tested: `lost_steps.rs` in `eventfull_core/tests/it/`; `attachments.rs`, `marks_attacked.rs` in `eventfull_store/tests/it/`.
- ✅ **CORE-268 undo-over-cuts**
  - A cut (`Store::cut`), and so a save that cuts, leaves undo, redo and revert as they were: steps from before it and after it in
    their order, and a step undone before the cut is redone after it. It ended them until the next open.
  - It holds for a project in one file, and for a memory project that keeps every piece and dropped none, as after a spill.
  - In a folder of pieces, whose oldest a trim takes, and in a memory project that drops its oldest, a cut still ends them: an undo
    of an entry whose piece is gone could not be read back.
  - `Store::end_undo` ends them on purpose while this open lasts and writes nothing: a compact after it frees the pictures of
    deleted comments (MRK-14). The next open offers again each step that misses nothing (CORE-267).
  - `compact` and `compact_runs` end only the steps that need what they removed (CORE-262).
  - Where: `eventfull_store/src/project/mod.rs` (`keeps_entries`), `project/history.rs`.
  - Tested: `eventfull_store/tests/it/undo_over_cuts.rs`, each project against a twin never cut; `eventfull_store_ops`, whose
    `show-ops` cuts and ends undo at random.
- ✅ **CORE-269 last-summary-blocks-lost-elsewhere**
  - Two other ways lost the blocks of CORE-265, so a drawing read the newest samples in place of their summary.
  - A copy (`Store::transfer`, `self_contain`, `copy_runs`) was made beside the writer, which still held them. The writer now ends
    its piece first, as for a compact, but only where chunks were written after the last end: a project copied twice is cut once.
  - A referenced project is only read, and a project with a run being written (`copy_runs`) is not cut: on a full disk the cut
    would stop the recording. Where such a piece lacks its end, a copy of the whole file beside the target is ended and
    copied from, then removed: twice the room while it lasts. Without that room the copy holds what the file holds.
  - A killed writer took them along. The next one reads the torn piece's chunks back before its first write anyway, but made
    trees only of tracks it held the definition of. An open to write now has it hold those of closed runs too.
  - Why there: a live recording pays nothing. A cut at each run's close would start a piece, which repeats every definition,
    and a reader that makes the blocks would do so at every open.
  - A project opened only to read after a kill still has none for that stretch, until a writer opens it, writes and closes.
  - A disk too full for the cut before a compact: the compact fails with the disk's error, nothing written is lost, and a new
    writer goes on in the file. A copy to another place is then made without the cut.
  - So does a memory store spilled to a file, at the size of `ProjectOptions::cut`, its readers reading on. `Store::cut` on a
    full disk goes the same way in both, while no run is being written.
  - Where the disk has room for the end of a piece and none for the head of the next, a spilled store refuses each call with the
    disk's error and goes on at the first call that finds room.
  - What still stops the writer on a full disk, until the project is opened again:
    - any cut while a run is being written, those made by size or age among them: the run's writer can't outlive the project's;
    - `Store::cut` where the next piece starts and the cut's own entry finds no room (`Refused::EntryUnwritten`);
    - a store of a file where the head of the next piece finds no room: it lets go of the file's lock, so it doesn't try again.
  - A store in memory or spilled refuses `transfer` and `copy_runs` of its own runs (CORE-182), so they make no cut there.
  - Where: `eventfull_store/src/project/{torn_piece,compact}.rs` (`go_on_after_cut`), `project/mod.rs` (`mux`).
  - Tested: `tests/it/compact_summaries.rs`, `spill_cuts.rs`, `together.rs`.
- 🐛 **CORE-270 tree-levels-of-another-run**
  - Bug: `ChainReader::event_tree_levels` can name levels that a run has no blocks of, after an open of a file where another run
    shares its index pages. Seen on a backfill run, which has no item tree. `event_tree` gives no wrong node, only `uncovered`.
- ✅ **CORE-271 spill-to-a-full-disk-stops-the-store**
  - `Store::spill` to a disk without room fails with the disk's error and removes the new file. The store goes on in memory, its
    bound, cut size and undo as before. Open runs are written on, readers read on, and a later spill holds everything.
  - So does a second spill to another file system: the store goes on in the file it had. It writes nothing to that file either,
    whose disk may be the full one.
  - How: only the spill writes to the new file until it holds every byte, synced. The piece being written is copied too, and its
    writer moves into the file between two writes, which wait for the last bytes to be copied and synced.
  - A first spill cuts in memory once most is copied, so what came before lies in ended pieces. A spill that fails after that cut
    leaves one piece more in memory, none lost. A store that drops its oldest pieces may drop one a cut earlier for it.
  - Why not begin the next piece in memory where the file can't take it: its head and definitions are written after it was
    begun, and a disk that fills up there would still stop the writer.
  - A disk that fills up after `spill` returned fails a write as in any store of a file: a push, a flush or an entry gives the
    disk's error, and so does every later one. The store then takes no more writes until it is opened again.
    - Kept in the file: all that was in memory at the spill, and what was written to the file since.
    - Lost: what was pushed and not yet written there. No copy of it stays in memory.
  - Where: `eventfull_store/src/project/spill.rs` (`Copying`), `piece_place.rs`, `sources.rs` (`follow_spill`).
  - Tested: `tests/it/spill_full_disk.rs` against twins that met no full disk; `src/spill.rs` (a second spill, a run written
    meanwhile).
- ✅ **CORE-272 import-memory-grows**
  - A project file is one piece as a rule, and its writer holds an index entry per block until the piece ends. Summary blocks
    of 2 KiB made 280 000 entries for 1 GiB of samples: an import of 2 GiB of sound held 599 MB at its peak.
  - Blocks of level 0 of series in the project file and in memory now hold up to 16 KiB (`PROJECT_SUMMARY_BLOCK_BYTES_MAX`):
    59, 69 and 83 MB at 256, 1024 and 2048 MiB. `RunOptions::summary_block_bytes` lowers it. A stream file has 64 KiB there (TL-98).
  - The levels above keep 2 KiB, in stream files too. A reader has a level only once its first block is full: with 16 KiB at every level a lane zoomed
    out over a run being written ended at 4 of 20 points. First reads take the bytes they took with 2 KiB, or fewer.
  - The newest samples, up to a block of level 0, are folded by the reader (TL-290), beside the raw bound of the lane: at most what
    a lane of 1,024 points reads raw (`FOLD_LEN_MIN_PX`), 512 KiB, each sample once: a block of 64 KiB covers as many. `SeriesLane::samples_folded` counts them.
  - Grids keep 2 KiB and events tracks 4: a reader folds that stretch for series only. At 16 KiB a whole view of a closed run of
    900 000 items read 7.5 MB, not 0.9, until the next cut.
  - Files with small blocks are read as before. A run in a piece that a crash left goes on in the size of the blocks it holds until
    the next cut, so no sample is summarised twice.
  - Where: `eventfull_store/src/write/mod.rs` (`summary_blocks`, `by_level`), `project/run.rs`, `project/torn_piece.rs`;
    `eventfull_view/src/series/mod.rs` (`fold_tails`); ww_tape's MUX-8.
  - Tested: store `tests/it/summary_sizes.rs`; view `tests/it/series_lengths.rs`, runs in the project file and in stream files just
    before and after each level's first block.
- ✅ **CORE-273 older-end-lost**
  - A project file closed, opened to write and closed again keeps the first close and its tail in the middle. With both lost
    in one sector, the project opens to write, and so does a stream file.
  - A track goes on only where its next item number is proven: no data was lost after its last chunk, or the run's close states
    the end. Else the reopen is refused (`RunRefused::EndLost`), and the run still reads. Attachments pass over the numbers
    the lost bytes could hold, and so do the places of entries. Where such bytes read again, the next open takes the calls in
    them, and the check names them.
  - In a folder an open after a lost end, the last one included, starts a new piece that holds the whole state, on the disk
    before the open returns: the hurt piece may not prove its state once the next close names the lost bytes.
  - A newer writer that was killed leaves no index that leads past the loss, so a reader stops there. In a project file an open to
    write finds the blocks behind it, places an end after them that leads a reader there, and goes on from the newest state.
  - Still refused: such a writer in a folder, where an end that names the loss leaves no later piece that holds the state alone
    (the older ones may be trimmed); and entries that may be lost with the end when nothing behind them states a place (`Refused::Hole`).
  - An open to write that is refused changes no file, however often it is tried. What the resume repairs (a torn end cut off, an
    end placed, a piece begun) is held in memory, and the open reads through it. It is written once nothing refuses any more.
  - A second end lost in the same project leaves its state unproven: a trim is refused (`StateNotHeld`) and keeps every piece.
    With the older pieces trimmed before, such a project no longer opens.
  - Where: `eventfull_store/src/project/mod.rs` (`open`), `next_item.rs`, `lost_places.rs`, `staged.rs`
    (`Staging`: the writes held back); ww_tape's WRITE-2.
  - Tested: `eventfull_store/tests/it/lost_sector.rs` (each sector of an older end, in a file, a folder and a stream file),
    `state_kills.rs` (`OlderEndLost` among every short sequence of acts), `refused_open.rs` (every repair with every refusal).
- ✅ **CORE-274 signal-read**
  - One interface to read digital signals of 1 to 65535 wires, `SignalRead`: level changes in batches of columns, the level at
    a tick, the next and the last change, columns for drawing. Levels of 2, 4 or 9 kinds; the clean case is one bit a wire.
  - A gap is a step of its own. The level behind it is stated anew and is no change, so no edge is told that a gap may hide.
  - `pick` takes wires of a signal, `joined` and `joined_mapped` put signals together, on one clock or through two-way clock
    maps. `MemorySignal` holds a signal in memory.
  - An implementer tells plain facts in time order (`Facts`); `Steps` settles ticks, joins gaps and cuts batches for all of them.
  - `RunSignals` opens a run of the store and gives the channels of a series of bits as a signal, samples not sealed yet
    included. Samples lost, damaged or dropped by a memory bound and those on a new grid leave a gap with its cause.
  - A read looks at 64 samples at once in the chunks (`ChainReader::visit_bits`). A signal stays as it was taken; a reader that
    follows a run takes a new one and goes on from its cursor's position.
  - Data on another PC: a read inside a `ReadView` does not wait and says `Away`; asked again it goes on where it was. Any other
    read waits, as every read of the store does.
  - Where: `eventfull_signal`, `eventfull_signal_store`, `eventfull_store/src/read/series_bits.rs`; the promises as tests for any
    implementer: `eventfull_signal_testkit` (`signal_promises!`). Speed: `eventfull_benchmarks signals`.
  - Tested: `tests/it/` of `eventfull_signal_testkit` and `eventfull_signal_store`, each answer against a naive model over random
    signals, joins and maps.
- 📋 **CORE-275 signal-over-layers**
  - A signal over what the timeline shows of a track, its layers merged, beside the signal of one run (CORE-274).
- ✅ **CORE-276 signal-summaries**
  - `columns`, `next_change` and `prev_change` of a series of bits are answered from its stored bit summaries (CORE-274,
    `eventfull_signal_store/src/nodes.rs`): a picture of a whole recording reads nodes, and samples only where no node fits.
  - A column may also tell of a change taken back within one tick. A damaged chunk that no read has checked yet counts as its
    writer summarised it (`ChunkChecks::Overview`); once found damaged it is a gap.
  - Tested: `tests/it/nodes.rs`, against the answers by every sample over random series with gaps.
- 🚧 **CORE-284 signal-banks**
  - A track holds a bank of digital signals: ww_tape's levels chunks (its TRACK-20), each with the changes of every signal over a
    stretch of time and a directory of them.
  - ✅ Every place that lists, copies, counts, drops or checks a track's chunks takes them (`kinds/mod.rs`): open, recovery, follow,
    gather, compact, spill, copies of referenced projects, straighten, prune, memory bounds, `check` and `ef`. A chunk in which no
    signal changed has the first item of the one after it and is told apart by its start.
  - ✅ `RunWriter::add_bank_track` gives a `BankWriter`: changes per signal in batches (`push`), gaps (`gap`), pauses (`restart`), and
    `advance`, which says up to which tick every change is in. Readers and chunks get nothing after that tick. Several changes at
    one tick settle to its last level, a pulse within it still seen; `Instants::Every` keeps each. Options are kept in no file: a
    run taken again gets them by `set_options`, then `restart`, and its producer states the levels it knows anew.
  - A chunk is due after a Mi changes, 24 MiB of open changes, or a second by the live log's clock. A signal that never changes
    costs less than 128 bytes in the writer. Without an `advance` the bank refuses more than a chunk takes (`BankRefused::OpenFull`),
    nothing of the call taken.
  - `BankChain::Shared`, the default, puts chunks into the project file, without summaries: a whole run in view reads each chunk's
    directory and unpacks no change. `BankChain::Own` gives the bank a stream file with ww_tape's summaries. No reader uses those yet.
  - ✅ `RunReader::bank` lists the chunks and the open changes of a bank written in this process, each change once whenever it looks.
    `RunSignals::bank` gives its signals as `SignalRead` (CORE-274): the same promises as every other signal, live and closed. Damage
    is a gap within its chunk.
  - `BankSignals::early` says how early a change may lie, `BankSignals::first_tick` where the bank begins, None while nothing
    was measured.
  - Saved, core wire `w4.25` (`WIRE_OF_BANKS`): stated in the project file before a bank's first chunk, and for good. An older build
    refuses such a project by name. A project without a bank is written as before.
  - Tested by random operations on a memory and a file store, with copies as a kill leaves them (`eventfull_store_ops::check_banks`).
    Speed and size: `eventfull_benchmarks bank` and `signals`.
  - ✅ Pipelines (FEED-11) and readers of files (DATA-10) write banks.
  - ✅ `Tracks::banks` lists the banks a store shows, each in each run that has it; lanes draw them (TL-394).
  - 📋 Menus, the inspector and exports of banks. `ef tracks` leaves a bank out; `ef run` names it and `ef track` counts it. The
    inspector lists no damaged chunks of it.
  - 📋 Summaries of a bank's own stream file used by `columns`, for runs of many thousand chunks.
- ✅ **CORE-287 shallow-send-proof**
  - An application holds a `Store`, its writers, readers and timeline in its own types, sends them to threads and documents them
    at the default `recursion_limit` of 128. The compiler proves each of them `Send` and `Sync` through every private field.
  - The objects a store shares lead to each other, so these proofs nested 92 to 123 levels deep. They end now where a type holds
    the store, the project or a folder's runs behind a trait object that states both. The deepest takes 79 levels, a `Store` 7.
  - Where: `eventfull_store/src/hidden.rs` (`Hidden`, `HiddenArc`).
  - Tested: `crates/fixtures/eventfull_store_consumer/` (compiled and documented at the default limit, every handle at 96).
- ✅ **CORE-289 put-cost-flat**
  - A run begun, closed and put over the others reads from the project file what that run wrote, however many runs the project
    holds. Before, each put read the file's whole index and made the layers of every track anew.
  - The project's index is read on: of a file of this PC that grew, only the blocks written since are walked, and their entries
    and definitions filed. A cut piece, a close of the file, a gap, damage, a number that changes its owner or more than
    `READ_ON_BYTES_MAX` (64 MiB) of new bytes take one whole read, and so does an opening.
  - After an entry only the layers of the tracks it touched (`TouchedTracks`, CORE-286) are made again. A put over a track's
    newest layers is added on top of the order kept for the track; an undo, a withdrawal or a pin orders that track anew.
    The version, the tracks touched and the puts' revision are read under one lock, and a revision (`PutsRevision`) holds for
    the model it was read from alone: an entry made meanwhile, or a model put in another's place, loses no put.
  - A put keeps the clock each run below counts, as a store keeps a bounded part of the runs open (CORE-291).
  - 📋 What still grows with the runs, in memory alone: a close makes the clock names of all runs anew (`ClockNames::of`), and a put
    looks at each layer below on its tracks.
  - Where: `eventfull_store/src/read/project_index/read_on.rs`, `kept_timeline.rs`, `store.rs` (`layer_clock_key`),
    `eventfull_core/src/layers/puts.rs`. Measured by `eventfull_benchmarks`'s `many-runs`.
  - Tested: `kept_timeline.rs` (puts beside a question, a model replaced), `rounds_tests.rs` (bytes read and layers made at 50
    and 400 runs), `project_index/read_on_tests.rs` (random histories and damage against a whole read),
    `eventfull_store_ops/src/layers.rs` (random entries against layers made from nothing), `eventfull_core/tests/it/layers.rs`.
- ✅ **CORE-291 opened-runs-by-bytes**
  - A store keeps opened runs by the bytes they hold, `StoreOptions::opened_runs_bytes_max` (256 MiB), no longer 256 of them: the
    least recently used is closed first, and one run past the bound is kept alone. `Store::kept_runs` tells runs, bytes and openings.
  - The count is of lists, not of the allocator: within 30 % of the heap in the test. Left out: the chunk cache, the index the runs
    of a file share, the bytes of runs held in memory, and a cache another thread is using at that moment.
  - What is known of closed runs is kept apart from their files, in `StoreOptions::run_facts_bytes_max` (128 MiB): definitions per
    run and stamp, and per project state the tracks' outlines (owners, extents, what was read). What came first stays, so a walk
    over more runs than fit does not empty it. `Timeline::stale` and a `Catalogue` asked again open no run while it has room.
  - `Timeline::track` gives a track with its runs open: asked again it opens none where all fit, else each of its runs once.
  - A run opened again under the same stamp leaves the tracks kept of it. One with another stamp takes them, and its facts, along.
  - A reader keeps no descriptor of a stream file. Runs of one project file share one open file of it: `OpenFiles` gives the file
    a reader still holds, where it is the one at the path, before it opens another.
  - The rows of index pages that several runs share are held once per file, no longer once per run.
  - Measured, 900 runs of 450 passes, asked `stale`, every track, the catalogue. Before (256 kept) each round opened 1310, 450 and
    854 runs, in 160 to 217, 136 to 205 and 118 to 186 ms. After: 900 openings in the first question, none later, 2 to 6, under 1
    and 8 to 16 ms; 107 MB held. With room for 50 runs: 450 openings for the tracks, none for the other two, 43 MB.
  - Measured, 240 runs in a file of 40 pieces: 63 MB held before the shared rows, 19 MB after.
  - Where: `eventfull_store/src/opened_runs.rs`, `outline.rs`, `held_bytes.rs`, `kept_timeline.rs`, `sources.rs` (`OpenFiles`),
    `read/shared_pages.rs` (`SharedPages::rows`).
  - Tested: `eventfull_store/tests/it/kept_runs.rs` (openings counted, both bounds, descriptors, a changed run, runs in memory, the
    count against the heap; its ignored tests measure), `opened_runs.rs`.
- ✅ **CORE-293 first-question-cost**
  - The first question over a project opens every run (CORE-291). Runs of one producer share their tracks' identities, so an
    index page lists several runs, and each run's reader copied every such page of the file. Each session writes pages of its own.
  - The file's index now files these pages once by track (`Filed::share_pages`), and a run takes those of its tracks by reference.
    No page is read for it. Of 12 tracks over 40 sessions an opening allocates 119 KB, before 2,253 KB; over one session 176 KB before.
  - The first `stale` over 240 such runs takes 23 ms in a release build, before 57 ms; over 900 runs of one session 97 ms, before 115 ms.
  - A piece of the file that holds other runs costs an opening 3.6 KB for two shared tracks, before 11.6 KB.
  - Run records are bounded with the definitions, in half of `StoreOptions::run_facts_bytes_max`. One of a run being written stays.
    What was learned of a record stays without it, so `Store::read_by` and `Store::claim` open no run again.
- ✅ **CORE-294 open-past-one-piece-slow**
  - `Store::open` of a project file past one piece took time by its tracks times the blocks each piece carries over: 800 runs of 48
    tracks (113 MB) 19 s, 600 such runs in one piece (62 MB) 2 s. Now both take about 2 s.
  - The cause was ww_tape's resume: for each track a piece's head lists, it walked what the piece carries from the start. Fixed
    there as READ-16, in the lock since ww_tape a3cf787d.
  - Tested: `eventfull_store/tests/it/kept_runs.rs` (`an_open_past_one_piece_costs_what_the_runs_do`: bytes allocated at 20 and 80
    passes in two pieces; fails with ww_tape f927d24d).
- ✅ **CORE-290 project-needs**
  - A project states what whoever reads it must understand beside eventfull: needs, short names a host gives, as `fine-clocks`
    for runs whose clocks tick in 1 fs, which an older build of the host would show a million times too long.
  - `Store::require_need` states one, on the disk before it returns, for good: no undo, and it goes into every new piece, compact,
    gather, copy and saved run. A host may state only what it lists in `ProjectOptions::needs_known` (`KnownNeeds`, none by default).
  - A host that does not list a need is refused by name (`NeedsRefused::Unknown`): an open to write or to read, one of a project
    that references it, and a follower that meets the need. Stating the first raises the project to core wire `w4.32`, which refuses
    builds from before needs.
  - Each is an entry of the project track (`Call::Need`) and all of them a slot, so the state carries them by itself. At most 64
    of at most 64 bytes (`[a-z0-9.-]`). `ef`, `eventfull_query` and a move between locations take any: they go by definitions.
  - Not asked: a run or a stream file read by itself, `ProjectFile::read_state` (which gives the needs) and `check`.
  - Where: `eventfull_core/src/needs.rs`, `eventfull_store/src/needs.rs`, `follow.rs`, `references.rs`. Tested:
    `tests/it/needs.rs` of both (each survival, a kill at every block after the call, the same bytes without one).
- ✅ **CORE-292 trim-leaves-a-project**
  - A trim first reads the pieces it would leave as an open does: the project their first head names, then the state and the
    entries. Where that fails nothing is removed, and `StoreError::TrimUnopened` says from which piece and why.
  - The project writes on after a refused trim, its open runs too; the folder grows until a trim is taken. The host tells its
    user from the error.
  - A damaged head in the middle of a folder costs nothing until it is the first: a trim past it goes on.
  - Pieces left without the definition of the project's track are refused as `Refused::StateNotHeld`. The state is not made
    again from the tracks: they don't say which runs are closed, nor their paths, puts and actors.
  - Where: `eventfull_store/src/project/pieces.rs` (`trim_leaves_a_project`), `project/mod.rs` (`read_chain`).
  - Tested: `eventfull_store/tests/it/long_heads.rs`, `state_kills.rs`.
- ✅ **CORE-296 small-cut-growth**
  - A project file whose cut size was below what a piece carries over got a new piece at nearly each call: 200 passes of 24 tracks
    with a cut of 1 MB made 3.4 GB, 21 MB in one piece. Now 35 MB in 8 pieces, and 44 MB in 13 with a cut of 256 KiB.
  - The cause was ww_tape's count: the second copies of what a piece carries counted as data and filled the cut size. They
    count up to half of it now (ww_tape WRITE-1).
  - A project file is cut by bytes only once its piece holds as much new data as it carries (`CutPolicy::carry_multiple`, at least
    1 there), so cuts about double the file at most, however small the size. A compact keeps old cuts by the same rule.
  - The price: such a piece grows past the cut size, and an open after a stopped writer reads that much. Pieces in memory, stream
    files and the pieces under a keep rule keep to their size.
  - Measured: the carry takes about 2 KB per run and 0.65 KB per track of a run. It reaches the 64 MiB of
    `PROJECT_CUT_BYTES_DEFAULT` at about 3,300 passes of 24 tracks (6,600 runs), 950 of 100 tracks or 270 of 400 tracks. These
    are extrapolated from 25 to 400 passes, where it grows in proportion.
  - Left: a file opened again counts no carry (ww_tape WRITE-25), so with a carry above the cut size each opening brings one cut.
    100 passes of 24 tracks opened every 2 passes, cut at 64 KiB, take 42 MB, 7.9 MB in one piece.
  - Where: `eventfull_store/src/project/mod.rs` (`ProjectOptions::file_cut`), `old_cuts.rs`.
  - Tested: `eventfull_store/tests/it/small_cut.rs` (at most twice the bytes of one piece, written and compacted).
- 🚧 **CORE-295 folder-open-time**
  - ✅ The clock names ask every run of a folder; the pieces' indexes are held until the last run is answered. Above
    `PROJECT_INDEXES_BYTES_MAX` the process let each index go before the next run asked for it, and read all again per run.
  - A folder of 26 pieces, 2 GB, 14 runs and 6,404 rows in the newest head: 154 s before, 33 s now, optimised.
  - Of the rest about half is ww_tape's `definitions_of`: it walks a piece's carry again for each row of its head that no
    definition in force names, so the time grows with rows times carry.
  - ✅ A follower of a folder looks once per piece file whether the path names it still, and at the start and end of each read.
    Of a file, which a compact replaces, it looks before every block (CORE-281).
    The same folder on a more loaded PC: 42 s with a look at each block, 26 s with one per piece.
  - Where: `eventfull_store/src/read/project_index/mod.rs` (`Indexes`, `of_folder`), `clock_names/made.rs` (`runs_say`).
  - Tested: `read::project_index::tests::an_index_let_go_is_found_while_somebody_holds_it`, `walk.rs`
    (`a_folder_is_looked_at_once_per_piece`), `tests/it/swapped.rs` (a folder replaced before every ask of an open).
- ✅ **CORE-288 lane-items-with-stamps**
  - `Store::lane_items` answers one question for the items of up to 1,024 lanes over up to 1,024 ranges, at one version of the
    project that the answer names: layers and late items merged, holes told, as `Timeline::lane` gives them.
  - Each lane has a stamp. Equal stamps of one `LaneItems` mean equal items. An ask names the stamps it holds: a lane whose stamp
    stands is answered `LaneEnd::Same` and no chunk of it is read, so after a change only lanes it touched are read again.
  - An answer comes in pages of one version, held for a limited time and number of asks. A page of a version no longer held is
    refused (`ItemsRefused::VersionGone`). While an ask is held, a compact that removes its runs is refused.
  - An ask has ranges on up to 1,024 clocks, and a lane is answered by those of its own clock, the one its ticks count in the
    timeline. Layers on other clocks are mapped to it, or told as a hole where no map leads there. A lane whose clock the ask does
    not name is answered `LaneEnd::OtherClock` with that clock; a series, grid or bank is `OtherKind`.
  - Ranges on other clocks do not move a lane's stamp. A lane without a known clock has no items, and its holes are told whole.
  - Asks, pages and tokens are plain, bounded data, for a contract to carry to another PC.
  - 📋 Ranges of one clock asked of lanes on others, mapped by the store.
  - Where: `eventfull_store/src/lane_items/`. Tested: `eventfull_store_ops/src/lanes.rs` (random histories against the timeline),
    `eventfull_store/tests/it/lane_items.rs`, `layer_clocks.rs`.
- 🚧 **CORE-277 keep-rules**
  - A track can have a rule by which its old data goes while the run is written, and stretches kept all the same. Setting the rule
    is the permission to remove; no track has one by default. It works in memory and in a project file.
  - A track to have a rule is added in pieces of its own (`EventsChain::Pieces`, `SeriesChain::Pieces`,
    `BankChain::Pieces`). A rule on a track in the shared chain, a state track or a grid is refused with its reason (`NoKeepRule`).
  - A piece is a 32nd of the window, 1 to 4 MiB, and never longer than its age. It goes once every rule over it lets it go: the
    entry first, then readers are told, then its bytes are freed. A closed run lets go of nothing.
  - In a project file the track's pieces are files in a folder of its own, `<name>.files/<run>-<track>/00000000.wwt`, of 1 to 64 MiB.
    Every reader of a stream file reads the folder too. A folder and a stream file of one track: refused (`Refused::TwoPlaces`).
  - A bank in such a folder has the summaries of a stream file. A follower that opens one starts in its newest file.
  - A file goes in this order: what the judges made and named is synced, then the `Dropped` entry with their marks, then the
    close that names the piece, then the file is deleted on a thread of its own. Before the first piece that stays, the entry names it.
  - A stop at any moment loses nothing that no entry names. The next open to write deletes what an entry names and a stop left.
  - The thread that writes samples syncs and deletes nothing, and waits for no lock held across either. It writes its piece files itself,
    so a killed process loses no sealed chunk of a track on the disk. Threads beside it do the rest, in the order above: one syncs the
    files and folders, one writes the entries of drops and of numbers in memory, one moves and deletes pieces.
  - The writer waits in these cases, each counted with its longest wait in `KeepNow::waits`:
    - 512 MiB or 32 pieces of a track are written and not synced (`UNSYNCED_MAX`, `KeepNow::unsynced`).
    - Data past the window waits to go, and 512 MiB, or a window's bytes where that is less, came since (`KeepNow::behind`).
    - The item numbers said to be in memory are used up. They are said 256 pieces ahead, and anew once half of them is used.
    - The system holds a write back for 10 ms or more, as the disk is slower than the data (`WriterWaits::throttled`).
  - It also waits, not counted, at the first chunk under a new or changed rule, until entries say where the rule starts, and at a close.
    With `deterministic` options it waits for each job, so the same calls make the same bytes.
  - An error of a thread beside it fails the writer's next call or its close.
  - What a power failure can take with the window on the disk, at most: 512 MiB are 2.7 s at 200 MB/s and 27 s at 20 MB/s, and 32 pieces
    of 1 MiB, those of a small window, 34 s at 1 MB/s. Each piece is synced as soon as it is closed, so it is less unless the disk is behind.
  - A power failure may take pieces not synced yet and leave later ones. What is missing is lost, by its item numbers, and the later
    pieces are read. The next writer goes on behind them. A file left without a readable start keeps its bytes as `.lost`.
  - Open: a timeline read shows no hole for such a piece; the counts and `ChainReader::damage` tell it.
  - Open: `Store::keep_now` and other reads of the project's state wait while a drop's entry is written and synced.
  - A delete that fails (a reader has the file open on Windows) is told by `Store::keep_now` (`Undeleted`) and tried again while the
    project is open. One that failed until the end is tried when the run is written again. Each file is told until it is gone.
    Only the file of the piece's own name is deleted, never a copy with a label. A run written again takes its deletes back first.
  - A file that is missing with no entry and no close that names it is lost, also to a follower, and never told as let go of.
  - `Measure` tells a file until the project file it measured has the entry that lets it go, so a copy never lacks both.
  - A reader in another process that has a file open reads on, or tells the hole with its rule.
  - A track's bytes stay below the window, a batch and two pieces, its definitions counted. Late items have the same bound once more.
  - What went reads as a hole with its rule and reason (`HoleWhy::Dropped`), at every open the same, also zoomed out.
  - `Store::spill` copies such a track into the file, `Store::write_file_bytes` into the bytes written: the same item numbers, holes
    and summaries. A failed copy leaves the track whole in memory.
  - `Store::set_keep_rule` says at once what keeps a new rule from letting anything go, `Store::held_past_rule` how many bytes a track
    holds past its rule and why.
  - `SetKeepRule` has the window (an age, bytes, or both: the first reached), the most bytes that wait for a judge and the most that
    are kept. Its four settings: a judge that hangs (drop and tell, or stop recording), a full budget (keep the first, or the
    newest), a thin overview of what went, and what is written to disk (kept stretches while the session is recorded, nothing, the window).
  - `KeepRule::around` is a list of at most 8: errors, or warnings too, with a margin before and after, 10 ms each by default. A
    stretch is what its entries ask for together. Empty by default. A margin above an hour is refused. Core wire `w4.28`.
  - A rule never covers data recorded before it. Its writer says with `KeepRuleFrom` from which item it holds. An undo or a redo of a
    rule needs that anew. An item goes only when every rule since it was recorded lets it go (`KeepState::rules_over`).
  - `KeptStretch` names spans, their margins applied, and who asked: a person, a trigger or a judge, for which item and why.
    `HoldKept` lets it go or holds it again; undo makes one. What is asked for and not kept is counted by `NotKept`.
  - `Dropped` names the rule, the items, ticks and bytes, and the reason with its limit: past the window, unjudged (with the judges
    that were behind), the budget full, or let go for newer stretches. It is refused for data the rule does not cover, a reason the
    rule does not give, a held stretch and data gone already.
  - A bank's chunks without a change (CORE-284) go as any other. A span then holds ticks and no item, a hole of such spans alone has
    `HoleKey::from`, and several may lie at one item number. Spans that follow each other join into one hole, across changes too.
  - Chunks without a change from before a rule have the number the rule starts at, and stay: the writer cuts a piece there, and the
    entries alone do not tell them apart.
  - Holes are in order and apart by item number alone; in ticks they may overlap, as late items go in any order of tick. A tick
    in several holes is answered by the one that starts last. Holes join only where no ticks lie between them.
  - A track's holes are found by item and by tick (`Holes`) without a pass over all of them: `eventfull_benchmarks keep-rules holes`.
  - `Dropped` is written and safe before the bytes go. From then on those bytes are never read again, also where a kill left them in
    the file: each open shows the same hole.
  - Bounded: the state joins neighbouring holes of one rule and one reason, so a million drops are one hole; it has at most 4096
    reasons told apart a track, 4096 kept stretches a run and 64 counts a track. The model lets go of all but the newest `Dropped`.
    A writer makes one entry a track for 8 pieces or 10 s at most (`DROP_BATCH_PIECES`, `DROP_BATCH_TIME`).
  - Saved, core wire `w4.24`, with slots `KeepRules`, `KeptStretch`, `Hole` and `NotKept`. A project without a rule is written as before.
    An older build refuses one that had a rule (`Refused::WireLine`): it would record on without it and take holes for lost data.
  - An entry of late items takes 559 bytes: 4.7 MiB a day at one each 10 s. A small window at a higher rate writes one for each
    piece of 1 MiB, 0.05 % of the bytes that go (`eventfull_benchmarks keep-rules late`).
  - Pieces go from anywhere in a track: a kept stretch, or data from before the rule, keeps nothing but itself. Readers of the
    timeline, a chain, a snapshot or a cursor tell a hole there, in memory and in the file the project moves to.
  - `kept_max` is enforced by whole pieces. Keep first: further stretches go as `DropWhy::KeptFull`, and `NotKept` counts each
    once. Keep newest: the oldest go as `DropWhy::LetGo`. `Store::held_past_rule` tells what stretches hold, and what no rule covers.
  - A stretch let go stays one more window, so an undo in that time loses nothing.
  - Judges: a host names readers of a track with `Store::add_judge`. Data past the window goes once each of them passed it, late
    items too. `Judge::keep` and `Store::keep` name a stretch and tell what of it was gone already; `NotKept` counts that.
  - A judge behind holds data up to `wait_max`. Then the oldest goes as `DropWhy::Unjudged` with the names of those behind, or the
    run refuses further data (`Refused::StoppedForJudge`) and its close says `Abort`; what was taken stays.
  - A handle dropped without `Judge::finished` holds as a hung judge does, until one of its name takes its place and its mark.
  - `Store::take_judge_notices` tells each once: half of `wait_max` waits, data goes unjudged, the run stopped. `Store::keep_now`
    tells what the window, the judges and the stretches hold.
  - The judge that keeps data around errors is the reader of a decoder's items, not the decoder: `Store::around_judge`, and
    `AroundItems` for a decoder a host runs itself. It names a stretch first and moves its mark after, the margin before behind.
  - A stretch reaches past the item by the margin or by the item's own length, whichever is longer. Those that touch join. A join
    is cut at 16 stretches, so a storm of errors holds no data back.
  - `KeepNow::around` counts stretches named and refused, cuts, items nobody could look at or that came late (CORE-285), and names
    the readers that are no judge because the track has 16 already. With a rule such a reader is refused.
  - A pipeline job is a judge of each live input by itself (`runs/judging.rs` in `eventfull_feed_store`): its mark follows what its
    outputs are complete up to, never the job's word alone. An error is looked at as it is written, before any mark passes it.
  - The judge stays over the restarts of a job. An error from before a program died is named, or its batch is read again. A job that
    finished or was stopped holds nothing; one that failed has its errors named and leaves its mark to the next of its name.
  - A job whose outputs share no clock with an input moves that input's mark one status late, by what it had worked off.
  - A track holds at most its window, `wait_max`, `kept_max`, the piece being written and a batch of pieces on their way out.
  - Marks are kept over a restart in a project file, core wire `w4.27`. A saved judge counts as hung until one of its name begins;
    `Store::let_judge_go` lets one go whose module is no more. At most 64 marks a judge wait for a sync.
  - `Judge::makes` names a track a judge writes: its mark is saved only once what it wrote there up to the mark is on the disk.
    Marks count in order. One whose output run was left without a close never counts, nor does a later one; the next judge of the
    name makes it again.
  - `HeldInMemory` names, up to an item number, what of a track is in memory only, by which rule. What a crash or a full disk took of
    it is a hole with that reason (`DropWhy::NotOnDisk`). After a crash its end is the most there can have been. Core wire `w4.31`.
  - With `KeepOnDisk::KeptWhileRecording`, the default, the window of a track in a project file is in memory. A kept piece goes to
    the track's folder once it is closed: written beside under `.part`, synced, renamed, the folder synced, then let go in memory.
    With no recording to disk nothing is written, and what is kept stays in memory below `kept_max`.
  - Measured for an hour at 200 MB/s on an NVMe disk with a 2 GiB window and a 200 ms stretch kept a minute (`eventfull_benchmarks
    keep-soak`, 2 Jan 2027). Every kept stretch read back bit for bit and everything else was a named hole.
    With the window in memory the rate held, memory stayed near 2.2 GiB, 8 GB were written and the close took 27 s.
    With `Window` 730 GB were written in 59 minutes and the writer fell seconds behind, up to 92 s beside other builds.
  - Open: the thread that writes samples syncs the project file (12 ms on average, single waits of 0.4 s), and the time of a drop
    grows with the run (the worst wait a minute from 0.15 to 2 s in 45 minutes). The project file grows 1.3 to 4 MiB a minute.
  - `KeepOnDisk::Window` writes the whole window once; `KeepRuleSet::writes_window` says it. `KeepOnDisk::Nothing` is refused in a
    project file (`NoKeepRule::NothingOnDisk`).
  - Readers of the process look in memory first, then in the folder, so a piece that moves is never missing and never there twice.
    A follower, a copier and `Measure` take pieces in any order and go on past numbers that are not there (`OverHoles`).
  - A close writes the window piece by piece, each let go in memory once it is synced; the run reads meanwhile, and
    `Store::keep_now` tells what is left. What kept stretches name of every track goes first, late items too, and the rest only
    once all of that is on the disk. `Store::close` does so over all its runs.
  - On a full disk the close fails with `StoreError::CloseWaits`: for each track the bytes left, how many of them are kept, and why.
    Nothing is lost and no hole told. The same close called again writes what is left, no piece twice, and ends the run as the first
    call said. `Store::close` fails the same way and leaves the project open; its other runs go on.
  - `Store::close` also leaves the project open where a run with data in memory can't begin its close, as an input it read does not
    read any more: that run takes data still. `close_losing_unwritten` then writes its sealed data and ends the project.
  - Open: a run whose input is damaged for good never closes, as its lineage can't be hashed; only the next open ends it, by recovery.
    It would take a checkpoint that says so, in place of the refusal.
  - While a close waits, the run counts as not closed: it takes no data, reads on from memory, has no `Closed` entry, and is a run
    being written to a compact and a gather. Nothing of it is written to the project file, whose writer a full disk would end. A kill is one of a
    run being written: the next open to write recovers it and names what was in memory (`NotOnDisk::WriterStopped`).
  - `close_waits` of a writer, a store and a project tells an app what is left now; the lane warns (`KeepNow::unwritten`).
  - `close_losing_unwritten` of a writer, a store and a project gives up what the disk refuses. Only it writes the holes
    (`NotOnDisk::DiskRefused`) with their overview; `RunClosed::lost` tells them. What is kept is tried every 10 s meanwhile.
  - A writer or a store dropped while a close waits never hangs: what is kept is tried once more, and the next open names the rest.
  - A run aborted while a handle is out keeps what the handle sealed: its last piece is written without an end.
  - Open: where the project file's own writer failed on the full disk, its close ends nothing. The next open recovers the run.
  - A piece the disk refuses while the run is written stays in memory, is told (`KeepNow::unwritten`) and tried again.
  - The bytes written are those of the pieces kept (`KeepNow::written`), and one file of definitions. A track held in memory has
    that file from its first move on, so that a run can be taken up again.
  - After a stop the next open to write puts the holes. The run goes on behind the last number that can have been given out.
  - Open: a spill of a memory project copies such a track into the project file, which keeps all of it from then on.
  - What goes leaves a thin overview (`KeepRule::overview`, on by default): a node for each stretch, with how many items there were, or
    the min, max and mean of each number of a sample. It is written by the entry that lets the data go, so an undo of the setting stops or starts it.
  - It is never data: `Store::overview` alone answers it, as `OverviewRead`, a type no decoder, statistic or export takes. Every read
    of those ticks answers the hole. It is saved beside the `Dropped` entry, core wire `w4.30`: a few nodes in the entry, more as a value.
  - A node has 32 bytes for a number, 12 for items. One stands for up to 2^18 samples, or 2^12 items, and for a 64th of the
    window at most. At 100 MS/s with a large window that is 12 KB/s, 44 MB an hour.
  - Bounded: `Store::overview_bytes` stays near a 32nd of the window, 64 KiB to 64 MiB. Past that share new nodes stand for
    twice as much each time; nodes written stay as they are. A call reads 4 MiB at most and says when more is to come.
  - Small overview values are joined from memory, 192 KiB a track at most, so a drop costs the same however long the run is.
  - Open: a node is written about three times, in the entry, its slot and a value: half of a project file whose windows are in memory.
  - What a close gives up leaves an overview too. What a crash took from memory has none: nothing read it before.
  - Open: no overview of late items, of banks of digital signals and of series of bits.
  - Open: a compact keeps values of overviews that nothing names any more, at most as many bytes again.
  - Open: an overview in a piece that a memory bound or a trim drops is lost (`OverviewRead::lacks_some`). One on another PC is untested.
  - Open: no rule for state tracks, keyed tracks and grids.
  - In a lane: TL-395. Open: no control of the timeline sets a rule.
  - Whether a kept stretch holds data to drop is a search over all of the run's, up to 4096. The writer asks once a batch.
  - At 4096 kept stretches a new one takes the place of the oldest that holds nothing. The writer names it, as only it knows whether a
    late item is left there (`KeptStretch::instead_of`). With none the new one is refused, and `NotKept` counts it.
  - Where: `eventfull_core/src/keep.rs`, `keep_state.rs`, `keep_holes.rs`; `eventfull_store/src/check/`,
    `keep_hole.rs`, `pieces_writer.rs`, `project/own_chains.rs`, `keep_window.rs`, `keep_apply.rs`, `own_copy.rs`,
    `gone_pieces.rs`, `read/rule_holes.rs`, `judge.rs`, `project/judges.rs`, `judge_marks.rs`, `keep_around.rs`; the folder: `stream_place.rs`,
    `track_folder.rs`, `folder_watch.rs`, `project/own_files.rs`, `piece_deleter.rs`, `folder_again.rs`; the window in memory:
    `held_pieces.rs`, `project/lost_in_memory.rs`, `files/grown.rs`; its close: `close_waits.rs`, `project/close_windows.rs`,
    `write/ending.rs`; the threads beside the writer: `beside.rs`, `syncs.rs`, `project/keep_beside.rs`, and a power failure's pieces
    `project/torn_pieces.rs`; the overview:
    `eventfull_core/src/keep_overview.rs`, `eventfull_store/src/project/overview_make.rs`, `overview.rs`.
  - Tested: `eventfull_store/tests/it/keep_files.rs`; `keep_moves.rs`: moves read, followed and copied;
    `keep_no_wait.rs`: which thread syncs and deletes, a disk whose sync blocks, the bounds, errors, power failures;
    `src/rounds_tests.rs`: a drop reads no overview back; `keep_close.rs`: a full disk at the close, tried again, given up, killed in between;
    `keep_kills.rs`: a stop after each operation on the files, with the window on the disk and in memory, with and without
    the loss of what was not synced, files that fail, a process killed; the tests of stream files on both layouts;
    the overview: `eventfull_store/tests/it/overview.rs`, `eventfull_gpu/tests/it/overview.rs`;
    `eventfull_core/tests/it/keeps.rs`; `eventfull_store_ops` `KeepOp` against a model (CORE-129);
    `eventfull_store/tests/it/keep_window.rs`, `keep_middle.rs`, `keep_judges.rs`, `keep_banks.rs`, `keep_around.rs`; `WindowOp` (judges too)
    and `BankOp` under a rule.
- 📋 **CORE-285 late-errors-kept**
  - Late items of a decoder's track go to a run of their own, where no reader looks at their flags. An error among them keeps no
    data around it. `KeepNow::around` counts late items, errors or not (CORE-277).
  - To do: the reader of a decoder's items reads its late items too, and a pipeline's feed gives them with their flags.
- 🚧 **CORE-236 dataset-paths**
  - Things of a project that belong to no track have a path, `data/loop gain`: tables, grids and files. Add, rename, move and
    remove are entries of the project, so each is undone and redone.
  - One entry changes several, all or none. Every version stays with its bytes. A run that a path names is not deleted.
  - Open: a table's data written anew at the end of a memory project's chain would let its old pieces go.
  - Open: every open to write reads all versions and every cut writes them again: both grow with versions, not with paths. A
    limit of versions a path, or old ones left to the entries, would bound it. `eventfull_benchmarks paths-open` measures it.
  - Open: a path takes over 4 KiB of memory while the project is open: 100 000 take 0.5 GiB, a million 4.3 GiB.
  - Open: opening reads each slot by itself: 7 s for 100 000 paths after a cut, over 3 minutes for a million.
  - Open: a removal keeps the versions, so only a higher `state_bytes_max` frees a full state (192 MiB or 2 Mi slots by
    default, a quarter of its bound for a memory project).
  - A state slot of a file that names an entry not made yet is left out and told; the entry's own value stands.
  - Open: one bad path in an entry leaves out the whole entry, its good paths too.
  - Open: a project with a state slot that does not read frees no space (`Refused::SlotsLeftOut`), and no call mends it.
  - One entry changes 16 384 paths, so a folder of 8192 is renamed at once while the entry fits in 4 MiB. Past that a rename is
    refused with the counts or bytes, and is made in parts.
  - Where: `eventfull_core/src/paths.rs`, `eventfull_store/src/paths/`, `contain.rs`, `project/{compact,pieces,memory}.rs`.
  - Tested: `paths.rs` in `tests/it/` of both, `eventfull_store/tests/it/paths_carry.rs`.
- ✅ **CORE-237 streamed-blobs**
  - An attached file of any size is written and read a piece at a time, with progress and cancel, never whole in memory.
  - `Store::blob_at` reads from any byte, up to the end of its 1 MiB part, checked by the part's own CRC.
  - A `BlobWriter` is kept between calls; once the project is closed it takes no more.
  - `Store::blob_writer` and `blob_reader` take and give parts, a few MiB in memory whatever the length; no cap.
  - The parts lie in the file before the entry that names them: a kill or a cancel leaves bytes nothing names, which
    `check` tells as such and the next compact frees. Bytes held already are not named twice.
  - A put waits after 4 MiB until they are placed, so a recording waits for no more. Up to 16 puts go on side by side,
    each on a track of its own (`StoredBlob::lane`, `blob_track`).
  - A compact while a put is under way, or a trim of its first parts, refuses that put (`Refused::BlobLetGo`).
  - A file with a blob above 64 MiB or on a lane above 0 states wire `w4.19`: an older build refuses it.
  - Where: `eventfull_store/src/project/{blob_parts,attachments}.rs`, `eventfull_core/src/blobs.rs`.
  - Tested: `eventfull_store/tests/it/blob_parts.rs`; the 2 GiB tests run with `--run-ignored only`.
- ✅ **CORE-238 typed-roots**
  - What a path holds states its type. A reader watches one path or all below it and learns of each change.
  - An application says the types it takes per folder when it opens the store (`StoreOptions::with_path_types`). An edit that
    puts another is refused whole; what the file holds stays, and `Store::path_entry` tells known, newer and other.
  - `Store::watch_paths` tells each change once, in order, undo and redo too. A slow watch keeps the newest per path.
  - Where: `eventfull_store/src/paths/typed.rs`, `watch.rs`. Tested: `eventfull_store/tests/it/paths_typed.rs`.
- ✅ **CORE-239 undo-by-kind**
  - Undo can step over the changes of a kind, such as settings, and leaves them as they are.
  - The model tells an entry's kinds and the next step for a list of kinds; `Store::undo_by` takes the list.
  - Where: `eventfull_core/src/undo_kinds.rs`, `eventfull_store/src/undo_by.rs`. Tested: `undo_kinds.rs` in `tests/it/` of both.
- ✅ **CORE-243 undone-keep-joins-its-cut**
  - The undo of a keep joins the kept stretch to its cut again, so the undo of the cut brings everything back.
  - A file an older build wrote opens as it was written; a check names what that build made differently, without damage.
  - Where: `eventfull_core/src/model.rs` (`join`, `apply_written`). Tested: `eventfull_core/tests/it/undo_kinds.rs`.
- ✅ **CORE-242 series-flags**
  - The flags given with a series' samples are kept in their chunk as runs and read back, sealed or open.
  - A chunk without a flag has no such column. A column that says what no writer writes makes a damaged chunk.
  - A grid's flags are those of its time steps, read from the chunks of one tile.
  - The block feed carries them in the chunk's own column, wire `w0.0` as it is; an older receiver reads the samples alone.
  - Flags in an unknown codec leave the samples readable; a salvaging read then can't tell that their flags are missing.
  - Where: `eventfull_store/src/series.rs`, `open_series.rs`, `read/series_flags.rs`, `read/grid/flags.rs`; `eventfull_feed/src/flags.rs`.
  - Tested: `eventfull_store/tests/it/series_flags.rs`; `eventfull_feed/tests/it/` (`cut.rs`, `writer.rs`, `pump.rs`,
    `refuse/blocks.rs`); `eventfull_feed_store/tests/it/reader.rs`.
- ✅ **CORE-245 late-items-after-a-reopen**
  - `Store::read_relations` finds a run's backfill run in a project opened again, to write or to read, by the id its
    record gives and the store's note. One that does not read is an error.
  - Where: `eventfull_store/src/store.rs` (`backfill_run_of`); CORE-71. Tested: `eventfull_store/tests/it/relations.rs`.

## Timeline widget (`TL`)

- ✅ **TL-10 egui-upgrade**
  - `egui` 0.38 in `[workspace.dependencies]`, one version for eventfull, IOWeaver and RockFace (vhrd_egui PLT-1).
  - Popovers, menus and the inspector keep their compact spacing where the app leaves egui's defaults, without a call.
  - Where: workspace `Cargo.toml`; `eventfull_timeline/src/theme/look.rs` (`compact`); CHANGELOG TL-10; CORE-11.
    Tested: `tests/ui/theme.rs`, `eventfull_gallery/tests/it/saved.rs` (what egui 0.36 saved opens).
- ✅ **TL-11 kittest-suite**
  - Headless egui_kittest tests of painters and widget: pixels read back and image snapshots on llvmpipe
    (`eventfull_headless::cpu_harness`, `gpu_harness`).
  - Where: `eventfull_timeline/tests/ui/`, `eventfull_gpu/tests/it/`, snapshots in each `tests/snapshots/`; TL-92,
    TL-95.
- ✅ **TL-13 random-lane-order**
  - Lanes come in a stable order: track path, then track id; never the host's or store's order.
  - A lane's settings in the layout (size, hidden, digits) never move it.
  - Where: `eventfull_view/src/lanes.rs` (`ordered`).
  - Tested: `eventfull_view/tests/it/lanes.rs` (`identity_order_and_default_groups`,
    `layout_sizes_pins_hides_folds_and_groups`).
- 🚧 **TL-15 pan-zoom-controls**
  - Wheel scrolls, Ctrl+wheel and pinch zoom, middle-drag pans, right-drag zooms, double-click fits (TL-119); overview
    box (TL-146); width button (TL-139).
  - Where: `eventfull_view::command` (`view.fit_all`, `view.zoom_in`, `view.zoom_out`, `view.zoom_to_selection`,
    `view.go_to`; IX-12); ruler TL-47.
  - Open: the widget binds no key to view commands, the host maps keys (IX-11); zoom buttons.
- 🚧 **TL-16 resize-tracks**
  - A drag on a lane head's lower edge sets `LaneDef::across_px`; a double-click resets it (TL-135).
  - Open: a richer layout for tracks as a lane grows (TRK-5 height presets).
- ✅ **TL-17 track-side-panel**
  - The heads column shows each track's name, the host's note on hover (TL-134), the info button and the resize edge
    (TL-135); a band with time down (TL-85).
  - Where: `eventfull_view::arrange`, `eventfull_timeline/src/widget/heads.rs`, `eventfull_timeline/src/window/`.
- ✅ **TL-18 reorder-tracks**
  - A click on a lane's head selects it, Shift and Ctrl several, Escape none (`Timeline::selected_lanes`). A drag moves
    the selected lanes in their group, into another or among the pinned ones; the others ease aside in 150 ms
    (`Motion::reorder`), the dropped card settles, Escape puts all back. The order is `Layout::order` (wire `w5.26`).
  - Where: `eventfull_view/src/reorder.rs`, `lanes.rs` (`ordered`); `eventfull_timeline/src/widget/organize.rs`.
  - Tested: `eventfull_view/tests/it/reorder.rs`; `eventfull_timeline/tests/ui/organize.rs`.
  - Open: view lanes and groups' heads do not drag; a lane keeps to its clock's lane group.
- ✅ **TL-19 track-groups**
  - Collapsible groups by path prefix and layout; a folded group is one summary lane (`lanes.fold`, `lanes.unfold`), a
    head click toggles it.
  - Where: `eventfull_view::lanes`, `eventfull_timeline::window`.
  - Tested: `eventfull_view/tests/it/lanes.rs`, `arrange.rs`; `eventfull_gallery/tests/it/window.rs`
    (`a_group_head_folds_and_unfolds`).
  - Open: inner open groups have no head with time down (TL-86).
- 🚧 **TL-20 analog-track**
  - Series lanes plot numeric tracks: min-max columns, lines with sample dots, linear or log axis, autoscale (TL-45);
    several series share a lane (TL-97). Angles that wrap (`Wrap`, from the host's `SeriesLook::wrap`) draw on their
    range: a line or band across an end goes on from the other edge, columns unwrapped, wide summary nodes read below.
  - Where: `eventfull_view/src/series/wrap.rs`, `read.rs`; `eventfull_gpu/src/series.rs`; gallery "A heading that wraps".
  - Tested: `eventfull_view` `series::wrap::tests`, `tests/it/series_wrap.rs`; `eventfull_gpu` `angle_*` snapshots.
  - Open: enum-state, 2D orientation (TL-150) and FFT plots; an unwrapped heading mode; the wrap read from the track's
    exact_units unit (TL-45 units); a quick-graph button on any value; a separate canvas; styling.
- ✅ **TL-21 overview-track**
  - The overview strip shows the run with the window as a box: a drag pans, an end drag zooms, a click beside centres.
  - It spans the run and the window together, so a window past the run's ends lies to it as in time; the run is then a
    lighter part of the strip. Either draws at least 3 points long.
  - A double click fits all the data; a right click opens the width button's menu (TL-139).
  - Where: `eventfull_timeline/src/window/overview.rs` (`OVERVIEW_LABEL`), `eventfull_view/src/arrange/overview.rs`
    (`OverviewScale`); TL-146.
  - Tested: `eventfull_view/tests/it/overview.rs`; `eventfull_timeline/tests/ui/window.rs`
    (`the_overview_*`, `a_double_click_on_the_overview_*`, `a_right_click_on_the_overview_*`).
  - Open: the strip's content is TL-51.
- 🚧 **TL-22 time-modes-indicator**
  - The ruler shows wall time and offsets from the cursor, window start or a pinned tick (`ruler::OffsetReference`, S26;
    TL-47).
  - Where: `eventfull_view/src/ruler/`.
  - Open: an indicator of T+ since capture start, M+ since a marker, and time since the last reboot.
- 🚧 **TL-23 clock-domain-ui**
  - A clock with no map to the view's reference clock gets its own lane group, axis, comb and named head (TL-92,
    CORE-28).
  - A series, event or state lane on a clock with a map to the view's draws in the view's group through the store's
    route (`eventfull_timeline/src/lane/routes.rs`; CORE-28).
  - Where: `eventfull_view::lanes`.
  - Tested: `eventfull_timeline/tests/ui/media.rs`, `hosts.rs`.
  - Open: packet lanes through a route (they refuse another clock); a separator with drag
    handles between domains; tracks kept in their domain; a clock's tracks highlighted.
- 🚧 **TL-24 comments-annotations**
  - User items at an instant or range (notes, flags, labels, grades) and drawings (strokes, shapes, arrows) (API-5,
    MRK-1).
  - Open: colours on events, jumping between comments, measurements, text boxes, overlays placed clear of each other.
- ✅ **TL-25 user-event-injection**
  - The user drops a marker, note, flag, label or grade by click or edit key, a span by Alt-drag (API-5).
  - Where: `eventfull_timeline/src/widget/edit.rs`.
  - Tested: `eventfull_timeline/tests/ui/edit.rs`.
- 📋 **TL-26 capture-ranges**
  - Will draw a track's gaps, error ranges and connect / disconnect as cut ends, from `Gap` entries (`Store::gaps`,
    CORE-136).
  - Open: lanes draw no gap, error range or cut end; only dropped stretches show (TL-78).
- 🚧 **TL-27 jump-navigation**
  - Commands `nav.next_item`, `nav.previous_item`, `nav.next_error`, `nav.previous_error` select the item and show it;
    `view.go_to` moves the cursor. Buttons near a lane's ends and `[` / `]` over a lane step to the track's previous
    or next item, on every lane kind (TL-297); disabled ones say why.
  - A lane with a filter has a second pair of buttons, Alt+`[` / Alt+`]` and `nav.previous_match`, `nav.next_match`: from
    match to match, however near the next one is drawn. A host calls `Timeline::jump_to_match` (TL-387).
  - Over a lane of digital signals they step from change to change, and to both ends of a gap (TL-394).
  - Where: `eventfull_view::command` (IX-12), `eventfull_view/src/jump.rs`, `eventfull_timeline/src/widget/jump.rs`.
  - Tested: `eventfull_view/tests/it/jump.rs`, `eventfull_timeline/tests/ui/jump.rs`.
  - Open: first / last, a distance toast, jumps from a list, jumps by kind, id, length.
- 🚧 **TL-28 highlight-and-dim**
  - A lane's filter dims what does not match (TL-387); hovering dims what is not pointed at (TL-92, `Surface::focus`).
  - Open: whole tracks dimmed; a blink on a hit; one search over all lanes.
- ✅ **TL-387 lane-filter**
  - A lane takes a result made outside eventfull: what matches is drawn as it is, the rest dimmed. Only the paint
    changes: height, rows, value scale, merging and grouping stay, and dimmed items are hovered and selected as before.
  - A result has one of two forms, one per run of the lane (`LaneFilter`). `ItemMatches` names items by run, track and
    ordinal, for events, spans, states, packets and their icons. `SpanMatches` holds stretches of the run's own clock,
    for series, a number of each item, heat maps and pictures.
  - A mark, group, bar or packet row is bright when any item in it matches, read from counts over all of them, never from
    a sample. Else it is "not judged" when any item is not judged: fainter, with a dashed line along its foot. Else dimmed.
  - Errors and warnings keep two thirds of their colour, dimmed texts a contrast of 4.5 to 1. The selection's and the
    highlight's outline and the hovered item stay at full strength; hover dimming (TL-92) lies over the filter's.
    The shares are `Theme::filter` (`FilterDim`).
  - `filter_state` counts the matches (`MatchCount`: items, or stretches and the time judged) of what the lane shows:
    items a newer layer covers are left out, and are no stop of a jump. A count is final once all is judged and the run closed.
  - A lane that cannot take a result says why and is drawn without it (`FilterRefused`): the wrong form, states without the
    starts they were judged by, a series drawn over another, clips, a track that does not read.
  - The builder takes pieces in any order; a snapshot is shared, and taking a newer one costs by the blocks changed.
    Memory: under 0.03 bytes an item when matches are rare, under 0.17 when half match. Limits: `PIECE_ITEMS_MAX`,
    `BLOCKS_MAX`, `SPANS_MAX`, `RUNS_MAX`.
  - Ordinals of sealed items stay over trims, prunes, undo and a resumed run. States, and the open items of a live run, are
    numbered by tick: a result keeps where they start, and where that moved they count as not judged.
  - `eventfull_filter::Judge` makes such a result from a `Filter` over any events track with fields, without a run of its
    own: a bounded step at a time, the window in sight first, following a live track. Items that do not read are counted.
  - A filter is not saved in the layout: the app keeps its text and judges again.
  - Where: `eventfull_matches`; `eventfull_view/src/filter/`; `eventfull_timeline/src/filter.rs`, `theme/filter.rs`,
    `lane/shade.rs`, `widget/filtered.rs`, `widget/list/filters.rs`; `eventfull_gpu/src/events.rs`, `packets.rs`;
    `eventfull_filter/src/judge.rs`. Small lanes: `SmallLane::filter`. Gallery: Filters on every lane kind.
  - Tested: `eventfull_matches/tests/it/`, `eventfull_view/tests/it/filter.rs`, `eventfull_timeline/tests/ui/filter.rs`,
    `eventfull_gpu/tests/it/filter.rs`, `eventfull_filter/tests/it/judge.rs`.
  - Measured (`gpu-lanes 60 --any`, llvmpipe, a busy PC): ten dense lanes of 1000 instances take 0.38 ms of UI time a frame
    with a filter and 0.36 ms without, with the same draws and bytes. A new layout or result costs 0.27 ms more a lane of
    1000 instances over 2 M items of which half match, and 0.04 ms a lane of 200.
  - A backfill run has numbers and a judge of its own; the lane counts and dims its items with the run's (TL-388).
  - Open: a judge of series by a condition on their numbers, whole summary nodes at a time.
- ✅ **TL-388 late-items-not-drawn**
  - An item that comes past the reorder window lies in the run's backfill run (CORE-48). Every lane of events reads both as one
    (CORE-278): marks, spans, packet rows, icons, groups and bins, jumps, hover, selection, counts, filters and small lanes.
  - A selection, a comment and a pin name the item by its own run and number, so they stay over a close and a reopened run. A
    late item moves the places after it; what a lane keeps by place is dropped from there on.
  - A lane that leaves late items out says so in its light: how many, whether they are too many, unreadable or still being read,
    and what shows them (`LaneState::LateLeft`). More than `LATE_ITEMS_FRAME_MAX` are read beside the thread that draws.
  - State and keyed tracks keep a late put in the run; a series refuses it (CORE-278).
  - The instance table, the histogram and a track's figures read both runs too.
  - Orientation icons (TL-389) read the late items of their own and of other tracks; a lane says which other track leaves some out.
  - Where: `eventfull_view/src/events/`, `filter/late.rs`, `late.rs`; `eventfull_timeline/src/lane/reads/`,
    `widget/highlight.rs`.
  - Tested: `eventfull_timeline/tests/ui/late.rs`, `filter.rs`; the reads by `eventfull_store/tests/it/joined.rs`.
- 📋 **TL-29 rollback-slider**
  - A handle will set a virtual capture end that hides later data, with pause, resume and a switch back to real time.
  - Open: the data processing behind it.
- 🚧 **TL-30 density-view**
  - A group draws a histogram or a block shaded by log count (`GroupGlyph`, per lane), scaled by `CountScale`.
  - A histogram's bar is a power of two of ticks, 2 to 4 points wide, so zooming only stretches the bars.
  - An item is shared by distance between its bar and the two beside it (quadratic B-spline), which keeps the sum and
    levels a steady signal. The bar two groups meet in holds the items of both. A bar whole in a pause of 3 points or
    more stays empty: its shares go to the bar beside the pause.
  - Over the zoomed-out half of a level's octave the counts go over to the next level's: no state, no jump.
  - A bar's height tells the items in `BIN_PX` (2) points of its time on the `CountScale`: its count times 2 points over
    its width. One item and the full count mean the same at every zoom and for a group.
  - All bars of a lane sink together by the scale's log of 2 an octave zoomed in. Against a time fixed in seconds they
    would stand still, but zooms span more decades than the scale: most tracks would be all full or all at the least.
  - Where: `eventfull_view::events`; packet groups likewise (TL-99). The widget takes both from the lane's `LaneDef`.
  - Open: a chart-like density on the value axis; clumps spread when there is room; candles from decoded numbers.
- 🚧 **TL-31 transpose-waterfall**
  - Time runs down with lanes as columns (`Orientation::Vertical`, TL-85), with heads and resize edges (TL-135).
  - Open: a table mode without the gaps between events (list mode, E16).
- 📋 **TL-32 striping**
  - Alternating stripes in the timeline.
- 📋 **TL-33 timing-overlay**
  - Timing requirements drawn on top of a track's signals.
- 🚧 **TL-34 debug-overlay**
  - Shows piece and chunk lines, each column's summary level, bytes read and held, unread or damaged stretches (TL-68,
    TL-76).
  - Where: `eventfull_timeline/src/overlay.rs`; CORE-32.
  - Open: elements in view, the hovered track's stats. Overlapping events show in rows (TL-199).
- 🚧 **TL-35 hover-snapping**
  - Hover takes the nearest mark within `HOVER_REACH_PX` (3 pt); a group's tooltip lists its first 16 items (TL-92).
    An item drawn long enough is picked alone, else the beam lights what the mark holds (TL-206).
  - Where: `eventfull_view/src/events/pointed.rs`, `eventfull_timeline/src/widget/mod.rs`.
  - Hover in a lane of rows takes the marks of the row under the pointer (TL-199).
  - Open: a wider reach when nothing is near, a scroll area for a group's items.
- 💡 **TL-37 phosphor-glow**
  - Float tracks drawn like an oscilloscope's phosphor, through the XY view's `BeamProvider` (TL-329).
- 🚧 **TL-38 media-tracks**
  - Video from a host's `FrameSource` (`FrameIndex`, `FixedRate`): `PictureLane` lays frames out at zoom (TL-130),
    `FrameView` shows the cursor's frame; `GpuPictures` converts YUV in WGSL.
  - Frames on their media clock line up with the host's tracks through a map from the media clock to the view's
    (`PictureLaneInput::map`, a route of the clock graph), each piece of the map tiled on its own; the frame view takes
    the cursor through the route back. A capture fits the map to its packets' arrival (`MapFit`, CORE-28).
  - In the widget: the host hands a frame source per track (`Timeline::set_frames`); the list's layout finds the
    frames' clock and route (TL-23), the lane is tiled each frame it is drawn, so a picture decoded later shows on the
    next repaint; `GpuLanes` draws the pictures (`Body::Pictures`), the widget the stripes and the cursor's outline.
  - Where: `eventfull_view/src/frames/`, `eventfull_gpu/src/pictures/` (TL-108), `eventfull_timeline/src/widget/pictures.rs`.
  - Tested: `eventfull_view/tests/it/frames.rs`, `eventfull_gpu/tests/it/pictures.rs`; gallery pages Video and Media.
    Through a map: `eventfull_view/tests/it/frames_through.rs` (a 60000/1001 fps proxy beside a 1 kHz sensor, 80 ppm
    drift); `eventfull_packets/tests/it/host_map.rs` (a stored proxy, its map track fitted to arrivals, the store's
    route, a seek to frames by id). In the widget: `eventfull_timeline/tests/ui/media.rs`; drawn by `GpuLanes`:
    `eventfull_gpu/tests/it/pictures.rs`.
  - Open: thumbnails as results, jump to the source file, a gallery page of a mapped camera in the widget, 3D
    orientation, stack traces.
- 🚧 **TL-39 builtin-track-renderers**
  - Items without a decoder show fields by name, else text, else hex (`eventfull_view::decode`, TL-90); media packet and
    key items decode by default.
  - Where: `eventfull_view/src/decode/` (`media.rs`).
  - Open: stream bytes (USART), log lines with level and module, notes at a time. State tracks draw as bands (TL-46).
- 🚧 **TL-40 colour-by-event-type**
  - A lone item's colour category comes from its payload (`Decoder::category`, TL-90) or flags
    (`FlagTable::with_category`); errors propagate up through groups (CORE-4).
  - Where: `eventfull_view/src/events/merge.rs`.
  - Open: groups carry no category.
- 💡 **TL-41 hdr-charts**
  - HDR output for charts and FFTs.
- 🚧 **TL-42 aggregation-glyphs**
  - `eventfull_view::events` merges narrow store segments into cell-aligned group glyphs that a pan never changes;
    height by log count (`CountScale`); errors on top, labelled.
  - Where: `eventfull_view/src/events/` (`mod.rs`, `merge.rs`, `cells.rs`), `eventfull_timeline/src/events.rs`;
    CHANGELOG TL-42; CORE-54.
  - Tested: `eventfull_view/tests/it/events.rs` (`a_pan_never_changes_a_glyph_or_its_label`).
  - Open: holds; a double-click on a group to zoom to fit it.
- 🚧 **TL-43 label-fitting**
  - Event lanes draw the longest decoder label that fits (`Decoder::labels`), clear of edges and neighbours; error
    labels win; full text on hover.
  - Where: `eventfull_view/src/events/labels.rs`, `eventfull_view/src/decode/mod.rs`; CORE-59.
  - Open: one key cycling the canvas text: none, labels, labels and values.
- 🚧 **TL-44 instant-glyphs-and-holds**
  - An item drawn narrower than `INSTANT_BELOW_PX` is a fixed-size diamond (`INSTANT_HALF_PX`, `INSTANT_ERROR_HALF_PX`).
  - Where: `eventfull_view/src/events/mod.rs`, `eventfull_view/src/events/merge.rs`.
  - Open: hold bars for an unchanged value between two samples.
- 🚧 **TL-45 analog-drawing-rules**
  - `eventfull_view::series` draws pan-stable min-max columns with a mean, sample lines with dots, a linear or log
    `ValueScale`, `RangeRule` and `CursorValue`.
  - A lane with a unit writes its cursor value, linear ticks and range texts in one SI prefix from its range's larger
    bound (`LaneDigits`, over exact_units' `Field`): "700 mm/s", "0.12 mm". A range that goes to and fro over 1 000
    keeps its prefix, up from 1 200 and down under 0.8. A log axis prefixes each value. Ticks and ranges stay exact.
  - exact_units reads the unit's symbol, of the lane's kind where known (`DisplayUnit`), and chooses its prefix and
    writes the unit (`exact_units::format`): a prefix binds to the first factor and takes its power, 7.4e-4 m² is
    "740 mm²", 6.1e-5 m³ "61 cm³", 3e-6 m²/s "3 mm²/s", 0.01 N·m "10 mN·m"; "kg·m²" takes none.
  - A unit without prefixes (`takes_prefix`: degrees, `g` as standard gravity, %, levels, units already prefixed, those
    exact_units does not read and those it gives none) writes plain decimals from 0.001 to under a million, else a
    power of ten by thousands, as a lane without a unit: noise reads "−23.9e−9 °", never "n°".
  - Each lane's significant digits are a setting (`LaneDef::digits`, `Digits`): 3 unless set, the cursor readout one
    more; its menu steps them. Floats without a unit and decoded fields' floats round too; integers stay exact.
  - Where a lane counts them is a setting too (`LaneDef::digits_from`, `DigitsFrom`): over the range's span by
    default, so 1000.1 to 1000.3 reads "1000.100", or at the larger bound ("1000"); set from the lane menu.
  - Between two samples the cursor holds the last by default, one value in its digits (TRK-2).
  - A growing track's range follows its lane's `LaneDef::range`: `Widen` (the default) is the range around every sample
    so far, whenever the lane opened; `Fixed` keeps the range found at the open. A lane opened before any sample
    takes its first samples' range, as a lane opened on them finds it. `Bounds` holds the range given (`ValueBounds`,
    in the track's unit) from before the first sample on, drawn exactly, never fitted or widened. Lanes that share a
    range hold the first bounds one of them defines; the person's own autoscale still wins, and a wrapping angle keeps
    its turn.
  - Where: `eventfull_view/src/series/` (`mod.rs`, `scale.rs`, `lane_digits.rs`, `units.rs`, `range.rs`, `cursor.rs`), `src/decode/fields.rs`,
    `eventfull_timeline/src/series.rs`, `src/widget/lane_menu/numbers.rs`, `src/lane/reads/mod.rs` (`Readers::follow`); CHANGELOG
    TL-45; data CORE-50.
  - Tested: `eventfull_view/tests/it/series.rs` (`a_lanes_digits_set_what_its_cursor_writes`), `tests/it/layout.rs`
    (`lane_digits_read_across_their_version`, `lane_digits_from_and_readout_read_across_their_version`),
    `tests/it/series.rs` (`a_narrow_range_counts_its_digits_over_its_span`), `eventfull_gallery/tests/it/series.rs`; `eventfull_gpu` `autorange_*`;
    `series::lane_digits::tests` (`a_unit_without_prefixes_writes_plain_decimals`, `a_prefix_on_a_power_takes_the_power`,
    `a_round_number_on_a_power_takes_the_power`, `a_lane_in_a_power_picks_its_prefix_by_the_power`), `series::units::tests`,
    `decode::tests::fields_write_floats_to_the_lanes_digits`; `eventfull_timeline/tests/ui/widget.rs`
    `the_lane_menu_sets_the_digits_of_its_values`, `a_shared_range_holds_the_bounds_a_lane_on_it_defines`;
    `tests/ui/lane_range.rs` `a_lane_defined_at_bounds_shows_them_from_before_its_first_sample`; view `tests/it/series.rs`
    `a_range_at_given_bounds_holds_them_whatever_the_samples`, `given_bounds_are_drawn_exactly`,
    `a_track_opened_before_its_samples_fits_them_as_one_opened_on_them`, timeline `tests/ui/lane_range.rs`
    `a_lane_defined_fixed_keeps_its_range_as_its_samples_grow`.
  - Open: hover min, mean and max; RMS band; step interpolation; gap policy; reference lines; axis drag and wheel;
    the unit read from the track's exact_units type; scales shared by unit; stack and fit; normalised overlay;
    derivative.
- 🚧 **TL-46 state-track-rules**
  - A state track draws each state as a band from its start to the next state's, named inside where it fits; equal
    neighbours merge, and the last state runs to the run's end (a live run's newest tick). A state holds only within
    the stretch its run owns (TL-180). The colour comes from the
    decoder's category (TL-40), else from the value's bytes. States starting within one point make one mixed mark,
    so a frame reads a few items a point (`STATE_STEPS_PER_PX_MAX`).
  - A gap (CORE-136) ends the band before it and shows as a gap; its card says since when the value is unknown.
  - Where: `eventfull_view/src/events/states.rs`, `Glyph::State`; gallery page "States as bands".
  - Tested: view `tests/it/states.rs`, `icons.rs`; gpu `tests/it/state_gaps.rs`; timeline `tests/ui/widget.rs`, `hover.rs`.
  - Open: value-to-label and value-to-colour maps, thresholds to named states, a hold or timeout policy, pending
    states, hideable labels, a choice between bands and ticks per lane.
- ✅ **TL-180 state-within-run**
  - A state holds only within the stretch of ticks its run owns: a band ends at the next state or at its stretch's
    end, whichever is first. A gap between two runs shows no state band, and equal states on its two sides stay
    apart; the lane marks the gap not recording (TL-277).
    The last state of a run being written ends at its live edge (`Store::covered`). An icon or the cursor in a gap
    reads no state.
  - Where: `eventfull_view/src/events/layers.rs` (`EventLayers::held_to`), `events/states.rs`, `icons/lane.rs`
    (`read_state`).
  - Tested: view `tests/it/states.rs` `a_state_ends_with_the_run_that_wrote_it`, `tests/it/icons.rs`
    `a_state_icon_in_a_gap_between_runs_shows_nothing`; timeline `tests/ui/widget.rs`
    `a_state_track_of_two_runs_draws_nothing_in_the_gap`.
  - Open: a stretch of an older run that resumes after a newer layer shows nothing until its run's next state; the
    state its run held there is not read.
- ✅ **TL-277 not-recording-band**
  - Every lane marks the ticks no run of its track recorded with a quiet hatched band, named "not recording" where
    the word fits: before its first run, between two runs, and after its last stopped run, only inside the project
    (TL-311). While any run is written the last band goes up to the host's now (`Timeline::set_now`), else the frame's run
    end. A stretch without data thus reads apart from one where nothing
    recorded. The band reaches now as each frame paints, so a moving now lays nothing out again.
  - A layer that says where it ends was recorded up to there, however early its last item lies; one that does not, as
    after a crash, ends with its run. Values, folds (TL-50), the project's end (TL-311) and the jumps (TL-359) go by it too.
  - A run being written records on, except past the end of a bounded put on its track: a source stopped while its
    run goes on. A layer whose file is missing counts as recorded and keeps its hole's word. A track computed from
    others, a pinned run's lane and a lane on a clock with no map to the view's mark nothing. The band lies on the lane's background; the lane's glyphs and
    texts, the cursor and the live edge draw over it. Its word is drawn after them, at the band's top or else its
    foot, clear of the icon row and of the lane's texts, whole or not at all (TL-337). A band under one point is left out.
  - Where: `eventfull_view/src/unrecorded.rs` (`spans`, `marks`), `eventfull_timeline/src/lane/reads/mod.rs`
    (`Runs::held_to`, `Runs::recorded`), `widget/list/mod.rs` (`unrecorded`), `src/unrecorded.rs` (the painter),
    `widget/unrecorded.rs` (`set_now`, `unrecorded`).
  - Tested: view `tests/it/unrecorded.rs`; timeline `tests/ui/run_end.rs`
    (`the_gap_between_two_runs_is_marked_not_recording` with snapshot `not_recording`,
    `a_stopped_run_is_not_recording_up_to_the_projects_end`, `a_track_stopped_inside_a_live_run_is_not_recording_from_its_stop`,
    `a_live_run_is_never_marked_not_recording`, `a_live_track_without_a_put_is_never_marked_not_recording`,
    `a_moving_now_lays_nothing_out_again`, `quiet_lanes_were_recorded_until_the_stop`,
    `an_open_put_ends_where_its_run_does`); gallery `page_project_colours`, `page_distribution_of_a_field`.
- ✅ **TL-363 not-computed-band**
  - A lane computed over a span of its input alone (`Timeline::set_computed_over`) marks the rest of the project as
    TL-277 marks what was not recorded, with the word "not computed". A computed lane that names no span marks nothing.
  - The card there says which span the lane covers, in the host's words, and carries the host's entries flagged
    `LaneAction::on_empty` as buttons: one that cannot be used is disabled with its reason. The pointer can reach that
    card, which stays while the pointer is on it.
  - Where: `eventfull_view/src/{absence,unrecorded}.rs`, `no_data` (`NoDataCard::not_computed`);
    `eventfull_timeline/src/widget/{unrecorded,no_data,hover}.rs`.
  - Tested: view `tests/it/unrecorded.rs`; timeline `tests/ui/no_data.rs`
    `a_lane_over_a_span_is_not_computed_outside_it`; the gallery's Item tooltips page.
- ✅ **TL-337 one-word-per-absence**
  - `absence::Absence` names each reason a lane shows no data, one word a case: "not recording", "no events", "no data
    yet", and a hole's: "missing", "incomplete", "damaged", "pruned", "gap", "dropped". Marks, heads and lanes take it from there.
  - An events track armed without an event says "no events" in its head, with a cursor and without. One that holds
    events says nothing at a cursor between them; its chip keeps the value's room (`HeadChip::keeps_room`). Inside a
    not-recording band the band alone says it: no value labels, no dash, nothing in an events head.
  - The cursor's values are left out in rows thinner than a text; a band's name and an event's label never overlap.
  - Where: `eventfull_view/src/absence.rs`; `eventfull_timeline/src/unrecorded.rs` (`names`), `surface.rs` (`Beside`),
    `series.rs` (`cursor_value`), `widget/layers.rs` (`readout`).
  - Tested: timeline `tests/ui/absence.rs`; view `absence::tests`.
- 🚧 **TL-47 ruler-design**
  - `eventfull_view::ruler` lays out exact wall time and offsets on one ladder along a `TimeAxis`: styles A B C (S2),
    UTC dates, fades, size (S30).
  - Where: `eventfull_view/src/ruler/`, `eventfull_timeline/src/ruler/mod.rs`; CHANGELOG TL-47.
  - Tested: `eventfull_view/tests/it/ruler.rs`; `eventfull_timeline/tests/ui/ruler.rs` (`the_head_shows_the_full_time`);
    bench `ruler`.
  - Open: hover readout of the exact time; stacked rulers; zoom presets on keys (TL-139 gives a menu of widths).
- 💡 **TL-48 anchored-period-grid**
  - A grid with a user period and phase from a marker pair or event, with cycle numbers; with snapping (IX-6) it steps
    one bit at a time.
- 💡 **TL-49 cycle-ruler**
  - A lane under the ruler with one cell per cycle (control loop, CAN SYNC) and per-cycle duration bars against a target
    (TL-32, CORE-36).
- 🚧 **TL-50 gap-collapse**
  - `TimeAxis` folds idle stretches (`Spans`) into `FOLD_ALONG_PX` bands (`IdleMode::Folded`, S4) without jumps on a
    pan; the ruler marks folds and skip pills.
  - The widget finds where no track has data from the timeline's coverage, once per put, run or catalogue change;
    a gap a producer recorded is quiet too. A run being written reaches on past its newest item: its live edge never
    folds. A run put over a range stops at its end: a producer's rerun keeps the folds after it. A track no layer
    covers holds every tick, so nothing folds.
  - `ViewState` folds stretches of at least `ViewSettings::idle_min_s` (0.5 s); a click on a band opens it
    (`open_fold`), a skip pill moves the view past its stretch. The gear's popover switches folded and true time,
    sets the threshold and folds again what was opened.
  - Pan, zoom, the cursor and a scrub work at the scale of the time drawn (`ViewState::axis`, `pan_s`).
  - Where: `eventfull_view/src/axis.rs`, `state/mod.rs`, `eventfull_timeline/src/ruler/mod.rs` (`picks`),
    `widget/quiet.rs`, `widget/settings.rs`, `window/mod.rs` (`ruler_pick`); TL-26, TL-31.
  - Tested: `eventfull_view/tests/it/folds.rs`, `eventfull_timeline/tests/ui/folds.rs`.
  - Open: the list of bursts.
- 🚧 **TL-51 overview-content**
  - The strip (TL-21) shows the window's box, dragged and clicked; content comes from the host through
    `LaneContent::overview`.
  - Where: `eventfull_timeline/src/window/overview.rs`.
  - Tested: `eventfull_timeline/tests/ui/window.rs` `the_overview_box_pans_on_a_drag_and_zooms_on_a_drag_of_either_end`,
    `time_running_down_the_overview_box_drags_along_its_height`.
  - Open: no content drawn and no host fills it (density, envelope, flags, markers, hits, gaps); peak
    labels; hover card; layers.
- 💡 **TL-52 event-link-arrows**
  - Arrows between linked events (CORE-52) for the hovered or selected event; links followed by key; "show chain"
    highlights a causal chain; same data as TBL-1.
- 📋 **TL-53 colour-rules-and-modes**
  - Will switch a track's colour mode (kind, flags, duration, numeric field) with a legend, plus ordered user rules,
    first match wins (TL-40, CORE-24).
- 💡 **TL-54 semantic-zoom**
  - Zoomed out, a group shows rate, throughput or error ratio and marks "more here than drawn" (TL-42).
- 🚧 **TL-55 tooltip-rules**
  - Tooltips show as cards (`eventfull_timeline::card`, TL-144): on a head or a button after `TOOLTIP_DELAY`, 0.5 s
    (`theme::install_tooltip_delay`); on a lane at once, or after `Motion::card_rest` where a host sets it (TL-182).
  - The card's order as data: title with a key value, time, distance, a text or three fields, foot; eight lines at most.
    A decoder places its rows with `RowMut::key`, `main`, `outcome`, `in_title` and `text`.
  - The last item of the same kind (`Decoder::item_kind`) is the nearest before it that also shows before it. The look
    back ends after `LAST_OF_KIND_ITEMS_MAX` items or `LAST_OF_KIND_BYTES_MAX` bytes (`LaneDecoder::tooltip`).
  - `CardClock` words its times: the start in full, signed distances from the cursor and the last of the kind.
    `Row::decimal_mark` says where a number aligns.
  - Where: `eventfull_timeline/src/theme/mod.rs`, `eventfull_view/src/card/` (`QuickCard`), `decode/tooltip.rs`
    (`TooltipItem::quick`); TL-35, TL-14.
  - Its place is a pure function (`card_place.rs`; the lanes' card uses it, TL-182), turned with time down. On a lane:
    under it 4 px, 12 px beside the pointer's column, else over it, else in it. On a head: beside it. On a button: over it.
  - `eventfull_timeline::card::quick` draws it, 320 points wide at most. Its numbers align on their decimal mark and are
    never cut; a path is cut in its middle and a text wraps to four lines. A lone item's foot names what the card leaves out.
  - A dense group's card counts by kind, the most first, a kind with errors always. One kind has its rate and its gaps, or
    its strongest and weakest item (`Decoder::level`). The nearest item follows. Count, span and rate come from the
    stored summaries, the rest from the first `GROUP_ITEMS_MAX` items or `GROUP_BYTES_MAX` bytes: past them "at least".
    Where: `eventfull_view/src/decode/group.rs`, `card/group.rs`, `eventfull_timeline/src/group_card.rs`.
  - The torch: over a group wider than `Sizes::torch_px` (24 points, a host sets 8 to 200,
    `TORCH_RANGE_PX`), the card tells the items within that reach of the pointer,
    held to the group's ends: count, times, kinds, rate. A quiet line says the whole: "of 1 274 in 3 min 32 s". Its rows
    are the whole group's, in their order. Its numbers change at most every `Motion::card_update`. The lane lights the
    reach in every frame, the rest of the group a little dimmed. With nothing in reach it says how far the nearest item
    is. P pins the items shown.
    Where: `EventLane::torch`, `GroupCard::lit`, `Spotlight::torch`, `eventfull_timeline/src/widget/hovered.rs`.
  - Two things held against each other have a card: a value and the expected one with its limit, two runs, an item and its
    answer. The host knows what belongs together and gives it with `Timeline::set_pair_card`. A linked item's card lies
    off both lanes. Where: `eventfull_view/src/card/pair.rs` (`PairCard`), `eventfull_timeline/src/pair_card.rs`,
    `widget/pair.rs` (`PairOver`).
  - Things that are no lane have the same card (`Timeline::thing_popup`): a head's light, name, facts, chips and scale,
    groups and their strips, the cursor's flag, the playhead, the selection, the markers and the project's ends. It goes
    from thing to thing at once; a press, the wheel or a glide puts it away. Over one thing it changes at most every
    `Motion::card_update`. A scale's card has the ends of the row pointed at, named where there are several
    (`SeriesLane::scale_ends`, `row_name`).
    Where: `eventfull_timeline/src/widget/thing/`.
  - A button has `ve_theme::Tip`: its name, what it does, why it is off.
  - Tested: `eventfull_timeline/tests/ui/card.rs`, in both themes, `hover.rs`, `torch.rs`, `things.rs`, `status.rs`, `head_facts.rs`,
    `head_tools.rs`; `eventfull_view/tests/it/decode.rs`. The gallery's "Item tooltips" page shows every card.
  - Open: the source badge, the clock's head and the project rail keep egui's tooltips; the arrows between
    linked items (TL-52).
  - Design: `docs/design/mockups/tooltips/README.md`.
- 💡 **TL-56 timing-violations**
  - A period with tolerance, or a timeout, per kind marks late, early and missing events, counted in AX-10; the rule
    behind TL-33.
- 💡 **TL-57 hide-boring**
  - Fields and events a decoder marks as boring are hidden until they are wrong (CORE-59).
- 💡 **TL-58 alternate-axes**
  - Will switch the whole view between device time, host receive time and plain event order.
  - Open: needs CORE-58.
- 🚧 **TL-59 themes-and-accessibility**
  - `Theme` holds light and dark colour tokens, sizes and bundled fonts; `Theme::text_scaled` scales the text.
  - Where: `eventfull_timeline/src/theme/`.
  - Tested: `eventfull_timeline` `tests/ui/theme.rs`.
  - Lane palette with contrast and colour-vision checks: TL-161; axes in red, green, blue: TL-170.
  - Open: colour-blind and print palettes for the item categories.
- 🚧 **TL-60 smooth-feel**
  - Every jump of the window glides over some frames: a width picked, Fit all, a fit, go-to, a reveal, a focus. The
    span moves on a log scale, the middle on a line, eased at both ends. The timeline steps it each frame; a pan, a
    zoom or follow stops it. Wheel zoom and drag pan stay direct.
  - `Motion::glide` is its length, 0.3 s, set each frame as `ViewState::set_glide_length`; 0 jumps at once.
  - Where: `eventfull_view/src/glide.rs`, `ViewState::glide`; `Timeline::show` steps it.
  - Tested: `eventfull_view` `tests/it/window.rs`, `eventfull_timeline` `tests/ui/window.rs`.
  - Open: animate the wheel zoom, draw the last result stretched while computing, and give handles drag
    thresholds and hit zones.
- ✅ **TL-61 export-view-image**
  - Exports the timeline, the spectrum or the XY view as PNG or SVG, for a report or a bug.
  - Where: `crates/modules/eventfull_export_picture`.
  - The window that asks for size, look and file is the app's: Scopewright offers it in each of these views.
  - `Timeline::set_alone` shows one lane by itself, so a host draws a picture of that lane without lines for the others.
  - Tested: `eventfull_export_picture/tests/it/`, read back by a PNG and an SVG parser; `eventfull_timeline`
    `tests/ui/hidden.rs`.
- 💡 **TL-62 log-text-details**
  - Will add coloured saved searches, in-line match highlights, a severity filter and a log marker lane, two-way hover.
  - Open: details for TL-39 and TL-28.
- ✅ **TL-63 ui-gallery**
  - `eventfull_gallery`: native window of UI element pages (`PageEntry`, TL-115), theme, orientation, zoom and text
    switches, frame times.
  - Where: `crates/apps/eventfull_gallery/src/` (`gallery.rs`, `registry.rs`, `frames.rs`, `pages/`); `just scenarios`
    (SCN-2).
  - Tested: `pages/theme.rs` unit tests, `tests/it/pages.rs`, `tests/it/snapshots.rs`.
- ✅ **TL-64 ruler-level-flip**
  - The ruler's labelled level follows only scale and room, never window position (`label_level`,
    `RulerLayout::wall_level`).
  - Where: `eventfull_view/src/ruler/mod.rs`.
  - Tested: `eventfull_view` `tests/it/ruler.rs` `the_labelled_level_holds_while_panning`,
    `the_labelled_level_holds_anywhere_on_the_clock`.
- ✅ **TL-330 live-edge-holds-still**
  - While the window follows a live edge, the ruler's label step and the lane heads keep still from frame to frame.
  - The labelled level reads the window's length to six digits, so rounding to ticks moves it across no rung.
  - An event lane's head and chips count the items at the cursor while it stands, not under a playhead that moves.
  - An item's label shows once the live edge has passed its end: it appears once and stays.
  - Where: `eventfull_view/src/ruler/mod.rs` (`steady_span`), `EventLane::settle_labels`; `eventfull_timeline/src/widget/`
    (`list.rs` `lay_out_events`, `Content::cursor`).
  - Tested: `eventfull_view` `tests/it/ruler.rs` `a_round_window_following_an_edge_keeps_its_label_step`;
    `eventfull_timeline` `tests/ui/live_steady.rs`.
- ✅ **TL-332 far-offset-labels**
  - Far from the cursor the offset labels count from whole periods (1 ms, 1 s, ... that hold 100 steps); the head says
    that shared part once, "offset from cursor +8.750 s". Label and shared part add up to the exact offset.
  - A step's shared part changes once a period, never back; the labelled step holds past the first one.
  - The compact style writes offsets of minutes short, "+1:05", so every label of a row keeps its offset.
  - A selection's length keeps three decimals of a second up to an hour: "1 min 03.450 s".
  - The head's time ends in the unit of the wall labels' last digits where they hold no decimal point.
  - Where: `eventfull_view/src/ruler/offsets.rs`, `RulerLayout::{offset_shared, wall_unit}`; `eventfull_timeline/src/ruler.rs`
    (`offsets_line`, `head_time`).
  - Tested: `eventfull_view` `tests/it/ruler.rs` `offset_labels_differ_and_are_exact_at_any_distance`,
    `offset_labels_never_flip_back_while_panning`; `eventfull_timeline` `tests/ui/ruler.rs`
    `the_head_says_what_far_labels_leave_out`.
- 🐛 **TL-65 event-lane-cost**
  - An event lane's cold first frame misses its 2 ms budget between about 100 and 2000 items a point.
  - Where: store segments read; `Mark::flags_known`, `Mark::checked` in the event lane.
  - Bug: cold windows of 100 to 2000 items a point in `eventfull_benchmarks event-lane`; no `#[ignore]` test.
  - Open: TL-91 and TL-94 cover 4 items a point and up.
- ✅ **TL-66 gpu-lanes-measure**
  - `eventfull_benchmarks gpu-lanes` times series, event and dense lanes through `GpuLanes`: frame, uploads, render
    pass, GPU time.
  - Where: `eventfull_benchmarks/src/gpu_lanes/`; led to TL-95.
  - Tested: `gpu_lanes::tests::a_frame_draws_every_kind_of_lane`.
- ✅ **TL-67 value-map-parse-per-call**
  - `ValueMap::new` parses the axis bounds once (`ValueMap::bounds`), so `ValueMap::across` parses nothing per call.
  - Where: `eventfull_view/src/series/scale.rs`.
  - Tested: `series::scale::tests::across_parses_no_bounds`.
- ✅ **TL-68 debug-overlay**
  - Switchable overlay shows chunk lines, answering levels, damage and a readout strip from the store's explain
    (CORE-94); no own reads.
  - Where: `eventfull_view::overlay`, `eventfull_timeline::overlay`; `OverlaySettings` in `Layout::overlay`; gallery
    `pages/overlay.rs`.
  - Tested: `eventfull_view` `tests/it/overlay.rs`, `tests/it/commands.rs`; `eventfull_gpu` `tests/it/overlay.rs`;
    gallery `tests/it/overlay.rs`.
- ✅ **TL-69 self-perf-tracks**
  - `SelfPerf::attach` records eventfull's own frame, store, memory, ingest and hitch tracks in a run the app lends.
  - Where: `crates/store/eventfull_selfperf/src/` (`lib.rs`, `tracks.rs`, `host.rs`, `memory.rs`).
  - Tested: `eventfull_selfperf` `tests/it/record.rs`, gallery `tests/it/live.rs`; bench `selfperf`.
- ✅ **TL-70 point-columns-vanish**
  - An envelope column a point long always fills at least one pixel; ve_gpu's `Batch::columns` folds a pixel's columns.
  - Where: `eventfull_gpu/src/series.rs` (`envelope`); ve_gpu `batch/columns.rs` (`fold`).
  - Tested: snapshots `frame4_cursor_h_light`, `frame4_off_range_h_light`; ve_gpu
    `a_band_spans_the_mapped_values_in_whole_pixels`.
- ✅ **TL-72 cut-text-tooltips**
  - A text drawn shorter shows its full form on hover: painters give `Cut`s from `cut::fit`, `cut::show` tooltips them.
  - Where: `eventfull_timeline/src/cut.rs`, `ruler/mod.rs`, `events.rs`.
  - Tested: gallery `tests/it/cut.rs` `every_cut_text_on_the_rulers_shows_its_full_form`.
- ✅ **TL-73 dead-ruler-switch**
  - Only `ruler::show_head` and `show_head_follow` draw the A B C switch; `paint_head` draws none.
  - Tested: gallery `tests/it/cut.rs` `a_lane_page_switch_picks_the_ruler_style`.
- ✅ **TL-74 hatch-per-renderer**
  - `draw::hatch` covers whole pixels, anchored to the glyph (`hatch_anchor`), so GPU and CPU snapshots match.
  - Where: `eventfull_gpu/src/draw.rs`; ve_gpu `Batch::hatch`.
  - Tested: `draw::tests::a_hatch_anchor_moves_with_its_glyph`; event lane snapshots in `eventfull_gpu/tests/snapshots`.
- ✅ **TL-75 snapshots-per-host**
  - Snapshot tests render on a CPU rasteriser only (llvmpipe, else lavapipe), so they pass alike on every PC.
  - The last user of a harness's device waits for it when it drops, so no test process exits while the rasteriser compiles a shader.
  - Where: `crates/fixtures/eventfull_headless/src/lib.rs` (`cpu_harness`, `gpu_harness`); `.config/nextest.toml`.
- ✅ **TL-76 overlay-styles**
  - The debug overlay (TL-68) has styles facts, layout and memory (`OverlayStyle`): chunk, pyramid and held-bytes bands
    per lane.
  - Where: `eventfull_view/src/overlay/lane.rs` (`LaneBands`); `eventfull_timeline::overlay`; built from CORE-96's
    explain.
  - Tested: `eventfull_view` `tests/it/overlay_styles.rs`; `eventfull_gpu` `tests/it/overlay.rs`; gallery
    `the_styles_switch_and_the_bands_follow_pans_and_zooms`.
- ✅ **TL-77 ruler-head-cuts**
  - A ruler head cuts a text only when wider than its cell (`HeadPlan`); `ruler::head_need` its least length.
  - Where: `eventfull_timeline/src/ruler/mod.rs`; gallery `panel::HeadFit`.
  - Tested: gallery `tests/it/cut.rs` `no_ruler_head_cuts_a_text_that_fits`.
- ✅ **TL-78 dropped-stretch-lanes**
  - Event and series lanes mark what a memory run's bound dropped (CORE-98) as a hatched `DroppedMark`, "N dropped".
  - Where: `eventfull_view/src/dropped.rs`; `eventfull_gpu/src/events.rs`; `eventfull_timeline` `events::dropped_text`.
  - Tested: `eventfull_view` `tests/it/dropped.rs`, `eventfull_gpu` `tests/it/dropped.rs`.
- ✅ **TL-79 book-shots**
  - `eventfull_book_shots` renders the ww_tape book's data figures from eventfull's painters (`just book-shots`).
  - Where: `crates/apps/eventfull_book_shots/` (`shots/`, `rf.rs`).
  - Tested: `tests/it/shots.rs` (deterministic, size bound, matches committed shots).
  - Open: log and temp lanes (CORE-109, TL-39), log-axis autorange (TL-45), damage shot (TL-81).
- ✅ **TL-80 flags-unread-without-flags**
  - `Segment::Entries` of a track whose definition has no flags reports flags known (0), so it is not hatched.
  - Where: `eventfull_store/src/read/segments.rs`.
  - Tested: `eventfull_store` `tests/it/segments.rs` `entries_of_a_track_without_flags_have_them_known`.
- 📋 **TL-81 lost-data-in-lanes**
  - Event and series lanes will mark stretches whose chunks are lost or damaged.
  - Open: only the debug overlay (TL-68) shows them; the book's damage shot waits for this (TL-79).
- ✅ **TL-82 complex-series-lanes**
  - A series lane draws `ComplexI16` and `ComplexF32` as I and Q values per channel, in own lanes by default.
  - Where: `eventfull_view/src/series/read.rs` (`node_values`), `series/mod.rs`.
  - Tested: `eventfull_view` `tests/it/complex.rs`.
- ✅ **TL-83 band-column-moire**
  - An envelope band covers every pixel once at any scale: ve_gpu's `Batch::columns` folds columns into whole pixels.
  - Where: `eventfull_gpu/src/series.rs` (`envelope`); ve_gpu `batch/columns.rs` (`fold`).
  - Tested: ve_gpu `a_band_spans_the_mapped_values_in_whole_pixels`; snapshots `frame4_cursor_h_light_2x`,
    `frame4_series_v_dark_2x`.
- ✅ **TL-84 envelope-edge-lines**
  - An envelope's extremes are drawn as lines (`EDGE_PX`, `EDGE_ALPHA`), so a one-column burst shows as a spike.
  - Where: `eventfull_gpu/src/series.rs` (`envelope`, ve_gpu `ColumnStyle::edge`).
  - Tested: ve_gpu `edges_and_mean_follow_the_columns`; book shot `rf-minute`.
- 🚧 **TL-85 window-arrangement**
  - `arrange::arrange` places the window's parts for time across or down; `window::show` paints chrome; lanes via
    `LaneContent`.
  - Where: `eventfull_view::arrange`, `eventfull_timeline::window`; settings `Layout::arrangement`.
  - Tested: `eventfull_view` `tests/it/arrange.rs`; `eventfull_timeline` `tests/ui/window.rs`; `eventfull_gpu`
    `tests/it/window.rs`.
  - Open: readout item counts and selection; marker lane content; overview content (TL-51); inner group heads (TL-86).
- 📋 **TL-86 vertical-inner-group-heads**
  - With time down, an open group inside another will get a head of its own.
  - Where: `eventfull_view/src/arrange/place.rs`.
  - Open: comes with nested lanes and path groups (E8).
- ✅ **TL-87 lane-layout-allocs**
  - Warm lane layouts and store reads allocate nothing: shared `ChunkCache`, kept `Texts`, `layout_into` refilling kept
    lanes.
  - Where: `eventfull_store/src/live.rs`, `read/kept.rs`; `eventfull_view/src/texts.rs`, `series/`, `events/`.
  - Tested: `eventfull_view` `tests/it/event_allocs.rs`, `tests/it/series_allocs.rs`; benches `event-lane`,
    `series-lane`.
  - Open: memory runs copy a chunk's block per parse (`TODO(TL-87)` in `sources.rs`); egui is TL-88.
- 📋 **TL-89 summary-blocks-in-cache**
  - Decoded series summary blocks will share the store's `ChunkCache` budget.
  - Where: `SeriesBlocks` in `eventfull_store/src/read/series_summaries.rs`.
  - Open: kept per chain reader up to `SERIES_BLOCKS_KEPT` (32 MiB) each, outside the cache.
- ✅ **TL-90 decoders-by-item-type**
  - `Decoders` picks a lane's `Decoder` by `ItemType`; else fields by name (`ww_self`; which bundle: CORE-211), UTF-8 text
    or hex.
  - Every decoder writes floats to the lane's digits (`TrackDecoder::with_digits`, TL-45): `Decoder` calls take them,
    `decode::float` writes one; media sizes and the samples' CAN signals follow.
  - A `DecoderFactory` (`Decoders::register_per_run`) makes a decoder per run from the run's reader, for items that
    need other items of their run. A lane of several runs decodes each layer with its run's decoder (`LayerDecoders`);
    the widget makes them once per run and track, a warm frame reuses them.
  - Where: `eventfull_view/src/decode/` (`lane.rs`, `run.rs`, `fields.rs`, `fallback.rs`, `media.rs`);
    `eventfull_timeline/src/lane/reads/mod.rs` (`Readers::decoders`).
  - Tested: `eventfull_view` `tests/it/decode.rs`, `src/decode/tests.rs` (`registered_decoders_get_the_lanes_digits`);
    `eventfull_sample_decoders` `signals_follow_the_lanes_digits`, `callsites.rs` (two runs, the same ids named
    apart); `eventfull_timeline` `tests/ui/run_decoders.rs`.
- ✅ **TL-91 view-bin-cache**
  - `events::BinCache` keeps sparse tiles of exact event bins per level, so dense lanes draw from bins.
  - Where: `eventfull_view/src/events/bins.rs`, `events/labels.rs`; design `time-storage.md`; first build TL-94.
  - Tested: `eventfull_view` `tests/it/bins.rs` (against a naive model); bench `view-bins`.
- ✅ **TL-92 widget-on-store**
  - `widget::Timeline` draws a store in the window (TL-85), laying out lanes in the frame (TL-181).
  - Where: `eventfull_timeline/src/widget/` (`mod.rs`, `list.rs`, `reads.rs`, `glyphs.rs`).
  - Tested: `eventfull_timeline` `tests/ui/widget.rs`; bench `widget`.
- ✅ **TL-93 bundles-from-the-run**
  - A lane decodes by the bundle its run carries, so the host passes none: `Decoders::for_described_track` for a run's
    `Described`. The host's bundles serve a run that carries none, by hash, then by wire version (CORE-211).
  - A stream track that names no item type decodes too: its path finds the stream in the bundle, array indices stepped
    over. A bare value reads by the stream's name, "level 300"; a named type takes its registered decoder.
  - The track of an observed property is read the same way: its items are the property's values, "3.30 V".
  - The inspector's Type section, the query and a field (`eventfull_field::Field`) find the type by the path too.
  - A run's bundle is decoded once and shared by the `Decoders`' clones, told apart by its bytes, not its hash alone.
  - Where: `eventfull_field/src/stream.rs` (`stream_item`, `known_stream`); `eventfull_view/src/decode/mod.rs`,
    `run_bundles.rs`; `SavedType::of_items` in `inspect/type_tree/mod.rs`; `eventfull_timeline/src/lane/reads/mod.rs`; sample `eventfull_samples/src/streams.rs`.
  - Tested: `eventfull_view/src/decode/stream_tests.rs`; `eventfull_timeline/tests/ui/run_decoders.rs`
    (`a_recorded_streams_values_show_by_its_runs_bundle`, `the_values_of_a_recorded_property_show_with_their_unit`),
    `inspector.rs` (`the_type_of_a_property_is_told_by_its_path_on_both_tabs`).
  - Open: a filter, rate or histogram has no field for an item that is a number itself.
- ✅ **TL-94 bins-first-build**
  - `BinCache::set_budget` limits a first build; lanes with tiles pending draw store segments
    (`EventLane::bins_pending`).
  - Where: `eventfull_view/src/events/bins.rs`; `eventfull_timeline/src/widget/list/mod.rs`.
  - Tested: `a_budget_spreads_the_first_build_over_layouts`; `tests/ui/widget.rs`
    `a_small_bin_budget_builds_over_several_lists`.
- ✅ **TL-95 gpu-lane-bodies**
  - `eventfull_gpu::GpuLanes`, a `SurfaceProvider` on `ve_gpu::Batch`, draws lane bodies on wgpu; texts stay egui.
  - Where: `crates/ui/eventfull_gpu/src/` (`lib.rs`, `events.rs`, `series.rs`, `packets.rs`, `draw.rs`).
  - Tested: `eventfull_gpu` `tests/it/allocs.rs`; lane-body snapshots on llvmpipe.
- ✅ **TL-96 envelope-edges-hairline**
  - An envelope's edges are a stroke of `EDGE_PX` (1 point) at any scale, not a one-pixel hairline.
  - Where: `crates/ui/eventfull_gpu/src/series.rs`; vhrd_egui GPU-7.
  - Tested: snapshots `*_2x` and the book shots.
- ✅ **TL-97 overlay-lane-painting**
  - `Timeline` draws an overlay lane's layers (TRK-18) in one rect, with per-track chips (`Timeline::active_layer`).
  - Where: `eventfull_timeline/src/widget/layers.rs`.
  - Tested: `eventfull_timeline` `tests/ui/widget.rs`; `eventfull_gpu` `lib.rs`.
  - Open: layers pinned to another run (TRK-19).
- 🚧 **TL-98 series-first-list**
  - The widget's first list over a 10 h series at full zoom-out; 64 KiB summary blocks of level 0, kept definitions cut it.
  - The levels above have 2 KiB in a stream file too since CORE-272: a lane over a live run of 262,143 samples stopped at 1.6 of
    20 points. The price, 10 h of one `i32` channel at 48 kHz, closed: 82,731 summary blocks in the index, 28,282 before; a cold
    first look 122 ms, 50 before; a warm one 15 to 21 ms, 6 to 17 before.
  - Level 1 keeps 2 KiB, not 4. In the project file, whose level 0 has 16 KiB, a level 1 of 4 KiB stopped a lane of 20 points over
    32,769 samples at 12.5. In stream files no lane stopped shorter, of 1, 3 or 8 channels.
  - Cold first look at 10 h of `i32` at 48 kHz in a stream file: summary blocks in the index, bytes read, time (best of three to six):

    | Blocks                                   | 1 channel                | 8 channels                 |
    |------------------------------------------|--------------------------|----------------------------|
    | 64 KiB at every level                    | 28,285, 4.2 MB, 52 ms    | 225,243, 30.2 MB, 280 ms   |
    | 64 KiB at level 0, 2 KiB above (chosen)  | 82,731, 10.9 MB, 111 ms  | 661,106, 83.4 MB, 520 ms   |
    | the same with 4 KiB at level 1           | 56,364, 7.7 MB, 111 ms   | 450,195, 57.7 MB, 458 ms   |

  - Open: a block of 2 KiB holds 32 nodes of one `i32` channel and 4 of eight. A size in nodes would keep the entries of many
    channels near those of one.
  - `ChainReader::series_timeline` reads a head per grid: chunks inside a grid go on by their entries' marks
    (ww_tape `GridFollow`).
  - The one chunk check holds a series chunk's head to the grid the timeline took it on.
  - Where: `eventfull_store/src/write/mod.rs`, `parts.rs`, `read/mod.rs` (`series_read_to`), `read/check.rs`.
  - Tested: `tests/it/series_verdicts.rs` (`a_timeline_reads_a_head_per_grid_not_per_chunk`), `tests/it/grid_marks.rs`.
  - Since TL-181 the timeline is built in the frame that first shows the lane. With every head read, that took 2 ms at
    1 h and 0.2 to 3.4 s at 3 h and 10 h.
  - At 1 Mi index entries (bench `series-open`) a fresh reader's first look takes 0.41 s: open 195 ms, timeline 45 ms,
    summaries 172 ms, each growing with the entries.
  - The prefix open reads each closed piece's index page rows, not its series tracks' entries. A series track's
    `ChunkList` reads pages by item range (`first_chunk`, `last_chunk`, `chunks_in`) into a page cache per reader of
    at most `StoreOptions::index_pages_bytes_max` (4 MiB by default). Reads still build the whole list on first use.
  - Bench `series-open` at 64 Ki chunks: open 17.9 / 18.8 ms before, 1.6 to 2.1 ms after. The timeline builds the
    whole list, 3 ms before, 10 to 11 ms after; first look 32 ms before, 21 to 24 ms after.
  - Where: `eventfull_store/src/read/chunk_list.rs`. Tested: `tests/it/chunk_list.rs`.
  - The timeline takes each closed piece's stretch list (ww_tape `series_stretches`, read at open) whole: no entry
    or head read. Pieces without one (scanned, being written) and held chunks go chunk by chunk with `GridFollow`.
  - Bench `series-open` at 64 Ki chunks: timeline 9.1 / 14.8 ms before, 0.0 / 0.1 ms after.
  - Where: `eventfull_store/src/read/series_timeline.rs`. Tested: `tests/it/series_verdicts.rs`
    (`a_timeline_reads_a_head_per_grid_not_per_chunk`), `tests/it/series.rs`.
  - A series track's chunk directory is built over its pages: groups of pages whose items overlap, their counts,
    items, bytes and gaps kept, a group opened through the page cache when a lookup needs its chunks. Verdict cells
    are given by first item when a read checks a chunk; counts of a range come from the cells' segments.
  - Verify, strict and prefix summaries, salvage, residency, explain, byte counts and checkpoints' span checks read
    by range.
  - A group's counts, items, bytes, step and gaps come from its pages' rows (ww_tape 0.24 `KeptFacts`). Only a group
    whose rows state no facts, hold copies, end early or overlap, of held chunks or of a page found bad is read. A page
    found bad makes the next directory read its group; gap positions come from opening a group with gaps (explain).
  - Bench `series-open` at 1 Mi chunks: summaries 116 / 126 ms before (1 / 993 grids), 3.0 / 2.8 ms after; the first
    look allocates 426 k times, 1.4 GiB before, 17 k, 79 / 91 MiB after.
  - Where: `paged_dir.rs` (`group_facts`, `Facts::of_kept`). Tested: `tests/it/chunk_list.rs`
    (`a_summaries_read_reads_no_chunk_page_between_its_ends`), `paged_dir.rs` (`row_facts_are_those_of_the_chunks_listed`).
  - Where: `eventfull_store/src/read/paged_dir.rs`, `verdicts.rs` (`counts_in`). Tested: `tests/it/chunk_list.rs`
    (`a_paged_directory_reads_as_the_whole_list`).
  - Samples of a range read the pages holding its chunks (`chunks_in`), a chunk the timeline refused among them.
    Tested: `tests/it/chunk_list.rs` (`samples_of_a_range_read_their_pages_alone`).
  - A refresh keeps the lists paged: closed pieces found and a walked piece once finished are paged and appended,
    dropped pieces' pages go. The directory is made again from the groups of pages kept, unread, held chunks' full
    pages too while their list keeps its stamp (`Held::stamp`); a warm samples read reuses its lists.
  - Where: `eventfull_store/src/read/refresh.rs`, `chunk_list.rs`, `paged_dir.rs` (`DirKept`), `held.rs`. Tested:
    `tests/it/chunk_list.rs` (`a_refreshed_reader_keeps_its_list_paged`), `tests/it/memory.rs`, eventfull_view
    `tests/it/follow.rs`, eventfull_timeline `widget::a_warm_pan_s_layout_allocates_nothing`.
  - Summary blocks are listed per level on first ask from that level's own pages (ww_tape 0.23 lists, FMT-22), each
    piece's kept across a refresh: no chunk page is read for them, no summary page for chunks.
  - Where: `eventfull_store/src/read/chunk_list.rs` (`LevelPages`, `paged_summaries`). Tested: `tests/it/chunk_list.rs`.
  - Events tracks are paged too: the prefix open reads no events chunk entries, in a stream file or the project file.
    The project index files each owner's pages; a page several owners share goes to each, its entries taken by track
    number. The live log reads only the pages that may change it. Item tree reads take summary blocks by item range,
    a level unlisted; `event_tree_levels` reads no page.
  - Event reads search the chunk directory per group of index pages, one `PagedDir` with series: a group opens on
    first lookup and claims its chunks' verdict cells (an entry other than the one judged is `EntriesDiffer`); a page
    that doesn't read is damage where a read reaches it, and its chunks are found without it by a scan of the piece. The live writer's whole directory sits behind the same
    `EventDir`. Searches give the chunk found with its group; walks hold it; leaf nodes are kept apart. Cells given
    out of order fill segments of their own, so counts stay per segment. Relations go through page rows, `state_at`
    through the pages of the state track's puts (below).
  - Where: `eventfull_store/src/read/events/dir.rs`, `paged_dir.rs`, `event_nodes.rs`, `verdicts.rs`. Tested:
    `read/events/paged_tests.rs`, `tests/it/chunk_list.rs` (`an_events_bad_page_is_damage_where_a_read_reaches_it`,
    `warm_events_reads_allocate_nothing`), `verdicts.rs` (`counts_over_batches_claimed_out_of_order`).
  - An events directory keeps each group once opened for the reader's life; a lookup finds its group by division and
    takes no lock, verdicts from the group's own cells.
  - Benches, before to after: `event_reads` (10 M items, warm) bursty get 427 to 352 ns, count 1542 to 1575 ns,
    periodic count 1233 to 1268 ns (within noise), scan 0.74 to 0.70 ns/item; `store_open` closed 1 h 5.0 to 1.0 ms.
    Segments of 2000 points, warm, at 1, 100 and 500 items a point: bursty 29, 695, 285 to 41, 952, 498 µs; periodic
    124, 491, 287 to 172, 690, 524 µs. Each directory lookup costs about 5 ns more, about 12 of them a segment.
  - Warm count and segments are back to their speed before paging. A walk lends each chunk it finds instead of
    copying it. Count joins whole groups at once and sums verdict counts packed in one word per cell segment.
  - Bench `event_reads`, before paging to after, interleaved on one pinned core, best: bursty count 1256 to 1304 ns
    (median 1500 to 1340), periodic 1057 to 991 ns; segments at 1, 100 and 500 items a point bursty 33, 742, 339 to
    31, 669, 289 µs, periodic 128, 480, 331 to 108, 471, 278 µs.
  - Where: `read/events/mod.rs` (`each_chunk_span`, `count`), `paged_dir.rs` (`try_tally`), `verdicts.rs`
    (`Cells::counts`). Tested: `read/events/paged_tests.rs` (`a_tally_over_groups_adds_up_its_chunks_verdicts`),
    `verdicts.rs` (`counts_past_a_lane_hold_every_verdict`).
  - `state_at` reads no page of a chunk list: it reads the pages of the state track's puts that reach its tick
    (TL-194).
  - Where: `eventfull_store/src/read/mod.rs` (`state_at`, `state_order`). Tested: `tests/it/chunk_list.rs`
    (`a_state_at_reads_no_chunk_list_page`), `tests/it/memory.rs` (`the_records_of_dropped_pieces_go_with_them`).
  - Relation lookups read only the pages that may hold their answer: a value by item, the range relation's values by
    the page rows' ranges, the enclosing late item by ticks, through an interval index of the rows (`Rows`). A
    lookup by another relation lists the chunks whole once. Stretches between breaks are counted from the hits.
  - Where: `eventfull_store/src/read/relations.rs`, `chunk_list.rs` (`PageIndex`, `chunks_where`). Tested:
    `tests/it/chunk_list.rs` (`a_relation_lookup_reads_only_the_pages_that_can_hold_its_answer`), `relations.rs`.
  - A value's chunk found through the pages is remembered by the lookups once it is also the one found for its first
    item, so a warm value is a search of the chunks known (`chain_holding`, at most 64 Ki), allocating nothing.
  - Bench `relations` (10 M items): a fresh reader's lookups made in 6 µs (566 before, the whole list read); warm
    value 280 ns (334 before), children 1.9 µs (1.7 before; interleaved under load, 2.1 to 2.6 against 1.4 to 2.4).
    `store_open` the same: closed open_read 1.0 ms.
  - Whole lists kept: `sealed.rs` and `resume.rs` (a resume, once: the writer's path), `parts.rs` (a backfill part's
    walk by tick needs every chunk), `origin.rs` (searched by stretch, a key the page rows don't carry), `items`
    (its order check needs every chunk), `directory_kept` (each chunk's verdict cell for `items`, chunk reads and the
    timeline's merge). Event reads list none: `lost_tail` takes the last chunk from the paged directory's last group,
    leaf nodes come per group from the item tree (`event_nodes.rs`).
  - Benches `event_reads` (10 M items, warm) and `store_open` (1 h, 4 h) show no change past their run-to-run noise:
    bursty get 257 to 435 ns before, 322 to 795 ns after; closed open_read 1.0 ms both.
  - Where: `eventfull_store/src/read/chunk_list.rs` (`paged_entries`, `summary_refs_in`), `project_index/`,
    `refresh.rs` (`log_pages`). Tested: `tests/it/chunk_list.rs` (`an_events_open_reads_no_chunk_entries`),
    `tests/it/recover.rs`.
  - Cold first look (bench `series-open`, `events-open`; build-1, 7 Dec 2026): a cold cache is each project file
    fsynced, then its pages dropped with `posix_fadvise(DONTNEED)` before every fresh reader; dentry and inode caches
    stay warm. Medians of 5.
    - Series, 64 Ki chunks: open 1.4 ms warm, 7.0 cold; summaries 1.0 / 2.6; first look 2.4 / 9.6 ms.
    - Series, 1 Mi chunks (34 pieces): open 15.3 / 110 ms; timeline 0.0 / 0.1; summaries 2.6 / 11.0; first look 17.9
      warm (a little over a frame), 121 ms cold. The cold open dominates: about 3 ms a piece, the page rows read.
    - Events, 1 Mi chunks of 4 items: open 3.9 / 1.9 ms, `event_reads` 1.7 / 4.3, get 0.07 / 0.2, count of the whole
      track 0.8 / 0.9, segments of the whole track at about 1600 points 69 / 192 ms; first look 76 warm, 199 cold.
      The segments walk is far over a frame: the open and the single reads are not.
  - An open reads each definition once per chain (`read/known.rs`): a piece whose index names only definitions an
    earlier piece gave reads none of their blocks and checks none. A damaged copy of one shows in `verify_pieces`, not
    in the open's damage. Series, 1 Mi chunks: a cold open makes 510 reads, not 1455; open 3.6 to 6.5 ms warm, not
    14.5 to 16.0; cold 20 to 84 ms, not 93 to 100 (build-1's disk varies run to run). Tested:
    `tests/it/chunk_list.rs` (`an_open_reads_each_definition_once`), `tests/it/salvage.rs`.
  - ww_tape 0.27.0 (READ-12) opens a closed piece by its tail in 3 reads, not 7, and reads its head on first need.
    eventfull still reads every piece's head at open, 1 read a piece: linking the chain needs it (`kept_pieces` in
    `read/mod.rs`, for an open, the project index and a refresh).
  - Benches at 1 Mi chunks, ww_tape 0.26.1 to 0.27.0 (alma-1b, a VM, 7 Dec 2026), medians of 3 interleaved runs:
    - Series (34 pieces): cold open 510 to 338 reads; open 7.0 to 7.4 ms warm, 63 to 67 ms cold; first look 95 to
      96 ms cold. The times do not change beyond run to run noise.
    - Events: open 3.0 to 3.2 ms warm, 3.1 to 3.0 ms cold; first look 11.1 to 11.6 ms warm, 20.3 to 20.2 ms cold.
  - A cold open still reads per piece: the tail, the close, the first block's header, the head, the final index's
    head and page rows, the records page and the series stretches.
  - Lookups by ordinal in a paged directory answer from a group's facts where those say enough: a group without gaps
    holds every ordinal from its first to its end, a group of equal chunks gives a chunk's items by division. Zoomed
    out, the held ordinals and chunk counts at a segment block's ends so read no page; a leaf node over an ordinal
    rules out an item segment unopened. Groups open where a block cuts finer than a leaf block, or rows don't hold.
  - Bench `events-open` (gpd-omarchy, 8 Dec 2026, file on disk): whole-track segments 48 to 61 / 171 to 173 ms
    before, 3.1 to 4.8 / 3.6 to 4.2 ms after (warm / cold); first look 5.7 to 9.4 / 9.9 to 12.0 ms. Bench
    `event_reads` warm segments at 1, 100 and 500 items a point stay within noise, interleaved on one pinned core
    (medians, µs): bursty 33, 700, 298 to 34, 690, 309; periodic 113, 471, 278 to 113, 445, 291.
  - A leaf node over an ordinal rules out a chunk unit for the run of adjacent nodes from it (`covered_from`), as a
    chunk's range did: the warm cut asks no more often than before.
  - Where: `paged_dir.rs` (`next_held`, `prev_held`, `items_of`, `held_below`, `try_tally`), `read/events/dir.rs`
    (`chunks_over`), `segments.rs` (`unit_at`), `directory.rs` (`covered_from`). Tested: `read/events/facts_tests.rs`
    (`lookups_from_facts_answer_as_the_group_walk`: facts against a walk opening every group, bursty, periodic and
    spans with gaps, a damaged chunk, a lost stretch).
  - Not yet under 16 ms: the series cold first look at 1 Mi chunks (about 96 ms, 338 reads over 34 pieces). TL-98
    stays 🚧 until it is.
  - Open, possible next steps for the cold case, none chosen:
    - A chain-level summary of the pieces, so an open and the top summaries read one place, not every piece's head.
      A ww_tape format change; needs a plan first.
    - Each piece's open reads batched into one ranged read, pieces opened in parallel. No format change; likely 20
      to 30 ms cold.
    - The close states the head's prev and integrity, saving one read a piece.
- ✅ **TL-99 packet-rows**
  - With time down, events draw as packet rows (`packets::layout_into`, `Decoder::packet`); a selected row opens an
    inspector card.
  - Where: `eventfull_view/src/packets/`, `decode/packet.rs`; `eventfull_gpu/src/packets.rs`.
  - Tested: `eventfull_view` `tests/it/packets.rs`, `eventfull_gpu` `tests/it/packets.rs`, `eventfull_timeline`
    `tests/ui/widget.rs`; bench `widget`.
  - Open: no focus veil on packet lanes; time-stretched inspector is TL-100.
- 📋 **TL-100 time-stretched-inspector**
  - S9's alternative card: the time axis stretched open under the selected packet row (TL-99).
- ✅ **TL-101 media-contracts**
  - no_std decoder contracts: `eventfull_picture` (`Picture`, `FrameIndex`, `VideoRead`) and `eventfull_sound` (`Sound`,
    `SoundRead`).
  - Where: `crates/model/eventfull_picture/src/`, `crates/model/eventfull_sound/src/`.
  - Tested: `eventfull_picture` `tests/it/`, `eventfull_sound` `tests/it/`, `eventfull_gpu` `tests/it/pictures.rs`.
- ✅ **TL-102 ffmpeg-reader**
  - `eventfull_ffmpeg`: `VideoReader` and `SoundReader` implement the media contracts over FFmpeg, with VA-API or CUDA
    decode.
  - Where: `crates/media/eventfull_ffmpeg/src/` (`source.rs`, `video/`, `sound/`, `hw.rs`).
  - Tested: `eventfull_ffmpeg` `tests/it/` (`read.rs`, `wav.rs`, `contracts.rs`); bench `media-read`.
  - Open: Windows decode (TL-103).
- ✅ **TL-189 grid-frames**
  - `VideoReader::set_frames(FrameSet::Grid { rate, references_only })` gives only the frames on a rate's slots, each
    on screen to the next slot. With `references_only` the decoder skips the frames no other refers to: a 12 fps
    stream with a reference frame every sixth frame reads as 2 fps for the cost of its reference frames.
  - Where: `crates/media/eventfull_ffmpeg/src/video/mod.rs` (`FrameSet`), `video/frames.rs`.
  - Tested: `eventfull_ffmpeg` `tests/it/grid.rs`.
- 📋 **TL-103 windows-decode**
  - Will add D3D11VA hardware decode on Windows, a cross-build check and a Windows run.
  - Where: `eventfull_ffmpeg/src/hw.rs` (`TODO(TL-103)`); decoders plan piece 9.
  - Open: `HwDecode::D3d11va` opens no device.
- 🚧 **TL-104 media-player**
  - `eventfull_player`: plays any `VideoRead` and `SoundRead` on reader threads, clocked by the sound heard; seek,
    scrub, J/K/L; sound at every forward speed (TL-154).
  - Where: `crates/media/eventfull_player/src/` (`player/mod.rs`, `readers.rs`, `audio.rs`, `frames.rs`).
  - `Player::drive` takes in the view's linked context first: a cursor put in another view while playing is a seek.
  - `Player::renew_sound` opens the sound's source anew while it plays, for a host whose mix changed or whose take begins.
    The old sound plays on until the new one is ready and crosses over in `PlayerSettings::renew_fade`; the playhead goes on.
  - A new sound later than what the feed holds leaves silence with the playhead going on (`RenewalState::Late`).
  - Renewal: `src/renew.rs`, `audio.rs`, `readers.rs`; its tests `src/renew.rs`, `tests/it/renew.rs`. Missing: the first
    compile and test run.
  - Tested: `eventfull_player` `tests/it/` (`play.rs`, `synth.rs`, `fast.rs`; sound only and live runs `live.rs`, TL-177).
    Clicks while playing: `eventfull_gallery` `media.rs`, `eventfull_timeline` `tests/ui/transport.rs`.
  - Open: reverse and fast play measured on a real recording.
- ✅ **TL-105 ffmpeg-write**
  - `eventfull_ffmpeg::Pump` reads a file once into `PacketSink`s and `FrameSink`s: remux, encoders, JPEG, raw video and
    sound, `FilterGraph` filters.
  - Where: `eventfull_ffmpeg/src/` (`pump/`, `sinks/`, `filter.rs`).
  - Tested: `eventfull_ffmpeg/tests/it/write.rs`.
- 🚧 **TL-106 audio-out**
  - `eventfull_audio_out::CpalOut` implements the player's `AudioOut` on cpal; device faults are `AudioFault`s.
  - Where: `eventfull_audio_out/src/device.rs`, `src/position.rs`.
  - Tested: `eventfull_audio_out/src/position.rs` unit tests; `tests/it/device.rs`
    `the_synth_tone_plays_on_the_default_device_as_the_clock`.
  - Open: a run on Windows and on a Mac. What a host adds for `alsa-sys` (spl `no-sys-crates`, ALSA's headers):
    `eventfull_audio_out/README.md`.
- 🚧 **TL-107 gallery-media-page**
  - The gallery's Media page plays a file with sound through `eventfull_ffmpeg`, `eventfull_player` and `CpalOut`.
  - Play moves the playhead from the press on the wall clock and joins the sound heard (TL-190); the frame shown is the
    playhead's. `MediaPage::with_wall` puts the player on a test's clock.
  - Where: `eventfull_gallery/src/pages/media.rs`.
  - Tested: `eventfull_gallery/tests/it/media.rs`
    `the_playhead_moves_from_the_press_and_joins_the_sound_the_player_hears`,
    `a_click_on_the_media_lane_seeks_and_the_frame_follows`; ignored `plays_a_long_recording_on_this_pcs_device`.
  - Open: frame view and thumbnails checked by eye; no TL-109 index for variable-rate files; no lanes of its tracks.
- ✅ **TL-108 still-images**
  - `eventfull_image` decodes PNG and JPEG in pure Rust (`decode_picture`, `Stills`) and encodes JPEG; `GpuPictures`
    draws stills.
  - Where: `eventfull_image/src/`; `eventfull_gpu/src/pictures/`.
  - Tested: `eventfull_image/tests/it/`; `eventfull_gpu/tests/it/pictures.rs`.
- ✅ **TL-109 frame-index**
  - `eventfull_ffmpeg::FrameScan` builds a video's `FrameIndex` from its packets without decoding, also as it grows.
  - Where: `eventfull_ffmpeg/src/index.rs`, `eventfull_picture/src/index.rs`.
  - Tested: `eventfull_ffmpeg/tests/it/index.rs`; `eventfull_player/tests/it/synth.rs`; bench `frame-index`.
  - Open: the index as a store track; the Media page scanning its files (TL-107).
- ✅ **TL-380 media-marks**
  - `eventfull_player` and `eventfull_ffmpeg` mark their work with `logweaver_marks`; off until a filter selects them.
  - Spans: `player.decode.picture` (per source call; `frames` 0 at the end), `player.decode.sound` (`samples`),
    `player.decode.thumb` (`frames`), `player.seek` (async, from the seek to its first frame; dropped when replaced),
    `ffmpeg.seek`, `ffmpeg.index.scan` (`frames` added a step).
  - Gauges: `player.queue.pictures`, `player.queue.sound` (samples), `player.queue.thumbs`.
  - Decode spans are at level `debug`, the rest at `info`. TL-382 shows them live.
  - Where: `eventfull_player/src/` (`readers.rs`, `shared.rs`, `player/mod.rs`), `eventfull_ffmpeg/src/` (`source.rs`,
    `index.rs`).
  - Tested: `eventfull_player` `tests/it/marks.rs`.
- 🚧 **TL-381 ui-marks**
  - The timeline, its GPU bodies and the gallery mark their frames with `logweaver_marks`; off until a filter selects them.
  - Instants, at `info`: `timeline.input` (an event's kind alone, never what was typed), `timeline.repaint` (egui's cause:
    file, line, reason; where the host calls `marks::repaint_causes`, as the gallery does).
  - Spans at `info`: `timeline.frame`, `timeline.list.layout`, `timeline.runs.open`, `timeline.xy.frame`,
    `timeline.histogram.frame`, `timeline.small.frame`, `gallery.frame`, `gallery.page`.
  - Spans at `debug`: `timeline.lane.layout` (index, track), `timeline.lane.range`, `timeline.bins.build`,
    `timeline.lane.bins` (on the pool's threads, caused by the build), `timeline.ruler.layout`, `timeline.lane.paint`,
    `timeline.lane.texts`, `timeline.paint.*` (window, lanes, marks, heads, ruler, overview, cards), `gpu.lane.fill`,
    `gpu.beam.fill`, `gpu.prepare.*` (pictures, beams, glass).
  - A warm frame allocates no more with marks on. `repaint_causes` alone does: egui gives its causes as a new list.
  - Where: `eventfull_timeline/src/marks.rs`, `widget/`, `window/`, `surface.rs`; `eventfull_gpu/src/`; `eventfull_gallery/src/gallery.rs`.
  - Tested: `eventfull_timeline` `tests/ui/marks.rs`; `eventfull_gpu` `tests/it/allocs.rs`; gallery `tests/it/marks.rs`.
  - Open, in vhrd_egui: the prepare of ve_gpu's lane batch, and GPU times by timestamp queries outside its headless harness.
  - Open, in eframe's run loop: the egui pass, tessellation, submit and present.
- 🚧 **TL-382 trace-panel**
  - `TracePanel` is a timeline over a run of the app's own trace, as logweaver's writer makes one, beside the app's data.
    It follows the newest 10 s until a pan; a zoom keeps following. Times count from the trace's start.
  - Lanes stand by thread and nesting depth in the groups Frames, Input, Store, Workers and System; an empty group is not
    shown. Input marks lie on the frame thread's lanes, where egui hands input over; Input takes threads named `input…`.
  - It leaves no marks: `TimelineOptions::untraced` keeps a timeline and its pool work out of the trace.
  - `eventfull_timeline` does not depend on the writer. The gallery's Trace switch does, behind its feature `trace`, off by
    default (`just scenarios` has it); without the feature the switch is disabled and says why.
  - The trace is a run in memory, bound by the store: `Settings::trace_bound_mib`, 64 MiB by default, drops the oldest pieces.
    logweaver's ring (its CAP-11) is not built. The panel's line says what is held and how many marks are lost.
  - While it is on the window repaints about 4 times a second, also when idle: the trace is sealed every 250 ms.
  - Cargo.lock holds one copy of each eventfull, logweaver and ww_tape crate, by the workspace's `[patch]`.
  - Where: `eventfull_timeline/src/trace_panel.rs`, `src/widget/mod.rs`; `eventfull_gallery/src/trace/`.
  - Tested: `eventfull_timeline` `tests/ui/trace_panel.rs`; gallery `tests/it/trace.rs` (`just trace`), `tests/it/lock.rs`.
  - The store's marks (CORE-32) lie on the lanes of the thread that did the work: the frame's own, or the store's threads in
    the group Store. The trace's own store has its marks off.
  - Open, in the event lanes' labels: a span's name stands at its start, so a long span whose start is out of view shows none;
    with a mark less than a pixel beside it, it says a count.
- ✅ **TL-110 vaapi-decode-probe**
  - `devices()` offers a GPU decoder only if it decodes from a later keyframe; an early failure falls back (`Fallback`).
  - Where: `eventfull_ffmpeg/src/video/probe.rs`, `src/video/mod.rs`, `src/pump/mod.rs`.
  - Tested: `eventfull_ffmpeg/tests/it/read.rs`, `tests/it/write.rs`.
- ✅ **TL-111 ffmpeg-render**
  - `Pump::run_ranges` renders ranges back to back on one clock; `SoundGraph`, `SoundEdit` and `Mux` finish the clip.
  - Where: `eventfull_ffmpeg/src/pump/mod.rs`, `src/filter.rs`, `src/sinks/` (`filtered.rs`, `edit.rs`, `mux.rs`).
  - Tested: `eventfull_ffmpeg/tests/it/render.rs`.
  - Open: hardware encode through VA-API.
- 📋 **TL-112 user-items-other-clocks**
  - The timeline will draw and edit user items anchored on a clock other than the view's reference clock.
  - Where: `eventfull_timeline/src/widget/edit.rs` `place_on`.
  - Open: the lanes' clock maps applied to user items.
- ✅ **TL-113 ffmpeg-threads**
  - `VideoOptions::threads` (`DecodeThreads`) sets CPU decode threads; `Threaded` runs a frame sink on its own thread,
    no copy.
  - Where: `eventfull_ffmpeg/src/video/mod.rs`, `src/sinks/threaded.rs`, `src/share.rs`.
  - Tested: `eventfull_ffmpeg/tests/it/write.rs`; bench `media-read`.
- ✅ **TL-114 ffmpeg-codec-name**
  - `VideoReader::codec` names the stream's codec as FFmpeg does (`h264`, `hevc`, `av1`).
  - Where: `eventfull_ffmpeg/src/video/mod.rs`.
  - Tested: `eventfull_ffmpeg/tests/it/read.rs`.
- ✅ **TL-115 gallery-stories**
  - Each gallery page shows one element variant under a `Story`, in a nested list (`PageEntry::order`).
  - Where: `eventfull_gallery/src/gallery.rs`, `src/registry.rs`, `src/pages/`.
  - Tested: `eventfull_gallery/tests/it/pages.rs` `every_page_tells_its_story`; `tests/it/snapshots.rs`.
- 🐛 **TL-116 fixed-card-line-pitch**
  - The packet card's field and hex lines sit a fixed 17 and 18 points apart; the theme's label size should set them.
  - Where: `eventfull_view/src/packets/card.rs` (`FIELD_LINE_PX`, `HEX_LINE_PX`).
  - Bug: at the gallery's 1.3x and 1.5x text the card's lines overlap. No ignored test yet.
- ✅ **TL-117 comb-pans-as-one**
  - A sub-pixel pan moves the ruler's comb as one on the device pixel grid (`TimeAxis::pan_anchor`, `PixelGrid`).
  - Where: `eventfull_view/src/axis.rs`, `eventfull_timeline/src/frame.rs`.
  - Tested: `eventfull_timeline/tests/ui/ruler.rs` `a_sub_pixel_pan_moves_the_comb_as_one`,
    `ticks_are_whole_pixels_at_every_zoom`.
- ✅ **TL-118 one-sound-clock-record**
  - The player's clock on a sound device is the sound heard (`AudioOut::heard`, `Heard`), per feed generation.
  - Where: `eventfull_player/src/audio.rs`, `src/player/mod.rs`.
  - Tested: `eventfull_player/tests/it/play.rs` `a_device_clock_that_steps_back_or_stalls_holds_the_playhead`;
    `eventfull_audio_out/src/position.rs`.
- ✅ **TL-119 window-pointer-input**
  - The window's wheel, drags and clicks work as in a video editor, one table for both orientations (`arrange::wheel`).
  - Where: `eventfull_view/src/arrange/mod.rs`, `eventfull_timeline/src/window/`.
  - Tested: `eventfull_timeline/tests/ui/window.rs`; `eventfull_view/tests/it/arrange.rs`.
  - A plain drag on the lanes selects (IX-2) or scrubs, as `Timeline::set_lane_drag` sets; Ctrl does the other.
- ✅ **TL-120 packets-out**
  - `Pump::open_source` demuxes a file, pipe or segments into `SourcePacket`s with `StreamParams`; `Pump::run_from`
    reads spans.
  - Where: `eventfull_ffmpeg/src/pump/` (`packets.rs`, `from.rs`), `src/feed.rs`, `src/params.rs`.
  - Tested: `eventfull_ffmpeg/tests/it/packets.rs`, `tests/it/outs.rs`, `tests/it/from.rs`.
- ✅ **TL-121 packet-source**
  - A `PacketSource` feeds `Pump` and the readers a caller's packets; `PacketBytes` passes bytes uncopied.
  - A parameter change inside a `Pump::run_from` preroll reopens the decoders at its place (`src/pump/from.rs`).
  - Where: `eventfull_ffmpeg/src/packet_source.rs`, `src/held.rs`, `src/params_in.rs`, `src/memory.rs`.
  - Tested: `eventfull_ffmpeg/tests/it/held.rs`, `src/held.rs` unit tests; `eventfull_player/tests/it/synth.rs`; on VA-API
    `live_stream.rs` (TL-384).
- ✅ **TL-372 broken-packet-skipped**
  - A packet its decoder refuses as invalid data is skipped and the read goes on: the pump over a file, ranges or a
    span, `VideoReader` and `SoundReader`. A capture stopped inside a frame leaves such a packet. Other errors still
    end the read.
  - `FrameSink::skipped` and the readers' `on_skipped` tell each `SkippedPacket`: its stream, its span (none without a
    presentation time) and the cause. `Threaded`, `Filtered` and `SoundEdit` pass it on. `Pumped::skipped` counts them
    per kind, also those a read over ranges tells no sink of.
  - A read from a file's start to its end of which a stream decodes nothing is an error. A span of which nothing
    decodes is not: it may hold only the broken packet.
  - A device's refusal within its first packets still gives it up for the fallback, which decides.
  - Where: `eventfull_ffmpeg/src/skip.rs` (`Sent`: which packet a decoder on frame threads refused), `src/pump/`,
    `src/sound/`, `src/video/`.
  - Tested: `eventfull_ffmpeg/tests/it/broken.rs`.
- 🐛 **TL-122 player-before-first-frame**
  - `Player::on_screen` shows no frame at tick 0 of an MPEG-TS file whose sound starts before its first picture.
  - Where: `eventfull_player/src/player/mod.rs`.
  - Bug: a `.ts` recording whose sound leads by 21 ms, seen in `eventfull_player/tests/it/synth.rs`. No ignored test.
- ✅ **TL-123 mux-from-packets**
  - `PacketMux` writes a container from `StreamParams` and held packets, by reference; `PacketMux::copy` copies a span.
  - Where: `eventfull_ffmpeg/src/sinks/packet_mux.rs`, `src/sinks/remux.rs`.
  - Tested: `eventfull_ffmpeg/tests/it/mux.rs`.
- ✅ **TL-124 packet-track**
  - `eventfull_packets` keeps a stream's packets on tape (`PacketWriter`, `PacketReader`, `Keys`, `Recovered`) over
    `eventfull_core`'s stream parameters. It links no FFmpeg and builds for wasm32.
  - `eventfull_packets_ffmpeg` joins it to FFmpeg: `PacketTape` and `EncodedTape` write a pump's and an encoder's packets,
    `TapePackets` gives a decoder the tracks as a `PacketSource`, each packet a slice of the mapped file.
  - `TrackFile` maps the stream file; on wasm32, and by `TrackFile::open_read`, it reads whole chunks instead.
  - Projects written before the split read the same: a project of 0.133.0 is kept in `tests/fixtures/written_0_133/`.
  - Open: a page does not decode packet tracks; no `VideoRead` without FFmpeg.
  - Where: `eventfull_packets/src/`; `eventfull_packets_ffmpeg/src/`; `eventfull_ffmpeg/src/packets.rs`;
    `eventfull_core/src/media.rs`; `eventfull_view/src/decode/media.rs`.
  - Tested: `eventfull_packets/tests/it/`, `eventfull_packets_ffmpeg/tests/it/` (`older.rs` in both);
    `eventfull_view/tests/it/media.rs`.
- ✅ **TL-125 packet-frame-index**
  - `TapeFrames` reads a packet track's `FrameIndex` on demand from its keys, which carry ordinals (`Key::ordinal`).
  - The keys are read chunk by chunk: the opening reads the last ones, a frame those about it, the reader thread the rest.
    The numbers of keys (`poll_keys_len`, `poll_key`, `poll_key_at`) are pending until every key before them is read.
  - Cost over a network, 2 h of keys in 186 blocks of 256 KiB: a frame reads 2 blocks at most, not 181.
  - Exact ranges in ww_tape_remote, computed for 2,859 chunks of keys, 631 kB, in a 977 MB file: 0.6 MB in place of
    680 MB. With 8 requests in flight they take 358 round trips: 1.8 s at 5 ms, 7.2 s at 20 ms, against 24.7 s measured.
    A picture needs a few blocks, about 10 ms each, so only the numbers of keys of a run not gathered would gain.
  - Where: `eventfull_packets/src/frames/`, `src/key_tape.rs`, `src/place.rs`.
  - Tested: `eventfull_packets/tests/it/partial.rs`, `frames.rs`, `remote.rs`, `place.rs` unit tests;
    `eventfull_packets_ffmpeg/tests/it/frames.rs`; bench `packet-index`.
- ✅ **TL-126 synth-closed-gop**
  - The synthetic recording closes every GOP by default (`synth::WriteOptions::closed_gop`), so keyframes are IDRs.
  - Where: `eventfull_ffmpeg/src/video/probe.rs`, `src/synth.rs`.
  - Tested: `eventfull_ffmpeg/tests/it/packets.rs` `closed_gop_keeps_an_idr_at_every_keyframe_of_an_mp4_file`;
    `eventfull_packets_ffmpeg/tests/it/round_trip.rs`.
- ✅ **TL-127 tape-seek-cost**
  - `TapePackets` reads the chunks of keys about a seek's tick, keeps them, and looks at the store again only on a change.
  - Where: `eventfull_packets/src/reader.rs`, `src/key_tape.rs`.
  - Tested: `eventfull_packets/tests/it/remote.rs`, `eventfull_packets_ffmpeg/tests/it/follow.rs`; bench `packet-seek`.
- ✅ **TL-128 series-look**
  - A host's `SeriesLook` (`Decoders::set_series_looks`) names a series track's channels, unit, sharing and value scale.
  - Where: `eventfull_view/src/series/mod.rs`, `src/decode/mod.rs`.
  - Tested: `eventfull_view/tests/it/series.rs` `channel_names_name_lanes_and_cursor_values`.
- ✅ **TL-129 player-fast-video**
  - Above 2x the player shows every frame of a `FastVideo` proxy, on its own reader thread
    (`PlayerSettings::fast_above`).
  - Where: `eventfull_player/src/player/mod.rs`, `src/readers.rs`, `src/shared.rs`.
  - Tested: `eventfull_player/tests/it/fast.rs`.
- 🚧 **TL-130 picture-lane-keys**
  - `PictureLane` never reads on the UI thread: `FrameIndex`'s `poll_` calls answer from memory; it tiles by keys.
    While the index still numbers its keys, it tiles by frames zoomed in, and waits zoomed out.
  - Where: `eventfull_picture/src/index.rs`, `eventfull_packets/src/frames/`, `eventfull_view/src/frames/`.
  - Tested: `eventfull_view/tests/it/frames.rs`; `eventfull_packets/tests/it/frames.rs`; bench `picture-lane`.
  - Open: a window on a long broadcast being written, played without stalls and under 1 GB.
- ✅ **TL-131 series-hover**
  - A series lane's tooltip gives the pointer's time and each channel's value (`SeriesLane::hover`,
    `Timeline::pointed_values`).
  - Where: `eventfull_view/src/series/mod.rs`, `eventfull_timeline/src/widget/mod.rs`.
  - Tested: `eventfull_view/tests/it/series.rs`; `eventfull_timeline/tests/ui/widget.rs`
    `hovering_a_series_shows_each_channel_s_value`.
- 🚧 **TL-132 zoom-cost**
  - A zoom step on a 4.4 h broadcast shows its picture lane in about 0.1 s (`VideoRead::keyframe_at`, `frames_at`).
  - Where: `eventfull_view/src/frames/lane.rs`, `eventfull_picture/src/read.rs`, `eventfull_player/src/readers.rs`.
  - Tested: `eventfull_view/tests/it/frames.rs` `tiles_whose_frame_step_reaches_a_key_stand_for_keys`;
    `eventfull_ffmpeg/tests/it/read.rs`; `eventfull_timeline/tests/ui/widget.rs` `the_list_drawn_times_each_lane`.
  - Open: a packet lane of the whole broadcast takes 7 s to bin; single-frame tiles under 10 s take 0.7 s.
- ✅ **TL-133 event-layers**
  - An events lane draws every current layer of its track (`EventLayers`, `layout_layers_into`).
  - A layer cut inside a leaf block draws only its own items zoomed out: the store's whole blocks at its ends are
    summed again for the items inside (`held_to_part`). A live run's layer is cut at the frame's edge.
  - Where: `eventfull_view/src/events/layers.rs`, `events/mod.rs`, `eventfull_timeline/src/widget/layers.rs`.
  - Tested: `eventfull_view/tests/it/event_layers.rs`; `eventfull_timeline/tests/ui/widget.rs`
    `a_track_of_chunk_runs_draws_every_runs_items`; `tests/ui/live.rs`
    `a_zoomed_out_run_growing_between_frames_draws_its_items_to_the_edge`.
- ✅ **TL-134 lane-notes**
  - Hovering a lane's name shows the host's note (`Timeline::set_lane_notes`, `LaneNotes`). The card opens at the
    pointer, as those of view and group heads do, never under a tall head.
  - Where: `eventfull_timeline/src/widget/heads.rs`.
  - Tested: `eventfull_timeline/tests/ui/widget.rs` `a_lane_s_name_shows_the_host_s_note`,
    `tests/ui/head_tools.rs` `a_heads_tooltip_opens_at_the_pointer_for_every_head`.
- ✅ **TL-176 lane-host-entries**
  - A host puts its own entries in a lane's menu, above the lane's own settings (`Timeline::set_lane_actions`, `LaneActions`): commands on
    the lane's track, each a `LaneAction` with its label, what it does on hover, and why it is off. An expected lane's
    menu carries them before its track has data.
  - A choice closes the menu and `TimelineResponse::lane_action` reports the track and the entry's id; an entry that is
    off shows disabled, saying why, and reports nothing.
  - Where: `eventfull_timeline/src/widget/heads.rs`, `widget/lane_menu/host.rs`.
  - Tested: `eventfull_timeline/tests/ui/widget.rs` `a_lane_s_menu_carries_the_host_s_entries_for_its_track`.
- ✅ **TL-226 lane-host-submenus**
  - A host's lane entry (TL-176) may sit under a name it gives (`LaneAction::menu`): text entries unfold behind it,
    tiles list behind one tile, a choice's values share the row it names. In the selection's menu the names are
    submenus, outermost first.
  - A host's choice among others shows on where it holds (`LaneAction::checked`), so a lane's own settings sit in
    its menu.
  - Where: `eventfull_timeline/src/widget/heads.rs`, `widget/lane_menu/host.rs`.
  - Tested: `eventfull_timeline/tests/ui/host_menus.rs` `a_host_entry_in_a_submenu_reports_its_choice`.
- ✅ **TL-135 lane-resize**
  - A drag on a lane's edge in the heads sets its size, 16 points to three times the lanes' area shows across
    (`Timeline::lanes_view_px`); a lane bigger than that scrolls. `TimelineResponse::resized` reports it. The icon
    and data rows of a lane drawn as both (TL-186) follow the same cap.
  - The lane keeps its place in the order and in its group; the lanes before it stay where they are.
  - A drag to a folded lane's size folds the lane, one back out opens it (TL-313).
  - An edge held past either end of the lanes' area scrolls them, faster the further past; the edge stays at the
    pointer.
  - Where: `eventfull_timeline/src/widget/heads.rs`, `widget/lane_menu/look.rs`.
  - Tested: `eventfull_timeline/tests/ui/widget.rs` `a_drag_on_a_lane_s_lower_edge_sets_its_size`; `tests/ui/resize.rs`
    (`a_drag_past_an_end_of_the_lanes_scrolls_them`, `a_lane_dragged_past_three_times_the_view_stays_at_that_size`).
- 🚧 **TL-136 pan-cost**
  - A pan settles a frame after the last move where lanes show few items a point; sparse cells split below a leaf block.
  - Where: `eventfull_view/src/events/cells.rs`.
  - Tested: `eventfull_view/tests/it/events.rs` `a_sparse_track_zoomed_in_reads_about_what_it_shows`,
    `a_pan_never_changes_a_glyph_or_its_label`.
  - Open: spans of 15 min to 2 h still take 0.2 to 0.7 s; packet tracks overrun the 64 MiB chunk cache.
- ✅ **TL-137 lane-name-fit**
  - A lane's name ends in `…` before the head's buttons, at the same place on every lane (TL-312).
  - Where: `eventfull_timeline/src/cut.rs` (`fit`), `src/head/grid.rs` (`HeadGrid::name_room`).
  - Tested: `eventfull_timeline/tests/ui/head_grid.rs`.
- ✅ **TL-138 lanes-behind**
  - "+N lanes" chips at both edges across count lanes past them; a click pages that way (`Arrangement::page_back`,
    `page_on`).
  - Where: `eventfull_view/src/arrange/mod.rs`, `eventfull_timeline/src/window/`.
  - Tested: `eventfull_view/tests/it/arrange.rs`; `eventfull_timeline/tests/ui/window.rs`
    `the_near_chip_brings_back_the_lanes_scrolled_past`.
- ✅ **TL-139 view-width**
  - The readout bar's width button lists Fit all, then standard widths (`VIEW_WIDTHS`); a pick zooms about the cursor
    (`ViewState::set_span`). Both glide (TL-60).
  - The button and the selection's chip keep room for their longest usual text: a zoom or a count moves no control.
  - Fit all, and a double-click on the lanes, fit where the data of every track on the view's clock lies, from what the
    store's timeline says each layer owns (`widget/quiet.rs`, `Quiet::data`). What is being written reaches to the end
    of `Frame::run`. While a track has no layer, its extent is not known and they fit `Frame::run`.
  - Open: the menu runs off the top of a window too short for it.
  - Where: `eventfull_view/src/width.rs`, `eventfull_timeline/src/window/width.rs`.
  - Tested: `eventfull_view/tests/it/window.rs`; `eventfull_timeline/tests/ui/window.rs`
    `the_width_button_lists_standard_widths_and_zooms_about_the_cursor`, `a_zoom_moves_no_control_of_the_bar`; `tests/ui/folds.rs`
    `fit_all_fits_the_data_and_not_the_frames_run`, `fit_all_reaches_the_end_of_the_frames_run_while_one_is_written`.
- ✅ **TL-140 timeline-follow**
  - Follow holds the cursor at a place on screen (`Follow::Place`, `Follow::Page`), with a ruler button and a handle.
  - Where: `eventfull_view/src/transport.rs`, `src/state/mod.rs`; `eventfull_timeline/src/ruler/mod.rs`, `src/window/follow.rs`.
  - Tested: `eventfull_view/tests/it/transport.rs`; `eventfull_timeline/tests/ui/transport.rs`
    `a_zoom_keeps_follow_about_the_handle`.
- ✅ **TL-141 offsets-from-play-start**
  - While playing with the playhead crossing the page, cursor offsets count from where play began
    (`ViewState::played_from`, `Reference::PlayStart`); at follow's place they count from the playhead (TL-185).
  - Where: `eventfull_view/src/state/mod.rs`, `src/ruler/mod.rs`.
  - Tested: `eventfull_view/tests/it/ruler.rs` `offsets_count_from_where_play_began_while_playing`;
    `eventfull_timeline/tests/ui/transport.rs` `the_offset_comb_holds_still_while_playing`.
- ✅ **TL-185 offsets-at-follow-place**
  - While follow holds the playhead at its place (`Follow::Place`, the default), the page scrolls under a playhead
    that stands still, and the ruler's offsets count from it: the offset comb holds still with the playhead, readable
    at any zoom. Let go by a pan, or turning pages, the playhead crosses the page and offsets count from play start.
  - Before, offsets counted from play start at follow's place too, so zoomed in the comb scrolled with the page.
  - Where: `eventfull_view/src/state/mod.rs` (`ViewState::played_from`).
  - Tested: `eventfull_view/tests/it/transport.rs` `the_playhead_held_at_follows_place_is_no_play_start`;
    `eventfull_timeline/tests/ui/transport.rs` `the_offset_comb_holds_still_with_the_playhead_at_follows_place`.
- ✅ **TL-142 packet-lane-time**
  - A packet lane draws each packet at its presentation tick (`Decoder::shown_at`); the menu offers decode order.
  - Where: `eventfull_view/src/decode/media.rs`, `src/events/mod.rs`; `eventfull_timeline/src/widget/lane_menu/look.rs`.
  - Tested: `eventfull_view/tests/it/media.rs` `packets_draw_at_their_presentation_ticks`;
    `eventfull_timeline/tests/ui/widget.rs`.
  - Open: packet rows with time down still draw at the decode tick.
- ✅ **TL-187 lane-head-gear**
  - A gear on each lane head, left of the i button, opens the lane's menu on a click, as the secondary click does.
    Faint, dark under the pointer, always in one place (TL-312).
  - A layer chip beside the buttons ends before them. A host's own mark on a head goes left of `Timeline::gear`.
  - Where: `eventfull_timeline/src/head/grid.rs` (`HeadGrid::buttons`), `src/head/kind.rs`; `Timeline::gear`.
  - Tested: `eventfull_timeline/tests/ui/head_tools.rs` `a_click_on_the_gear_opens_the_lane_menu`,
    `nothing_in_a_head_covers_its_buttons`.
  - Open: a head too narrow for the name and both buttons draws no gear; the secondary click is the way in.
- ✅ **TL-188 hover-cursor-line**
  - A thin line at the pointer's time across the lanes and the marker column while the pointer is over the lanes, the
    marker column or the ruler. Fainter than the cursor's line; it moves no cursor or selection.
  - Where: `eventfull_timeline/src/window/chrome.rs` (`hover_line`), `theme` (`Colors::hover_line`,
    `Sizes::hover_line_px`); `Timeline::hover_line`.
  - Tested: `eventfull_timeline/tests/ui/head_tools.rs` `the_hover_line_follows_the_pointer_and_moves_no_cursor`.
  - Open: the ruler's hover readout of the exact time (TL-47) does not show it yet.
- ✅ **TL-143 lane-info**
  - An i button on a lane's name opens a window with its track's overview (TL-328), the host's
    note and what the producer says of its origin (`Timeline::toggle_info`).
  - Where: `eventfull_timeline/src/widget/info.rs`, `info_card.rs`, `src/card/mod.rs`.
  - The window takes the wheel and the pointer over it (`window::hover_pos`); the lanes under it get none.
  - Tested: `eventfull_timeline/tests/ui/widget.rs` `the_i_button_opens_the_track_s_overview`;
    `tests/ui/info.rs` `the_wheel_over_an_info_window_leaves_the_timeline`.
  - The window is vhrd_egui's `ve_theme::window::Window`: a compact header with the track's name and a
    Close button: `tests/ui/info.rs` `an_info_window_has_the_compact_header`.
  - A grid track (fixed axes beside time) reads "grid · f32", kind "grid of 2,049 frequency cells a time step", and
    counts time steps: `tests/ui/heatmap.rs` `a_grid_tracks_info_names_it_a_grid`.
- ✅ **TL-144 rich-tooltips**
  - Every tooltip and the info window draw as one card: title, time, grouped rows with units and marks
    (`eventfull_view::card`).
  - Where: `eventfull_view/src/card/`, `src/decode/tooltip.rs`; `eventfull_timeline/src/card/mod.rs`.
  - Tested: `eventfull_view/tests/it/media.rs`; `eventfull_timeline/tests/ui/widget.rs`
    `a_hovered_packet_shows_its_card`.
- ✅ **TL-145 wheel-modifiers**
  - Shift+wheel scrolls time; Alt goes `FAST_WHEEL` (5) times as far; Alt+Shift both; Ctrl zooms.
  - Where: `eventfull_view/src/arrange/mod.rs` (`Wheel::along`, `Wheel::fast`), `eventfull_timeline/src/window/mod.rs`,
    `src/input.rs` (`WheelTurn` undoes egui's folds). These are eventfull's preset (IX-23).
  - Tested: `eventfull_timeline/tests/ui/window.rs` (`shift_turns_either_wheel_along_time`, `alt_*`);
    `eventfull_view/tests/it/arrange.rs`.
  - Open: with time down, a mouse without a sideways wheel scrolls lane columns by the chips and scroll bar only.
- ✅ **TL-146 viewer-layout**
  - No toolbar row: the brand cell at the top left holds the orientation switch, then the name, on the same points in
    both orientations; the overview box pans and zooms on a drag.
  - Where: `eventfull_view/src/arrange/`; `eventfull_timeline/src/window/` (`chrome.rs`, `overview.rs`).
  - Tested: `eventfull_view/tests/it/arrange.rs`; `eventfull_timeline/tests/ui/window.rs`.
  - Open: the marker lane's content (E7).
- ✅ **TL-147 lane-sizes-per-orientation**
  - A lane keeps one size per orientation (`LaneDef::down_px`, `across_px`); default-size lanes grow to fill the window.
  - A lane with a set size counts at its default size while the others grow, so its size moves no other lane.
  - Where: `eventfull_view/src/layout.rs`, `src/arrange/place.rs`; `eventfull_timeline/src/widget/heads.rs`.
  - Tested: `eventfull_view/tests/it/arrange.rs`, `tests/it/layout.rs`; `eventfull_timeline/tests/ui/widget.rs`
    `a_lane_keeps_its_size_for_each_way_time_runs`.
- ✅ **TL-148 kept-looks**
  - An event lane decodes each sealed item's labels, colour category and shown place once and keeps them across layouts.
  - Where: `eventfull_view/src/decode/looks.rs` (`ItemLooks`, two generations of `LOOKS_ITEMS_MAX` 4096),
    `LaneDecoder::with_looks`; the timeline's layout keeps one per lane.
  - Tested: `eventfull_view/tests/it/decode.rs` `kept_looks_decode_each_item_once`.
- ✅ **TL-149 vertical-text**
  - With time down, a packet row's line wraps over the free lines before the next item (`packets/text.rs` `wrap`).
  - Where: `eventfull_view/src/packets/` (`mod.rs`, `text.rs`), `eventfull_timeline/src/packets.rs`.
  - Tested: `eventfull_view/tests/it/packets.rs` `a_row_wraps_its_line_until_the_next_item`; `eventfull_gpu` `v02_*`
    snapshots.
- ✅ **TL-150 xy-view**
  - A spatial view beside the timeline: a path from two series (x, y) with optional heading, over a host-drawn background.
    Cursor, skim and selection link both ways through `ViewContext` (API-1, IX-1): a click or a drag on the path puts
    the cursor, the selection draws its stretch, other runs draw as ghosts. Each path draws at most 16 384 points a
    frame, a longer one on the GPU (TL-374): three 1 h runs at 1 kHz take 4.3 ms a frame, thinned (`eventfull_benchmarks`
    README, XY view).
  - x, y and the heading each come from a run of their own on one clock (`XyRuns`), so two series recorded or computed
    apart draw against each other.
  - While a play runs its cursor goes on at its own window's rate, also with the timeline hidden (API-1).
  - Where: `eventfull_view/src/xy/` (`XyPath`, `XyTransform`, `read_path`, `runs_with`); `eventfull_timeline/src/xy/mod.rs`
    (`XyView`); `eventfull_samples/src/xy.rs`; gallery page "Path beside the timeline", example `xy_view`; bench
    `xy-view`.
  - Tested: `eventfull_view/tests/it/xy.rs`; kittest `eventfull_timeline/tests/ui/xy.rs`; the gallery's page snapshot.
  - Open: series on another clock than the
    context's are refused (`XyError::OtherClock`) until clock maps reach the view; ghosts line up by tick, not by run
    start or distance (TL-153); no range selection made on the path itself; timed geometry is TL-152. First consumer
    gripandgo (micromouse pose over the maze). Covers TL-20's open 2D orientation plot.
- ✅ **TL-271 xy-read-on**
  - A live XY path grows each frame by its new samples: `XyRead::read_on` reads x, y and the heading past the items
    read before, the writer's open frames included, and `XyView::path_mut` grows the shown path in place. The view
    keeps each trace while its view is unchanged and traces on over the new samples (`XyPath::trace_on`). An x sample
    waits until y and the heading reach its tick; `XyRead::settle` joins the rest once the run is closed.
  - `XyPath::push` grows the box hierarchy from the new sample's leaf up; `XyPathBuilder` is gone.
    `Store::refresh_held` follows a held run in place, as the timeline's reads do.
  - Cost: 48 samples read and 16 traced a frame at 1 kHz whatever the path's length, the refresh included (CORE-199);
    reading a 163 200 pose path whole again takes 13 ms (`eventfull_benchmarks` README, XY view, live lines).
  - Where: `eventfull_view/src/xy/read.rs` (`XyRead`), `xy/path.rs` (`push`, `trace_on`);
    `eventfull_timeline/src/xy/mod.rs` (`Traced`, `path_mut`); `eventfull_store/src/store.rs` (`refresh_held`);
    `eventfull_samples/src/xy.rs` (`PoseRun`).
  - Tested: `eventfull_view/tests/it/xy.rs` (`a_live_path_reads_on_past_its_items_across_a_seal`,
    `a_path_read_on_settles_the_x_samples_left_waiting`, `a_trace_goes_on_over_the_samples_a_path_grew_by`,
    `a_path_grown_sample_by_sample_answers_as_one_pushed_at_once`); kittest
    `a_path_grown_in_place_traces_on_over_its_new_samples_only`.
- ✅ **TL-329 xy-phosphor**
  - A switch on the XY view draws its path as light on a CRT's phosphor: bright where the beam is slow or crosses
    itself, faint where it is fast, a thin core in a soft halo. A persistence beside it, 100 µs to 1 min or for ever,
    fades the light behind the cursor, or behind the path's end without one; what comes after is dark. "For ever" shows
    the whole path. Both are kept with the layout, per view (`Layout::xy`, `w5.31`).
  - The same path, view, persistence and time draw the same picture, whatever frames came before (`xy::Beam`): each
    segment carries the time the beam spent on it, weighed from the start of an epoch of four decay times, and one
    factor fades all of it. The median light sets the exposure, so zoom and sample rate do not dim a path.
  - `GpuLanes` adds the segments into a float texture and shows it through a tone curve in `Colors::beam` and
    `beam_hot`, green. A still view draws no segment, a live one its new ones; a new view or a cursor going back lights
    again what still shows (TL-374). Without a wgpu renderer the switch is disabled and says why.
  - The switch, its persistence and Fit are one segmented control (`xy/controls.rs`): on is neutral, not blue.
  - `phosphor::BeamProvider` takes any `Beam`: series lanes can use it (TL-37). Ghosts and the selection stay lines.
  - Where: `eventfull_view/src/xy/beam/`, `xy/look.rs`; `eventfull_timeline/src/phosphor.rs`, `xy.rs`;
    `eventfull_gpu/src/beams/`; bench `xy-view`, light lines.
  - Tested: `eventfull_view` `xy::beam::tests`, `tests/it/layout.rs` `an_xy_view_s_look_reads_back`; kittests
    `eventfull_timeline/tests/ui/xy.rs`; pixels in `eventfull_gpu/tests/it/beams.rs`.
- ✅ **TL-355 xy-tubes-and-grids**
  - The XY view's phosphor takes a tube from a menu of swatches: the path's own colour (as before, the default), P1, P31,
    P39, P3, P11, P4 and P7. A tube brings its glow, its near-white core, its brightness and the time it glows, which stays
    a setting of its own. P7 is two lights, a blue flash fading 16 times as fast as the yellow-green one under it.
  - Light needs a dark ground: a tube brings its dark screen on the light theme too (`XyView::screen_theme`, for a host's
    background). The path's own colour stays on the theme's ground.
  - A grid under the path from a menu of pictures: lines, dots, a scope's graticule of 10 by 8 round divisions, rings and
    spokes, or the decision grid of BPSK, QPSK, 8-PSK, 16, 64 and 256-QAM. One strength, off to full. Lines along an axis
    are one pixel wide on whole pixels; a layout's cost follows the view's size alone.
  - A constellation fits the path's power until its handle is dragged; a double-click fits it again. Both axes always have
    one scale, and the tips of polar and constellation say why.
  - A fit keeps the controls' row free, and as much below it, so no part of the path lies under a control.
  - Tube, Grid, Phosphor, persistence and Fit are one neutral row at the view's upper right, with no outer edge. A narrow
    view shows Phosphor and Fit as pictures, so every control stays. A view under 120 points has a grid without labels.
  - Kept with the layout per view (`XyDef`, `w5.32`); a tube, grid or modulation a build does not know reads as the default.
  - Where: `eventfull_view/src/xy/tube.rs`, `xy/grid/`, `xy/look.rs`; `eventfull_timeline/src/xy/`;
    `BeamFrame::exposure` in `phosphor.rs`; gallery page "Tubes and grids".
  - Tested: `eventfull_view/tests/it/xy_grid.rs`, `tests/it/layout.rs` `an_xy_view_s_tube_and_grid_read_back`; kittests in
    `eventfull_timeline/tests/ui/xy.rs`; `eventfull_gpu/tests/it/beams.rs`
    `a_p7_trace_turns_from_blue_to_yellow_green_as_it_ages`.
- ✅ **TL-361 xy-screens**
  - A menu "Screen" chooses the ground an XY view's path is drawn on, apart from the tube and for lines too. The default
    "As the tube" keeps TL-355's ground. The others are the theme's ground, black, P31 behind clear glass, a green, a blue
    and an amber filter, P11 behind clear glass, and P4 and P7 bare. Each says where it was used. The faces' colours are
    chosen by eye: the sources name the filters, not the colours.
  - Inks and light follow the ground: a pale screen takes the light theme's inks and draws the tube's light as a dark
    trace of its hue. Every tube on every screen keeps a named least contrast for path, grid, labels, legend and cursor.
  - "Glass", 0 to 100 % in the same menu, 0 at first: rounded corners, a fall-off to them, and the beam's light spread
    faintly around bright parts. A pale screen has no spread. The same state gives the same pixels; a still view computes
    none of it again. Without a GPU the slider is off and says why.
  - A switch "Selection": off, the path has no thick outline over the stretch selected on the timeline. The selection, the
    runs shown, the cursor's dot and the skim's ring stay.
  - Kept with the layout per view (`XyDef`, `w5.33`); a screen a build does not know reads as the default.
  - Where: `eventfull_view/src/xy/screen.rs`, `xy/look.rs`; `eventfull_timeline/src/xy/screen.rs`, `xy/controls.rs`;
    `GlassFrame` and `BeamFrame::spread` in `phosphor.rs`; `eventfull_gpu/src/beams/glass.rs`, `glass.wgsl`,
    `beams.wgsl`; gallery page "Tubes and grids".
  - Tested: `eventfull_view/tests/it/layout.rs` `an_xy_view_s_screen_reads_back`; kittests in
    `eventfull_timeline/tests/ui/xy.rs`, `every_tube_on_every_screen_is_readable` over all pairs;
    `eventfull_gpu/tests/it/beams.rs` `glass_rounds_shades_and_spreads_and_costs_nothing_while_still`.
- ✅ **TL-374 xy-long-paths**
  - A path of any length draws right, such as a film of thousands of pictures drawn by a stereo sound. Before, every path
    was cut down to 16 384 points, so a film showed one dot or nothing.
  - Light that fades lights only the samples that still show at the cursor, nine decay times back. A frame of a play
    lights the new ones alone.
  - Light kept for ever lights every stroke at full detail, newest first, over several frames for a long path. The view says
    how much is drawn, and so it does while its host still reads the path (`XyView::set_reading`, `XyRead::read_step`).
  - A line of more than 16 384 points is drawn whole on the GPU too, over several frames. Without a GPU it is thinned, and
    the view says so and what helps.
  - `LIT_SAMPLES_MAX` samples a frame at most, fewer while frames are slow, shared by the paths of a view.
  - The GPU keeps textures of the view's size, no list of strokes: memory does not grow with the path. The light is
    summed in two half floats, a value and its rest, so millions of strokes add up without loss on every backend, OpenGL too.
  - A provider that lost a beam's light, such as one in another window, says so (`BeamProvider::kept`); the beam begins again.
  - Where: `eventfull_view/src/xy/beam/`, `xy/read.rs`; `eventfull_timeline/src/xy/long.rs`; `eventfull_gpu/src/beams/`;
    bench `xy-film`.
  - Tested: `eventfull_gpu/tests/it/xy_film.rs` (the picture at the cursor forwards, after a jump, backwards; for ever and
    lines; the few strokes of every frame); kittests `eventfull_timeline/tests/ui/xy_long.rs`; `xy::beam::tests`;
    `eventfull_view/tests/it/xy.rs`.
  - Open: the frame time on a fast GPU is not measured.
- ✅ **TL-375 shown-by-host**
  - A track is shown by whatever the host asks: a script, a module, a decoder built in (`Decoders::show_track`, `ShownBy`, `ShowHost`). It
    speaks the contract of MOD-26.
  - The items a lane wants to draw are gathered and asked for in one call per batch. Answers are kept by the bytes and flags of an item.
  - Drawing never waits: an item without an answer has its plain fields, and the lane is laid out again when the answer is there.
    `Timeline::settled` is false until then, so a picture waits.
  - The answer gives a lane its labels, colours, severities of items drawn alone, and rows by name; the cards their title, value and rows.
    A group's card has the host's summary of its first 256 items.
  - The first failure ends it: all items have their plain fields again, and the lane's head says `plain fields` with the reason.
  - Open: a severity from an answer shows only where an item is drawn alone; zoomed out, the item's own flags tell the errors.
  - Where: `eventfull_view/src/decode/shown/`, `decode/lane.rs`; `eventfull_timeline/src/widget/{list,head,hovered}.rs`.
  - Tested: `decode::shown::tests`; `eventfull_view/tests/it/{shown,rows}.rs`; kittests `eventfull_timeline/tests/ui/shown.rs`.
- ✅ **TL-154 speed-sound**
  - Forward play above real time plays the sound at its own pitch: WSOLA in pure Rust, 40 ms frames, a 10 ms seek.
  - The sound clock counts the samples heard times the speed, so the picture keeps to the sound; backward has none.
  - Where: `eventfull_player/src/stretch.rs`, `readers.rs`, `player/mod.rs`; `PlayerSettings::stretch_frame_ms`,
    `stretch_seek_ms`.
  - Tested: `stretch.rs` unit tests (period, level, channels, chunking); `tests/it/play.rs`
    `sound_faster_than_real_time_is_heard_at_the_clock`,
    `each_speed_keeps_the_picture_on_the_clock_and_forward_the_sound`.
- ✅ **TL-376 wait-without-a-click**
  - Play that waits at a live extent's end lets the last sample die away over 5 ms, and comes back over 5 ms.
  - The fades are no sound heard: the playhead stands. A loop's end and a pause at a stretch's end have none.
  - Where: `eventfull_player/src/audio.rs` (`Smooth`), `player/mod.rs` (`tell_edge`); `PlayerSettings::hole_fade`.
  - Tested: `eventfull_player/tests/it/live.rs`
    `a_wait_at_the_live_edge_dies_away_and_comes_back_without_a_step`.
- ✅ **TL-384 live-stream-in-memory**
  - `LiveTape` takes a stream's segments as they come and keeps its last minutes in memory: 10 minutes, at most 512 MiB
    (`LiveOptions`). `LiveReader` gives players its packets, its frame index and its reach. The packets are decoded in place.
  - The timeline is the tape's own: a clock that jumps, wraps or starts anew goes on right after what is held. A hole of at
    most 2 s stays a hole. A segment that comes twice adds nothing.
  - `Player::go_live` plays a set time behind the edge, `behind` tells how far. With `PlayerSettings::live_refill`, play that
    ran dry stands until so much is ahead, then picture and sound start together.
  - What is dropped under a paused playhead is told (`Player::lost`): the picture stays, the playhead goes with the front, and
    play goes on `front_margin` past it.
  - The last 3 pictures of a segment with B-frames wait for the next segment or `LiveTape::finish`.
  - Measured, 1080p50 H.264 and AAC at 7 Mbit/s (bench `live-stream`): the first picture 80 ms after a segment of 4 s came,
    36 ms of it to take the segment in. Taking in costs 0.9 % of a core, play on VA-API 8 %, in software 24 to 45 %.
    10 minutes held (512 MiB) take 551 MiB of memory after 6 h of stream (CORE-256).
  - `LiveTape` of `eventfull_packets` takes packets of any source; that of `eventfull_packets_ffmpeg` demuxes the segments.
  - Where: `eventfull_packets/src/live/`, `src/read.rs` (`HeldBytes`), `src/reader.rs`; `eventfull_packets_ffmpeg/src/live.rs`;
    `eventfull_player/src/player/mod.rs`,
    `readers.rs`.
  - Tested: `eventfull_packets/tests/it/reader.rs`; `eventfull_packets_ffmpeg/tests/it/live.rs`; `eventfull_player/tests/it/live_stream.rs`, on VA-API where a GPU opens.
- ✅ **TL-386 decoding-chip**
  - On a PC with several graphics chips each is tried for a video's codec, profile and size, then the fallback. What a chip
    refused is remembered for the process, so the next video of that profile starts on the chip that decodes.
  - `NodeChoice` names a chip, or the one to try first: the one that draws. A chip that fails midway goes behind the others
    with the next read; one that decoded a profile before is never written off.
  - `VideoReader::decoded_by`, its `DecodeWatch` and `Pumped::node` say which chip decodes, or that the CPU does.
  - CUDA opens the first device, as before. Windows waits for TL-103.
  - Where: `crates/media/eventfull_ffmpeg/src/nodes.rs`, `hw.rs`, `video/mod.rs`, `pump/mod.rs`.
  - Tested: `nodes.rs` with made chips; `eventfull_ffmpeg` `tests/it/refused.rs` on a PC with a GPU.
- ✅ **TL-385 lost-sound-device**
  - `Player::reopen_with` opens a lost sound device again, or one that was not there at the start: of any rate and channels.
  - The picture goes on by the wall clock; the new device's sound joins at the playhead, which neither jumps nor stops.
  - A device that stops without a fault holds the picture for `PlayerSettings::device_stall` (0.2 s) at most; tries come each
    `device_retry` (1 s). `eventfull_audio_out::opener` opens the PC's device; the gallery's Media page uses it.
  - Where: `eventfull_player/src/player/device.rs`, `eventfull_audio_out/src/device.rs`.
  - Tested: `eventfull_player/tests/it/reopen.rs` on a fake device; `eventfull_audio_out/tests/it/lost.rs` on a private PipeWire
    server whose sink is removed and made again (skipped without WirePlumber).
- 🚧 **TL-379 player-over-another-pc**
  - `Player::over` takes the files its sources read. Over another PC the readers wait for bytes on their own threads.
  - Play goes on through what is here. Where a reader runs short the playhead stands and the sound dies away.
  - Picture and sound start again together, once half of what is kept ahead is here. No key is needed.
  - A seek, a pause and a drop end a read that waits. A read that lacked bytes is no fault.
  - `Player::waiting` says `NotHere` or `Link`; `Player::drive` passes it to the transport, whose bar says it beside the keys.
  - Missing: the first compile and test run.
  - Where: `eventfull_player/src/away.rs`, `player/mod.rs` (`Held`), `readers.rs`, `audio.rs` (`Gate`); `eventfull_timeline/src/window/transport.rs`.
  - Tested: `eventfull_player/tests/it/remote.rs`; kittest `eventfull_timeline/tests/ui/transport.rs`
    `the_bar_says_what_the_hosts_player_waits_for`.
- ✅ **TL-190 play-from-the-press**
  - Play on the sound moves the playhead on the wall clock from the press and joins the sound heard without a step.
  - The sound starts the device's latency ahead (`AudioOut::latency`, `Player::latency`); a gap closes at 10 %.
  - Where: `eventfull_player/src/player/mod.rs` (`Join`, `joined`), `src/fake.rs` (`PacedAudioOut`, `DevicePace`);
    `eventfull_audio_out/src/position.rs` (`latency_s`).
  - Tested: `eventfull_player/tests/it/join.rs`; `eventfull_audio_out/tests/it/device.rs` on the desk's PipeWire
    device: the clock keeps within 0.5 ms of the wall after a pause.
- ✅ **TL-191 output-period**
  - The sound output's period is a setting (`OutputSettings::period_frames`, 256 frames by default), clamped to the
    device's range.
  - `CpalOut::period` says what was asked, the device's range, and what the stream and its callbacks run at.
  - Where: `eventfull_audio_out/src/device.rs` (`OutputSettings`, `OutputPeriod`, `range_of`, `build_in_range`).
  - Tested: `eventfull_audio_out/tests/it/device.rs` on the desk's PipeWire device: 256 frames asked, 256 run.
- ✅ **TL-192 clip-writer**
  - A host that follows a project another process writes sets a `ClipWriter` on the widget (`Timeline::set_clip_writer`):
    the blade's cut, a clip's move, its copy by an Alt-drag, the trim of its edges, and the keys' split, delete, ripple
    delete, cut, paste, duplicate and undo go to it as a `ClipWrite`, naming each clip as read. The edit shows once
    the project holds it (`EditEvent::Sent`). The `Editor` is the writer without one, so both take the same path.
  - A lane menu's sync lock goes to a host's writer too (`ClipWrite::SyncLock`), and the layout stays: the host keeps
    the lock with its project and lays the lane out from it. Without one the menu writes the layout (TL-165).
  - `Timeline::command` runs an edit command as its key would, for a host's own keys and buttons.
  - Where: `eventfull_view/src/edit/write.rs` (`ClipWrite`, `ClipWriter`, `Editor::clip_write`, `finish_clip`),
    `edit/mod.rs` (`Editor::paste_from`); `eventfull_timeline/src/widget/edit.rs`, `widget/mod.rs`.
  - Tested: timeline kittests `a_clip_writer_takes_the_blade_and_the_keys_and_the_project_stays`,
    `a_clip_writer_takes_the_drags_and_the_undo`, `a_clip_writer_takes_the_sync_lock`, `the_lane_menu_writes_the_sync_lock_into_the_layout`; the TL-164 to TL-167
    kittests through the editor's own writer.
- ✅ **TL-194 paged-state-records**
  - A prefix open reads no block of puts and no page of puts' index entries: ww_tape lists each state track's puts
    apart, in pages whose rows state their ticks. A whole closed piece's pages are kept unread. A piece with a lost
    block, a partial index or a bad block of definitions has its puts listed at open, each lost one known. Blocks
    holding a definition are still read at open, so their damage shows there.
  - `state_at` reads the pages whose rows reach its tick, newest first, then the block of the put in force. Pages are
    kept up to 1 MiB (`STATE_PAGES_BYTES_MAX`), blocks decoded up to 4 MiB (`STATE_BLOCKS_BYTES_MAX`), the least
    recently used let go. Where a put is lost or not known, or the track's order is built, it searches the order.
  - A page of puts that doesn't read is damage. Its puts are found without it by a scan of the piece; where a block of the piece
    is lost beside it they are not, and no state of the chain is whole from then on.
  - A block that doesn't read, or lacks the record its entry names, is damage from then on: its puts are lost, `whole`
    and `suspect` as an open that read every block. `state_records` and `items` without a range read every block of
    the track's puts.
  - A lane reads by range: `event_reads` and the store timeline take a state track as a `StatePart`, item times from
    the entries, each payload read when a read reaches its item. `items` of a range reads the blocks of its puts
    alone. A block found bad by a lane's read is `Damaged` for the items in it, as a chunk.
  - Puts found by a walk (salvage, the piece a refresh walks) hold their items. A refresh drops the puts of dropped
    pieces; a drop in place is refused while a put is known lost.
  - Bench `state-at` (1 M puts): open 0.5 ms, a fresh reader's first `state_at` 54-70 µs, warm `state_at` 8 µs.
    A lane's first look and the items of 200 puts 0.5 ms (130-150 ms reading every page), all items 465 ms.
  - Ordinals come from the page rows' put counts (ww_tape `PagePuts`): a lane counts, places and searches its items
    reading no page of puts, then reads the pages of the clusters it reaches. Clusters are runs of pages whose ticks
    don't overlap the others'. Puts that disagree with their rows are damage, and the track takes the whole order
    from then on, as where a put is lost or not known. The store timeline still takes the whole order (TL-196).
  - Where: `eventfull_store/src/read/state_puts.rs`, `state_ordinals.rs`, `events/open.rs`, `mod.rs`
    (`index_piece`), `refresh.rs`, `project_index/` (`state_owners`). Tested: `tests/it/state_ordinals.rs`,
    `tests/it/chunk_list.rs` (`an_open_reads_no_block_of_puts`,
    `a_state_at_reads_only_the_block_of_the_put_in_force`, `a_lane_reads_the_blocks_of_the_items_it_shows`,
    `a_state_at_reads_only_the_pages_reaching_its_tick`, `a_page_of_puts_that_does_not_read_is_damage`),
    `tests/it/chains.rs`
    (`a_state_read_across_a_lost_block_of_puts_is_not_whole`), `state_puts.rs` (`the_blocks_kept_are_bounded`).
- ✅ **TL-197 follow-style**
  - How follow moves the view, a choice in the timeline's gear (`FollowStyle`, saved in `Layout::follow`, wire
    `w5.4`), owned by eventfull for every app: Scroll (the default), Page or Sweep. The layout's style sets the
    transport's `Follow` each frame.
  - Scroll: the followed time stays at follow's place and the data scrolls. A followed run moves its samples by the
    frame's time each frame: 20 ms samples by 16.7 ms at 60 Hz, most of their spacing, and the eye matches each dot
    with the one behind it, so slow lanes' dots seemed to crawl back and wobble (the wagon-wheel effect) while 1 ms
    lanes, moved by whole samples, stood still. A series lane leaves its dots out while a followed frame of the last
    8 moved its samples more than half their spacing, by pan, zoom or both (`SeriesLane::hide_moving_dots`): the
    farthest any time on the axis moved counts. The line stays; the dots come back once the view stops or is let go.
  - Scroll that takes the window over while playing moves it to follow's place over the theme's glide, never in one
    frame (`glide::TakeOver`); the playhead plays on meanwhile. A zoom or a new place then shows at once.
    Tested: `eventfull_timeline/tests/ui/transport.rs` `follow_eases_to_its_place_when_play_starts`.
  - Page: the data stays still and the window turns a page when the followed time reaches its far edge
    (`Follow::Page`).
  - Sweep, as a patient monitor (`Follow::Sweep`): the data stands still and the write point runs along, wrapping to
    the start edge after a span and writing over the page before behind a gap of 3 % (`SWEEP_GAP`). The window is
    the newest span, laid out as a plain window and drawn cut at the write point, its two parts swapped (`Sweep`):
    the ruler, the lanes' texts, the cursor, the selection and the hover line are painted once and copied per part,
    clipped; the lane bodies are one GPU batch drawn twice through ve_gpu's `Batch::paint_moved` (GPU-8,
    `SurfaceProvider::moved`), pictures by `GpuPictures::moved`. The parts move by whole pixels against the axis's
    pan anchor, so a time keeps its pixel until it is overwritten; the zero lines' dashes keep their place in time.
    The pointer reads the time drawn under it in either part (`Arrangement::sweep`); the gap points at nothing. Idle
    time is not folded while it sweeps, the dots stay, zoom holds the window's end, the follow handle hides. A pan
    or drag lets the view go and draws the plain window; an edit tool, an edit gesture or the comment lane draws it
    unrolled too, since they map the pointer as in a plain window.
  - Where: `eventfull_view/src/transport.rs` (`FollowStyle`), `layout.rs`, `series/mod.rs`
    (`DOTS_MOVE_SPACING_MAX`), `sweep.rs`, `state/mod.rs` (`ViewState::sweep`, the page), `arrange/mod.rs`;
    `eventfull_timeline/src/widget/motion.rs` (`MotionWatch`), `widget/settings.rs`, `widget/list/mod.rs`, `window/sweep.rs`
    (`Swept`), `surface.rs`; `eventfull_gpu/src/lib.rs`, `pictures/mod.rs`, `series.rs`.
  - Tested: `eventfull_timeline/tests/ui/follow_style.rs` (the gear; the dots out under a followed pan and zoom; a sweep's wrap, the ruler's pixels still, the
    pointer on both sides of the write point and in the gap, a pan unrolling it); `eventfull_gpu/tests/it/live.rs`
    (a sweep's two parts of the lane's batch still); `eventfull_gpu/tests/it/steady.rs` (pixels: the dots out under
    a fast pan, at rest and under a slow pan kept; a slow lane's dots and lines under pans at fractional scales);
    `eventfull_view/src/sweep.rs`. A picture lane in a sweep has no test of its own.
- ✅ **TL-199 overlap-rows**
  - An event lane draws overlapping items in rows: packed by default into the fewest, each item in the lowest row
    free at its start, kept while it lasts. A decoder that gives keys (`Decoder::keyed`, `key`) gives each key its
    own row for the whole track, the key in the row's head.
  - Rows come from one walk of the track (`RowIndex`, a budget of items a frame, a live track walked on from its last
    sealed item), so they hold under pan and zoom. A track without overlaps is never walked and draws as before.
  - Measured (`event-rows`): a 10 M frame bus without overlaps lays out within 2 % of before. 1 M spans walk in 87 ms
    packed, 315 ms keyed, spread over frames at 5.4 ms a call at most; their lane lays out in 0.8 to 1.7 ms.
  - The lane grows to its rows up to `LaneDef::rows_max` (8 by default, wire `w5.6`); the rest fold into the last
    row, whose head names what it holds ("piece 03, ... and 14 more keys", "rows 8 to 23 of 23"). A click on that
    head or the lane menu's "Show all rows" opens the fold (`rows_open`).
  - Zoomed out, a group spans the rows its items lie in, its count on it. Hover and tooltips take the row under the
    pointer; snapping and the overview read items by time and take every row. With time down a row is 64 points wide.
  - Where: `eventfull_view/src/events/rows.rs`, `events/mod.rs` (`LaneRows`, `RowMark`, `Mark::band`, `row_px`),
    `decode/mod.rs`, `layout.rs`; `eventfull_timeline/src/events.rs` (heads), `widget/list/mod.rs`, `widget/mod.rs`,
    `widget/lane_menu/look.rs`; `eventfull_gpu/src/events.rs`; gallery page "Overlapping items in rows"; benchmark
    `event-rows`.
  - Tested: `eventfull_view/tests/it/rows.rs` (packing, budget, pan and zoom, keys, the fold, zoomed out, no overlaps,
    a live track); `eventfull_timeline/tests/ui/rows.rs` (the lane grows, hover per row, the fold's click, the menu,
    keyed heads); `eventfull_gpu/tests/it/rows.rs` (snapshots: packed, keyed, folded, both orientations, zoomed in
    and out).
- 🐛 **TL-198 split-run-idr-after-change**
  - A `Pump::run_from` over a packet source that changes from MP4's H.264 to MPEG-TS's seeks five times, back to the
    file's start, where one seek does: `gather` finds IDR pictures by the NAL framing of the parameters at open.
  - Where: `eventfull_ffmpeg/src/pump/from.rs` (`gather`), `src/pump/packets.rs` (`Streams::starts_decode`).
  - Bug: `held::a_split_run_finds_idr_pictures_in_the_form_of_a_change`, ignored. Taking the new framing at each change
    leaves four seeks; the rest is not yet explained.
- ✅ **TL-184 steady-series-pan**
  - A pan moves a series lane's picture and changes none of it, a pan by a part of a point too: a window that follows
    a live run draws each frame the one before, moved by whole pixels.
  - Columns of the grid fold per point counted from the axis' pan anchor, not from the window's start: the same samples
    fold into each column wherever the window stands. Before, a followed 1 kHz lane refolded most columns each frame.
  - The envelopes and traces are placed on whole pixels from the pan anchor (`Frame::on_pixels`), as the ruler's ticks
    are: under half a pixel from a sample's true place.
  - Where: `eventfull_view/src/series/read.rs` (`Columns::anchored`), `series/mod.rs` (`SeriesLane::pan_anchor`),
    `eventfull_timeline/src/frame.rs` (`Frame::on_pixels`), `eventfull_gpu/src/series.rs`.
  - Tested: `eventfull_gpu/tests/it/steady.rs` (pixels), `eventfull_timeline/tests/ui/live.rs` (columns: play, step, pause).
- ✅ **TL-210 views-in-groups**
  - A person's group of lanes holds view lanes beside its tracks (`GroupDef::views`, by view id, view wire `w5.11`).
    They lead the group's lanes in the group's order and fold with it; the group's pin does not apply to them. A
    group with views and no track here still gets its head, after the groups before it.
  - A group keeps while it names a view, its tracks gone (`Layout::drop_gone`). A view hidden in the layout stays
    hidden.
  - `Timeline::scroll_to_start` scrolls the lanes back to the first, for an app that shows another set of lanes; the
    scroll otherwise keeps the lane at the top where it was.
  - Where: `eventfull_view/src/layout.rs` (`GroupDef`), `lanes.rs` (`place_views`, `LaneGroup::place_in_group`);
    the gallery's View lanes in a group page (`pages/view_lane.rs`).
  - Tested: `eventfull_view/tests/it/lanes.rs` (`view_lanes_fold_with_the_group_that_names_them`,
    `a_group_of_views_outlives_its_tracks`), `eventfull_timeline/tests/ui/view_lanes.rs`
    (`a_view_lane_folds_with_its_group`).
- ✅ **TL-250 host-line-and-rows**
  - A host's `LaneNote` names the track in its own words: its `line` (`sound · WAV · 48 kHz · 24-bit`) shows on the
    lane's name and in its info window in place of the kind and item type, and its `groups` add rows to the window
    under their own headings.
  - Where: `eventfull_timeline/src/widget/heads.rs` (`LaneNote`, `note`), `widget/info.rs` (`body`).
  - Tested: `eventfull_timeline/tests/ui/widget.rs` (`a_host_line_and_rows_name_the_track_in_its_own_words`).
- ✅ **TL-249 sound-file-details**
  - `SoundFile::details` tells what a sound file says of itself beyond its sound: its container and codec by
    symphonia's short name (`wave`, `pcm_s24le`, `flac`), its bits a sample, and its tags.
  - Tags come by a plain name where one fits (`title`, `date`, `encoder`), else by the file's own key. A WAV's `LIST`
    `INFO` chunk counts before or after its data, and a Broadcast WAV's `bext` gives its description, originator and
    origination. At most `TAGS_MAX` tags, each part at most `TAG_BYTES_MAX` bytes.
  - Where: `eventfull_symphonia/src/file/` (`details.rs`, `riff.rs`).
  - Tested: `eventfull_symphonia/tests/it/details.rs` (a tagged 24-bit WAV, Vorbis comments of a FLAC, `INFO` after
    the data and `bext`, an untagged file).
- ✅ **TL-222 sound-files-pure-rust**
  - `eventfull_symphonia::SoundFile` reads WAV (8 to 32-bit integers, 32 and 64-bit floats) and FLAC through
    symphonia, with no native code: a `SoundRead` at the file's own rate and channels, and `next_block` gives its
    samples as stored, as `i16`, `i32` or `f32`.
  - `Reshape` wraps any `SoundRead` and reads it at any shape: channels mixed, rates changed by rubato's 256-tap sinc
    resampler, the span's edges as exact as its middle. A sample lies within half an input sample of its tick.
  - Where: `eventfull_symphonia/src/` (`file/`, `reshape/`).
  - Tested: `eventfull_symphonia/tests/it/` (`file.rs`: 16, 24 and 32-bit and float WAV, 16 and 24-bit FLAC at
    192 kHz, spans after seeks; `reshape.rs`: 192 to 48 kHz, 44.1 to 48 kHz, 48 to 192 kHz against a sine).
- ✅ **TL-221 envelope-without-mean**
  - `SeriesLook::mean` (`MeanLine`) leaves the mean line out of a track's envelopes, in its lane and in a clip's
    waveform. For a wave around zero, such as sound, a column's mean is what is left of the periods it cuts: the line
    wiggles and takes another shape at every zoom. Other tracks draw it as before.
  - Where: `eventfull_view/src/series/mod.rs` (`MeanLine`, `SeriesLane::mean`), `eventfull_gpu/src/series.rs`
    (`envelope`), `eventfull_timeline/src/widget/list/mod.rs`, `widget/clips.rs`.
  - Tested: `eventfull_timeline/tests/ui/widget.rs` (`a_look_hides_the_mean_line`).
- ✅ **TL-220 unbroken-coarse-envelope**
  - Where the finest summary nodes are wider than a point and the samples pass the raw bound, an envelope's columns are
    as wide as the nodes. They lay on a finer grid before, whose empty columns broke the band at every node: the lane
    drew separate bars, with no edges, between two zooms that drew a band.
  - Where: `eventfull_view/src/series/mod.rs` (`fold_stretch`).
  - Tested: `eventfull_view/tests/it/series.rs` (`a_lane_finer_than_the_finest_nodes_draws_its_whole_length`).
- ✅ **TL-219 hover-list-near**
  - A group's card lists up to 16 of its items, those around the item at the pointer, and says how many lie before and
    after them. It listed the group's first items before, wherever the pointer was. `Timeline::hovered` gives the same
    items; a note or an edit made from the keyboard takes the one at the pointer.
  - The card is of a mark by its first item: while its group grows, it keeps its size and shows each frame's count.
  - A pointer that moves over the lanes reads the items under it and lays no lane out again.
  - Measured (`CASE=live`, a pointer moving over a group of 16 384): layout from 0.47 to 0.03 ms at p50.
  - Where: `eventfull_view/src/decode/lane.rs` (`listed_near`), `eventfull_timeline/src/widget/list/mod.rs`
    (`HoverAsk::subject`, `only_hover_moved`, `item_at`), `card.rs` (`rest_text`).
  - Tested: `eventfull_timeline/tests/ui/hover.rs` (`a_group_s_card_lists_the_items_at_the_pointer`,
    `the_card_follows_a_group_that_grows`), `eventfull_view/tests/it/decode.rs`
    (`group_tooltip_lists_the_items_near_one`).
- ✅ **TL-218 steady-live-groups**
  - An event lane read from its bins and from the store's segments draws the same groups: a bin that straddles a cell
    line is cut at it, each part summed from the store. The two differed by the items of the straddling bins, so a
    live lane, whose end the host gives a little late, changed its groups' counts and edges and dropped diamonds in
    its lower rows each time it went from one read to the other. A layer held to an edge reads its bins too.
  - Measured (`CASE=live`, 72 000 frames and 60 more a frame, the end given every 20 frames): frames that changed a
    mark before the last one went from 29 of 300 to 0; a growing lane's layout, hovered, from 1.4 to 0.7 ms at p50.
  - Where: `eventfull_view/src/events/read.rs` (`held_to_cells`), `events/bins.rs` (`Bin::of`); the benchmark in
    `eventfull_benchmarks/src/widget.rs`.
  - Tested: `eventfull_view/tests/it/bins.rs` (`a_group_holds_the_same_items_from_bins_and_from_the_store`,
    `a_layer_held_to_an_edge_draws_its_bins`).
- ✅ **TL-217 wav-resample**
  - `SoundReader::sound` resamples a plain WAV frame: its unspecified channel order took the default layout for its
    channel count before the resampler ran, where swr rejected the frame's own layout as changed from the one
    before it on every call.
  - Where: `eventfull_ffmpeg/src/sound/stream.rs` (`SoundSpan::fill`).
  - Tested: `eventfull_ffmpeg` `tests/it/wav.rs`.
- ✅ **TL-216 hover-veil-exact**
  - The hover's veil leaves unveiled exactly the glyphs it lights: an item picked alone its own glyph, inside its row;
    the beam the hull of its glyphs. A diamond's stroke and a group's chevron count as part of their glyph. No room
    is added around them, so the glyphs beside the item, in its row and in the rows around it, stay veiled.
  - Where: `eventfull_gpu/src/events.rs` (`veil`, `lit`, `drawn`).
  - Tested: `eventfull_gpu/src/events.rs` (`an_item_alone_lights_its_own_glyph_exactly`), `eventfull_gpu/tests/it/hover.rs`
    (`zoomed_in_the_hover_lights_its_item_and_nothing_beside_it`, `zoomed_out_the_beam_lights_a_cluster`).
- ✅ **TL-215 head-host-widgets**
  - A host adds its own widgets to track lanes' heads each frame (`Timeline::show_with`, a `HeadExtras` or a closure): a pass's
    light, a mark. They sit in a right-to-left row before the gear while the whole name keeps its room, else at the end
    of the line under it, else nowhere: the name gives way last. On a head of one line a mark, up to 16 points wide, stays
    before the gear and the name is cut. Nothing overlaps at any head size or window width. Their own tooltips show instead of the head's. An
    expected lane's head (TL-171), its track not in the store yet, carries them too, after its name.
  - Where: `eventfull_timeline/src/widget/heads.rs` (`HeadExtras`), `widget/head_extras.rs`, `widget/head.rs`,
    `window/mod.rs` (`LaneContent::head_ui`).
  - Tested: `eventfull_timeline/tests/ui/head_tools.rs` (`a_hosts_widgets_on_a_head_stay_clear_of_its_buttons_and_name`,
    `a_hosts_control_moves_under_the_name_or_goes_before_the_name_gives_way`,
    `a_hosts_mark_stays_under_the_name_of_a_head_without_buttons`,
    `a_hosts_mark_stays_on_a_head_of_one_line_and_cuts_a_long_name`),
    `tests/ui/expected.rs` (`an_expected_lane_s_head_carries_the_host_s_widgets`).
- ✅ **TL-212 loop-selection**
  - Loop play of the selection's range (TL-207 range, a shape's time extent): Ctrl+L (`transport.loop`) and the
    selection menu's "Loop it" play it from its start to its end again and again until paused or stopped there. The time
    past the end counts from the start, so a slow frame loses none.
  - A changed selection loops the new range; one without a range ends the loop, play goes on. Speed steps keep it.
  - The ruler marks it: solid selection edges with an accent bar, a loop mark on the playhead's flag.
  - Hosts that play themselves read `ViewState::loop_span` and `loop_seek`. `eventfull_player` loops by them
    (`Player::set_loop`, set by `drive`): no sound past the loop's end, the device's latency played out on the wall.
  - Where: `eventfull_view/src/{transport,state/mod}.rs` (`play_loop`, `toggle_loop`, `loop_span`, `loop_seek`),
    `eventfull_timeline/src/ruler/mod.rs`, `widget/{transport,shape}.rs`.
  - Tested: `eventfull_view/tests/it/transport.rs` (`a_loop_play_wraps_within_the_selection_until_paused`,
    `a_selection_changed_while_looping_loops_the_new_range`, `a_loop_backward_wraps_at_the_start_and_the_host_hears_where_to_seek`),
    `eventfull_player/tests/it/play.rs` (`a_loop_plays_its_span_again_and_again_with_no_sound_past_its_end`,
    `the_player_loops_a_views_selection`), `eventfull_timeline/tests/ui/transport.rs`
    (`ctrl_l_loops_the_selection_and_the_ruler_marks_it`), `tests/ui/shapes.rs`
    (`the_menu_loops_the_selection_and_stops_the_loop`), the ruler extras snapshots; the gallery's Loop play page.
- ✅ **TL-211 group-head-tooltip**
  - A group's name cut short to fit its head shows whole in a tooltip on hover; a name that fits shows none.
  - Where: `eventfull_timeline/src/window/chrome.rs` (`heads`, `group_head`).
  - Tested: `eventfull_timeline/tests/ui/view_lanes.rs` (`a_cut_group_name_shows_whole_on_hover`).
- ✅ **TL-213 host-items-lane**
  - A host's own items, such as labels a person edits, laid out as a track's event lane at every zoom: groups with
    their counts zoomed out, labels where they fit, nothing left out. `HostEvents` writes them into events tracks of a
    store in memory, once per revision, and answers pointing with the host's ids.
  - Rows: one, packed once items overlap, or given by the host with a head each. A given row is a track of its own,
    laid out alone in its band: a group holds one row's items, so every item keeps its row at every zoom and pan.
    Rows past the most drawn fold into the last.
  - A view lane hands its lane to the widget (`LaneView::events`), which draws it through the surface provider as a
    track's body, its texts and its focus.
  - Where: `eventfull_view/src/events/host.rs`, `events/rows.rs` (`RowIndex::given`),
    `eventfull_timeline/src/lane_view.rs`, `widget/views.rs` (`Pass::events`); the gallery's Host items lane page
    (`pages/host_lane.rs`).
  - Tested: `eventfull_view/tests/it/host.rs` (rows at every zoom, groups of one row, the fold, pointing, revisions,
    packed rows), `eventfull_timeline/tests/ui/host_lanes.rs` (rows while zooming, the card), the gallery's snapshot.
- ✅ **TL-214 view-head-tip**
  - A view lane adds to the card over its head, under its name (`LaneView::head_tip`): what its colours and rows
    say. The lane's i window shows it too (TL-261).
  - Where: `eventfull_timeline/src/lane_view.rs`, `widget/heads.rs` (`view_card`), `widget/views.rs`.
  - Tested: `eventfull_timeline/tests/ui/host_lanes.rs` (`the_heads_card_carries_the_views_tip`).
- ✅ **TL-261 one-lane-path**
  - A track's lane and a view lane go through one path, keyed by `LaneId`: one head painter (name, gear, i button), one
    heads loop with one card, one menu, one i window, one size, hide and pin.
  - The menu is one panel (TL-317), the same for both. A view's i window gives its id, its tracks and its `head_tip`.
  - A menu taller than the window scrolls, filling the window's height.
  - `Timeline::toggle_info`, `info_open`, `info_button`, `gear` and `info_rect` take any `LaneId`.
  - Where: `eventfull_timeline/src/widget/lane_id.rs`, `widget/heads.rs` (`Heads::frame`), `widget/lane_menu/mod.rs`
    (`show`), `widget/info.rs`, `widget/mod.rs` (`Content::any_head`).
  - Tested: `eventfull_timeline/tests/ui/view_lanes.rs`, `comments.rs` (the comment lane's menu, hide, unpin, i
    window, resize), `head_tools.rs`, `info.rs`, `widget.rs` and `heatmap.rs` (a scrolled menu, `menu_click`).
- ✅ **TL-202 view-lanes**
  - A lane a host draws from tracks of its choosing: a `LaneView` registered by `Timeline::set_view` under a string id.
    It goes through the lanes' one head, menu, i window, size, hide and pin path (TL-261), a size dragged on its edge,
    both orientations, the input map and the wheel, the cursor and its snap, the hover card from `hit`, a click's
    selection (its items, or its span over its sources), the overview strip and rows (TL-199). The view adds to the
    head's card (`head_tip`) and the menu (`actions`, `act`), not to the head itself.
  - The layout keeps a person's settings under the id (`Layout::views`, `ViewDef`, view wire `w5.7`); a def of a view
    not registered stays. Placement: pinned, after the track `ViewPlace::after` names, or first in its clock's group.
  - The comment lane (MRK-5) is a view, `COMMENTS_VIEW`; its cards and composer stay the widget's.
  - A view can name a path of groups it stands in (`LaneView::scope`), which fold as the lane groups do (TL-394).
  - Commands `lanes.hide_view` and `lanes.show_view` hide and show a view lane by id.
  - Where: `eventfull_timeline/src/lane_view.rs`, `widget/views.rs`, `eventfull_view/src/lanes.rs` (`place_views`),
    `layout.rs` (`ViewDef`), `command.rs`; the gallery's View lanes page (`pages/view_lane.rs`).
  - Tested: `eventfull_timeline/tests/ui/view_lanes.rs` (place, card, click, edge drag, wheel, snapshots both ways),
    `eventfull_view/tests/it/lanes.rs` (`place_views`), the gallery's page snapshot.
- ✅ **TL-201 clock-time-text**
  - A time on a clock reads as a clock time (`0:00:03.400`, `2 d 3:04:05.000`, the date on a Unix clock), with the
    digits the zoom tells apart. A duration reads as `120 ms`, `3.4 s`, `1 h 02 min`. No card or readout writes `ks`.
  - One writer of lengths of time over exact_units' `Field`. A still one (card, table, menu, ruler offset) has at most
    two decimals and a `~` where rounded; from a minute up its two largest units, `3 min 20 s`. A distance has its sign.
  - A live one (Δ, rate, view width, a held sample's age) keeps its digits and unit in place: up from 1 200 (72 s), back
    under 0.8. The readout bar's Δ has every decimal of its clock's tick, the ruler's three; `ViewState::held_extent`
    keeps them. A packet row's Δ has three digits at most, for its narrow column.
  - `clock_time` takes a `Moment`, `duration_exact` an `ExactTicks` (CORE-62). The view zooms to 1 fs; on clocks of
    1 ns or finer the ruler steps below the tick. `ViewState::set_span` far from the window's anchor re-anchors near the
    place that stays, so a femtosecond width is taken hours in.
  - A decoder's value in seconds reads as a duration from one minute up.
  - Where: `eventfull_view/src/time_text/mod.rs` (`clock_time`), `time_text/length.rs` (`TimeText`, `HeldLength`,
    `HeldExtent`), `series/scale.rs`, `decode/fields.rs`, `eventfull_timeline/src/card/mod.rs`.
  - Tested: `time_text/mod.rs`, `time_text/length.rs`; `eventfull_view/tests/it/arrange.rs`
    (`a_drag_and_a_zoom_move_nothing_beside_their_numbers`); `eventfull_timeline/tests/ui/hover.rs` (`cards_over_spans_and_points_show_clock_times`).
- ✅ **TL-324 one-size-writer**
  - Sizes in bytes and sample rates have one writer over exact_units' `Field`. A card's size has at most three digits, or
    its lane's, and a `~` where rounded (`~12.3 kB`); a label or a list has no `~`.
  - A size that changes up to a bound (free of a drive's size, copied of a project's, the overlay's memory band) keeps
    the bound's unit, decimals and width; one without a bound keeps one width from kB up.
  - Where: `eventfull_view/src/amount.rs` (`Size`, `SizeText`, `sample_rate`); used by `inspect/`, `decode/media.rs`,
    `holes.rs`, `overlay/`, `eventfull_timeline/src/overlay.rs`, `eventfull_locations_ui/src/text.rs`.
  - Tested: `amount.rs`; `eventfull_view/tests/it/media.rs`, `holes.rs`; `eventfull_locations_ui/tests/it/widget.rs`.
- ✅ **TL-352 pinned-cards**
  - P pins the card of the items under the pointer, else of the selected item, with every field. It stays where it is in
    the window while the lanes scroll and zoom, until Esc (the last one first) or its cross.
  - A thin dashed line leads to its item. Out of view, the line ends at the lane's edge with an arrow, the item's title
    and how far past the edge it lies; a long title is cut there, the distance never. Go to brings the item back, the
    title moves the card. It keeps its widest width while the cursor moves. Copy takes the card's text, its numbers
    plain with their unit (`4096000 Hz`).
  - A group's card lists every item, scrolling in at most 0.6 of the window's height, opened at the item under the
    pointer. Items are read as they come into view, so a group of millions costs what a short one does. A click on one
    goes to it. Copy takes the first 10 000 and counts the rest. A card whose items a memory bound dropped stays and says
    `dropped`.
  - At most `PINNED_CARDS_MAX` (8): one more closes the oldest. The foot of an item's card names P.
  - Commands: `card.pin`, `card.close`, `card.go_to`. Series values, holes and other cards are not pinned.
  - Where: `eventfull_timeline/src/widget/pinned/mod.rs` (`Timeline::pinned_cards`), `items.rs` (a group's list),
    `list.rs` (`ListLayout::items`), `card.rs` (the foot),
    `eventfull_view/src/command.rs` (`CardAct`), `state/mod.rs` (`take_card_acts`).
  - Tested: `eventfull_timeline/tests/ui/pinned.rs`, `widget/pinned/mod.rs`, `eventfull_view/tests/it/commands.rs`.
- ✅ **TL-182 steady-hover-card**
  - One card over the lanes: it stays up from one lane or item to the next, its content changed in place, under its
    lane beside the pointer's column (`eventfull_view/src/card_place.rs`, TL-55).
    It goes when the pointer leaves the timeline, or after
    `Motion::hover_grace` (150 ms of wall time) over nothing, with one repaint for its end.
  - A press, the wheel, a key that moves the view, a glide or an open menu puts it away at once. It comes back once
    the pointer rested for `Motion::still` (0.2 s). Else it shows in the frame the pointer reaches something, with no fade.
  - It stands still inside one item and follows the column over a series, a heat map or a stretch where nothing happened.
    Such a stretch takes the card of an item over only after `Motion::hover_grace`. Under a resting pointer it
    changes at most every `Motion::card_update` (0.2 s: five changes a second, about a glance per number); another
    thing under the pointer changes it at once. It keeps its item while the lanes scroll on, until that
    leaves the window.
  - An `egui::Area` on the tooltip layer in the theme's raised colour. Its size only grows while one subject (a series
    lane's values, or one range of a lane's items) stays under the pointer; another subject starts at its own size.
  - Where: `eventfull_timeline/src/widget/hover.rs` (`HoverPopup`), `widget/mod.rs` (`hover_card`,
    `Timeline::hover_popup`), `theme/mod.rs` (`Motion`).
  - Tested: `eventfull_timeline/tests/ui/hover.rs`.
- ✅ **TL-181 frame-layout**
  - The widget lays its draw list out in the frame that draws it, on the UI thread: each lane holds the store's
    newest sample at its place in the window drawn, playing, stepping, paused, panning and zooming. No worker.
  - A frame lays out only when its request or the store changed, or bins are left to build; it then asks for the
    next frame. `Timeline::settled` says the last frame kept its list.
  - Lanes new to the list or at a new scale get their bins built first, a lane a thread of rayon's pool, joined in
    the frame (`events::build_bins`); the lanes are then laid out in order on the UI thread, so nothing drawn
    depends on the threads.
  - Measured (bench `widget`, 24 threads): warm pans 0.3 ms (10 M events), 0.4 ms (packets), 0.8 ms (10 h series),
    8.7 ms (100 tracks, 65 lanes) a frame at the 95th percentile. 100 tracks open cold in one 44 ms frame
    (bins 21 ms on the pool; 96 ms on one thread).
  - Where: `eventfull_timeline/src/widget/list/mod.rs` (`ListLayout`, `build_bins`), `widget/mod.rs`; bench `widget`.
  - Tested: `eventfull_timeline/tests/ui/live.rs` `every_frame_of_a_live_run_draws_the_store_s_newest_sample`;
    `eventfull_view/tests/it/bins.rs` `bins_built_ahead_on_a_thread_leave_the_layout_nothing_to_build`.
  - Open: a 10 h series opens in one frame of 0.2 to 3.4 s, read from disk (TL-98).
- ✅ **TL-174 no-live-hold**
  - A line lane draws nothing past a track's last sample, also while a live run's edge lies past it: no dashed hold,
    no line. The cursor there still reads the last value held (TRK-2). A lane of bits still draws its last sample to
    the edge.
  - Where: `eventfull_view/src/series/mod.rs` (no `SeriesLane::holds`, no `SeriesLaneInput::covered`),
    `eventfull_gpu/src/series.rs`.
  - Tested: `eventfull_gpu/tests/it/series.rs` `a_live_line_lane_draws_nothing_past_its_last_sample`;
    `eventfull_timeline/tests/ui/widget.rs` `a_covered_series_ends_at_the_live_line_every_frame`.
- ✅ **TL-173 field-resolution**
  - The fields fallback writes no digit of a quantity finer than its resolution. An integer-stored quantity's is its
    step: the `Fixed` scale or the `Quantity` prefix.
  - A float's is its type's decimal digits (6 or 15) of the largest quantity of its dimension in the same struct,
    variant, tuple or sequence; without a larger one it is written as it is. A bundle declares no float precision.
  - A value under half its resolution is about zero in the step's or that neighbour's prefix: "≈0 mm", never
    "59 zm"; only a zero is "0 mm".
  - Where: `eventfull_view/src/decode/resolution.rs`, `decode/fields.rs`, `series/lane_digits.rs`.
  - Tested: `decode/tests.rs` `fields_write_quantities_to_their_resolution`.
- ✅ **TL-160 unit-kinds**
  - A unit whose symbol names several kinds takes an SI prefix by its kind (`DisplayUnit`, `SeriesLook::kind`): "g"
    of a mass is grams ("12.5 mg"), of an acceleration standard gravity (no prefix); with no kind, none.
  - The fields fallback writes `exact_units::Fixed`, `ww_si::Quantity` and `Point` fields with their unit in the
    lane's digits ("12.5 mg"); a packet's field puts prefix and unit in its unit column.
  - Where: `eventfull_view/src/series/units.rs`, `series/lane_digits.rs`, `decode/fields.rs`.
  - Tested: `units.rs` `g_takes_a_prefix_as_a_mass_and_none_as_an_acceleration`; `decode/tests.rs`
    `fields_write_quantities_with_their_unit`.
  - Standard gravity is exact_units' `StandardGravity`, written "g_n", which takes no prefix by exact_units' table;
    a bare "g" of a kind other than mass takes none either.
- ✅ **TL-159 edge-pan**
  - A drag along time (a scrub, a selection's drag, an edited item's) held past either end of the lanes pans the view
    that way, faster the further past, as a lane's edge past the lanes scrolls them (TL-135); the release stops it.
  - Where: `eventfull_timeline/src/window/mod.rs` (`edge_pan`, `past_edge_px`), `widget/mod.rs` (edited items).
  - Tested: kittest `tests/ui/edge_pan.rs`.
  - Open: no test drags an edited item past an end.
- 🐛 **TL-158 path-page-timing**
  - The gallery's "Path beside the timeline" page prints the measured path time (`eventfull_gallery/src/pages/xy.rs`),
    so `snapshots::every_page_as_a_snapshot` fails when a loaded PC changes the digits.
- 📋 **TL-151 grid-snapshots**
  - A track of 2D grid snapshots: cells with a value, a colour and edge flags, shown as a picture lane and, at the
    cursor, as a full grid beside the timeline; a step through changes.
  - Open: everything; the payload as a wire_weaver item (CORE) rather than a picture. First consumer gripandgo (a
    solver's wall map and flood-fill distances over a run).
- 📋 **TL-152 xy-geometry**
  - Timed geometry in the XY view (TL-150): points, segments and polylines with a style, shown for the cursor's time
    or a selection; the timeline lane shows when they exist.
  - Open: everything; first consumer gripandgo (rangefinder rays, collision points).
- 📋 **TL-153 series-axis**
  - The horizontal axis follows a monotonic series instead of time (distance along a path, cell index), so runs at
    different speeds line up; cursor and selection map back to time.
  - Open: everything; first consumer gripandgo (runs compared by distance travelled).
- ✅ **TL-155 bit-lanes**
  - A series of bits is a digital lane: a thin named row per channel, filled where set; zoomed out, a group of samples
    set and clear both is lighter. The cursor reads each bit as true or false.
  - Zoomed out, the lane folds ww_tape's bit summaries (`BitStats`, SUM-5) at the level an envelope would read;
    samples are read only where no node covers.
  - Where: `eventfull_view/src/series/bits.rs` (`BitRun`, `NodeList`), `eventfull_gpu/src/series.rs`;
    `eventfull_store/src/read/series_summaries.rs` (`NodeView::bits`); gallery page "Bits as a digital lane".
  - Tested: `eventfull_view/tests/it/series_bits.rs` (`a_long_track_of_bits_zoomed_out_draws_from_summaries`: no raw
    read); the gallery's page snapshot.
- ✅ **TL-156 view-settings**
  - A gear, a third button beside the orientation switch's → and ↓, opens a popover of view settings that the layout
    saves.
  - Its first setting is where the pointer puts the cursor (`Layout::cursor_snap`, wire w2.2): free by default, the
    nearest sample or item start of a chosen track, or the nearest multiple of a period (1 µs to 1 s) from tick 0.
  - A period snaps at once. A track snaps through the layout: the cursor moves when the next list answers.
  - Keys, commands and the playhead never snap; command `view.cursor_snap` sets it (IX-12).
  - No existing toggle moved into it: orientation, ruler style and follow stay where they are seen.
  - The popover holds its own open state, not egui's one open popup, so a dropdown in it opens over it.
  - Where: `eventfull_view/src/snap.rs`; `eventfull_timeline/src/widget/settings.rs`, `window/chrome.rs` (the gear).
  - Tested: `snap.rs` `a_period_snaps_to_its_nearest_multiple`; `tests/it/snap.rs`; `tests/it/commands.rs`
    `the_cursor_snap_is_set_by_command`; kittest `tests/ui/settings.rs` (`the_track_dropdown_opens_inside_the_popover`,
    `the_gear_sits_beside_the_orientation_switch`)
    and its `view_settings` snapshot.
  - A track on another clock snaps through its run's map, to the exact place (TL-396).
  - Open: the snap applies to clicks and cursor drags, not to the hover line.
- ✅ **TL-157 fixed-width-numbers**
  - A series lane's and a heat map's numbers stand still as they change: a place for the sign and for every integer
    digit of the range's larger bound, one count of decimals, one prefix. A value past the bound takes the room it
    needs.
  - `LaneDef::width` (wire w2.2) says what fills the unused digits: figure spaces (U+2007, the default) or leading
    zeros. Set in the lane menu ("Width") or by command `lanes.number_width` (IX-12).
  - It applies to the value at the cursor and the tooltip under the pointer. Ticks and range texts stand at their own
    width. No value is a dash in the number's width, its unit in place. A log axis' value keeps its width in every
    prefix.
  - Where: `eventfull_view/src/series/lane_digits.rs` (`LaneDigits`, `Steady`), `series/scale.rs` (`NumberWidth`,
    `Padding`), `series/cursor.rs`, `series/mod.rs`, `heatmap/mod.rs`; `eventfull_timeline/src/widget/lane_menu/numbers.rs`.
  - Tested: `lane_digits.rs` `a_number_keeps_its_digits_in_place`, `a_number_past_its_bound_takes_its_room`,
    `a_range_around_a_thousand_keeps_its_prefix`, `a_readout_over_decades_keeps_its_width`; `tests/it/series_steady.rs`
    (a live series); `tests/it/heatmap.rs` `the_pointer_moves_no_digit_from_row_to_row`; `tests/it/commands.rs`; kittest
    `the_lane_menu_sets_the_fill_of_its_numbers`.
  - Open: an events lane's labels and tooltips come from its decoder, which writes them at their natural width.
- ✅ **TL-161 lane-colour-families**
  - One lane palette in the theme, light and dark: twelve hues every lane may take and three warm and red hues of
    fault lanes. Any two entries stay apart in OKLab for normal vision and simulated protan, deutan and tritan vision;
    each keeps 3:1 against both lane backgrounds.
  - Each lane takes its own hue by its key: its producer's hint (`TrackHints::colour`, `ColourHint::named`, core wire
    w3.1), else its track's name; the same in every run. The six families (motion, sensors, commands, states, faults,
    neutral) only order the pick, faults alone take the fault hues. Lanes under one group header, or a lane and its
    layers, never share a hue while one is free, each channel of a lane counting (`colour::lane_colours`); a lane of
    several channels gives each the next hue, never a shade of one.
  - A hint may name its palette entry (`ColourHint::with_hue`). The lane menu or `lanes.set_colour` sets an entry or an
    own colour (`LaneDef::colour`, view wire w3.1); a click on the colour the name picks and `lanes.default_colour` return to the pick.
  - A lane of several channels in a custom colour steps each further channel 22 % toward white, or black for a light
    colour (Q170).
  - A state lane colours each state by its value's category, the hue at that place (`LaneColour::value`, Q171); a
    packet lane takes its colour as accent: group bars, brackets and ids, rows without a category.
  - Where: `eventfull_core/src/hints.rs`, `eventfull_view/src/colour.rs`, `eventfull_timeline/src/theme/mod.rs`
    (`Colors::palette`), `widget/lane_menu/look.rs`, `widget/layers.rs`; gallery page "Lane palette".
  - Tested: core `round_trip.rs` (`a_colour_hints_hue_reads_across_its_version`); view `tests/it/colour.rs`
    (`a_group_of_twelve_takes_every_hue`, `lanes_of_a_group_never_share_a_hue`, `a_lanes_channels_reserve_their_hues`),
    `commands.rs`; timeline `tests/ui/theme.rs` (`every_palette_entry_reaches_3_to_1_on_both_lane_backgrounds`,
    `palette_entries_differ_also_without_full_colour_vision`), `widget.rs`
    (`a_hinted_lane_draws_in_its_hue_and_the_menu_overrides_it`); gpu `colours.rs`, `packets.rs`.
- ✅ **TL-170 axis-colours**
  - Channels or lanes named as axes take x red, y green, z blue (vermilion, green and blue of the palette): x/y/z,
    u/v/w, roll/pitch/yaw, whole or as the last word (`accel_x`), and r/g/b whole. A triad counts where two of its
    axes are named; a quaternion's w takes none. Other channels of the lane take hues the axes left.
  - Applies to the channels of one series lane (`SeriesLane::axes`, `colour::axes_of`) and to the lanes of one group by
    their names; a person's chosen colour turns it off (`LaneHue::axes`).
  - Where: `eventfull_view/src/colour.rs` (`Axis`, `LaneHue`), `eventfull_timeline/src/series.rs` (`layer_colour`).
  - Tested: view `tests/it/colour.rs` (`names_name_axes`, `axes_take_red_green_blue`); timeline `tests/ui/theme.rs`
    (`axes_are_red_green_blue`).
- ✅ **TL-162 icon-lanes**
  - A series or a state track's lane draws as icons of its value, like a video's thumbnails: the lane menu's "Draw
    as" or `lanes.form` sets it (`LaneDef::form`, view wire w3.1). Other events tracks draw an icon at each item
    (TL-203); an edit track or a bytes track has the choice disabled, saying why.
  - Icons sit on multiples of the shortest 1-2-5 step that leaves an icon's side and gap, so a pan keeps each on its
    tick. Each holds the last sample or state at or before its tick, as the cursor readout does, up to the run's live
    edge, a stopped run's own end (TRK-2); a state only within its run's stretch (TL-180). Past it an icon shows no
    value (`tests/ui/run_end.rs`). The icon nearest the cursor shows the value at the cursor, outlined in the accent.
  - A renderer (`IconRenderer`) paints a value into a rect through an `IconPainter`, in the lane's colour and the
    theme's. `Decoders::register_icons` registers one by track label or item type; else `DefaultIcon` picks by what
    the track holds: a needle for an angle (the unit through exact_units, or the look's wrap), a dot in a box for x
    and y, a pose's heading as a tick, bits as dots, a state as its colour and name. A plain number has none (TL-341).
  - Where: `eventfull_view/src/icons/` (`lane.rs` sampling, `defaults.rs`, `paint.rs`), `series/units.rs`
    (`radians_per`); `eventfull_timeline/src/icons.rs` (egui painter), `widget/list/mod.rs`, `widget/lane_menu/look.rs`;
    gallery page "Icons along a lane".
  - Tested: view `tests/it/icons.rs` (step, pan, held value, live edge, cursor, states, registration, defaults,
    units, saved form), `commands.rs` (`a_lanes_form_is_set_by_command`); timeline kittest
    `the_lane_menu_draws_a_series_as_icons_and_back`; the gallery page's snapshot.
  - A renderer may read other tracks (`IconRenderer::inputs`, by label or type): the lane binds each to a track on its
    clock, and every icon reads each input's held value at its tick, up to that track's live edge
    (`IconValue::inputs`). `PointIcon::pose_of` draws a pose from a position track and a heading track.
  - A point's or pose's box spans its x and y channels only (`SeriesTrack::value_range`), never a heading's values;
    a range the host declares, or `PointIcon::with_bounds`, wins.
  - Tested also: view `a_renderer_reads_its_other_tracks_at_each_icons_tick`, `a_poses_box_spans_its_x_and_y_only`;
    timeline kittest `an_icon_lane_binds_its_renderers_inputs`.
- ✅ **TL-186 icon-data-pair**
  - A series or a state track's lane draws as icons and data: a row of icons (TL-162) at the lane's top (its left with
    time down), and the track as its kind draws it in the rest, lines or envelopes or bands. One slot: one time axis,
    one cursor, one hover; it hides, moves and resizes as one. The lane menu's "Draw as" offers it beside its kind and
    icons, and `lanes.form` sets it (`LaneForm::IconsAndData`, view wire w5.3).
  - Each row's size is a setting: the icon row's `LaneDef::icons_px` (default the theme's medium lane), the data row
    the rest of the lane's size; the menu sets both, disabled with a reason for a lane drawn otherwise. The data row
    keeps at least `PAIR_DATA_MIN_PX`.
  - Where: `eventfull_view/src/icons/mod.rs`, `layout.rs`; `eventfull_timeline/src/lane/layout.rs` (`icon_rows`,
    `lay_out_icon_row`), `widget/mod.rs` (`icon_row_px`, `Content::icon_row`, `Timeline::icon_row`), `layers.rs`
    (`plan` after the icon row), `widget/lane_menu/look.rs` (`rows`).
  - Tested: view `tests/it/icons.rs` (`a_pair_and_its_icon_row_are_saved`); timeline kittest `tests/ui/pair.rs`
    (`a_pair_draws_icons_over_the_data_on_one_axis`, `a_pair_shares_its_cursor_and_hover`,
    `the_lane_menu_switches_a_pair_and_back`).
  - Both rows end where the track's run does: past a stopped run's end or a live run's edge no icon shows a value and
    no band or line is drawn (TRK-2, `tests/ui/run_end.rs`).
- ✅ **TL-341 icons-only-where-they-fit**
  - A series of plain numbers has no icon that says anything of it: "Icons" and "Both" are off in its menu, with the
    reason. A layout saved with either draws the lane as lines, and its head says "no icon fits".
  - A renderer registered for its label or type turns both on (`IconRenderers::fit`, `Decoders::icons_fit`).
  - Where: `eventfull_view/src/icons/mod.rs`; `eventfull_timeline/src/lane/layout.rs` (`icons_fit`), `applies.rs`,
    `head.rs`, `lane_menu/mod.rs`.
  - Tested: `eventfull_view/tests/it/icons.rs`; `eventfull_timeline/tests/ui/applies.rs`.
- ✅ **TL-389 orientation**
  - A track's convention says how its numbers are an orientation: a quaternion, three angles or a matrix, which way it turns, the world's up axis, the frame and the mounting. The project keeps it at `settings/orientation/TRACK`; one edit puts it and an undo takes it back. It outlives its track and holds for every version of it.
  - Any convention becomes one unit quaternion (`Turn`), from the thing's axes (X its nose, Y its left, Z its top) to the world's. A turn about the up axis is not judged.
  - Names and units say a convention by themselves; four numbers without names never do.
  - An icon lane draws a series of 3, 4 or 9 channels, the fields of a struct's items, or three or four tracks beside each other, each read at the icon's tick, through a clock map where one exists. The cursor's icon turns the shorter way between two samples where the lane's readout interpolates.
  - A wrong length is drawn normalised with a mark, and the head tells it. No value, a gap and a length of zero draw a dash. A mirrored matrix, a convention that does not read, names its own track or one not there, and one of a newer version are told, never guessed, and a newer one is never replaced.
  - The lane menu's Orientation button, beside Draw as, puts or removes the convention; off, it says why. Tracks beside a track of one or two channels are looked for only while its menu is open. A group under Look changes it: form, order, each part's number, axes, unit, direction, world up and how the sensor sits. The track's info says it in words.
  - Where the mounting is at no right angle, a row above those of the sensor's axes says its roll, pitch and yaw to a tenth of a degree. Within 0.05° of a right angle the rows are marked instead.
  - A host's entries (TL-176) with `LaneActionGroup::Orientation` stand under these rows: settings and plain lines, checked, or off with a reason. A choice comes back as `TimelineResponse::lane_action`. A lane without a convention shows them in the group too.
  - A host takes the menu's change with `Timeline::set_path_writer` and writes it under its person, whose undo then takes it back. Without one the store's own actor writes it.
  - `IconPainter::model` draws the thing by its name. Without a model it draws three axes: an arrow with a tail for the nose, a ring for the left, a crossbar for the top.
  - A field's path names a place in an array, a tuple or a struct of unnamed fields (`q.0`), as filters and analyses take it too. Arrays of at most `ELEMENTS_LISTED_MAX` elements are listed (`eventfull_field/src/field/mod.rs`).
  - Where: `eventfull_orientation`; `eventfull_view/src/icons/orientation.rs`, `axes.rs`; `eventfull_timeline/src/lane/orientation.rs`, `widget/lane_menu/turns.rs`; gallery page A tumbling body; `eventfull_samples/src/attitude.rs`.
  - Tested: `eventfull_orientation/tests/it/`; view `tests/it/orientation_icons.rs`; timeline `tests/ui/orientation.rs`. Open: only the first of several orientations of a track is drawn and changed. The 3D model is TL-390.
- ✅ **TL-390 orientation-models**
  - An orientation's icon is a shaded 3D model, turned as the track says and looked at from where the axes are. A painter without a GPU still draws the three axes.
  - The built-in model tells its sides by shape and by colour: a long nose, a fin on top, an orange left side, a violet right one.
  - An app hands in its own with `GpuLanes::set_model(name, model)`, from triangles and edges in memory (`Model`, `Scene`, `Mesh`). The name is the track's label, with the orientation's own name after a dot where it has one. A name without a model shows the built-in one. A model with nothing to draw or a broken mesh is refused, and the name keeps what it showed.
  - `GpuLanes::set_track_model(track, model)` names one track by its id, before the name: tracks of one label show different models.
  - A model whose axes differ from the thing's is turned by the host before it is handed in.
  - Over an orientation's icons the hover card shows the thing 160 points large as it stands at the pointer, in the same frame. A series lane drawn as data shows it below its values. A series turns the shorter way between samples where the lane's readout interpolates; an item's turn holds until the next.
  - Numbers that say no turn draw as in the lane, with the reason in words below.
  - A track on another clock is read at its own tick there: through its map to the view's clock, or on the axis of its lane group. The card's time is on the view's clock, or on the group's own. In a hole of the map there is no model.
  - While a hand drags the playhead, the same card stands beside it at the first orientation lane in sight; not while it plays. The pointer's card goes first.
  - All new pictures of a frame go in one pass per page and model. A picture is kept by its model, turn and size, so a frame at rest draws and uploads nothing, and turns alone upload no triangles (`GpuLanes::model_stats`). The kept pictures take at most `MODEL_BYTES_MAX`, 64 MB; past it the rest of a frame shows the axes.
  - After a lost graphics device the app makes new `GpuLanes` and hands in the same `Model` again.
  - Where: `eventfull_gpu/src/models.rs`; `eventfull_timeline/src/models.rs` (`ModelProvider`), `widget/turns.rs`, `widget/list/turns.rs`, `card/lane.rs`; `eventfull_view/src/icons/lane.rs` (`IconLane::only`); gallery page A tumbling body.
  - Tested: `eventfull_gpu/tests/it/models.rs`; timeline `tests/ui/orientation_card.rs`.
- ✅ **TL-391 mapped-icons**
  - A lane in the view's group whose track is on another clock draws its icons through the map to the view's clock: a lane of icons (TL-162), of an events track's items (TL-203), and the icon row (TL-186).
  - Sampled icons stand at round times of the view's clock, as those of every other lane. Each holds the last tick of its track at or before it. An item's icon stands where the map puts the item's start. Inputs are read at the icon's own tick.
  - In a hole of the map no icon stands, and with the cursor there none shows a value. An icon does not count the items the map puts nowhere. Its ordinals may span them where it also stands for items after the hole.
  - A one-way map may show one time twice, so the lane says that instead of drawing icons, as an event lane does.
  - Where: `eventfull_view/src/icons/through.rs`, `icons/lane.rs`, `lane_map.rs` (`LaneMap::track_tick`); `eventfull_timeline/src/lane/layout.rs` (`lay_out_icons`).
  - Tested: view `tests/it/icons_through.rs`; timeline `tests/ui/orientation_card.rs`.
- ✅ **TL-392 own-clock-card-time**
  - In a lane group on a clock of its own (TL-23), the card over an item or a group and the pinned card (TL-352) state times on that clock: 7 s of a 1 MHz clock reads as 7 s. They state no distance from the cursor, which has no tick on that clock.
  - A pin's line leads to the item where the group draws it, and Go to brings it back. A flag or marker put on an item there is anchored to the item, its tick where the item is drawn on the view's clock.
  - Where: `eventfull_timeline/src/widget/list/mod.rs` (`OwnClock`, `DrawList::own_clock`), `widget/mod.rs` (`hover_card`, `edit_target`), `widget/hover.rs`, `widget/pinned/mod.rs` (`own_of`).
  - Tested: timeline `tests/ui/own_clock.rs`.
- ✅ **TL-393 refine-budget-test-flake**
  - The budget of a view (TL-378) was never passed: 348,160 of 400,000 bytes. The test also counted chunks that the lane had asked for in the harness' first window, 0 to 2 s, before the test set its own. A view that jumps drops such an ask, but a busy PC had already sent it.
  - `a_coarse_block_says_so_and_becomes_exact` had the same fault, and a busy PC could make its blocks exact before its first look.
  - Now the tests open in their own window (`Both::far_in`), and the link stands still until the coarse picture was looked at.
  - Where: `eventfull_timeline/tests/ui/remote/mod.rs`.
- ✅ **TL-394 signal-lanes**
  - Digital signals (CORE-274) draw as lanes of logic levels: 0 and 1 as a line with a filled 1, Z as a line at mid height, X and U hatched, weak levels lighter. A signal of several wires is a bus: a band with its value, in hex, binary or decimal, or by the names its definition gives.
  - A lane reads the signal by tiles of 256 columns, from summaries once a column holds more than a tick, and keeps them: a pan reads what comes into view. Columns with several changes draw as one busy stretch; an X or a Z in any of them is a mark at least 3 points long. What is not known is a gap with its reason, never a 0.
  - A bank gets its lanes by itself: a group of its label, a group in it for each scope, a lane for each signal in the bank's order. An older run with the same bank has a group of its own. The layout keeps hiding, sizes, pins and folds of them by stable ids.
  - A folded scope is one row that says where something in it changes, is at Z or is unknown, of up to 4,096 signals. At most 1,024 rows are open at once; a scope folded for room says so on its card, and a click opens it in place of others.
  - An app shows signals it picks in lanes of its own (`SignalLane`): several in one lane, in its order, from banks and from channels of a series of bits, as buses too. The bank's own lanes leave those out.
  - The card names the state under the pointer: the settled value of its instant with its name, since when, why a gap is there, and the signal's other names. Each lane writes its values beside the cursor. `[` and `]` go to the previous and next change.
  - A bank still being written draws as far as it is told. A bank on a clock without a map to the view's has a group on its own clock. Folded idle time and Fit all count banks as they count tracks.
  - Signals whose run counts another clock than the view's are read in ticks of their own clock, and placed through the run's map (`SignalRoute`). Three edges of a 1 ps or 1 fs clock inside 1 ns stand apart, are three jumps, and have their levels between them at the cursor. A click on a level selects it from edge to edge, exactly. This holds in a bank's lanes, in an app's lanes, where each signal may have a clock of its own, and in a folded scope, whose signals may count several.
  - Each segment of a map is a line of its own, drawn from a tick near the window. Time the map leaves out is a gap that says so; its ends are jumps. Over a jump of the clock that loses no tick the level goes on. Segments shorter than a point are drawn as one line. Past the last tick of its clock (2 h 33 min 43 s at 1 fs) a lane is empty.
  - Signals on the view's own clock are drawn as before, to the last bit.
  - Where: `eventfull_signal_view` (`route.rs`: another clock); painters in `eventfull_timeline/src/logic.rs` and `eventfull_gpu/src/logic.rs`; `eventfull_timeline/src/signals/`, `widget/banks.rs`, `widget/bank_reach.rs`; the gallery's pages "Digital signals" and "Signals an app picked".
  - Tested: `eventfull_signal_view/tests/it/`, `eventfull_timeline/tests/ui/signals.rs` and `fine_signals.rs`, `eventfull_gpu/tests/it/logic.rs` (every level at three zooms, both themes). Cost: `eventfull_benchmarks widget` with `CASE=signals`: 256 lanes over 10 million changes pan at 4 to 8 ms a frame; the pan adds 19 allocations to a still frame's, as it does over one series lane.
  - Limits: an app's lane on a clock without a map to the view's stands in the main group and says why it does not open. A signal given by `with_signal` is not in the strip of a folded scope. A group on a clock without a map has no values at the cursor and no jumps. A one-way map places no signal; the lane says so.
  - 📋 The runs of one bank joined into one lane. A signal's page in the inspector, its menu entries.
- ✅ **TL-395 keep-rules-in-lanes**
  - What a keep rule (CORE-277) does to a track, in its lane. A track without a rule looks as before.
  - A hole says why the data went, each reason with its own pattern, word and card: past the window, not judged, no room to keep, and kept but let go for a newer stretch. A crossed hatch has its lines twice as far apart, so it covers no more than the others. The card gives the rule's limit and names the judges that were behind.
  - Under the hatch of a hole lies what is left of its data, pale: of a series the band its samples lay in with the line of their mean, of items bars as high as a histogram's. The hole's word adds "overview only". The card says that the data is gone and only its overview is left, with how many of all items or samples were there and what the samples lay between.
  - The lane's range leaves room for what went, also a range lanes share. It follows the window or the track as before; a range set by hand stays. Angles that wrap draw no mean. Where the hole says it, the lane leaves out the older count of items dropped.
  - Open: lanes of states, icons, packets and of a number of each item draw no overview.
  - While the track is recorded a fine line stands where its window ends. Its card says that older data goes next.
  - A thin bar lies over each kept stretch, at the lane's near edge. Its card says who asked, for which item and why. A click goes to the item, or to the stretch where it is for none. A right click opens a menu: go to the item, let the stretch go.
  - The lane's head has a sign while a rule is in force, in the warning colour where something needs a look: a judge past half of its wait, data gone unseen, the recording stopped, kept data at its limit, stretches refused. Its card has the settings and the numbers of `Store::keep_now`, its menu keeps what just happened.
  - Keep by hand: `keep.selection` and the selection's menu keep the selected stretch, `keep.just_happened` (Shift+K) what every window holds now, up to the newest item (`Store::newest_start`). Hosts call `Timeline::keep_selection`, `keep_what_happened` and `let_kept_go`. Each is an entry an undo takes back; a stretch let go stays one more window, so an undo in that time loses nothing.
  - Of several runs, or more than 256 tracks of one, each has an entry of its own, so as many undos.
  - Who keeps by hand is the actor the host names (`Timeline::set_keep_actor`), else the editor's, else the store's own.
  - Bars that lie closer than a point are drawn as one: the shapes are bounded by the lane's length, not by the stretches. A lane's rule and stretches are read four times a second at most.
  - Limits: a lane with other tracks laid over it shows what its own track keeps; a lane that shows another run for a while shows none. The sign has no room on a narrow head, whose card says it instead.
  - Where: `eventfull_view/src/holes.rs`, `gone.rs`, `no_data/`, `keep/`; `eventfull_timeline/src/holes.rs`, `widget/keep.rs`, `widget/thing/keep.rs`, `head/mod.rs`; `eventfull_store/src/kept.rs`.
  - Tested: `eventfull_view/tests/it/holes.rs`, the unit tests of `keep/`; `eventfull_gpu/tests/it/holes.rs`, `overview.rs`; `eventfull_timeline/tests/ui/keep.rs`; `eventfull_store/tests/it/kept.rs`.
- ✅ **TL-396 exact-places**
  - The cursor, the skim, the selection's ends, snaps, jumps, steps and a play's start, loop and stop are exact points (`Moment`, CORE-62). They count the view's reference clock. Three edges of a 1 ps clock inside 1 ns are three stops, three snaps and two exact lengths.
  - Calls in whole ticks stay and see what they saw. A point is the tick at or below it; a range is the ticks around it (`MomentSpan::ticks`), so a reader in ticks misses nothing selected. The exact call has the same name with `_moment` after it.
  - Setting the tick that the cursor already stands at leaves its exact place, in `ViewState::set_cursor`, `drive` and `Shared::cursor`; `set_cursor_moment(Moment::at(t))` goes to the tick itself. `Shared::cursor_exact` counts only while it belongs to the tick in `Shared::cursor`.
  - A click, a drag and the skim land on a tick of the finest clock shown that the zoom tells apart (`ViewState::free_moment`). With the reference clock alone, that is the tick they always landed on.
  - A place converts through its run's map. One that the map rounds is used as rounded. One that it refuses, or that leaves the clock's range, is no stop, no snap and no cursor in a linked view (`OffMap`). It is never moved to the map's edge.
  - Still in whole ticks, as `eventfull_core` saves ticks: shapes (TL-207), edits of user items, the editor's clipboard and comments. So are the ends of runs and stretches, a run placed by hand on its track's clock, `view.go_to`, and the card where a lane has no data.
  - A layout saves no cursor and no selection. A host that keeps them has `MomentDef`.
  - Texts say exact places: the readout bar, the ruler's cursor flag, pointer tag and selection labels, jump tips, and the cursor's, selection's and play's cards. Between ticks a text has the digits the zoom tells apart, at least the clock tick's, `~` where rounded; on whole ticks it is unchanged. The bar, which has no screen to ask, takes a thousandth of the window as a point.
  - Lanes of digital signals take part with their own clocks (TL-394).
  - Open: the ruler's offset labels of markers count from the exact cursor, its comb labels from the tick. Comments, the item table and the inspector say the whole ticks they store.
  - Where: `eventfull_view/src/moments.rs`, `arrange/readout.rs`, `ruler/`, `card/text.rs`, `state/mod.rs`, `selection.rs`, `jump.rs`, `snap.rs`, `filter/next.rs`, `context.rs`, `through.rs`, `running.rs`; `eventfull_timeline/src/window/select.rs`, `widget/settings.rs`, `widget/convert.rs`, `widget/list/mod.rs`.
  - Tested: view `tests/it/fine_clock.rs`; kittest `tests/ui/fine_clock.rs`, on a 1 ps clock and at 2 h 30 min of a 1 fs clock; view `tests/it/readout.rs`.
- ✅ **TL-203 event-icons**
  - An events track of no states draws as icons (TL-162) and as icons and data (TL-186): an icon at each item's start, a span's or an instant's, drawn by the renderer registered for its label or item type, else the state's swatch. A donation's coin sits at the donation.
  - Icons never overlap: an item starting within an icon's side and gap after the icon before it takes none of its own; that icon counts it (`Icon::folded`) and shows a faint second frame behind it. The lane reads one item per icon, at most `ICONS_MAX`, however many the window holds.
  - Each icon has the room up to the next one (`Icon::room_px`, at most `ICON_ROOM_MAX_PX`), given to its renderer as `IconStyle::beside`: an amount beside a coin. The icon at the cursor is the nearest whose square holds the cursor, else the last whose item does; it shows its own item.
  - A renderer's inputs may be events tracks of no states: each icon reads the item that holds at its tick, a span to its end (`IconLane::read_input_events`).
  - An edit track draws its clips: its menu names the choice as not for it, saying why.
  - Where: `eventfull_view/src/icons/lane.rs` (`layout_events`, `read_input_events`), `icons/mod.rs` (`IconSource::Events`, `IconTrack::drawable`), `icons/paint.rs` (`IconStyle::beside`); `eventfull_timeline/src/icons.rs` (fold frame, room), `widget/list/mod.rs`, `widget/lane_menu/look.rs`.
  - Tested: view `tests/it/event_icons.rs`; timeline kittests `the_lane_menu_draws_events_as_icons_and_back`; `tests/ui/applies.rs`.
- ✅ **TL-163 clip-tracks**
  - An edit track (an events track of `Clip` items) holds clips as user items: a `Clip` plays ranges of source tracks
    over its anchors' spans, one anchor per track, so linked picture and sound are one item. The store refuses a
    malformed clip (`UserRefusal::BadClip`); the shape takes several sources, speed, effects (up to 4096), a parent and an
    author.
  - `Editor::place_clip`, `move_clip`, `delete`: one entry each, undone per actor (API-5); a clip never lies over
    another of its track (`IntentError::Overlap`); a drag moves every half alike. A picture source draws its frames
    (TL-38), a series its waveform (`Timeline::set_waveform` names one for a sound source), each through the map of its
    range onto the clip's span.
  - A clip without a colour of its own is framed and tinted in its track's; the accent marks the selected one.
  - Where: `eventfull_core/src/user.rs` (`Clip`), `eventfull_view/src/clips.rs`, `intent.rs`;
    `eventfull_timeline/src/widget/clips.rs`, `widget/edit.rs`; gallery page Clips; `SampleStore::with_clips`.
  - Tested: core `tests/it/clip.rs`; store `tests/it/user_layer.rs` (a clip with the most effects); view
    `tests/it/clips.rs` (place, move, remove, undo, redo, reopen); timeline kittest `tests/ui/clips.rs`. Open:
    clips on another clock than the view's (TL-112); a derived clip's drawing; unlink.
- ✅ **TL-164 blade**
  - The blade (B) stays picked until Escape: a click on a clip cuts it at the click on every track it lies on. A split at
    the playhead (Ctrl+B) needs no tool and cuts every clip under it. A host binds either key; neither is a mode for
    navigation.
  - A cut is one entry (`Call::EditItems`): the piece before keeps the clip's id, the piece after is new, both linked
    and with the name, colour, effects and parent. Each source is cut at the tick of its range its span reaches,
    rounded down to a source tick; a cut that would leave a source an instant is refused.
  - Where: `eventfull_core/src/entry.rs` (`EditItems`), `model.rs`; `eventfull_view/src/clips.rs` (`split_clip`,
    `split_at`), `intent.rs` (`EditIntent::Items`, `ItemChange`), `edit/mod.rs` (`Editor::edit_items`, `blade`,
    `split_at`); `eventfull_timeline/src/widget/edit.rs`.
  - Tested: core `tests/it/clip.rs`; view `tests/it/clips.rs`; timeline kittest
    `a_blade_cuts_a_pair_and_a_ripple_closes_the_gap_on_both_tracks`.
- ✅ **TL-165 ripple-delete**
  - Delete of a clip leaves a gap (lift); ripple delete (Shift+Delete) closes it: every later clip of the clip's tracks
    and of every sync-locked track moves back by the gap's length, all its tracks alike, so linked sound and picture
    stay in sync. One entry, one undo; a move onto a clip lying over the gap is refused (`IntentError::Overlap`).
  - Every lane is sync-locked by default; a lane's lock is turned off in its menu or by `lanes.sync_lock`
    (`LaneDef::sync_off`, view wire w5.2), keeping its clips in place unless the ripple starts on it.
  - `Editor::edit_items` changes several items in one entry for a host's own edits; an item changed since it was read
    is refused, not kept as a conflict.
  - Where: `eventfull_view/src/clips.rs` (`ripple_delete`), `edit/mod.rs` (`Editor::ripple_delete`,
    `set_unlocked`), `layout.rs`, `command.rs`; `eventfull_timeline/src/widget/lane_menu/mod.rs`.
  - Tested: as TL-164; view `a_ripple_leaves_an_unlocked_track_in_place`, `a_lanes_sync_lock_is_set_by_command`,
    `a_lane_saved_before_its_sync_lock_is_locked`. Open: user items of other lanes (markers, comments) moving with the
    clips; a ripple of a selected gap.
- ✅ **TL-166 trim-edges**
  - A clip's edge drags either way; what each source plays grows or shrinks with it at the clip's speed, rounded down
    to a source tick. It never plays past what its source's track holds (`IntentError::PastSource`), nor over another
    clip. The linked anchors whose edge lies with it follow; with Alt held only the dragged half moves, the item staying
    linked (an L or J cut). Edges snap to the playhead and other edges (IX-6). One entry per trim, one undo.
  - Where: `eventfull_view/src/clips.rs` (`trim_clip`, `source_reach`, `Edge`, `Trim`), `edit/gesture.rs`
    (`Gesture::Trim`), `edit/mod.rs` (`Editor::trim`, `begin_trim`); `eventfull_timeline/src/widget/edit.rs`.
  - Tested: view `tests/it/trim.rs`; timeline kittest `an_audio_clip_trims_both_ways_and_not_past_its_source`.
  - Open: a ripple trim that moves the later clips; a roll of two touching edges; a slip of the source under a clip.
- ✅ **TL-167 clip-clipboard**
  - Copy (Ctrl+C), cut (Ctrl+X) and paste (Ctrl+V) of the selected clip or user item with its children, pasted with
    its first tick at the playhead on the tracks it came from; duplicate (Ctrl+D) puts a copy right after it. An
    Alt-drag of an item moves a copy and leaves the item. Each is one entry, one undo; a clip pasted onto another is
    refused (`IntentError::Overlap`). A window's copy, cut and paste events reach the same commands.
  - Where: `eventfull_view/src/edit/clipboard.rs` (`Clipboard`, `deletes`), `edit/mod.rs` (`Editor::copy`, `cut`,
    `paste`, `duplicate`), `edit/gesture.rs` (`Gesture::copying`), `edit/keys.rs`; `eventfull_timeline/src/widget/edit.rs`.
  - Tested: view `tests/it/trim.rs`; timeline kittest `a_copied_pair_pastes_at_the_playhead`, `an_alt_drag_leaves_a_copy`.
  - Open: a selection of several items; paste across projects; paste onto other tracks; the lane cut, copy and paste
    of TRK keep their own commands.
- ✅ **TL-168 viewer-zoom**
  - The wheel over `FrameView` zooms the picture about the pointer, up to 64 times; a drag pans it; a double-click fits
    it again. The zoom is a view only; it changes no clip.
  - `eventfull_gpu::pictures::show_frame_view` is the widget; `paint_frame_view` paints the same zoom.
  - Where: `eventfull_view/src/frames/zoom.rs` (`PictureZoom`); `eventfull_gpu/src/pictures/viewer.rs`.
  - Tested: `eventfull_view/tests/it/frames.rs`; `eventfull_gpu/tests/it/viewer.rs`.
  - Open: the zoom is not kept in a layout; no zoom command or readout beyond the frame's note.
- ✅ **TL-169 sheet-bytes**
  - A lane's info window shows the track's bytes on disk with its share of its run, or its bytes in memory and "in
    memory only" for a run with no file.
  - A track counts every block it owns: its chunks and summary blocks, or a stream file of its own whole. The run's
    total on disk is its files whole, the project file's shared index, definitions and records included.
  - Counters, no scan: the chunk cache counts bytes per run and track (`ChunkCache::track_bytes`), the series blocks
    per track; the chunk blocks come from the directory, the summary blocks are summed once per refresh. A run being
    written grows as it seals.
  - Where: `eventfull_store/src/read/bytes.rs` (`TrackBytes`, `ChainReader::track_bytes`, `RunReader::bytes`),
    `src/read/events/explain.rs` (`EventReads::bytes`), `eventfull_timeline/src/lane/reads/mod.rs` (`figures`),
    `eventfull_view/src/inspect/overview.rs`.
  - Tested: `eventfull_store/tests/it/bytes.rs` (memory run, file run, live run); `tests/ui/widget.rs`
    `the_i_button_opens_the_track_s_overview`; `lane/reads/mod.rs` `a_run_being_written_has_its_bytes`.
  - Open: chunks a reader with neither a cache nor pieces in memory holds are not counted.
- ✅ **TL-171 expected-lanes**
  - A host lists the lanes it expects before their tracks are in the store (`Timeline::set_expected_lanes`): each an
    `ExpectedLane`, the track's identity, path, clock, relations and hints, and how its items will be stored. A track
    enters the catalogue only once a run that writes it opens, so a producer that waits or never runs has a lane only
    this way.
  - Each listed track not in the catalogue shows as a lane placed as its track's lane will be: its glyph and name
    muted, "no data yet" in its body and as its kind in the name's tooltip, a series lane at a series lane's size. Once
    the track is in the catalogue, its facts draw the lane; an empty list shows none. `Timeline::awaits_data` tells a
    host which lanes have no data, `head_rect` and `lane_rect` where they are.
  - Where: `eventfull_timeline/src/widget/expected.rs`, `widget/mod.rs` (`upkeep`, `expected_head`, `expected_body`),
    `widget/heads.rs`.
  - Tested: timeline kittest `tests/ui/expected.rs` (`an_expected_lane_shows_before_its_track_has_data`), unit
    `the_revision_moves_only_when_the_list_changes`.
- ✅ **TL-172 series-read-budget**
  - A series lane reads per point of its length at most `SeriesBudget::nodes_per_px` summary nodes (16) and
    `raw_bytes_per_px` bytes of raw samples (512), counted as the track stores a sample.
  - A host sets it in `TimelineOptions::series_budget`; layouts take it in `SeriesLaneInput::budget`.
  - Where: `eventfull_view/src/series/mod.rs` (`SeriesBudget`, `SeriesTrack::sample_bytes`),
    `eventfull_timeline/src/widget/list/mod.rs`.
  - Tested: `eventfull_view/tests/it/series.rs` (`the_raw_bound_counts_the_samples_bytes`).
- ✅ **TL-290 wave-reaches-newest**
  - A zoomed-out series lane of a run being written draws to its newest sample, first takes too. Its stored summaries
    trail it by the open chunk and the level-0 nodes still in the writer's tree (a 96 kHz stereo card: about 1.4 s);
    the raw bound read only the oldest of those, so the wave ended up to 0.9 s short.
  - The reader folds the samples past its stored level-0 blocks into nodes of every level as they come
    (`ChainReader::fold_series_tail`); a summary read takes them where no stored node lies. Past the raw bound the lane folds
    first, beside that bound (CORE-272), under it after drawing, within what the bound leaves. So the tail keeps up.
    A tail node carries its samples' flags (CORE-242); at most `TAIL_NODES_MAX` level-0 nodes.
  - Where: `eventfull_store/src/read/series_tail.rs`, `read/series_summaries.rs` (`visit_series_nodes`),
    `eventfull_view/src/series/mod.rs` (`fold_tails`); P2555#21dec-2342.
  - Tested: view `tests/it/series.rs` (`a_recording_lane_reaches_its_newest_frame`); store `tests/it/live_series.rs`
    (`a_folded_tail_reads_the_nodes_the_writer_stores`).
- ✅ **TL-177 sound-only-player**
  - A player without video (`PlayerInput::<NoVideo, _>`) plays a host's `SoundRead`, such as sound it makes from a
    run, over the extent the host's `ExtentSource` gives: a run's span.
  - A live extent (a run being written, its end at `Store::covered`) grows: the sound reader reads up to its end and
    waits there, play stands at the end without pausing and goes on as it moves. A closed run's end pauses play.
  - Where: `eventfull_player/src/extent.rs`, `no_video.rs`, `player/mod.rs` (`Reach`), `readers.rs` (`room_before_edge`),
    `shared.rs` (`set_edge`), `audio.rs` (`at_edge`).
  - Tested: `eventfull_player` `tests/it/live.rs`
    (`sound_only_play_stands_at_the_live_edge_and_goes_on_as_the_run_grows`,
    `seek_and_scrub_on_a_live_run_stay_within_its_edge`, `a_sound_only_player_drives_a_view_over_a_growing_run`).
- 📋 **TL-178 ruler-run-offset**
  - The ruler counts offsets from the start of the run under the cursor: an `OffsetReference` beside the cursor,
    window start, pinned tick and play start.
  - Why: a host that lays several runs one after another on one time axis wants each run's own time. `Pinned`
    replaces the cursor and play-start offsets and has no UI to unpin.
  - Where: `eventfull_view/src/ruler/` (`OffsetReference`, `Reference`).
- 📋 **TL-196 lazy-timeline-state**
  - The store timeline's state tracks numbered from page rows as `event_reads` are: its merge of layers and parts
    takes a state track's whole order, every page of its puts read on first look (TL-194).
  - Where: `eventfull_store/src/timeline.rs`, `parts.rs` (`state_part`).
- ✅ **TL-204 layer-source-badge**
  - A lane head shows where its layers come from (CORE-160): a badge naming the projects its layers' data lies in,
    the hidden and the missing ones counted; red for missing, amber for hidden, neutral for referenced. Its text folds
    from the names to a count to one fact to its icon, on a second line where the lane is tall enough. A head of one line
    has the icon alone before the gear, for hidden layers and for missing ones its light does not tell of; the name is cut.
  - A click opens the track's layers top first (`Store::stack`), a row per project (TL-327): its state, the time it
    covers, the project that put it; each opens alone, read only (`Store::referenced`, `TimelineResponse::opened`), or shows why not. Every
    project referenced is folded below. The host names projects (`Timeline::set_project_names`).
  - Why: a referenced layer is never hidden without being shown.
  - Where: `eventfull_view/src/sources.rs`, `eventfull_timeline/src/widget/sources.rs`,
    `eventfull_samples/src/references.rs` (`SampleStore::with_references`).
  - Tested: `eventfull_view/tests/it/sources.rs`, `eventfull_timeline/tests/ui/sources.rs` (snapshots
    `layer_badges.png`, `layer_opener.png`), `head_grid.rs` (`a_head_of_one_line_keeps_the_icon_of_a_pressing_badge`),
    `head_tools.rs` (`a_hidden_layers_badge_stays_on_a_head_of_one_line_beside_a_hosts_mark`).
- ✅ **TL-327 layers-by-project**
  - The layers list has one row for each project whose data the lane shows, where its topmost layer lies: its state,
    "38 shown · 2 hidden by bench" where its layers differ, and the time they cover, overlaps counted once.
  - Several layers of a project are in a closed fold, "40 runs of speech-model": each run's name or short id, state,
    times and peek buttons. A project with one layer keeps its peek buttons in its row and has no fold.
  - A list higher than the window scrolls inside it.
  - Why: a track written in pieces, one run each, repeated its project's row 40 times and hid the other project.
  - Where: `eventfull_view/src/sources.rs` (`LaneSources::groups`, `SourceGroup`),
    `eventfull_timeline/src/widget/sources.rs` (`group_row`, `run_row`); sample `ChunkedLane` in
    `eventfull_samples/src/references.rs`; gallery page "Layers by project".
  - Tested: `eventfull_view/src/sources.rs`; `eventfull_timeline/tests/ui/layers_list.rs` (snapshot
    `layers_by_project.png`), `sources.rs`, `layer_clocks.rs`.
- 📋 **TL-205 missing-only-lane**
  - A track whose every layer is missing has no lane: the catalogue takes a track's facts from a layer whose run
    reads, so its badge never draws and its missing project shows only in another lane's opener (TL-204).
  - Plan: a lane for it as an expected lane is drawn (TL-171), its head named from the project's entries, with the
    badge; and a project-level list of references outside any lane.
  - Where: `eventfull_store/src/catalogue/mod.rs` (`refresh`), `eventfull_timeline/src/widget/expected.rs`.
- ✅ **TL-206 hover-pick**
  - Zoomed in, the pointer picks the one item drawn under it: an item alone drawn at least the pick length long (6 pt,
    `Layout::pick_min_px`, set in the view settings) lights alone, its card and the host's links (`Timeline::hovered`)
    its own. Groups and shorter items show the beam: every mark holding one of their items lights, the card lists them.
  - The choice is per mark, so one lane picks a wide item alone beside a cluster under the beam. Of marks as near,
    the topmost drawn is picked; in a lane of rows, only the row under the pointer (TL-199).
  - The rest of the lane dims in the frame the pointer reaches an item, and the light follows it at once.
    `Timeline::set_spotlight(false)` leaves every lane as it is; the card tells the same.
  - While a button is held or a file is dragged over the window, no lane dims and no card opens or stays. Both come back
    `Motion::still` after the release or the drop.
  - Content that moves (follow, playback, pan, zoom, glide, scroll) dims nothing. The pick and `Timeline::hovered`
    answer at once all the same.
  - The delays left, all in `Motion`:

    | Value | Default | Why |
    |---|---|---|
    | `dim_settle`, `dim_ease`, `card_rest` | 0 ms | A wait or an ease reads as slow work; `Motion::eased` sets `dim_ease`. |
    | `dim_hold` | 100 ms | Crossing the few points between two marks does not flash. Another lane's light ends it at once. |
    | `still` | 200 ms | After a pan, a zoom, a scroll, a release or a drop the content counts as moving: a lane does not blink. |
    | `dim_live` | 2 000 ms | A live edge that steps about once a second does not blink. |
    | `card_update` | 200 ms | Numbers over one thing stay readable while they change. |
    | `hover_grace` | 150 ms | The card does not blink between neighbours, and the pointer can reach its buttons. |

  - The card keeps its item while marks slide past a moving pointer, until that rests or leaves the lane (TL-182).
  - Why: a group in one row spans items of the rows around it, so lighting what an item overlaps lit a whole region.
    Dimming at once made a lane blink as often as marks slid under the pointer.
  - Where: `eventfull_view/src/events/pointed.rs` (`EventLane::pointed`, `Focus`); `eventfull_timeline/src/surface.rs`
    (`Surface::focus`, `Spotlight`), `widget/calm.rs` (when it dims), `widget/mod.rs` (`under`), `widget/settings.rs`;
    `eventfull_gpu/src/events.rs` (`veil`); gallery page Pointing at items in rows.
  - Tested: view unit tests in `events/pointed.rs`; gpu `an_item_picked_alone_veils_the_group_beside_it`; timeline
    kittests `each_of_two_adjacent_items_is_picked_alone`, `zoomed_out_a_cluster_shows_the_beam`,
    `the_pick_length_is_the_layout_s`, `the_popover_sets_the_pick_length`; unit tests in `widget/calm.rs`, kittests
    in `tests/ui/calm_focus.rs`; gallery snapshot `page_pointing_at_items_in_rows.png`.
- ✅ **TL-207 shape-selection**
  - A selection may be drawn as a shape over the lanes: a rectangle, a lasso or a free stroke, beside the time range
    (`SelectTool`). A shape is kept in timeline terms, one piece per lane it crosses: the lane's track, a span of
    time, its extent across (fractions of the lane, or values on a series lane) and its outline (`shape::Shape`).
  - `Selection::shaped` keeps the shape with the items it covers; its range is the shape's span over its tracks, so
    a host that reads only the range or the items gets what the shape selected. A new range lets the shape go.
  - Keys: Alt+1 range, Alt+2 rectangle, Alt+3 lasso, Alt+4 stroke (`select.*`, rebindable in the timeline's key map).
  - A comment on a shape keeps its outline: one entry puts the thread's root and, as its children, a drawing per
    piece (`CommentWrite::Post`, `DraftOf::Thread`); a series piece names its values (CORE-162).
  - The widget: a tool strip and the selection's chip on the readout bar (`window/tools.rs`); a drag with a shape tool
    draws (each tool says on hover what it selects, and its key), and the sweep stays unrolled while a shape tool or shape is on. Escape, a click on an empty place or the
    chip's cross clears; Escape goes to the editor only while it has something to cancel.
  - A right click on the selection opens its menu: the host's entries (`set_selection_actions`, answered in
    `TimelineResponse::selection_action`), then comment on it (or the host's own entries, TL-365), play it, zoom to it, copy its times, clear it. A
    disabled entry says why. `select_shape` selects a host's shape as if drawn.
  - A thread whose root carries drawings shows them over their lanes while it is open (`widget/edit.rs`).
  - Where: `eventfull_view/src/shape.rs`, `selection.rs`, `input.rs`, `series/scale.rs` (`ValueMap::value`),
    `series/mod.rs` (`SeriesLane::values_at`, `across_of`), `comments/compose.rs`, `comments/write.rs`;
    `eventfull_timeline/src/widget/shape.rs`, `window/tools.rs`, `window/select.rs`; gallery `pages/shapes.rs`.
  - Tested: `eventfull_view/tests/it/shape.rs`, `tests/it/comments.rs` (`a_comment_on_a_shape_keeps_its_outline`);
    `eventfull_timeline/tests/ui/shapes.rs`, `tests/ui/comments.rs` (`a_comment_on_a_rectangle_opens_on_it`,
    snapshot `comment_on_rect.png`); gallery snapshots `page_a_rectangle_over_two_lanes.png`, `page_a_lasso.png`,
    `page_a_free_stroke.png`.
- 📋 **TL-208 shape-over-group-row**
  - A shape drawn over a group's row takes no piece there: only tracks' own lanes take pieces, so the members'
    items are marked on their own lanes and a group's row shows no outline. A range still selects over it.
  - Wanted: a piece per member under the group's row, drawn on the row while the group is folded.
- ✅ **TL-209 picture-step-pan**
  - A picture lane's rung, the frames or keys a tile stands for, comes from the frames counted over the points they
    cover, not over the window's: a window reaching past the first or last frame, or over frames whose place is still
    read, keeps the rung of its zoom. Before, a window following a playhead to a recording's end dropped a rung at the
    same zoom, every tile took a frame not yet decoded and the lane went bare.
  - Where: `eventfull_view/src/frames/lane.rs` (`Tiling::step`, `keys_covered`).
  - Tested: `eventfull_timeline/tests/ui/media.rs` `a_pan_past_the_last_frame_keeps_the_rung`.

- ✅ **TL-223 heatmap-lane**
  - A grid track of one fixed axis (a spectrogram's frequency) draws as a heat map: time along the lane, the axis
    across it, each point coloured by the highest level of the cells it covers, in the theme's colour map (TL-225).
  - Zoomed in, cells come from the grid's chunks at the space overview level no finer than a point; zoomed out in
    time, from the tiles' summary nodes no longer than a point. A layout reads up to a budget of blocks into a step
    cache (TL-231) and stands while the axis, the lane's size and the grid's index stay the same and nothing is pending.
  - The levels' range comes from the tile summaries: a power in dB from its maximum down to the noise floor, at most
    120 dB. The floor is a percentile (`HeatmapFloor`, the 5th by default) of the whole tiles' mean levels at the
    coarsest summary level with 64 nodes along time; a tile cut short by the grid's edge is left out. A grid of levels
    in dB (AX-26) takes the same rule, its means raised by 2.5 dB. A grid with negative values is linear, down to its
    minimum. A grid without a summary level yet (a run being written places its summary trees only at a piece's cut
    and at its close) takes the means of its chunks' tiles instead. Frequency ticks at round values; the pointer reads the coordinate and the
    level.
  - The timeline lists a grid track as `TrackShape::Grid` and draws its raster as an egui texture over the lane, a
    cell per point, nothing on the GPU. The head shows the axis' ticks at its edge toward the lane and the levels'
    range; the hover card reads the time, the coordinate and the level under the pointer. Jumps and the cursor's snap
    go to the grid's time steps. With time down the axis runs from left to right, its ticks wider apart.
  - A grid track of several layers draws each over its own ticks (TL-255); as a layer of an overlay lane it draws as
    any heat map.
  - Why: spectrograms of ice-crackle recordings (P2654) over time and frequency (P2555#6dec-1723b).
  - Where: `eventfull_view/src/heatmap/` (`layout_into`, `HeatmapLane`, `LevelRange`, `ColourMap`, `grid_neighbours`,
    `grid_nearest`); `eventfull_timeline/src/heatmap.rs` (texture, head axis), `widget/heat.rs` (head axis, hover),
    `lane/reads/mod.rs` (`Readers::heatmap`); `eventfull_store/src/catalogue/mod.rs` (`TrackShape::Grid`).
  - Tested: `eventfull_view/tests/it/heatmap.rs` over `eventfull_samples::grid::chirp_run`; `heatmap_levels.rs`
    `a_short_spectrogram_takes_its_range_from_its_levels` (live and closed, both precisions);
    `eventfull_timeline/tests/ui/heatmap.rs` over `SampleStore::with_spectrogram` (snapshots `heatmap_lane`,
    `heatmap_lane_down`); `eventfull_store/tests/it/grid_tracks.rs` `the_catalogue_lists_a_grid_track_as_a_grid`.

- ✅ **TL-231 heatmap-frame-budget**
  - A heat-map layout reads at most `HeatmapBudget::blocks` blocks (256 by default) and keeps the levels it read by
    time step, in units of 256 steps. Every read takes whole columns, oldest first; its bands of tiles across are read
    over as many layouts as the budget asks, the columns drawn once all are in. A pan or zoom over steps read before
    reads nothing. A window not read yet first reads a coarser summary level in whole columns, drawn where the window's
    own columns are not read; the lane says `pending` until the rest is in, the widget laying it out again each frame.
  - The raster takes its colours from a table of 4096 along the map; the axis ticks stay while the grid and thickness
    do. Steps past what every tile sealed are read again with the next index.
  - A read ends where its blocks end, so a block is read once. It takes only the steps every tile holds; the chunks
    stand in past the summaries' end. A new time step shows as a whole column, never its low rows first.
  - Why: a 45 s 192 kHz spectrogram drew frames of 100 ms and more in Scopewright (P2555#18dec-0037). Measured with
    `eventfull_benchmarks heatmap-lane` at 1920x300 points: pans 1861/228/169 ms (median, whole, a tenth, a
    hundredth) before, 13/8/7 ms of CPU after; the first frame still builds the grid index, some 0.5 s.
  - Where: `eventfull_view/src/heatmap/strip.rs` (`Strips`), `heatmap/mod.rs` (`fill`, `HeatmapBudget`);
    `eventfull_store/src/read/grid/mod.rs` (`GridBlocks`, `GridIndex::whole_end`, `blocks_meeting`);
    `eventfull_timeline/src/heatmap.rs` (`raster`), `widget/list/mod.rs` (pending heat maps).
  - Tested: `eventfull_view/tests/it/heatmap.rs` (`a_pan_or_a_zoom_within_what_was_read_reads_nothing`,
    `a_layout_past_its_budget_shows_a_preview_and_reads_on`, `a_grid_opened_at_once_fills_column_by_column`);
    `eventfull_timeline/tests/ui/grid_follow.rs` (`a_spectrogram_being_computed_draws_each_new_column_whole`,
    `a_spectrogram_catching_up_fills_whole_columns`); benchmark `eventfull_benchmarks heatmap-lane`.

- ✅ **TL-255 heatmap-layers**
  - A grid track with several layers, such as a spectrogram per recording on one sound track, draws every layer on
    its heat-map lane. Each column comes from the layer that owns its ticks; where none does, the lane stays empty.
  - Each layer is laid out on its own and keeps its own read cache. The lane's range is the hull of the layers'
    ranges, and the composed picture stands while no layer's version changes.
  - Why: a sound track of two files drew only the newest file's spectrogram (P2482#18dec-2345c).
  - Where: `eventfull_view/src/heatmap/layers.rs` (`layout_layers_into`, `HeatmapLayer`), `heatmap/colour.rs`
    (`LevelRange::hull`); `eventfull_timeline/src/lane/reads/mod.rs` (`grid_layers`, `Readers::heatmap`).
  - Tested: `eventfull_view/tests/it/heatmap.rs` `a_lane_over_layers_draws_each_over_its_own_ticks`;
    `eventfull_timeline/tests/ui/grid_follow.rs` `a_grid_of_two_layers_draws_both_on_one_lane`, both over
    `eventfull_samples::grid::LayeredGrid`.

- 📋 **TL-256 heatmap-layer-jumps**
  - Jumps and the cursor's snap on a grid track of several layers go to the time steps of the layer under them. Today
    they read the newest layer alone (`Readers::grid_first`, `neighbours`, `nearest`).

- ✅ **TL-257 lane-body-menu**
  - A right click anywhere on a track's lane body opens the lane's menu, as one on its head or its gear does. Over the
    selection the selection's menu opens instead; a right drag still zooms.
  - Where: `eventfull_timeline/src/widget/heads.rs` (`body_click`, `Heads::frame`), `widget/shape.rs`
    (`over_selection`).
  - Tested: `eventfull_timeline/tests/ui/head_tools.rs`
    `a_right_click_on_the_lane_body_opens_the_lane_menu_and_over_the_selection_the_selection_menu`.

- ✅ **TL-258 heatmap-colour-maps**
  - A heat-map lane's menu offers colour maps in place of the lane colour: the theme's, magma, red-purple, viridis,
    inferno, plasma, cividis and grey, each shown as a strip. The choice is kept in the lane's settings
    (`LaneDef::heat_map`, wire w5.20); reset goes back to the theme's.
  - Where: `eventfull_view/src/heatmap/colour.rs` (`ColourMap`), `layout.rs` (`LaneDef::heat_map`);
    `eventfull_timeline/src/widget/lane_menu/look.rs` (`colour_map`), `surface.rs` (`Layer::heat_map`),
    `heatmap.rs` (`paint`).
  - Tested: `eventfull_view/src/heatmap/colour.rs` `every_other_map_runs_dark_to_bright_end_to_end`;
    `eventfull_timeline/tests/ui/heatmap.rs` `a_heat_map_lane_s_menu_offers_colour_maps_not_a_lane_colour`, `each_colour_map_draws_the_lane_in_its_colours` (a snapshot per map).

- ✅ **TL-263 lane-layer-clocks**
  - An events or grid lane over layers on several clocks (CORE-196) draws each layer at its place on the track's
    clock, and so does a hidden layer a lane peeks at (TRK-23). An events layer reads its run through one mapped
    reader: times come out in the track's ticks, and a lower bound goes back to the run's. A grid layer lays out on
    its own clock through its route, then the lane's map. A series lane reads its layers as the store places them.
    A grid run now counts as a layer of its track, its extent
    from its time steps; before, the store took it for unreadable.
  - Where: `eventfull_store/src/placed.rs` (`LayerPlace`), `timeline.rs` (`TimelineTrack::place`, `Timeline::place`,
    `RunAt::grid`); `eventfull_view/src/events/layer_reads.rs` (`LayerReads`), `events/layers.rs`
    (`EventLayer::placed`), `heatmap/layers.rs` (`LayerClock`); `eventfull_timeline/src/lane/reads/mod.rs`
    (`layer_clock`, `peek_place`), `lane/layout.rs` (`lay_out_peek`); `eventfull_samples` (`placed_events`,
    `placed_series`, `LayeredGrid::placed`).
  - Tested: `eventfull_store/tests/it/layer_clocks.rs` `a_grid_on_another_clock_is_placed_by_its_route`;
    `eventfull_timeline/tests/ui/layer_clocks.rs` `an_events_layer_on_another_clock_draws_at_its_mapped_ticks`,
    `a_series_layer_on_another_clock_draws_at_its_mapped_ticks`,
    `a_peeked_layer_on_another_clock_draws_at_its_mapped_ticks`;
    `tests/ui/grid_follow.rs` `a_grid_layer_on_another_clock_draws_at_its_mapped_place`.

- 📋 **TL-224 heatmap-level-range**
  - The heat-map lane's levels' range set by the user: a floor and a top in dB from the lane's menu, kept in the
    layout, and a range taken from the window shown instead of the whole grid.
  - Why: on a recording of ice crackle (P2654, `cube_18_water22.wav`) the floor comes from the quiet band above
    24 kHz (−134 dB of a −134 to −31 dB range), far below the crackle band's: the crackles use the top of the map.

- ✅ **TL-225 heatmap-theme-colours**
  - A heat-map lane's colour map follows the theme, whose low end lies near the panel's background: on the light theme
    RdPu (ColorBrewer), white through pink to deep purple; on the dark theme magma, black through orange to pale
    yellow. Both change lightness one way throughout. The map is a theme token, `Colors::heat_map`, a host may set
    another; the theme follows egui's light or dark switch (`Theme::for_egui`), and a new map uploads the texture again.
  - Why: magma on the light theme drew a dark block on a white panel, its quiet floor the darkest part of the screen.
  - Where: `eventfull_view/src/heatmap/colour.rs` (`ColourMap`); `eventfull_timeline/src/theme/mod.rs`
    (`Colors::heat_map`), `heatmap.rs` (`paint`).
  - Tested: `eventfull_view/src/heatmap/colour.rs` `the_light_map_runs_from_near_white_to_dark`;
    `eventfull_timeline/tests/ui/heatmap.rs` `each_theme_draws_the_lane_in_its_own_colour_map` (snapshots
    `heatmap_lane`, `heatmap_lane_dark`).
- 🐛 **TL-228 core-quantity-fields-opaque**
  - The fields fallback shows an `eventfull_core` item with a quantity field (`Burst`) as opaque: the core's bundle
    leaves `exact_units`' definitions out, and `Decoders` does not put them back from a snapshot resolver.
  - Found by AX-23, whose filter takes a resolver (`eventfull_field/src/field/mod.rs`); `Decoders::decode_bundle` could too.
- ✅ **TL-230 hole-looks**
  - A lane draws each hole of its track with its kind's look, never as empty data: missing run, backfill missing,
    damaged, pruned, gap, dropped (CORE-184). A hole's card says why, since when on the track's clock, and for a drop
    the bound.
  - `TimelineTrack::holes` gives a track's holes known without reading a chunk; `EventLane::holes` and
    `SeriesLane::holes` mark them, neighbours of one kind within a point joined (`HoleMark`), `NoDataCard::hole`
    words them (TL-325).
  - Looks: a hatch leaning back for missing, incomplete and damaged data, leaning forward for dropped data, edges alone for
    a gap, a plain stripe for pruned items; the kind's word over it where it fits. The widget's hover card shows the
    hole's card. Damaged holes come from the chunks a lane's layers read around (TL-232).
  - A state track's gap is titled "Value unknown" (`EventLane::mark_state_holes`), of a run no put shows too.
  - Where: `eventfull_store/src/timeline.rs` (`TimelineTrack::holes`); `eventfull_view/src/holes.rs`;
    `eventfull_timeline/src/holes.rs`, `lane/reads/mod.rs`, `widget/mod.rs` (`hole_hit`); `eventfull_gpu/src/events.rs`
    (`holes`).
  - Tested: `eventfull_store/tests/it/evicted.rs`; `eventfull_view/tests/it/holes.rs`; `eventfull_gpu/tests/it/holes.rs`;
    `eventfull_timeline/tests/ui/hover.rs` (`a_pruned_track_s_hole_has_its_card`, `an_events_gap_has_its_card`,
    `a_state_gap_says_since_when_it_is_unknown`).
- ✅ **TL-232 damaged-hole-lanes**
  - An events lane reads around a chunk a read found damaged: the ticks its items start in are a damaged hole with
    its card, and the items after it show, numbered on. `EventReads::found_damaged` gives such chunks from the
    directory and the verdicts, reading nothing; each layer keeps up to `DAMAGED_CHUNKS_MAX` of them.
  - A chunk is found damaged by the first read of it. That layout fails, and the widget takes the lane's layers again
    and lays it out once more, at most `DAMAGE_FOUND_MAX` times a layout. Packet and state lanes read around it too;
    a state lane marks no hole, as with every hole kind, and a peeked hidden layer still fails on it.
  - Where: `eventfull_store/src/read/events/damaged.rs`; `eventfull_view/src/events/layers.rs` (`Part::cut`);
    `eventfull_timeline/src/lane/reads/mod.rs` (`layer_holes`, `forget_damaged`), `lane/layout.rs` (`around_damage`).
  - Tested: `eventfull_store/tests/it/verdicts.rs` (`found_damaged_gives_the_chunks_a_read_found`);
    `eventfull_timeline/tests/ui/hover.rs` (`a_damaged_chunk_is_a_hole_and_the_lane_goes_on`).
- ✅ **TL-235 head-cell-title**
  - The overview's head cell shows `Frame::title`, the project's name or source, cut to fit; its accessible label is
    the whole title, and a cut one shows whole on hover. Only an empty title shows "eventfull".
  - Where: `eventfull_timeline/src/window/chrome.rs` (`brand`).
  - Tested: `eventfull_timeline/tests/ui/window.rs` (`the_head_cell_shows_the_projects_title`,
    `an_untitled_window_shows_eventfull_in_its_head_cell`,
    `the_name_shares_the_overviews_row_and_its_tooltip_shows_the_title_soon`).
- ✅ **TL-236 project-colours-snapshot-flake**
  - Bug: `eventfull_gallery`'s `snapshots::every_page_as_a_snapshot` failed about 1 run in 2-3 on
    `page_project_colours`: the event glyphs of the two passes' lanes swapped colours, violet and slate.
  - Cause: `lane_colours` broke a tie between lanes of one name by `LaneTrack`, whose `ProjectId` is 16 random bytes.
    `AttachedPair` makes new projects each run, so either pass could take its key's hue first. llvmpipe was not the
    cause: its picture is the same bit for bit with any thread count.
  - Fix: lanes take hues in lane order (`lanes::lane_order`): a kept-apart project by the order it was kept apart
    (TRK-21), never by its id's bytes.
  - Where: `eventfull_view/src/colour.rs` (`lane_colours`), `eventfull_view/src/lanes.rs` (`lane_order`).
  - Tested: `eventfull_view/tests/it/colour.rs` (`lanes_kept_apart_take_hues_in_attach_order_not_project_id_order`).

- ✅ **TL-233 bar-parts**
  - The readout bar's parts are pieces a host places in a bar of its own: `BarParts` holds the readout's fields, the
    tool in use, the selection's chip and the width menu of one frame. `readout_ui` draws the fields cut to the room
    and `tools_ui` the chip, the tool buttons and the width button; the window draws its own bar with the same two.
    A host with tool buttons of its own leaves them out (TL-365).
  - `Timeline::set_own_bar(false)` hides the window's bar and gives its room to the lanes. `bar_parts` gives the parts
    of the last frame, and `ask_bar` takes what a click on the host's copy asked: a tool, a clear, the selection's
    menu or a width.
  - Where: `eventfull_timeline/src/window/bar.rs`, `window/tools.rs`, `window/width.rs`, `widget/bar.rs`;
    `eventfull_view/src/arrange/readout.rs` (`ranked_readout`, `fit_readout`).
  - Tested: `eventfull_timeline/tests/ui/host_bar.rs`.

- ✅ **TL-234 ruler-labels-across-zero**
  - Bug: on a clock without a calendar, a window across zero labelled every other tick of a level too fine for it.
    Labels on both sides of zero share no prefix, so they read whole and overlap. The first label in view set the
    phase of those kept, and the set flipped by half a step as it slid out, while a host followed its clock.
  - Fix: a window across zero also fits its level's spacing to its own labels, read whole. A window away from zero
    keeps the level its sample gives (TL-64); a vertical ruler too narrow for them keeps its labels elsewhere.
  - Where: `eventfull_view/src/ruler/mod.rs` (`label_level`, `WallSpec::signed`).
  - Tested: `eventfull_view/tests/it/ruler.rs` (`labels_keep_their_instants_while_the_window_slides_across_zero`,
    `a_window_away_from_zero_keeps_its_fine_labels`).
- ✅ **TL-238 unsaved-mark**
  - A lane an unsaved run (CORE-188) is put on draws a hatched band at its head, after a project's band (TRK-22),
    sized by `Sizes::unsaved_band_px`. Its tooltip says "not saved: kept in RAM, lost on close"; a click opens Save
    and Discard.
  - The band changes nothing in the store: `TimelineResponse::unsaved` reports `UnsavedChosen::SaveAsked` or
    `DiscardAsked` with the run, and the host saves or discards it through its own commands.
    `Timeline::unsaved_mark` gives where the mark was drawn.
  - Where: `eventfull_timeline/src/widget/unsaved.rs`, `widget/sources.rs` (`paint_unsaved`), `widget/mod.rs`
    (`track_head`); `eventfull_store/src/unsaved.rs` (`Store::unsaved_tracks`).
  - Tested: `eventfull_timeline/tests/ui/unsaved.rs` (snapshot `unsaved_mark.png`); sample `eventfull_samples::unsaved`.
- ✅ **TL-241 run-names-in-sources**
  - A host names runs (`Timeline::set_run_names`, a `RunNameHook`): a lane holding several runs of the open project
    that the host names, such as recordings placed one after another on one track, gets a neutral badge naming them,
    then counting them ("2 runs"). Each row of its opener leads with its run's name, and a hidden row says which
    named run hides it. Runs the host leaves unnamed count as before, so hosts that do not name runs see no change.
  - Where: `eventfull_view/src/sources.rs` (`ProjectNames::with_runs`, `SourceRow::run_name`, `Tone::Runs`),
    `eventfull_timeline/src/widget/sources.rs`.
  - Tested: `eventfull_view/src/sources.rs` (unit), `eventfull_timeline/tests/ui/sources.rs`
    (`a_lane_of_runs_the_host_names_names_them`).

- ✅ **TL-237 transport-bar**
  - The readout bar starts with the transport: play to the end of a recorded stretch or pause (Space), play all the way
    (Shift+Space) and jumps between the stretches' ends (TL-359), Stop, loop play of the selection (Ctrl+L), the
    play speed with a menu of speeds forward and backward, and the playhead's place in the run ("0:01.250 / 0:10.000").
    It is vhrd_egui's transport widget (TL-310).
    A control's card on hover (ve_theme's `Tip`) has its name, its keys, what a click does now ("Goes back to 0:01.000,
    where the last play began."), and while it is off the reason and what turns it on. `TransportBar` is a part of `BarParts`, and `transport_ui` draws it in a host's
    bar.
  - Stop (`ViewState::stop`, command `transport.stop`, unbound) pauses and puts the playhead back where the last play
    began; a cursor put while paused forgets that place. The widget reports Stop's move as a pointer's, a seek for a
    host's player.
  - A control that cannot act is disabled and says why: Stop before any play, Loop without a range, play while
    nothing can play. `Timeline::set_play_blocked` gives the host's reason (no sound device, no player); a view on its
    own clock without a run has none to play. While blocked, play pauses and the keys that start it do nothing.
  - `Timeline::set_transport_bar(false)` leaves the part out.
  - Where: `eventfull_timeline/src/window/transport.rs`, `window/bar.rs`, `widget/transport.rs`;
    `eventfull_view/src/state/mod.rs` (`stop`, `stop_to`), `arrange/readout.rs` (`run_place`).
  - Tested: `eventfull_timeline/tests/ui/transport.rs` (`the_bars_play_button_plays_pause_holds_and_stop_goes_back`,
    `the_speed_menu_plays_at_the_speed_picked`, `the_loop_button_loops_the_selected_range`,
    `a_blocked_play_disables_the_button_and_says_why`, `stop_and_loop_say_what_a_click_does_now`,
    `the_transport_bar_snapshot`), `tests/ui/host_bar.rs`
    (`the_host_s_play_button_plays_and_pauses`); `eventfull_view/tests/it/transport.rs` (`stop_*`),
    `tests/it/arrange.rs` (`run_place_counts_from_the_start_of_the_run`).

- ✅ **TL-364 under-area**
  - `Timeline::under_area` tells what lies under a rectangle of the screen as last drawn, or under a shape in it: the time it
    spans, the tracks touched, and per track its items (ordinals, ticks, text), each channel's lowest, highest, first and
    last value, and the values at the area's edges. At most `UNDER_ITEMS_MAX` items a track, the rest counted.
  - It reads nothing from the store, so it answers for the frame drawn; a sweep (TL-197) and folds are mapped as drawn.
  - `Timeline::items_under_pointer` names the items under the pointer, of a group those read nearest it, and says when a
    read is still out (`widget/hovered.rs`; tested in `hover.rs` and `remote/mod.rs`).
  - Where: `eventfull_timeline/src/widget/under.rs`. Tested: `eventfull_timeline/tests/ui/under.rs`.
  - Open: heat maps, picture lanes and clips are named without their contents.

- ✅ **TL-365 window-tools**
  - For a host whose selection tools draw over its whole window, with any number of timelines or none.
  - `Timeline::path_shape` takes a tool's kind and the pointer's path in window points. It answers with the shape the
    timeline's own tool draws for that drag (`PathOver::Lanes`), with the part on the lanes where the path leaves them
    (`Partly`), or with nothing. It answers for the frame last drawn.
  - `ToolButtons` are the tool buttons on their own. The host keeps the tool, gives it to each timeline
    (`set_select_tool`, at any frame; a drag goes on with the tool it began with) and turns the time range off with a
    reason. `set_own_tools(false)` takes the buttons out of the timeline's bar and `BarParts` and stops their keys.
  - `set_comment_entries` puts the host's entries where the selection's menu has Comment; `selection_action` reports the
    one chosen, and `comment_on_selection` opens the timeline's composer.
  - `set_ghost_pin` shows a hollow pin on the ruler and a dashed line across the lanes. After `pick_time(true)` the next
    click on the ruler or a lane comes back as `TimelineResponse::time_picked` and moves nothing; Escape ends it.
    Wheel, middle-drag and right-drag still move the window.
  - Where: `eventfull_timeline/src/widget/window_path.rs`, `widget/time_pin.rs`, `widget/shape.rs`, `window/pin.rs`,
    `window/tools.rs`, `window/select.rs` (`Ground`); `eventfull_view/src/shape.rs` (`clip_to_rect`).
  - Tested: `eventfull_timeline/tests/ui/window_path.rs` (snapshot `ghost_pin.png`); `eventfull_view/tests/it/shape.rs`.

- ✅ **TL-359 stretch-transport**
  - A recorded stretch is a time in which a lane holds data: of the lanes selected, else of all lanes shown. Stretches that
    overlap or touch count as one (`stretches::Spans`). The widget sets them each frame (`ViewState::set_stretches`).
  - The first play button, a plain triangle (Space, `transport.play_stretch`, `ViewState::toggle_play`), plays to the end of
    the stretch under the playhead, or of the next one, and pauses there; backward to its start. A gap passes in real time.
    After the last stretch it starts at the first. While anything plays it pauses.
  - The second, a triangle with a double tip (Shift+Space, `transport.play_pause`, `ViewState::toggle_through`), plays on
    through the gaps to the end of the run; also from a play of the first kind or a loop, without a stop. It is lit while it
    does, and a press then pauses. L and J play this way too.
  - Two jumps in place of the bar's rewind (Shift+[ and Shift+], `transport.previous_edge` and `transport.next_edge`,
    `ViewState::jump_stretch`) put the playhead at the nearest start or end and glide the window there. The jump back
    ends at the run's start; a click with Ctrl (Cmd on macOS) goes there at once. While playing, it passes over an edge
    crossed less than half a second ago.
  - A click with Shift, or Ctrl+Shift+[ and Ctrl+Shift+] (`transport.previous_lane_edge`, `transport.next_lane_edge`), goes
    to the nearest start or end of any one of those lanes, the others recording on or not (`EdgesOf::AnyLane`,
    `ViewState::set_lane_edges`). A button is off only while no click on it goes anywhere. Past
    `LaneEdges::STRETCHES_MAX` stretches it goes by all lanes together.
  - A host's player stops at the same tick: `Player::set_until`, which `Player::drive` sets from the view.
  - Where: `eventfull_view/src/stretches.rs`, `state/stretches.rs`; `eventfull_player/src/player/mod.rs`;
    `eventfull_timeline/src/widget/quiet.rs`, `widget/transport.rs`, `window/transport.rs`.
  - Tested: `eventfull_view/tests/it/transport.rs`, the unit tests of `stretches.rs`; `eventfull_player/tests/it/play.rs`
    (`the_player_stops_at_the_end_of_a_views_stretch`); `eventfull_timeline/tests/ui/transport.rs`
    (`the_jumps_go_to_the_recordings_ends`), `tests/ui/run_end.rs` (`a_jump_with_shift_stops_where_one_lane_does`),
    `tests/ui/transport.rs` (`space_plays_to_the_recordings_end_and_shift_space_all_the_way`).

- ✅ **TL-397 slow-play**
  - A speed is an exact ratio with a direction (`Speed::of`), from 1 ns of data per second to the top speed. Whole speeds
    play, step and read as before.
  - Shift+J (`transport.slower`, `Transport::slower`) goes one step slower in the same direction: 3, 2, 1, then 1/2, 1/5,
    1/10 and on. Below real time L and J turn round at the same speed; the key of the direction it plays in goes back up.
    Paused, Shift+J plays at 1/2.
  - Below the whole speeds, the speed menu has Slower, then 1/2, 1/5, 1/10 and each power of ten, forward. At 1 ns/s Slower is off with the reason.
  - A speed reads `1/5×` down to 1/100 and as data per second below that: `1 ms/s`, `1 ns/s`.
  - Below real time the playhead is the exact start plus elapsed time by the ratio, a `Moment` between two ticks (TL-396).
    Loops, stops at a stretch's end and linked views go by it. Whole speeds stay on whole ticks.
  - A host's player says with `Transport::set_slow_play` what it does: `Plays`, `Silent` (no sound) or `Refused`, the default.
    Refused speeds are off in the menu with the reason and never play. `eventfull_player` shows the picture at any ratio
    by the wall clock, without sound.
  - Open: sound below real time; slow speeds backward in the menu (J turns a slow play round).
  - Where: `eventfull_view/src/speed.rs`, `transport.rs`, `running.rs`, `state/stretches.rs`; `eventfull_player/src/player/mod.rs`;
    `eventfull_timeline/src/window/transport.rs`, `widget/transport.rs`.
  - Tested: `eventfull_view/tests/it/slow_play.rs`; `eventfull_player/tests/it/play.rs`
    (`slow_play_shows_the_picture_on_the_wall_clock_without_sound`); `eventfull_timeline/tests/ui/transport.rs`
    (`slow_play_by_key_and_menu_says_its_speed_and_its_end`, `a_player_of_whole_speeds_has_the_slow_ones_off`).

- ✅ **TL-240 derived-source-lines**
  - Resting the pointer on a lane head's i button (TL-143) draws a line to the head of each track it derives from, an
    arrow at the source, and one from each lane derived from it. The heads at both ends light up in the accent colour.
    Elsewhere on the head, its name included, no line shows.
  - A lane scrolled away ends its line at the edge of the lanes' heads, its name in a box there.
  - The relations are the runs' recorded inputs (CORE-87), read again when the project or the catalogue moves.
    A host names more with `Timeline::name_sources`, a relation it knows before any run records it (TL-230).
  - Where: `eventfull_view/src/lineage.rs` (`Lineage`, `links`); `eventfull_timeline/src/widget/lineage.rs`
    (`LinkDrawn`, `Timeline::lineage_links`); `eventfull_samples/src/store.rs` (`SampleStore::derived`).
  - Tested: `eventfull_timeline/tests/ui/lineage.rs` (`only_the_i_button_draws_the_lines`), snapshots
    `lineage_line.png`, `lineage_scrolled.png`.

- ✅ **TL-260 span-relation-lines**
  - A track derived from ranges of its source (AX-31: every run of it recorded a `TrackRead::range`) draws its
    relation line, arrow and lit head in `Colors::span_link`, apart from the accent of a whole-source relation.
  - Resting on the derived lane's i button also dims the source's lane outside the ranges, mapped to the view's clock
    through the clock graph; a range on a clock without a route leaves the lane undimmed.
  - Where: `eventfull_view/src/lineage.rs` (`Lineage::spans`, `Link::span`); `eventfull_timeline/src/widget/lineage.rs`
    (`dim`, `LinkDrawn::span`, `LinkDrawn::dimmed`), `theme/mod.rs` (`span_link`).
  - Tested: `eventfull_timeline/tests/ui/lineage.rs` (`a_span_relation_dims_its_source_outside_the_span`), snapshot
    `lineage_span.png`.

- ✅ **TL-259 selection-menu-submenus**
  - A host's entries of the selection's menu (TL-207) sit in the submenus their `LaneAction::menu` names
    (TL-226): "Analyse span ⏵ Spectrogram".
  - Where: `eventfull_timeline/src/widget/shape.rs` (`menu`), `lane_menu/host.rs` (`entries`).
  - Tested: `eventfull_timeline/tests/ui/shapes.rs` (`the_selection_s_menu_shows_a_host_entry_in_its_submenu`).

- ✅ **TL-243 lane-status-light**
  - A light in each track lane's head, after the unsaved band, shows its track's most pressing state: failed,
    computing, live, stale, unsaved, done. A ring fills as a computation goes; its card says each state and why.
  - The store says live, computing, done, stale and unsaved: `Timeline::progress` (`RunProgress`) gives a derived run's
    live edge (`RunWriter::cover_to`) against the ticks its inputs hold. A host sets what the store cannot, such as a
    failure and its reason: `Timeline::set_lane_status`, replacing the store's state of its kind.
  - `LaneState::Waiting` is a host's too: the recording waits for a device that is away, and since when. It stands for
    the store's live; the light is amber, the head says "waiting", and so do the info window and the inspector.
  - A derived run being written draws the stretch still to compute over its lane, its edge marked, "computing N %"
    where it fits. The spectrogram producer moves its run's edge on each `seal`.
  - A stale mark says which input or setting changed, and offers to compute again (TL-338).
  - Where: `eventfull_view/src/status.rs`; `eventfull_timeline/src/widget/status.rs`, `widget/list/mod.rs` (`statuses`),
    `lane/reads/mod.rs` (`store_facts`); `eventfull_store/src/lineage.rs` (`progress`); `eventfull_spectrogram/src/producer.rs`.
  - Tested: `eventfull_timeline/tests/ui/status.rs` (snapshots `status_*.png`), `eventfull_view/tests/it/status.rs`,
    `eventfull_store/tests/it/timeline.rs`, `eventfull_spectrogram/tests/it/main.rs`; sample `eventfull_samples::status`.

- ✅ **TL-245 head-menu-under-badge**
  - A right click opens a lane's menu anywhere on its head, the source badge (TL-241) included: the badge sat on an
    interactive widget of its own, which otherwise swallowed the head's hover and the click with it.
  - Where: `eventfull_timeline/src/widget/heads.rs` (`Heads::frame`): the pointer's own position decides, not the
    head's hover.
  - Tested: `eventfull_timeline/tests/ui/sources.rs`
    `a_right_click_opens_the_menu_over_the_badge_the_name_and_an_empty_spot`.
- ✅ **TL-370 live-until-the-track-stops**
  - A recorded track says "live: being recorded" only while a put shows what its run still takes. A track whose every
    put ends has stopped, though its run is written on: no light, "closed" in its window, and its card says so too. An
    open put lights it again. A computed run fills the span its put names, so it says "computing" until it closes.
  - The window reads its track's state from the store as the lane does, also for a track in no lane in sight.
  - Where: `eventfull_timeline/src/lane/reads/mod.rs` (`stopped`, `Readers::light_facts`), `widget/list/mod.rs`
    (`statuses`), `widget/inspect.rs`.
  - Tested: `eventfull_timeline/tests/ui/status.rs` `a_track_that_stopped_before_its_run_is_not_live`,
    `a_run_computed_over_a_span_still_says_computing`; `inspector.rs` `the_head_says_live_until_the_track_stops`;
    `info.rs` `a_track_that_stopped_before_its_run_is_not_live`.
- ✅ **TL-338 stale-says-why**
  - The card of a stale lane's light names each cause: the input or setting that changed, and how
    (`StaleCause`, `StaleWhy`). A result that only waits for its next live piece is not stale (CORE-104).
  - A click on the light computes the lane again where the host offers it: the `LaneAction` marked `recompute`, reported
    as `TimelineResponse::lane_action`. The card says so; off, it says why. A host that offers none shows the causes alone.
  - Where: `eventfull_view/src/status.rs`; `eventfull_timeline/src/widget/status.rs`, `reads.rs`, `heads.rs`.
  - Tested: `eventfull_view/tests/it/status.rs`; `eventfull_timeline/tests/ui/status.rs`.
- ✅ **TL-339 hidden-lanes-line**
  - While a lane is hidden, a line under the last head says how many: "2 hidden tracks". Opened, it lists each with its
    icon, colour and name; a click shows one where it stood, "Show all" all. A producer's hidden track says so.
  - A lane being hidden eases towards the line, and a notice offers Undo for 6 s. With time down or a strip of
    heads the list opens as a menu.
  - Where: `eventfull_timeline/src/widget/hidden.rs`; `eventfull_view/src/arrange/place.rs` (`HiddenRoom`).
  - Tested: `eventfull_timeline/tests/ui/hidden.rs`; `eventfull_view/tests/it/arrange.rs`.
- 🐛 **TL-247 chip-over-head-button**
  - The near "+N lanes" chip (TL-138) is drawn over the top of a head scrolled part way under the ruler, its i button
    included: the button is hidden but still takes the pointer.
  - Seen: `eventfull_timeline/tests/ui/lineage.rs` `a_source_scrolled_away_is_named_at_the_edge`, snapshot
    `lineage_scrolled.png`.
- ✅ **TL-251 scroll-lanes**
  - `Timeline::scroll_lanes(points)` scrolls the lanes across in the next frame, as far as they go, for a host's input
    that is not the wheel, such as a 3D mouse. Calls before a frame add up; time stays.
  - Where: `eventfull_timeline/src/widget/mod.rs` (`scroll_by`, taken where the lanes are arranged).
  - Tested: `eventfull_timeline/tests/ui/window.rs` `scroll_lanes_moves_the_lanes_and_leaves_time`.
- ✅ **TL-252 heatmap-cache-per-run**
  - A heat-map lane keeps the levels it read per grid, a track of one run. Before, it kept them per track: a lane
    laid out from another run of its track (a rerun, another file's spectrogram on the same lane) drew the earlier
    run's cells under the new run's steps. Scopewright showed a block where the sound was missing and a missing
    corner.
  - Where: `eventfull_view/src/heatmap/strip.rs` (`Strips::renew`), `heatmap/mod.rs` (`layout_into`).
  - Tested: `eventfull_view/tests/it/heatmap_levels.rs`
    `a_lane_laid_out_from_another_run_of_its_track_draws_that_run_alone`.
- ✅ **TL-264 heatmap-no-power-range**
  - A heat-map lane of levels leaves the nodes and blocks of no power, an i16 grid's least value, out of its range.
    Before, a spectrogram whose computed part was digital silence read the range -3277.8 to -3276.8 dB and drew a
    pale block. Scopewright showed it while its analysis ran.
  - Where: `eventfull_view/src/heatmap/range.rs` (`range_of`).
  - Tested: `eventfull_timeline/tests/ui/grid_follow.rs` `a_spectrogram_of_silence_so_far_reads_a_range_below_0_db`,
    over `eventfull_samples/src/sound.rs` (`SoundSpectrogram`: 45 s at 192 kHz computed a batch at a time).
- ✅ **TL-367 silence-no-level**
  - Digital silence is no level: its cells stay out of the average the colours start at, and out of its percentile.
    A summary node holding some silence keeps no count of it: it is left out while a node free of silence is there;
    where every node holds some, 64 of them at most, spread over the grid, are read cell by cell. The files stay as
    they are, and an old file shows the same. A grid of silence alone keeps the range -120 to 0 dB.
  - Where: `eventfull_view/src/heatmap/range.rs` (`RangeFold`).
  - Tested: `eventfull_view/tests/it/heatmap_levels.rs` `silence_between_noise_leaves_the_floor_at_the_noise`.
- ✅ **TL-368 heatmap-least-span**
  - The colours of a heat map in decibels span 60 dB at least, up from their low end: noise alone, some 13 dB between
    its floor and its top, stays dark instead of taking every colour. The host sets another least span or none
    (`Timeline::set_least_level_span`); a lane with levels of its own choice shows those alone.
  - Off decibels, volts say, a range spans a thousandth of its greatest value at least, around its middle: values around
    a constant are no picture of their rounding. Counts start at none as before.
  - Where: `eventfull_view/src/heatmap/colour.rs` (`LevelRange::at_least`), `heatmap/range.rs` (`HeatmapFloor::least`);
    `eventfull_timeline/src/lane/layout.rs` (`LaneAsk::of`).
  - Tested: `colour.rs` `a_narrow_range_goes_on_above_its_top`; `eventfull_view/tests/it/heatmap_levels.rs`
    `noise_alone_stays_dark`; `eventfull_timeline/tests/ui/heatmap.rs`
    `a_host_sets_the_least_span_of_a_lane_without_a_choice`.
- ✅ **TL-369 steady-live-colours**
  - While a grid grows a heat map's colours don't jump: the range opens at once to a louder value, else its ends move by
    a twentieth of its width at most for a second of data, 3 dB of 60 dB. Showing all levels, it opens at once to a
    lower one too. It settles on the range of the whole grid once the run is closed, and starts there in a new lane.
  - Where: `eventfull_view/src/heatmap/range.rs` (`RangeFold::shown`).
  - Tested: `eventfull_view/tests/it/heatmap_levels.rs` `a_growing_grids_colours_do_not_jump`.
- ✅ **TL-383 range-reads-whole-track**
  - A first frame read every sample of one track for its value range: 2,240 blocks (196 MB) in 2.5 s, in 6 of 44 runs on a
    loaded PC.
  - Why only sometimes: runs open beside the thread that draws (CORE-250), and the list kept the lane that came first where it
    was. Lanes that came above it left the list scrolled down, at other lanes from one opening to the next.
  - The list now stays at its start while runs open, unless it was scrolled. Where: `Timeline::show_in`, `widget/mod.rs`.
  - It holds no lane from the first frame on, before any list said what is missing, until the lanes that came have slid in.
  - Why so much was read: a track without summaries, or with NaN in its samples, had its range read sample by sample. Which of
    the two the real track is was not checked; no summary levels were lost in a race.
  - The range takes a node over NaN by its minimum and maximum. Only infinities and samples without summaries are read raw.
  - A call reads at most `RANGE_RAW_BYTES_MAX` (2 MiB) of raw samples in whole chunks, one chunk at least. The rest waits.
  - `SeriesTrack::read_range_on` reads on, once a layout, and the range widens. Until `SeriesTrack::is_range_whole`,
    `SeriesLane::range_unread` and `IconLane::range_unread` say so, and `Timeline::settled` is false.
  - Samples on another PC (TL-378): the lane is drawn on the range of what was read, and no frame is asked for until bytes
    come. `SeriesLane::range_waits` and `IconLane::range_waits` say why, and `Timeline::settled` is false.
  - The range goes on where it was when bytes come. A failed read keeps what its call read before.
  - An info window reads the whole range on its own thread. Where: `eventfull_view/src/series/range.rs`.
- ✅ **TL-378 lanes-over-another-pc**
  - No read of a frame waits for another PC: lanes, cards, the overview, the ruler, search marks and jumps read inside a `ReadView`.
  - A lane whose bytes are away draws what it has, moved with the view. A quiet band says `loading` over each stretch it lacks.
  - A new layout takes the lane's place once it is whole. The stretches beside the old one are laid out alone where they are here.
  - `the other PC is not reached` stands there while the link is down. What was read stays, and neither answer is kept as a fault.
  - Bytes that come ask for one frame; waiting asks for none. After a jump or a zoom, what is on screen is fetched first.
  - An answer lays out only the lanes that lacked some of it, each with the lanes that share its value range.
    An events lane asks for the chunks at both ends of its window in one layout.
  - Bins built on the thread pool read inside their lane's view. Over files of this PC nothing changes.
  - The first picture of dense events comes from the summaries: a block of 2048 items up to 32 points wide is drawn evenly
    over its length while its times are not here. It is coarse: a quiet wash and the word `coarse` lie over it, an error
    mark spans all of it, and `EventLane::coarse`, `Timeline::lane_coarse` and `SmallLaneAnswer::coarse` name it.
  - Late items (TL-388) count in the coarse block they start in. A click names them by their own run before it is exact.
  - Jumps, snaps, the card and exports read the exact chunk, never a place inside a coarse block.
  - Once the view stands still its coarse blocks become exact by themselves, up to `TimelineOptions::refine_bytes` a view
    (4 MiB; 0 for none): errors first, then unknown flags, warnings, and the nearest to the pointer.
  - A pan or zoom drops what was asked for that. What the budget does not reach stays coarse and marked;
    `Timeline::refining` is true while times are on their way. A view that follows a live run is not refined.
  - A small lane (TL-377) keeps its values and says the same; before its first value the words stand in place of its graph.
  - Where: `eventfull_timeline/src/widget/list/away.rs`, `src/away.rs`, `src/lane/reader.rs`, `src/lane/refine.rs`; `eventfull_view/src/away.rs`, `axis_move.rs`.
  - Tested: kittests `eventfull_timeline/tests/ui/remote/mod.rs`, `remote/asks.rs` (asks and layouts counted), over another PC in memory; `eventfull_view/tests/it/coarse.rs`.
- 🚧 **TL-377 small-lane**
  - One lane as a widget outside the timeline, for a panel (`SmallLane`): a measured value over time, drawn as the timeline draws it.
  - It starts at zero; fitted to the values and fixed bounds are the other scales. The last stretch up to now, or from tick to tick.
  - The lowest and highest value shown always stand in a strip at its end, with the unit, and never lie over the line.
  - Where the two read the same, one label stands in the middle; the strip keeps its width, so nothing moves when they part.
  - From zero it goes to a `reach` at least, where the host gives one: noise far below it stays a flat line.
  - A value the host names (`words`), such as low and high, is said by its name in place of the number.
  - On hover: a line at the pointer, a card with the value and its time, a line of help (`about`) where the host gives one, and a small button group where it has room.
  - A right click opens the whole menu. A choice that cannot be used stays, disabled with its reason. The host carries out what was chosen.
  - It shows values up to where its own track is written (`Store::covered_of`), else its run; a track of another device holds nothing back.
  - A writer says so in steps: the lane is live until that lies more than 1 s, or 2 pixels, behind now. Then it is quiet and keeps its last value.
  - After a gap the same value is a value again: the line goes on where the gap ends, though a state track writes no item for it.
  - All small lanes of a window share one `LaneReader` per store: a run is opened once, a write lays out the lanes of its track alone.
  - Missing: the reader, the layout, the drawing and the menu; the types, and the choices with their reasons, are there.
  - Where: `eventfull_timeline/src/small/`, `src/lane/` (one lane's reads and layout, which the timeline and the info window call too).
  - Tested: `small::choice::tests`; kittest `eventfull_timeline/tests/ui/small.rs`.
- ✅ **TL-371 range-free-of-chunks**
  - The colours of a growing heat map don't depend on how its writer cut the grid into chunks. Without a summary level
    yet the floor took one mean per chunk: a loud moment in a long chunk raised the floor over the noise around it, by
    46 dB in the test, and a loaded PC, whose chunks differ, drew other colours. The means are now over 4 steps each,
    from groups away from silence where there are some: a frame over a silence's edge is quieter than the sound.
  - Showing all levels, the lowest is that of the cells: a chunk holding silence is no longer left out whole.
  - Where: `eventfull_view/src/heatmap/range.rs` (`RangeFold::chunk`, `GROUP_STEPS`).
  - Tested: `eventfull_view/tests/it/heatmap_levels.rs` `a_growing_grids_range_does_not_depend_on_its_chunks`.
- ✅ **TL-265 heatmap-keep-grown-rows**
  - A heat-map lane of a growing grid keeps the levels of a unit read past the steps every tile held, and reads it
    again from a new index past the steps it holds whole. Before, each sealed batch dropped the unit, 256 columns, and
    read it again from the bottom band: a staircase of empty tiles, never filled while batches came faster than the
    frame budget read.
  - Where: `eventfull_view/src/heatmap/strip.rs` (`Unit::stale`, `Strips::renew`).
  - Tested: `eventfull_timeline/tests/ui/grid_follow.rs` `a_spectrogram_being_computed_keeps_the_rows_it_drew`.
- ✅ **TL-266 heatmap-summary-tail**
  - A heat-map lane drawn from summary nodes reads the steps past those every tile's nodes hold from the chunks.
    ww_tape's mux places a grid's last summary block once full or at the project file's close: a finished spectrogram
    in an open project drew its nodes alone, to step 8192 of 8485, and left the top right corner empty. Another cause
    than TL-252's, which a closed file shows.
  - Where: `eventfull_view/src/heatmap/mod.rs` (`fill`).
  - Tested: `eventfull_timeline/tests/ui/grid_follow.rs` `a_finished_spectrogram_draws_every_row_to_its_end`.
- ✅ **TL-267 heatmap-same-index-reads-on**
  - A heat-map lane reads a unit again only when a new index of its grid adds steps to it. Before, any new index,
    such as a reader refreshed by another run's writes, read a grid's last unit again from the bottom band: one that
    took more than a layout's budget never got its upper rows. Scopewright refreshes on every write to its store.
  - Where: `eventfull_view/src/heatmap/strip.rs` (`Strips::renew`, `Unit::held`).
  - Tested: `eventfull_view/tests/it/heatmap_levels.rs`
    `a_lane_read_a_budget_at_a_time_from_new_indexes_of_the_same_grid_reads_on`.
- ✅ **TL-262 ruler-dates-any-clock**
  - The ruler reads wall time as a UTC calendar on a clock of any origin whose tick 0 has a known UTC, such as a
    session clock counting from its start: `ViewState::set_wall_zero`, `RulerInput::wall_zero` (ns since the Unix
    epoch). Wall labels, the cursor flag, the prefix and the head cell shift by it; a day change shows the date.
    Offsets and folds stay as they are. The shift rounds down to a unit of the clock's grid.
  - Where: `eventfull_view/src/ruler/mod.rs` (`layout`, `utc_instant`), `state/mod.rs`;
    `eventfull_timeline/src/window/mod.rs` (`lay_out_ruler`); gallery page "A session clock across midnight" (`pages/ruler/rungs.rs` `session`).
  - Tested: `eventfull_view/tests/it/ruler.rs` `a_boot_clock_with_its_utc_reads_dates`,
    `a_32768_hz_boot_clock_with_its_utc_reads_dates`; `eventfull_timeline/tests/ui/window.rs`
    `the_ruler_reads_the_views_utc`; `eventfull_gallery/tests/it/ruler.rs` `a_session_clock_reads_its_utc`.
- ✅ **TL-269 lanes-grow-and-shrink**
  - A lane that appears grows in from nothing to its size; one that goes stays where it stood and shrinks out. The
    lanes after it move with it, eased at both ends. Lanes shown at the first frame appear at once. A lane back while
    it shrinks grows on from the share it kept. `Timeline::settled` waits for the motion to end.
  - `Motion::lanes` is its length, 0.25 s; 0 shows and drops lanes at once.
  - Where: `eventfull_view/src/lane_motion.rs` (`LaneMotion`); `eventfull_timeline/src/widget/mod.rs` (`upkeep`,
    `arrange`, the lane closure of `show_with`).
  - Tested: `eventfull_view` `lane_motion` unit tests; `eventfull_timeline/tests/ui/expected.rs`
    `a_lane_grows_in_and_shrinks_out`.
- ✅ **TL-270 heatmap-falling-axis**
  - A heat-map lane's fixed axis runs rising, its low end at the bottom (at the left with time down), or falling, its
    low end on top (at the right), for a list read from the top such as frames per identifier. Raster, ticks and the
    pointer's card follow it. The lane menu's "Low end" sets it, kept with the lane's settings
    (`LaneDef::fixed_axis`, wire w5.21).
  - Where: `eventfull_view/src/heatmap/direction.rs` (`AxisDirection`), `heatmap/mod.rs` (`HeatmapLaneInput`,
    `pointed`), `layout.rs` (`LaneDef::fixed_axis`); `eventfull_timeline/src/heatmap.rs` (`raster`, `paint_axis`),
    `widget/lane_menu/look.rs` (`fixed_axis`).
  - Tested: `eventfull_view/tests/it/heatmap.rs` `a_falling_lane_reads_its_low_end_at_the_top`;
    `eventfull_timeline/tests/ui/heatmap.rs` `a_falling_lane_draws_the_low_end_on_top` (snapshot
    `heatmap_lane_falling`), `the_menu_puts_the_low_end_on_top`.

- ✅ **TL-292 lane-channels-menu**
  - A series lane of more than one value per sample sets how it draws its channels from its menu: auto, overlaid on
    one scale, or a lane each, kept with the lane's settings (`LaneDef::channels`) and set by the `lanes.channels`
    command. Auto follows the host's look of the track, else its count. Disabled, saying why, for one value per
    sample, a lane shared with overlaid tracks, events and heat-map lanes. Stereo sound is a plain series track and
    goes the same way. The gallery's Series channels page shows it over a stereo and an eight-channel series.
  - Where: `eventfull_view/src/command.rs` (`SetLaneChannels`), `series/mod.rs` (`Channels::name`);
    `eventfull_timeline/src/widget/lane_menu/look.rs` (`channels`), `lane/layout.rs` (`LaneAsk::channels`);
    `eventfull_samples/src/store.rs` (`SampleStore::with_stereo`); `eventfull_gallery/src/pages/store.rs`.
  - Tested: `eventfull_timeline/tests/ui/widget.rs` `the_lane_menu_sets_how_a_series_lane_draws_its_channels`.

- ✅ **TL-294 heatmap-level-span**
  - A heat-map lane in decibels shows every level its data holds by default. Its lane menu starts the colours at the
    quietest area's average instead, or 60, 80, 90 or 120 dB below the top; the choices are disabled with a reason off
    decibels and kept with the lane's settings (`LaneDef::level_span`, `level_floor`, wire w5.27).
  - The host sets what a lane without a choice shows (`Timeline::set_levels_default`); the menu names it.
  - Where: `eventfull_view/src/heatmap/colour.rs` (`LevelsShown`, `LevelSpan`, `LevelFloor`, `LevelRange::of_stats`,
    `of_levels`), `heatmap/mod.rs` (`HeatmapFloor::levels`), `layout.rs` (`LaneDef::levels`, `set_levels`);
    `eventfull_timeline/src/widget/lane_menu/look.rs` (`levels`).
  - Tested: `eventfull_view/src/heatmap/colour.rs` `a_range_without_a_span_reaches_its_floor`;
    `eventfull_view/tests/it/heatmap.rs` `the_levels_shown_set_where_the_range_starts`; `tests/it/layout.rs`
    `a_lanes_shown_levels_read_back`; `eventfull_timeline/tests/ui/heatmap.rs`
    `a_heat_map_lane_s_menu_sets_the_levels_it_shows`.
- ✅ **TL-295 move-selection-by-drag**
  - A drag from inside the selected range, on a lane it covers, moves it along time with its length, tracks and items
    kept; one from an end moves that end, past the other too. Past the lanes' ends the view pans (TL-159). The pointer
    shows a hand or a resize arrow. Shift still extends, Ctrl scrubs, a drag beside the range selects anew.
  - A selected shape (TL-207) moves the same way with any tool picked and selects the items it covers there
    (`Shape::moved`). With a shape tool picked, a drag inside a range draws.
  - Where: `eventfull_timeline/src/window/select.rs` (`does`, `move_drag`), `widget/shape.rs` (`outlines`);
    `eventfull_view/src/shape.rs`. Tested: `eventfull_timeline/tests/ui/selection_move.rs`.
  - Open: a shape's edges do not resize; a moved shape selects only items on screen, so parts outside the window lose
    theirs.
- ✅ **TL-297 jumps-on-every-lane-kind**
  - `[` / `]` and a lane's end buttons step from the cursor, or from the view's middle while the cursor is out of view,
    and put the cursor on the next stop. The view moves only when it does not show the stop, the zoom kept.
  - Stops: events and states at starts, spans at starts and ends, series and heat maps at each sample or column once
    they lie 6 points apart (`DOTS_FROM_PX`). Closer, the first sample at each round time, 48 points apart or more
    (`CELL_PX`), so a step is always visible and lands on a real sample. Both edges of a gap are stops at any zoom.
  - Items within 3 points (`STOP_GAP_PX`) draw as one mark and take one step. Lanes on another clock step through its
    map; without a map, by the seconds into their group's window.
  - Where: `eventfull_view/src/jump.rs`, `state/mod.rs` (`ViewState::step_from`);
    `eventfull_timeline/src/widget/jump.rs`, `reads.rs` (`Readers::neighbours`), `list.rs` (`JumpAsk`);
    `eventfull_samples/src/kinds.rs`; the gallery's page "Jumps on every lane kind".
  - Tested: `eventfull_view/tests/it/jump.rs`, `heatmap.rs`; `eventfull_timeline/tests/ui/jump.rs`, a test per kind.
  - Open: a span's end is not found when more than 64 items start after it does and before the step
    (`OPEN_SPANS_MAX`).
- ✅ **TL-298 lane-menu-applicability**
  - Every lane's menu names the same settings. Those its kind can never use are one grey line of names, each saying why
    on hover; one that only the lane's state rules out keeps its row, disabled with the reason (TL-317).
  - A grid track is no icon track: a spectrogram whose saved layout says icons draws its heat map, where it failed.
  - Where: `eventfull_timeline/src/widget/applies.rs` (`LaneKind`, `Setting::why_never`, the one table), `lane_menu/mod.rs`;
    `eventfull_view/src/icons/mod.rs` (`IconTrack::drawable`).
  - Tested: `eventfull_timeline/tests/ui/applies.rs`, a lane of each kind.
- ✅ **TL-299 steady-heatmap-columns**
  - A heat map's columns are cut on a fixed grid of time, whole device pixels wide, so a view that follows a playing
    file moves the picture and never recolours it.
  - Where: `eventfull_view/src/heatmap/mod.rs` (`HeatmapLaneInput::pixels_per_point`).
  - Tested: `eventfull_view/tests/it/heatmap.rs` `a_view_moving_by_parts_of_a_pixel_keeps_its_columns`;
    `eventfull_timeline/tests/ui/heatmap.rs` `a_heat_map_slides_without_walking`.
- ✅ **TL-308 value-range-of-the-window**
  - A series lane's value range follows what the window shows, live too: to its min and max, or to round values. Fixed,
    the default, is the range of its rule (TL-45). Symmetric keeps zero in the middle of any range but bounds a person
    gave. Per lane, in its menu, kept with its settings (`LaneDef::auto_range`, `symmetric`, wire w5.28), set by
    `lanes.auto_range` and `lanes.symmetric`. Lanes on one range follow together, set on any of them.
  - Rows of channels each centre the range that follows on their own channel, all of one span: the channel that swings
    most sets it. Overlaid channels, lanes on one range, a symmetric or fixed range and a log scale keep one range.
  - The dashed zero line has a colour of its own (`Colors::zero_line`) and is in every row whose range holds zero. A
    row of several whose range leaves zero out shows "0" with an arrow at that edge; its tooltip says why.
  - A text of the scale without room is left out: both bounds stay, zero goes first.
  - Where: `eventfull_view/src/series/range.rs` (`AutoRange`), `axis_state.rs`, `scale.rs` (`ValueRange::tight`,
    `mirrored`), `mod.rs` (`SeriesLane::shown`, `axis_of`), `row_ranges.rs`, `zero.rs` (`Zero`);
    `eventfull_timeline/src/widget/ranges.rs`, `lane_menu/look.rs` (`value_range`), `scale_texts.rs`, `zero.rs`,
    `widget/zero_tip.rs`; `eventfull_gpu/src/series.rs`; the gallery's page "Value range of the window".
  - Tested: `eventfull_view/tests/it/series.rs`, `series_rows.rs`, `series_allocs.rs`;
    `eventfull_timeline/tests/ui/lane_range.rs`, `value_scale.rs`; `eventfull_gpu/tests/it/zero_line.rs`.
- ✅ **TL-340 value-range-eases**
  - A series lane's value range moves to a new one over `Motion::range` (0.25 s; 0 at once), slowing down to its end. What
    the lane shows stays inside from the first frame, so a live peak is never cut off.
  - The bounds written are those it moves to, from the first frame. Lanes on one range move alike. Bounds a person
    holds, a change between linear and log and a lane's first range are there at once.
  - Where: `eventfull_view/src/series/ease.rs` (`SeriesLane::ease_range`); `eventfull_timeline/src/widget/list/mod.rs`.
  - Tested: `ease::tests`; `eventfull_timeline/tests/ui/lane_range.rs`.
- ✅ **TL-310 segmented-controls**
  - Every group of buttons is vhrd_egui's segmented control (`ve_theme::segments`): time across, down and the gear; the ruler
    styles, each by a small picture, and follow; the tools; the view's width; the histogram's toolbar; the comments'
    state filter; the idle time choice. The transport is its transport widget (`ve_theme::transport`), in the timeline's colours
    (`Theme::segment_look`, `Theme::transport_colors`).
  - The transport gains Rewind (`ViewState::rewind`): the playhead goes to the run's start, in view; play goes on from
    there.
  - Where: `eventfull_timeline/src/theme/controls.rs`, `window/bar.rs`, `chrome.rs`, `tools.rs`, `transport.rs`,
    `width.rs`, `ruler/mod.rs`, `histogram.rs`; `eventfull_view/src/arrange/readout.rs` (`RunPlace`).
  - Tested: `eventfull_timeline/tests/ui/transport.rs` `the_jumps_go_to_the_recordings_ends`, `settings.rs`, `ruler.rs`,
    `host_bar.rs`; `eventfull_view/tests/it/transport.rs` (`a_rewind_*`), `arrange.rs`.
- ✅ **TL-321 neutral-picks**
  - A button that is on is turned round: the ink is its ground. These are the tools, the gear, scroll and follow.
  - What is picked stands on the neutral `Colors::wash`: the time selection, a selected lane's head and the cursor's icon. The
    accent is its thin edge, and the cursor.
  - The histogram's picked bars keep their grey over a thin red edge, the others fade.
  - Neutral texts: the histogram's picked range, the vernier ruler's span, an open thread with its tags,
    the count of anchors past a lane's end.
  - Where: `eventfull_timeline/src/theme/mod.rs` (`Colors::wash`), `theme/controls.rs`, `histogram.rs`, `ruler/mod.rs`,
    `comment_panel/`, `widget/comments/lane.rs`.
  - Tested: `eventfull_timeline/tests/ui/theme.rs` `what_is_picked_stands_on_a_neutral_ground`, `comment_panel.rs`
    `an_open_thread_and_its_tags_are_not_red`, `histogram.rs`
    `picked_bars_are_marked_by_a_thin_red_edge_only`, `comments.rs`.
- ✅ **TL-311 project-ends**
  - Every lane ends where the project does, in a torn edge: from the earliest start to the latest end of all its runs,
    in a lane or not, each through its clock's map. Past it is the theme's quiet outside: no lane, no band, no label.
  - While a run is written the end is the live edge, without a tear. A lane without a map to the view's clock draws no end.
  - Where: `eventfull_view/src/tape.rs` (`Tape`, `TapeEnds`), `eventfull_timeline/src/widget/tape.rs` (`TapeFinder`,
    `Timeline::tape`), `src/tape.rs` (the painter, labels held inside), `Colors::outside`; the gallery's page "Project ends".
  - Tested: `eventfull_view/tests/it/tape.rs`; `eventfull_timeline/tests/ui/tape.rs`, `run_end.rs`, `src/tape.rs`.
- ✅ **TL-312 heads-one-grid**
  - Every lane's head, a group's and a clock's too, is one grid: rail, the kind's icon, name, gear, i button, light, and
    the scale at the edge toward the lane. Nothing a lane has or lacks moves a part; a part without room hides.
  - Under the name: channel chips in their colours, the source badge, the state in words with the lane's facts
    (`eventfull_view::inspect::words::facts_line`), a heat map's colours. A cut text shows whole on hover.
  - Beside a host's widgets (TL-215) the words and the facts start on the next line where they would take more rows or
    break inside a word there; never where that cuts what shows whole.
  - The light's colour is the lane's state. Something computing fills a pie; a sector turns while the share is unknown,
    still under reduced motion (vhrd_egui DASH-5).
  - Where: `eventfull_timeline/src/head/` (`LaneHead`, `HeadGrid`, `HeadIcon`, `HeadState`, `scale`),
    `src/widget/head.rs`, `src/ruler/mod.rs` (`paint_clock_head`); the gallery's page "Every kind in every state".
  - Tested: `eventfull_timeline/tests/ui/head_grid.rs`, `facts_beside.rs`, `head_tools.rs`;
    `eventfull_gallery/tests/it/cut.rs`.
- ✅ **TL-313 lanes-fold**
  - A click on the arrow in the kind icon's place folds a lane to one line, 22 points by default
    (`Layout::folded_px`, 16 to 32): its name, light and one value. A drag of the lane's edge folds and opens it too;
    the head keeps its icon for the whole drag. The lane slides between both sizes.
  - A folded group's row shows its lanes in little, a strip each; a click on one opens the group there. An open group's
    row shows its name in faint ink at its right end and folds it on a click; a drag there is the lanes' own.
  - The layout keeps folds: `LaneDef::folded`, `ViewLaneDef::folded`. `Layout::lanes_stay_open` turns folding off
    (wire `w5.29`).
  - Where: `eventfull_timeline/src/widget/fold.rs`, `widget/overview.rs`, `widget/heads.rs`;
    `eventfull_view/src/layout.rs`, `lane_motion.rs`.
  - Tested: `eventfull_timeline/tests/ui/lane_fold.rs`, `resize.rs`.
- ✅ **TL-314 head-strip**
  - A switch in the corner steps the heads through full, names and icons; a drag on the column's edge sets the width.
    The two strips are 96 and 44 points wide (`Sizes::head_names_px`, `head_icons_px`), 22 high per tier with time down.
  - A strip's head opens whole beside it under the pointer, with its controls. Its light says its state on hover.
  - The arrangement keeps the step and the width (`HeadStep`, `heads`, `head_px`, wire `w5.29`).
  - Where: `eventfull_timeline/src/window/strip.rs`, `widget/strip.rs`; `eventfull_view/src/arrange/`.
  - Tested: `eventfull_timeline/tests/ui/head_strip.rs`.
- ✅ **TL-316 several-timelines**
  - Several timelines of one app stand apart. Every key goes to the active one: the last clicked, dragged, scrolled or
    given keyboard focus in the focused OS window. The wheel and drags stay under the pointer. While several show, the
    active one has a thin accent line along its top. A host asks and sets it (`active::active`, `takes_keys`, `set`).
  - A view with a place of its own (`ViewState::set_own_place`) keeps its window, cursor and transport; selection,
    hover and highlight stay shared. The active view leads: what other views read is its cursor and window.
    `link_windows`, a tick in the timeline's settings, puts all on one window; off by default.
  - What the lanes' painters keep between frames is the timeline's own (`Timeline::kept`), and so are the ids of all it draws.
  - Where: `eventfull_timeline/src/active.rs`, `kept.rs`, `widget/mod.rs` (`lane_scroll`, `set_lane_scroll`),
    `widget/settings.rs`; `eventfull_view/src/state/mod.rs`, `context.rs`.
  - Tested: `eventfull_gpu/tests/it/two_timelines.rs`.
- ✅ **TL-362 window-threads**
  - A timeline goes to a window on another thread, with an egui context of its own: `Timeline`, `XyView`,
    `HistogramView`, `GpuLanes` and `GpuPictures` are `Send`, checked as they compile. So are the views, writers and
    closures a host gives (`LaneView`, `CommentWriter`, `ClipWriter`, `LaneNotes`, `LaneActions`, `SelectionActions`).
  - `Timeline::moved(ctx)`, called after the move, makes textures and glyphs again and drops times of the old clock.
    View, selection, folds, undo, pinned cards and open windows stay; a read on its way wakes the new window.
  - The host brings what else a context holds: fonts, input presets, and `GpuLanes` made for the new renderer.
  - Timelines in windows of their own contexts share a `ViewContext`: the lead goes to the one with the focus and stays.
  - Limit: `active::last_active` and the settings' tick for linked windows know the timelines of one context only.
  - Where: `eventfull_timeline/src/widget/moved.rs`, `wake.rs`, `active.rs`.
  - Tested: `eventfull_timeline/tests/ui/moved.rs`, `inspector/read.rs`.
- ✅ **TL-317 lane-menu-panel**
  - A lane's menu is one panel on vhrd_egui's `ve_theme::menu` blocks, every setting in sight and a click away. It fits
    a window 700 points high for every lane kind (design: `docs/design/mockups/lane-menu`).
  - The header holds the lane's name, kind and colour, the computing mark while its job runs, and Pinned, the fold
    to one line (TL-313) and Hide as buttons. Then come the settings of what computed the lane, Analyse, Look and
    Numbers. The last lines name what the lane's kind can never use (TL-298) and hold Hidden (TRK-25), Reset size and
    Sync lock, disabled with a reason.
  - A host's entry says where it goes and how it is drawn: `LaneAction::group` (Analyse, or the settings of a computed
    lane by name), `picture` (`LanePicture`, lines and dots as data, the common ones as constants) and `control`: text,
    a tile for lanes of samples or of events, a choice in a row, a stop of a slider. One without them is a line of
    text under Analyse.
  - Tiles for the other input fold behind "for events" or "for samples". A choice or a stop keeps the menu open; a
    tile or a text closes it. A slider reports the stop it is let go at.
  - Where: `eventfull_timeline/src/widget/lane_menu/` (`mod.rs` the panel, `look.rs`, `numbers.rs`, `host.rs` the
    host's entries, `pictures.rs`), `widget/applies.rs`; gallery page "Lane menu".
  - Tested: `eventfull_timeline/tests/ui/lane_menu.rs` (a snapshot per lane kind, the host's controls), `applies.rs`.
- ✅ **TL-319 host-head-facts**
  - A host gives a lane's facts line its own words, in place of the track's own, and what they mean as names and values
    on a card (`Timeline::set_head_facts`, `HeadFacts`, `HeadFact`). A head without a line for them says them on its
    name's card.
  - Where: `eventfull_timeline/src/widget/head_facts.rs`, `src/head/lines.rs` (`PaintedHead::facts`).
  - Tested: `eventfull_timeline/tests/ui/head_facts.rs`.
- 🚧 **TL-323 ruler-hover-values**
  - Where a lane's value stands while the pointer rests on the ruler, as a pure function. It stands in the lane, beside
    the pointer's column where nothing is drawn; a heat map's at the lane's foot. Else at the end of the lane's head. Half a lane
    in view counts as that half; a folded group and a lane out of view have none.
  - Where: `eventfull_view/src/value_place.rs` (`value_place`). Tested: its unit tests.
  - Open: reading each lane's value under the ruler's pointer, and painting it.
  - Design: `docs/design/mockups/tooltips/README.md`.
- 🚧 **TL-325 no-data-cards**
  - A card for every stretch of a lane without data says why there is none and what would change it, as data. `Pointed`
    is what is known of the point; `Pointed::why` picks one reason, `NoData::card` words it.
  - Around the project: before it, after it, not yet, source missing.
  - In its data: a hole (dropped, pruned, damaged, missing, gap), not recorded, no data yet, reading (after 300 ms),
    nothing here.
  - Of a computed track: failed, computing. `NoDataCard::stale` is the card of a stale value.
  - A value from elsewhere is named as such. Data is promised after now only for a track being recorded.
  - Where: `eventfull_view/src/no_data/mod.rs`. Tested: its unit tests, one per state and one for the order of reasons.
  - `eventfull_timeline::card::no_data` draws it. The widget shows it over a hole (`NoDataCard::hole`), a gap between a
    series' samples and a band not recorded, titled with the lane's own word, and over an event lane where no item is:
    `No events` of a track without any, else `Nothing here` with the distance to the events on both sides.
  - In a lane that shares its place with others the card of their values stays while one of them has data there.
  - Where: `eventfull_timeline/src/widget/no_data.rs`. Tested: `eventfull_timeline/tests/ui/no_data.rs`.
  - Open: a card outside the project, and over an empty stretch of a lane on a clock of its own. Why a recording stopped
    (`Unrecorded::why`), a job's time left and where a source was come from the host.
  - Design: `docs/design/mockups/tooltips/README.md`.
- 🚧 **TL-328 track-inspector**
  - The i button opens an overview of the track: picture, three numbers, a line per section. A line opens the inspector
    window: contents, type, storage, provenance, time, all derived from the track, its type and the store.
  - Replaces the sheet of TL-143. Needs CORE-214, CORE-216.
  - Overview as data: `eventfull_view/src/inspect/overview.rs` (state, numbers, lines, picture axis, means read in steps).
    Tested: `eventfull_view/tests/it/inspect_overview.rs`.
  - The overview behind the i button: `eventfull_timeline/src/widget/info_card.rs` draws it, `info_read.rs` reads it off
    the UI's thread, again at most once a second while the store changes. Tested: `tests/ui/info.rs`.
  - Damage that a read of the overview finds is named, a grid's too. A line names at most 12 tracks or fields and says
    how many more its section lists.
  - Open: the picture of icons, clips and host pictures is empty.
  - Design and steps: `docs/design/mockups/inspector/README.md`.
- ✅ **TL-333 one-size-of-buttons**
  - Buttons that stand together have one size: the direction and settings buttons in the corner, and the buttons of the
    lane menu's rows, which fill the row in equal parts.
  - Where: `eventfull_timeline/src/window/chrome.rs`; the equal parts are vhrd_egui's `Segments::fill_width`.
  - Tested: `eventfull_timeline/tests/ui/heatmap.rs`, `transport.rs`.
- ✅ **TL-334 follow-below-styles**
  - The follow button is a button of its own below the three ruler styles, as large as the settings button. In a head
    too low for that it stands beside them; only the narrowest head draws it smaller. The head's texts keep off it.
  - Where: `eventfull_timeline/src/ruler/follow.rs`, `mod.rs` (`HeadPlan`).
  - Tested: `eventfull_timeline/tests/ui/transport.rs`.
- ✅ **TL-335 stops-from-a-list**
  - A slider of fixed steps in the lane menu moves by its handle only. A click on its number opens the list of steps,
    each with its reason where it is off; a pick there applies at once.
  - Where: `eventfull_timeline/src/widget/lane_menu/host.rs`; the widget is vhrd_egui's `StopSlider`.
  - Tested: `eventfull_timeline/tests/ui/lane_menu.rs`.
- ✅ **TL-336 neutral-focus-ring**
  - The ring of the keyboard focus on the timeline's buttons is thin and neutral, and shows for the keyboard only.
  - Where: `eventfull_timeline/src/theme/controls.rs`; the ring is that of vhrd_egui's `ve_theme`.
  - Tested: in vhrd_egui.
- ✅ **TL-343 type-tree**
  - An item type read out of its saved bundle, as data: its structure (fields, docs, units, since, variants, sizes and
    places in an item), and its `ww_self` entry as the file keeps it, with the entries it names, the bundle around it
    and any part as text. Both tabs of Type in the inspector (TL-328).
  - A type kept by name alone gets its fields from a bundle the caller has; its unit and stored number are read from
    the names where none is at hand. A part whose place or size depends on the value says so.
  - A bundle is untrusted: nodes, depth, text, rows and layout steps have limits, and what was left out is said.
  - Where: `eventfull_view/src/inspect/type_tree/`. Tested: `tests/it/type_tree.rs`, sizes against written values.
- ✅ **TL-358 known-types**
  - A type a file only names is shown as the program knows it. The program gives `Decoders::set_known_types` the
    definitions it embeds (`ww_api::snapshot_set!`) and its own name; eventfull names no crate of types.
  - The file's own definition always leads, also a damaged one: its error is shown. The program's is taken for the very
    crate version the file names, or where its wire version reads the file's. Else the page says both versions and shows
    no fields.
  - The inspector says where a definition came from, on both tabs of Type: "From this file." or "Known to Scopewright, not
    in this file.". A type the file's definition leaves out by name is filled in from the program and said so.
  - Every reader of definitions asks the same source: the fields of a lane, its card and table, the counts, the info
    card, the settings of Made from, and a filter's field through its resolver. Nothing is decoded before it is asked for.
  - A unit that a file written before AX-41 names by its symbol is found by it, for `exact_units` only.
  - Where: `eventfull_view/src/known_types.rs`, `inspect/type_tree/`, `eventfull_timeline/src/inspector/type_section/`.
    Tested: `eventfull_view/tests/it/known_types.rs`, `eventfull_timeline/tests/ui/inspector.rs`.
- 🚧 **TL-360 lanes-in-a-browser**
  - `eventfull_gpu` builds for wasm32; `webgl` puts WebGL2 beside WebGPU in one bundle, picked at start by `ve_gpu::web`.
  - The stores, views and lanes run in a page: `web-time` for the clock, the browser's random numbers for ids, reads on
    the caller, and a writer without a thread (ww_tape MUX-7). The app calls `eventfull_store::write_queued` once per
    frame.
  - Where: `eventfull_gpu/Cargo.toml`; `wasm = true` in `spirit_level.toml`, so `spl check` builds it.
  - Open: a picture test of the lanes in a browser under each backend.
- ✅ **TL-344 made-from**
  - How a track came to be, for the inspector (TL-328): the producers and tracks before and after it as a chain, its
    producer's settings by name, text and unit from the type the run saves (CORE-216), version and commit, what it read,
    which input is stale or gone, and what it wrote.
  - A file without a settings type says so; the chain is cut at 64 boxes and says so.
  - Its page draws the chain first; a box opens its track's inspector. Settings, inputs and results stand below as
    tables. A changed input takes the stale colour, a lost one red.
  - Where: `eventfull_view/src/inspect/made_from/`, `eventfull_timeline/src/inspector/made_from.rs`. Tested:
    `tests/it/made_from.rs`, on files real producers wrote, and `tests/ui/inspector.rs`.
- 🚧 **TL-345 inspector-window**
  - The window of TL-328: one per track, several open, always inside the app: a window of the system hides the lanes
    where the desktop keeps an app's windows in one group of tabs. Its head has the track's name, kind and state, and
    scrolls the lanes to it; its rail has the six sections, each with one fact, and takes the arrow keys. Escape closes
    it.
  - One read of the track as the window opens fills the rail's six facts, the same words whatever page is open. A live
    track's are read again while it grows, a closed one's with the catalogue or on a page that says the same.
  - A section is an `InspectorSection`, whose page reads the store off the UI's thread and only while open.
  - Type is built, on TL-343. Structure: fields that open level by level with units and texts, one item byte by byte,
    what is kept around the type; for a series or a grid its numbers and axes. `ww_self`: the record as kept, its numbers
    lead to their entries and back, any field as text to copy.
  - Storage is built: TL-349.
  - Where: `eventfull_timeline/src/inspector/`, opened by `Timeline::inspect`. Tested: `tests/ui/inspector.rs`;
    the gallery's Inspector page.
  - Overview is what the i button opens, drawn by the same painter over the page's width, with a higher picture and a
    finer time axis; a line or the picture goes to its section.
  - Open: a box of Made from opens its track in a window of its own; the design has it in the same window, with a way
    back.
- ✅ **TL-349 inspector-storage**
  - The Storage page of TL-345: where a track's bytes are, from CORE-217's walk of its file and the store's explain.
  - `StorageReader` reads it, on while the run is written, bounded at any length: the file as cells of equal bytes, the
    track's chunks numbered with their times, a strip of chunks a run along time, summary levels, a grid's chunks over
    its axis, bytes by column and codec, bytes by owner. Damage counts once a read has found it.
  - Figures: the file line after line, the runs' strips along time with each chunk's state, a grid's chunks over its
    axis, two tables. A chunk under the pointer lights up in both pictures; a click moves the cursor to its start.
  - Where: `eventfull_view/src/inspect/storage/`, `eventfull_timeline/src/inspector/storage/`. Tested:
    `tests/it/storage.rs`, `file.rs` over a million chunks, `tests/ui/inspector.rs`.
- ✅ **TL-346 track-time**
  - When a track's data is and by which clock, for the inspector (TL-328): the clock's origin and rate, its maps to
    other clocks with error, drift and source, a strip per layer with the newest on top, and every hole by its kind.
  - No data is read for it, so damage shows once a read found it, a grid's once for all blocks over the same time.
    Marks, rows, layers and maps have limits, and what was left out is said.
  - Its page draws the strips over one axis, holes as the lanes draw them. A click on a strip or a hole's row moves
    the cursor there, through the map between the clocks.
  - Where: `eventfull_view/src/inspect/time/`, `eventfull_timeline/src/inspector/time.rs`. Tested:
    `tests/it/inspect_time.rs`, `tests/ui/inspector.rs`, and beside the code.
- ✅ **TL-348 inspector-contents**
  - What a whole track holds, as figures. Events: the items along time as high as their first number, items a second,
    and for their length, the quiet between them and each field how the values spread. Series: each channel's envelope
    and rms, the quiet part drawn higher, the largest sample close up, the samples by value, and the numbers over all.
    Grid: per axis a heat map and the mean and the most along it, and the cells by value.
  - The time runs to the end of the last item, sample or step. Items that all start at one time give no rate; an
    infinite or NaN sample is a gap. Unread and dropped data is said at the foot, never taken for quiet.
  - Names, texts and units come from the track's definition and its type's bundle, so a new item type needs no code.
  - A window has one count for its sections: Type shows from it, beside each field, the values it takes in this track.
  - The count runs off the UI's thread while one of them is open: a blue bar, what is counted so far, Cancel. Both
    closed, an unfinished count stops and a whole one keeps its figures. A live track counts on, laid out four times a
    second.
  - Where: `eventfull_view/src/inspect/contents/` (`Subject`, `Figures`: laid out, no egui),
    `eventfull_timeline/src/inspector/contents/` (`count.rs` the job, `tally.rs` the one count of a window,
    a painter per kind of track).
  - Tested: `eventfull_view/tests/it/contents.rs`, `eventfull_timeline/src/inspector/contents/tests.rs`,
    `eventfull_timeline/tests/ui/inspector_contents.rs`.
- ✅ **TL-350 value-cards**
  - The card over a lane of values has the order of every card (TL-55): title and value, time, distances, rows.
  - Series: one channel's value beside the title, else a row per channel in its colour, four at most, then "4 of 12
    channels". The rows keep the lanes' order and stand still; the one nearest the pointer is marked.
    Zoomed out the least, mean and most of the samples under the point, and how long a point is.
    The unit stands by the value at every zoom.
  - A line of bits: its level and from when to when it holds, period and duty where it repeats, the other lines' levels,
    a dash for one of both.
  - Heat map: the level, the cell's time and coordinate and its size; zoomed out how many cells share the point.
  - Histogram over time: the items of the bin, their share of the window's, and how many that has.
  - The ruler says the pointer's time at once, over the hover line: the digits the zoom tells apart, the distance from the
    cursor, and under it the time on the clock of the lane pointed at. Labels under it are left out.
  - A histogram's axis writes all ticks with one count of decimals, counts in groups of three digits.
  - Where: `eventfull_view/src/lane_card.rs` (`LaneCard`), `series/card.rs`, `series/edges.rs`, `heatmap/card.rs`,
    `ruler/pointer.rs` (`RulerLayout::point_at`), `histogram/plot.rs` (`Axis::tick_texts`);
    `eventfull_timeline/src/card/lane.rs`, `widget/lane_card.rs`, `ruler/mod.rs` (`paint_pointer`).
  - Tested: `eventfull_view/tests/it/` `series_bits.rs`, `series_steady.rs`, `heatmap.rs`, `heatmap_counts.rs`,
    `ruler.rs`, `histogram.rs`; `eventfull_timeline/tests/ui/hover.rs`, `heatmap.rs`, `widget.rs`.

## Interaction (`IX`)

Three independent reports of the survey said the same thing first: the list covered what to draw and almost
nothing of how the user works with it. There was no cursor, no selection and no view navigation. This area is
that model; the new viewer starts here.

- 🚧 **IX-1 cursor-and-skimmer**
  - A click on a lane or the ruler parks the cursor; a drag on the ruler or the cursor's line, or a Ctrl-drag on the
    lanes, scrubs it (TL-119); `ViewContext` shares it (API-1). The time under the pointer is shared as the skim
    (`Shared::skim`); the timeline draws another view's as a dashed line.
  - Where: `eventfull_view/src/state/mod.rs`, `context.rs`; `eventfull_timeline/src/window/mod.rs`, `window/chrome.rs`
    (`skim`), `widget/mod.rs`.
  - Tested: `eventfull_timeline/tests/ui/window.rs`
    (`a_drag_on_the_ruler_or_a_ctrl_drag_on_the_lanes_moves_the_cursor_and_the_player_hears`), `tests/ui/widget.rs`
    (`the_pointer_gives_its_time_and_another_view_skim_draws_a_line`), `eventfull_view/tests/it/context.rs`.
  - Open: the skimmer at the timeline's own pointer, its time and delta to the cursor.
- 🚧 **IX-2 selection-model**
  - `Selection` holds items and a range, the hover apart (`ViewState::hover`); linked views share both.
  - A range covers every track or only some (`Selection::range_on`, `covers`); Shift's extension moves the nearer end.
  - Items turn into a range over their tracks and back (`items_as_range`, `range_as_items`), at most
    `SELECTION_ITEMS_MAX` items; the widget reads their times in its layout (`Timeline::selection_to_range`,
    `selection_to_items`).
  - In the widget a drag on the lanes selects a range on the tracks it crosses, Shift extends it, Ctrl (Cmd) scrubs
    instead (`LaneDrag`, `Timeline::set_lane_drag`); a click selects a mark's items, Shift the run from the last one
    clicked, Ctrl toggles them; the wash covers only the tracks of the range.
  - Where: `eventfull_view/src/selection.rs`, `state/mod.rs`, `context.rs`, `command.rs`;
    `eventfull_timeline/src/window/select.rs`, `src/widget/select.rs`, `src/widget/convert.rs`.
  - Tested: `eventfull_view/tests/it/selection.rs`, `tests/it/context.rs`, `tests/it/commands.rs`;
    `eventfull_timeline/tests/ui/selection.rs`.
  - Open: select by kind or instant; palette commands for the conversions; an outline on selected marks. A layered
    track's `ItemRef` holds the lane's ordinal, not its source run's.
- 🚧 **IX-3 selection-readout**
  - `arrange::readout` lays out the readout bar: cursor, selection ends, Δ, rate, host fields, dropped to fit.
  - Where: `eventfull_view/src/arrange/readout.rs`, `eventfull_timeline/src/window/chrome.rs`.
  - Tested: `eventfull_view/tests/it/arrange.rs` (`readout_fields_drop_by_priority_to_fit`).
  - Open: editable fields, a per-track statistics panel, analysis views scoped to the selection (CORE-23, CORE-41).
- 📋 **IX-4 measure-cursors**
  - Pinned cursor pairs read delta time, frequency and per-track event counts; delta value and slope on analog tracks.
  - Open: all of it; the readout bar's Δ and rate (IX-3) is the only measurement. Part of TL-24.
- 📋 **IX-5 hover-measurement**
  - Hovering an event shows its duration, gaps to its kind's neighbours and local rate; click, move, click spans tracks.
- 🚧 **IX-6 snapping**
  - User item moves, resizes, clip trims and new spans snap to event and user item edges, every anchor of a clip, and
    the playhead within `SNAP_PX` (6 points) (`Snap`).
  - Where: `eventfull_view/src/edit/snap.rs`, `eventfull_timeline/src/widget/edit.rs`.
  - Tested: `eventfull_view/tests/it/edit.rs` (`snapping_to_item_edges`), `eventfull_timeline/tests/ui/edit.rs`
    (`a_drag_snaps_to_an_item_edge`).
  - Open: snapping the cursor, selection and measure ends; markers and grid lines as targets; guide, badge, lock mark.
- 📋 **IX-7 edge-stepping**
  - Tab moves the cursor to the next event edge on focused tracks, Shift+Tab extends the selection to it.
  - Open: edges, focused tracks, Tab; steps by item exist as `nav.*` commands (IX-12) and lane-end buttons. See TL-27.
- 🚧 **IX-8 zoom-gestures**
  - Ctrl+wheel and pinch zoom about the pointer, a right-drag zooms, a double-click fits all the data (TL-119); `view.*`
    commands fit, zoom and go to.
  - Where: `eventfull_timeline/src/window/mod.rs`, `eventfull_view/src/state/mod.rs`, `command.rs`.
  - Tested: `eventfull_timeline/tests/ui/widget.rs` (`a_right_drag_zooms_and_a_double_click_fits_all_the_data`),
    `tests/ui/window.rs`; `eventfull_view/tests/it/commands.rs`.
  - Open: zoom to a dragged range, fit one event, a fit/previous toggle, fit to activity, vertical zoom, command keys.
- 📋 **IX-9 view-history**
  - Back and forward through views (Alt+Left/Right), pushed on discrete jumps; a breadcrumb for step-ins.
- 📋 **IX-10 keyboard-map**
  - A full keyboard map (W/S zoom, A/D pan, F, 0, Ctrl+F find); `?` lists the keys.
  - Open: the widget binds only transport, edit and lane jump (`[` / `]`, TL-27) keys, not the `CommandSpec::key`
    defaults.
- 🚧 **IX-11 input-mapping**
  - A host-replaceable table maps context, button, modifiers and gesture to commands, with presets per tool family.
  - The wheel's mapping has presets (IX-23) and is bound by hand: `WheelKeys::new`, `WheelKeys::with` per
    `WheelGesture` (zoom, scroll time, five times as far), refusing a key another gesture holds and naming it;
    `WheelKeys::swapped` gives that gesture the old key instead, so a settings page changes one of three.
  - `WIDGET_KEYS` lists every key the widgets take themselves (transport, lane jumps, comment commands and the
    composer, a value axis's linear or log), each with its id, title, `KeyContext` and default chord. `InputMap::keys`
    (`KeyBindings`) binds them by hand, refusing a chord another key of the same context holds and naming it; the
    widgets read their chords from the map each frame, and a jump button's tooltip names the bound key.
  - Tooltips name every chord of every key doing their action, from the map (`keys_label`): pause is Space or K,
    play to the end of the run is Shift+Space or L. `WIDGET_KEYS` alone writes a widget key's default chord; a command table writes `WIDGET` there.
  - Where: `eventfull_view/src/input.rs`; `eventfull_timeline/src/input.rs` (`pressed`, `key_label`, `keys_label`).
  - Tested: `eventfull_view/tests/it/input.rs`; `eventfull_timeline/tests/ui/jump.rs`
    (`a_jump_key_the_host_rebinds_*`), `tests/ui/window.rs` (`wheel_keys_bound_by_hand_*`), `tests/ui/transport.rs`
    (`the_play_tooltip_names_every_key_of_each_action`).
  - Open: the pointer table (fixed, TL-119); the edit keys stay per widget (`Timeline::set_edit_keys`).
- 🚧 **IX-12 command-registry**
  - View commands by stable id and typed arguments (`Command`, `CommandArg`) in `COMMANDS`, run by `apply` on a
    `CommandEnv`; layout undo through `CommandHistory`; edit commands in `EDIT_COMMANDS`.
  - A command takes up to two arguments: `lanes.set_digits`, `lanes.digits_from`, `lanes.cursor_readout`,
    `lanes.number_width` and `lanes.set_colour` a track and a value (TL-45, TRK-2, TL-157, TL-161); `lanes.form` too
    (TL-162).
  - Where: `eventfull_view/src/command.rs`, `edit/keys.rs`.
  - Tested: `eventfull_view/tests/it/commands.rs` (`lane_digits_are_set_by_command`), `tests/it/transport.rs` (`transport_commands_run_on_the_view`).
  - Open: a `CommandEnv` over a store, command keys in the widget, a palette, macros, a start-up set, remote control.
- 💡 **IX-13 ruler-as-control**
  - A ruler drag scrolls and zooms in one gesture, double-click fits; today it scrubs the cursor (TL-119).
- 🚧 **IX-14 follow-mode**
  - `ViewState::follow_to` holds live time at a place (`Follow::Place`) or turns pages (`Follow::Page`); a pan detaches
    (TL-140). `ViewState::set_following` and `toggle_following` take the view back with the playhead in view at once.
  - Where: `eventfull_view/src/transport.rs`, `state/mod.rs`; `eventfull_timeline/src/window/follow.rs`, `ruler/mod.rs`.
  - Tested: `eventfull_view/tests/it/transport.rs`, `eventfull_timeline/tests/ui/transport.rs`
    (`the_follow_button_turns_follow_off_and_takes_the_view_back_after_a_pan`,
    `the_follow_button_brings_a_paused_playhead_back_into_view`).
  - Open: a fit state, End to re-attach, freezing while typing, a trigger driving the view (CORE-43).
- 🚧 **IX-15 replay-transport**
  - `Transport` in `ViewState` plays the cursor by a `PlayClock` times the speed; Space, Shift+Space, J, K, L as `transport.*`
    (speed steps: IX-22).
  - One formula says where the playhead stands, for the view that plays and those linked to it (`RunningPlay`, API-1).
  - Where: `eventfull_view/src/transport.rs`, `running.rs`, `state/mod.rs`; `eventfull_timeline/src/widget/transport.rs`.
  - Tested: `eventfull_view/tests/it/transport.rs`, `eventfull_timeline/tests/ui/transport.rs`; gallery page Transport.
  - Open: stepping, stop conditions, event-paced play (CORE-55). Looping the selection: TL-212. The bar's controls:
    TL-237.
- 💡 **IX-16 focus-on-kind**
  - A click on a CAN id or log module locks focus on its events, the rest fades; sticky form of TL-28.
- 📋 **IX-17 hidden-state-indicators**
  - A badge with a count on each control that hides or alters data; one popover lists them with resets.
  - A track's own state (computing, stale, unsaved) shows in its lane's head: TL-243.
- 💡 **IX-18 range-arithmetic**
  - Keys shift the time selection by its length, double or halve it, or select between adjacent markers.
- 💡 **IX-19 multi-range-selection**
  - Several time ranges at once to compare, export or view without gaps; per-track rectangular areas.
- 💡 **IX-20 gesture-overlay**
  - A middle-button drag becomes a direction gesture with an overlay; today it pans (TL-119).
- ✅ **IX-21 host-playhead**
  - With `PlaySource::Host`, the host's player drives the playhead through `ViewState::drive` each frame and hears of
    key and pointer changes in `TimelineResponse`.
  - Where: `eventfull_view/src/transport.rs`, `state/mod.rs`; `eventfull_timeline/src/widget/transport.rs`.
  - Tested: `eventfull_timeline/tests/ui/transport.rs` (`the_host_drives_the_playhead_and_hears_of_clicks`),
    `eventfull_view/tests/it/transport.rs` (`the_host_drives_the_playhead_and_follow_keeps_it_in_view`).
- ✅ **IX-22 shuttle-speed**
  - L steps the speed one times faster, J one times slower, through real time into backward; K pauses, play starts at 1.
    Below real time: TL-397.
  - `Transport::set_top_speed` bounds the steps (`SPEED_TOP_DEFAULT` 8, at most `SPEED_LIMIT` 127).
  - Where: `eventfull_view/src/transport.rs`; `eventfull_timeline/src/widget/transport.rs`; gallery page Transport.
  - Tested: `eventfull_view/tests/it/transport.rs` (`l_and_j_step_one_times_each_way_and_k_pauses`,
    `the_top_speed_bounds_the_steps_and_slows_faster_play`).
- ✅ **IX-23 wheel-presets**
  - A host picks the wheel's mapping from `WheelPreset`: eventfull's (Shift scrolls time, Ctrl zooms, Alt five times as
    far, TL-145) or DaVinci Resolve's (Ctrl scrolls time, Alt zooms, Shift five times as far). The first piece of
    IX-11's table.
  - One `InputMap` for every view of an egui context (`set_input_map`). A key may mean different things in different
    contexts: over a picture or an XY plane every wheel zooms, and only the fast key changes it.
  - Setting a map sets egui's zoom key, for the host's other widgets too.
  - The key types are `ve_chart`'s (vhrd_egui CHART-3), so the charts of a host take the same keys.
  - Where: `eventfull_view/src/input.rs`; `eventfull_timeline/src/input.rs`; gallery switch "Wheel".
  - Tested: `eventfull_timeline/tests/ui/window.rs` (`under_resolve_s_preset_*`, `a_host_that_goes_back_*`);
    `eventfull_gpu/tests/it/viewer.rs`; `eventfull_view/tests/it/arrange.rs`; `eventfull_gallery/tests/it/viewer.rs`.
  - Bound by hand: IX-11.
- ✅ **IX-24 viewer-fullscreen**
  - `view.viewer_fullscreen` shows the viewer (`FrameView`) fullscreen and back (`ViewState::viewer_fullscreen`); the
    host binds its key. The widget also asks the window to go fullscreen, and has an "Exit fullscreen" button.
  - Where: `eventfull_view/src/command.rs`, `state/mod.rs`; `eventfull_gpu/src/pictures/viewer.rs`; gallery pages Video and
    Media (F, Esc).
  - Tested: `eventfull_view/tests/it/commands.rs`; `eventfull_gpu/tests/it/viewer.rs`;
    `eventfull_gallery/tests/it/viewer.rs`.
- ✅ **IX-25 two-axis-scroll**
  - A touchpad moved diagonally pans time and scrolls the lanes across in the same frame, with time across or down.
    The fast key keeps both ways (`WheelTurn` reads the wheel unfolded, IX-27); the along key scrolls time the larger
    way only.
  - Where: `eventfull_view/src/arrange/mod.rs` (`wheel`, `WheelAction`); `eventfull_timeline/src/input.rs`
    (`WheelTurn`), `src/window/mod.rs`.
  - Tested: `eventfull_timeline/tests/ui/window.rs` (`a_diagonal_trackpad_scroll_*`, `under_resolve_s_preset_a_diagonal_*`);
    `eventfull_view/tests/it/arrange.rs`.
- ✅ **IX-26 strip-wheel**
  - Over time's strips, the ruler and a pinned strip lane (pictures, `LaneView::strip`), the plain wheel zooms time
    about the pointer and a sideways wheel scrolls it, under both presets: there are no lanes to scroll across. The preset's along key scrolls
    time either way, its fast key goes five times as far.
  - `InputMap::strips` holds the keys (`StripKeys`), where a gesture may take the plain wheel; a host binds them like
    the lanes' keys and saves them by `WheelGesture::strip_id`. `strip_turn` gives a host's own strip the same turn.
  - Where: `strip_wheel` of `ve_chart`, `StripTurn` of `ve_chart_ui`; `eventfull_timeline/src/input.rs` (`strip_turn`,
    `move_by_strip`), `src/window/mod.rs`.
  - Tested: `eventfull_timeline/tests/ui/window.rs` (`over_the_ruler_the_plain_wheel_*`);
    `eventfull_view/tests/it/input.rs` (`over_time_s_strips_*`), `tests/it/arrange.rs` (`over_a_strip_*`).
- ✅ **IX-27 wheel-own-keys**
  - Each wheel turn does what the keys of its own event say. `WheelTurn` reads the platform's wheel events, spreads a
    notch over a few frames and takes pinches, for the window, the strips, pictures and the plane.
  - egui keeps every key held during a wheel touch until the touch ends. winit on Wayland starts a touch for a
    high-resolution mouse wheel and never ends it, so one zoom-key turn left the plain wheel zooming over the lanes.
  - Where: `WheelTurn` of `ve_chart_ui`; `eventfull_timeline/src/input.rs` (`zoom_factor`, `strip_turn`, `chart_turn`),
    `src/window/mod.rs`.
  - Tested: `eventfull_timeline/tests/ui/window.rs` (`a_wheel_touch_that_never_ends_keeps_no_key_held_once`).

## Tracks and layout (`TRK`)

- 📋 **TRK-1 header-switches**
  - Per-track solo, mute, shy, lock, pin in its own scroll area, rename with F2; extends TL-17.
  - Open: switches in the lane menu (TL-142, digits TL-45); pin and hide exist (`LaneDef::pinned`, `hidden`, `lanes.*`),
    pinned lanes in their own area (TRK-20).
- 🚧 **TRK-2 value-at-cursor**
  - Series lanes draw each channel's value at the cursor (`series::CursorValue`); overlay chips give each layer's value.
  - Between two samples each lane writes as `LaneDef::cursor_readout` (`CursorReadout`) says: held by default, the
    last sample, its dot ringed where the lane draws dots; interpolated; or neighbours, "a … b". Bits hold. Set from
    the lane menu and `lanes.cursor_readout`. The held sample's age ("12 ms ago") shows only from the tick its next
    sample is due.
  - A line lane ends at its last sample, also while the run's live edge lies past it (TL-174).
  - On a sample's tick the cursor takes that sample. Past the track's last sample the cursor and the pointer's
    tooltip hold it whatever the readout (`CursorSample::Past`): up to the run's live edge (`Store::covered`,
    CORE-153), else the frame's run end, else one period (`series::covered_to`). A lane of bits draws its last
    sample as far. No value, only in a restart's gap, before the first sample and past that coverage, is a dash in
    the number's place; a lane of bits writes "no data".
  - A stopped run holds its tracks' values to its own end, never past it, however far the frame's run end lies (a
    host's frame may span later runs): its record's `covers`, else where its series' and events tracks reach
    (`RunReader::ends`, each series one period past its last sample). A state, a state icon and an icon's held
    value end there too; past it, and in the gap before the next run, the cursor, the pointer and the icons read
    no data (`Runs::end`, `list.rs` `run_end`).
  - A frame reads each live run's edge as it is built and its request carries it; the layout holds every read of
    a run being written to it: samples, items, states, the value range, the tooltip, snaps and jumps. A list laid
    out after the store gained more shows nothing past the cursor the frame drew (`Readers::pin`,
    `SeriesTrack::hold_to`).
  - The values keep one side of the cursor, sample, held or missing alike: after it, before it only near the lanes'
    far end, back after with hysteresis.
  - Where: `eventfull_view/src/series/cursor.rs`, `eventfull_timeline/src/series.rs`, `src/widget/layers.rs`,
    `src/widget/lane_menu/numbers.rs`, `src/lane/reads/mod.rs` (`Pin`), `src/widget/list/mod.rs` (`Request::edges`).
  - Tested: `eventfull_view/tests/it/series.rs` (`the_value_at_the_cursor_is_a_sample_or_between_two`,
    `the_cursor_between_samples_reads_as_the_lane_says`, `the_cursor_past_the_last_sample_holds_it_up_to_the_run_s_end`,
    `the_cursor_on_a_sample_s_tick_takes_that_sample`, `a_track_held_to_an_edge_shows_nothing_past_it`,
    `a_covered_lane_holds_each_channel_s_last_value_to_the_edge`, `the_age_shows_only_once_the_next_sample_is_due`),
    `eventfull_timeline/tests/ui/widget.rs` (`hovering_past_the_last_sample_holds_it_up_to_the_run_s_end`,
    `a_live_series_holds_its_newest_sample_up_to_the_written_edge`, `a_list_shows_nothing_past_the_edge_its_frame_read`,
    `a_covered_series_ends_at_the_live_line_every_frame`), `tests/ui/held_ring.rs`, `tests/ui/run_end.rs`
    (a stopped run, a live edge, the gap between two runs), `eventfull_samples/tests/it/main.rs`
    (`a_stopped_runs_end_is_where_its_tracks_reach`),
    `src/series.rs`
    (`the_cursor_s_values_keep_one_side_and_flip_only_near_the_end`), `tests/it/series_bits.rs`
    (`bits_between_samples_read_one_value_held`, `the_last_bits_draw_as_far_as_the_cursor_holds_them`), `tests/it/layout.rs`, `tests/it/commands.rs`
    (`a_lanes_cursor_readout_is_set_by_command`); `eventfull_gpu` `frame4_cursor_*`, `frame4_held_*` snapshots.
  - Open: event tracks' last item (`EventReads::last_at_or_before`, CORE-55), a column for every track, copy; an
    overlay lane's shared range still fits samples past the edge (`SeriesTrack::extents`).
- 📋 **TRK-3 track-finder-and-filter**
  - A fuzzy track finder, a filter box and chips; tracks empty at this zoom hide (IX-17).
  - Open: today only `lanes.pin_matching` pins lanes by path text.
- 💡 **TRK-4 visibility-rules**
  - One-click rules for which tracks show: events in the selection, data at the cursor, errors in view.
- 📋 **TRK-5 height-presets**
  - Stepped lane heights, each a defined layout, set for all or selected lanes; answers TL-16.
  - Open: the widget sizes lanes by kind, ignoring `TrackHints::size` (`SizeClass`); edge drag exists (TL-135, TL-147).
- 💡 **TRK-6 zoom-toggle**
  - One key fills the window with the selection and its tracks, and restores the view.
- 💡 **TRK-7 split-by-key**
  - One click splits a track into lanes by a key (CAN id, address, level) and merges them; covers RockFace TL-7.
- 🚧 **TRK-8 nested-lanes**
  - A child track (`parent`, CORE-53) nests in its parent's lane (TRK-17); `Layout::nest_max` folds deeper levels.
  - Where: `eventfull_view/src/lanes.rs`, `layout.rs`.
  - Tested: `eventfull_view/tests/it/placement.rs` (`child_levels_past_nest_max_fold_into_the_deepest_shown`).
  - Open: a depth control, folded error flags, compound items stepped into (CORE-7, CORE-38, CORE-47), layer selector.
- 🚧 **TRK-9 field-sub-lanes**
  - Numbers in the items of an events track draw as graphs, each a lane with its own unit and scale: a struct opens into
    a group, a track of one number draws as its graph. Only a view splits (`Tracks::with_fields`); the store keeps one track.
  - `Layout::numbers` asks for it (`Items` until a host sets it), `LaneDef::numbers` per track, "Numbers as" in the menu.
  - An `Index`, `IndexFrom1` or `Seq` only counts items, so it has no graph until `LaneDef::counters` ("Counters too" in
    the menu) asks for it. The type decides (`eventfull_field::is_counter`), not the name.
  - Limits: `GRAPH_FIELDS_MAX` (64), `ARRAY_GRAPHS_MAX` (16); past `GRAPHS_SHOWN_MAX` (8) under a counted fold.
  - `layout_items_into` lays a graph out from items and a path, without a timeline; it holds to the live edge,
    or to where a gap starts (`ItemNumbers::unknown`).
  - Where: `eventfull_store/src/catalogue/fields.rs`, `eventfull_view/src/{numbers,lanes}.rs`, `decode/graph.rs`,
    `series/of_items/`, `eventfull_timeline/src/widget/{splits.rs,list/number.rs}`.
  - Tested: `eventfull_view/tests/it/graphs.rs`, `eventfull_timeline/tests/ui/graphs.rs`; neither has run yet.
  - Open: overlays with a graph (refused with the reason), a shape selected on a graph names the graph's lane.
- 🚧 **TRK-10 layers-in-a-lane**
  - Overlay lanes (TRK-18, TL-97) draw other tracks' layers over a host, at most `SCALES_MAX` (2) scales.
  - Open: generic layer kinds with CSV import and export, a blend slider, hiding a layer in place. Would unify TL-20,
    TL-24, TL-28, TL-33, TL-39.
- 📋 **TRK-11 group-summary-lane**
  - A collapsed group draws a merged strip of its children, keeping the worst flag; TL-19.
  - Open: drawing it; the lane model has `Entry::Group::members` and `Fold::hidden`.
- 🚧 **TRK-12 lane-housekeeping**
  - Layout undo and redo (`CommandHistory`, `layout.undo`, `layout.redo`), apart from the window.
  - Where: `eventfull_view/src/command.rs`.
  - Tested: `eventfull_view/tests/it/commands.rs` (`layout_commands_undo_and_redo`).
  - Open: dividers, comment lanes, drag multi-select, regex select, sort, lane colours, lane cut/copy/paste, a resizable
    label column.
- 💡 **TRK-13 track-manager**
  - The track table (TBL-2) as a manager: show/hide cells, filter, mirrored selection, drag to reorder.
- 💡 **TRK-14 track-versions**
  - One lane holds alternative versions (test runs, decoder settings), switched in place.
- 📋 **TRK-15 time-shift-gestures**
  - Ctrl+drag shifts a track in time; "align these" from event pairs; an offset badge; UI of CORE-28 and TL-23.
  - Storage side: a shift is a manual map segment with an author over the estimate (CORE-28).
  - Open: the UI; the store has manual map segments (`PutMapSegment`, `DropMapSegment`).
- 📋 **TRK-16 value-formats-and-maps**
  - Per-track value formats without code, value-to-name maps from a file; beside TL-90's decoders.
- ✅ **TRK-17 lane-placement-rules**
  - Lanes are placed by layout, hints, relations, path, then id (`TrackInfo::from(&TrackFacts)`); children nest, derived
    tracks hang under their source, a cycle breaks at its lowest id.
  - Where: `eventfull_view/src/lanes.rs`.
  - Tested: `eventfull_view/tests/it/placement.rs`.
- ✅ **TRK-18 overlay-lanes**
  - `Entry::Track::over` lists layers drawn over a host; `Layout::overlays` (`OverlayDef`, `LayerRef`) replaces `Over`
    hints. Refused past `LAYERS_MAX` (8) or a third value type; painting is TL-97.
  - Where: `eventfull_view/src/lanes.rs`, `layout.rs`.
  - Tested: `eventfull_view/tests/it/overlays.rs`.
- 📋 **TRK-19 pinned-run-layers**
  - A layer pinned to another run (`LayerRef::run`) will be read in that run; today it is not drawn (TL-97).
  - Where: `eventfull_timeline/src/widget/layers.rs`, `list.rs`.
  - Open: the layout reads one run per track and keys lanes by track.
- ✅ **TRK-20 pinned-area**
  - Pinned lanes of any kind (tracks, views) stand in their own area between the ruler and the scrolling lanes, time
    across or down, and do not scroll. It takes at most half the lanes' room (`PINNED_SHARE`); pinned lanes past it lead
    the scrolling lanes, so a pin never hides a lane. The wheel over a pinned lane scrolls the lanes as over any lane;
    over a pinned strip (a picture lane, a view whose `LaneView::strip` says so) the plain wheel zooms, as over the
    ruler (IX-26).
  - Where: `eventfull_view/src/arrange/` (`Arrangement::pinned`, `pinned_head`, `Slot::pinned`, `pin_into`),
    `eventfull_timeline/src/window/` (painting, `StripTurn`).
  - Tested: `eventfull_view/tests/it/arrange.rs`, `eventfull_timeline/tests/ui/view_lanes.rs`
    (`the_plain_wheel_over_a_pinned_*`).
- ✅ **TRK-21 lanes-per-project**
  - A layout keeps attached projects apart (`Layout::apart`, `LayoutOwned::set_apart`): each such project's tracks get
    lanes of their own, a comparison; every other project's layers merge into the host's lanes, one lane per track, as
    before. Each lane's source badge (TL-204) names its project.
  - Lanes are keyed by `LaneTrack` (a track and the project kept apart, none for the merged lane): `LaneDef::project`,
    `OverlayDef::host_project` and `LayerRef::project` name it, so one project's track overlays another's lane (TRK-18).
    Layout wire `w5.16`; a `w5.15` layout reads with every lane merged.
  - Store: a track's layers are split into parts by project (`LaneTrack`, `Layer::origin`); each part merges on read
    as one project's reruns do (`Store::timeline_apart`, `Timeline::lane`, `Store::stack_in`, `Catalogue::set_apart`).
    A put is checked for one clock only against layers of its own project.
  - Where: `eventfull_core/src/layers/mod.rs` (`ProjectModel::layers_apart`), `eventfull_store/src/apart.rs`,
    `timeline.rs`, `catalogue.rs`; `eventfull_view/src/layout.rs`, `lanes.rs`, `sources.rs`;
    `eventfull_timeline/src/widget/` (lanes by `LaneTrack`, `ListLayout::keep_apart`).
  - Tested: `eventfull_store/tests/it/attach.rs` (`attached_projects_kept_apart_*`), `eventfull_view/tests/it/apart.rs`,
    `layout.rs` (`a_layout_saved_before_lanes_per_project_reads`), `eventfull_timeline/tests/ui/apart.rs`,
    `eventfull_view/src/lanes.rs` (`ordered_ties_break_by_attach_order_not_project_id`),
    `eventfull_store/src/apart.rs` (`apart_keeps_insert_order_not_project_id_order`).
  - Open: no control in the widget keeps a project apart; the host sets it in the layout.
- ✅ **TRK-22 project-colours**
  - A host that colours its projects (Scopewright's tabs, P2482) gets a band of that colour at each of a project's
    lanes' heads (`LaneTrack::project`, TRK-21) and inside the lane's source badge (TL-204); a lane kept for no
    coloured project draws as today. The band has a tooltip naming the project. The colour is always the host's.
  - `Timeline::set_project_colours` takes the host's `ColourHook` (a colour per `ProjectId`, or none); theme tokens
    size the band inside the badge (`Sizes::project_band_badge_px`).
  - Where: `eventfull_timeline/src/widget/sources.rs` (`ColourHook`, `Pass::band`, `paint_band`), `widget/mod.rs`
    (`track_head`), `theme/mod.rs`.
  - Tested: `eventfull_timeline/tests/ui/project_colours.rs`; `eventfull_gallery/src/pages/project_colours.rs`.
- ✅ **TRK-23 peek-hidden-layer**
  - The sources opener (TL-204) shows a hidden row's run instead of its lane's top layer, or as a lane of its own
    under it, from `Timeline::peek`; `Timeline::peek_top` goes back. Both are ephemeral, not saved in the layout.
  - `LaneTrack::pinned` reads a track's one run alone; `Tracks::get` and `LayerRef::lane` (TRK-19) carry it through.
    `Readers::pinned_reads` and `Runs::open`'s `pinned` set open a hidden run the epoch would not open otherwise.
  - Where: `eventfull_store/src/apart.rs`, `catalogue.rs`; `eventfull_timeline/src/lane/reads/mod.rs` (`pinned_reads`,
    `Runs::open`), `list.rs` (`lay_out_peek`, `ListLayout::set_pinned`), `mod.rs` (`Timeline::peek*`, `apply_peek`),
    `sources.rs` (the opener's peek buttons).
  - Tested: `eventfull_timeline/tests/ui/sources.rs`.
- ✅ **TRK-25 show-hidden-lane**
  - Every lane's menu has "Hidden: N", a list of the lanes hidden by a hint, the layout or Hide lane; a click
    shows one. Disabled with the reason when none is hidden.
  - Where: `eventfull_timeline/src/widget/unhide.rs`, `lane_menu/mod.rs`; `eventfull_view/src/layout.rs` (`hides`).
  - Tested: `eventfull_timeline/tests/ui/head_tools.rs` (`a_lanes_menu_shows_a_hidden_lane_again`).
  - The line under the last head shows them as well, also with every lane hidden (TL-339).

## Markers and annotations (`MRK`)

TL-24 and TL-25 are the one-line origin of this area; these items say what they have to be.

- 🚧 **MRK-1 marker-objects**
  - `Marker` (`MarkerKind`): `M`, Shift+M and F land on the selection, hovered item or cursor (`edit::Target`); API-5.
  - Where: `eventfull_core/src/user.rs`, `eventfull_view/src/edit/`, `eventfull_timeline/src/widget/edit.rs`.
  - Tested: `eventfull_view/tests/it/edit.rs`, `eventfull_timeline/tests/ui/edit.rs`
    (`a_marker_named_moved_deleted_and_each_undone`).
  - Open: Alt-drag splitting a point, duration shown and typed, kind icons, a key for Issue, a live capture test.
- 📋 **MRK-2 quick-marker-slots**
  - Shift+1..9 sets a numbered marker at the cursor, 1..9 jumps to it.
  - Open: the marker column draws only the host's numbered markers (`window::Marker::number`).
- 📋 **MRK-3 marker-lanes**
  - Several named, hideable marker lanes under the ruler, one the target for new markers.
  - Open: one lane shows the host's point markers (`MarkerColumn`); user markers (MRK-1) draw over lanes.
- 🚧 **MRK-4 marker-manager**
  - A marker table with jump, filter, batch edit, and CSV or Markdown export and import.
  - The comments panel (`comment_panel::CommentPanel`), a widget beside the timeline on the host's `CommentView`, writing
    through the host's `CommentWriter`: the
    thread list filtered by state, author, tag, text and scope (a track or the selection); a click focuses a thread
    and brings the view to it. The thread view: anchors as chips that jump, posts with state changes inline, edit with
    every earlier version (`Store::post_history`), delete, reply, resolve and reopen. Ticked threads take a batch
    resolve, reopen or delete, one entry each, so an undo takes back one thread.
  - Where: `eventfull_timeline/src/comment_panel/`, `eventfull_view/src/comments/panel.rs`,
    `eventfull_store/src/threads.rs` (`post_history`); the gallery's Comments panel page (`pages/comments.rs`).
  - Tested: `eventfull_timeline/tests/ui/comment_panel.rs` (filter, open, reply, resolve, reopen, edit and history;
    batch resolve of three, one undone, delete all), `eventfull_view/tests/it/comments.rs`,
    `eventfull_store/tests/it/threads.rs` (`a_posts_history_lists_each_version_in_force`).
  - Comment threads export through a view's filter: Markdown review notes (anchors as track names and times, items as
    their decoders label them), CSV (a row per comment) and JSON through wire_weaver's JSON codec.
    Markdown lists the late items a stretch of items holds, marked `(late)` (CORE-278).
  - CSV import: time-only rows (start, end, author, text, tags, state) become new threads by one entry, one undo.
    Input is bounded (`CSV_BYTES_MAX`, `CSV_COLUMNS_MAX`, `PUT_ITEMS_MAX` rows); the CSV's author is the credit.
  - Export and import live in `eventfull_export/src/`, tested in `eventfull_export/tests/it/` (golden files per form,
    a CSV round trip, one undo, limits, the largest import over a reopen).
  - Open: the panel in eventfull's own window, other user items (flags, notes, labels) in the table, batch edit of
    tags, the marker table, markers' export, a CLI entry, import of item and track anchors.
- 🚧 **MRK-5 comment-threads**
  - Comments with author, replies, resolved state and `#tags`; their drawings show only while focused (TL-24).
  - The core: `Comment { text, tags, state }` as a user item's payload, replies by `parent`, one level deep; a root's
    delete takes its replies in one entry, undone whole. `DefineActor` names an actor. Limits refuse with `Refusal::User`.
  - `put_items` puts many user items by one entry; their ids derive from it, and each may credit an author.
  - The store reads threads with replies, drawings, authors' names, edits and state, filtered by state, author, tag,
    text or track and run (`ProjectFile::threads`, `Store::threads`).
  - The view model (`CommentView`): threads read on a project change, filtered also by a selection, each anchor placed
    on the view's clock through the host's maps (`AnchorEnv`). The lane's layout stacks overlapping threads in rows and
    groups the rest into count marks.
  - One thread is focused: its anchors lit per lane, those off screen counted. Next and previous thread or anchor move
    the cursor (`CommentCommand`). The composer anchors a new thread to the
    selection, the hovered item or the cursor, merging item anchors past `ANCHORS_MAX`. Posts, replies, edits,
    resolves, deletes, attach and detach go to a `CommentWriter` as `CommentWrite`s: the `Editor` makes each one entry,
    and a stale edit is a conflict; a host that follows a project another process writes sends them to that process.
  - The widget's commentary lane (`Timeline::set_comments`), a view lane (TL-202) pinned by default: under the ruler, or
    beside it with time down. Its head, menu, i window, size, hide and pin are every lane's (TL-261); one row of
    marks by default, more rows as a person sizes it. Marks in the author's colour, hollow when resolved, count marks
    that fit the window to their threads on a click. An empty lane hints to select and press C, or just that it is
    empty without a writer. Its menu has New comment and the threads with no place, its
    head's card counts them. A click focuses a thread: its card (posts, anchor chips, Reply,
    Resolve, Show all), its anchors lit on their lanes, arrows at the lane's ends counting anchors off screen. C opens
    the composer on the selection or the hovered item; Ctrl+Enter posts, Escape cancels, Discard asks first. A host's writer
    (`Timeline::set_comment_writer`) takes the posts with editing off. Controls that need an editor or a writer are
    disabled and say why. `Timeline::set_thread_part` lets a host draw its own part under the posts of the open thread.
  - Where: `eventfull_core/src/user.rs`, `eventfull_core/src/model.rs`, `eventfull_store/src/threads.rs`,
    `eventfull_view/src/comments/`, `eventfull_timeline/src/widget/comments/`; the gallery's Commentary lane page.
  - Tested: `eventfull_core/tests/it/thread.rs`, `eventfull_store/tests/it/threads.rs` (cascade delete undone over
    a reopen, 1000 threads cut at seeded bytes), `eventfull_view/tests/it/comments.rs` (a host creates on a
    selection, replies, resolves, filters, focuses, jumps and undoes; 500 overlapping threads in 3 rows),
    `eventfull_timeline/tests/ui/comments.rs` (create on a selection, focus by click, jump by keys, reply, discard,
    disabled without an editor, time down, a host's writer with editing off; pinned, unpinned and resized snapshots;
    the empty-lane hint, with and without a writer).
  - Kept: comments are user items of the project, saved and undone as its entries; the layout keeps only the lane's
    `ViewDef` (size, hidden, pinned, rows).
  - Open: the widget reads no clock maps, so an anchor on another clock is listed in the card, not placed (the thread
    panel is MRK-4's); `[n]` links and
    `@name` mentions in the text, a re-anchor action, user lanes as saved filters (MRK-3), a focus shared by linked
    views.
- 🚧 **MRK-6 time-references**
  - The ruler's offset scale counts from a pinned tick (`OffsetReference::Pinned`), else the cursor or window start.
  - Where: `eventfull_view/src/ruler/mod.rs`.
  - Tested: `eventfull_view/tests/it/ruler.rs` (`offsets_reference_is_a_setting`).
  - Open: right-click to set, several references, table delta columns, saving them; extends TL-22.
- 🚧 **MRK-7 annotation-anchors**
  - A user item has 0 to `ANCHORS_MAX` anchors; each sits on time, a track, a run of items with a field path, or another
    user item (`On`), on that thing's clock. Edits by key land on the hovered item; a move acts on the first anchor.
  - An anchor resolves on a timeline to its span, track and items, or says why not: an older result under a rerun,
    gone (run deleted, removed or pruned, user item deleted), or no map to the view's clock (`Timeline::resolve`).
  - Where: `eventfull_core/src/user.rs`, `eventfull_view/src/edit/mod.rs`, `eventfull_store/src/threads.rs`.
  - Tested: `eventfull_view/tests/it/edit.rs` (`flags_notes_labels_and_grades_land_on_the_target`),
    `eventfull_core/tests/it/thread.rs` (`new_types_round_trip`),
    `eventfull_store/tests/it/threads.rs` (`anchors_resolve_exact_then_older_result_gone_and_without_a_map`).
  - Open: an anchor on a value, a pin when zoomed out, the capture's own notes. Attachments are MRK-14.
- 💡 **MRK-8 tagging-panel**
  - Hotkey tag buttons with lead and lag put user events (TL-25) on a track per tag; feeds CORE-44.
- 💡 **MRK-9 saved-views**
  - Numbered slots recall a view per property, saved with the capture.
  - Open: named `Layouts` (API-2) exist; slots, keys and per-property recall do not.
- 💡 **MRK-10 chapters**
  - Chapters from found structure and manual markers; a segmented overview, keys to step.
- 💡 **MRK-11 aligned-boundaries**
  - A handle on annotation lanes inserts a boundary at the cursor; same-time boundaries drag together.
- 📋 **MRK-12 trigger-markers**
  - Fixed trigger-hit lines with a jump key; the trigger as t = 0; widget side of CORE-43.
- 💡 **MRK-13 saved-searches**
  - A named saved search is a live collection shown as a track (CORE-47).
- ✅ **MRK-14 item-attachments**
  - Bytes kept in the project file beside the items that name them, first a comment's pictures. `Store::put_attachment`
    stores them and gives a `BlobRef` (BLAKE3 hash and length); `Store::attachment` reads them, both checked.
  - Equal bytes are stored once. An open reads none; a damaged one fails its own read alone and a put heals it.
  - `UserItem::attachments` names them, at most `ATTACHMENTS_MAX`; an item naming bytes the project lacks is refused.
  - They stay while an item names them or an undo can bring such an item back; the first compact or trim after that
    drops them. A one-file project gives a deleted picture's bytes back at a compact after
    `Store::end_undo` (CORE-268).
  - An older version of a comment, once it can't be undone to, may name bytes that are gone.
  - Bytes put in this open and not named yet stay until it ends; those of a crash go at the next compact.
  - `ProjectOptions::attachments` limits each and all of a project, neither by default, refused with a typed error.
  - A save as, a self-contained copy and a spill take them along. An overlay reads its base's and stores its own.
    A memory project that drops its oldest pieces refuses them until it is spilled.
  - A call that changes a base's comment copies the pictures it or its undo names into the overlay, so the base may
    drop them. The limit of all refuses such a call, the limit of one does not; a picture that is lost stops no edit.
  - A trim is refused while a needed picture in its pieces doesn't read, until the same bytes are put again. A read
    opens every piece of a folder project.
  - Core wire `w4.17`, stated by a project file from its first attachment on: an older build reads files without one
    and refuses the others (`Refused::WireLine`). Layouts hold core's types: view wire `w5.35`.
  - Where: `eventfull_core/src/blobs.rs`, `eventfull_store/src/attachments.rs`,
    `eventfull_store/src/project/attachments.rs`.
  - Tested: `eventfull_store/tests/it/attachments.rs` (cut at every block of a put, damage, limits, undo over a
    compact, trim, spill, copy, overlay, a w4.8 file), `eventfull_core/tests/it/blobs.rs`.

## Analysis (`AX`)

- ✅ **AX-1 instance-table**
  - One row per event of any events track: start, duration, gap, each decoded field; sorted by any column. A click
    selects and moves the cursor, a double-click zooms, the hover and skim are shared; 100 000 rows scroll.
  - A column's numbers share one prefix and align on the decimal mark, a "~" before a rounded one; over six decades
    each keeps its own prefix.
  - A column's head says on hover what it measures: the time columns by the table, a field by its decoder
    (`Decoder::about`; a burst's by `burst_about`).
  - Where: `eventfull_view/src/table/` (`EventTable`, `read_table`, `Decoder::cells`); `eventfull_table` (egui_tabular).
  - Tested: `eventfull_view/tests/it/table.rs`; `eventfull_table/tests/it/table.rs` (sort, select, zoom, hover, snapshot).
  - A late item has its row in order of time, under its own run and number; the line above the table says which it leaves out.
  - Open: TBL-1 (growing tables, filters, mixed tracks).
- ✅ **AX-2 distribution-histogram**
  - A histogram of one number of any events track's items: a field a decoder lists (`TrackDecoder::numbers`, by
    fields or a registered decoder; bursts by `BurstDecoder`, which gives
    the table its cells too), or the items' durations or the gaps between starts.
  - Linear or log bins, a linear or log height axis, counts or the CCDF; the bin count and scales are settings. The
    settings' percentiles marked (p50, p90, p99 by default).
  - A power law fitted by maximum likelihood over a range of values (truncated to it), drawn over the bars with its
    exponent, error, range and count; "Fit selection" fits over the selected bins.
  - A drag across the bars selects whole bins; their items become the context's `Highlight` (ordinals), which a linked
    timeline takes and its event lanes outline. Another view's highlight ends the selection; new items in the
    selected range join it.
  - The axes have numbers by their length, fine lines between them (a button turns those off) and one SI prefix each; a
    log axis has numbers inside a decade too. The bar under the pointer has a card: count, range, share, share at or
    above. The wheel zooms and moves the value axis by the preset (IX-23), Show all and a double click reset it.
  - Where: `eventfull_view/src/histogram/` (`mod.rs` bins and settings, `fit.rs`, `plot.rs` the layout in points,
    `ticks.rs` an axis' numbers and fine lines,
    `values.rs` `TrackValues`), `decode/number.rs`, `decode/burst.rs`, `context.rs` (`Highlight`);
    `eventfull_timeline/src/histogram.rs` (`HistogramView`), `card/value.rs` (`ValueCard`), `input.rs` (`ChartTurn`);
    `eventfull_gpu/src/events.rs` (the outline);
    `eventfull_samples/src/bursts.rs`; the gallery's *Distribution of a field* page.
  - Tested: `eventfull_view/tests/it/histogram.rs` (binning, CCDF, percentiles, the fit on synthetic power-law data,
    the plot), `histogram_track.rs` (numbers, batched reads, durations and gaps, the highlight through a link);
    `eventfull_timeline/tests/ui/histogram.rs` (drag and click highlight, Clear, another view's highlight, a fit and its
    snapshot); `eventfull_gpu` (the outline).
  - Open: the table (AX-1) does not take the highlight yet: `EventTableView` keeps it in its `shared()` but marks no
    rows; a histogram lane in the timeline's layout; fields of core items by their bundle (CORE-183).
- 💡 **AX-3 unusual-search**
  - Search by measurement for the rarest events, beyond 1, 3 or 5 sigma; hits overlaid; keeps scanning live data.
- 💡 **AX-4 outlier-explanation**
  - Charts each field's values in a selection against the rest, ranked by difference; a click filters. Form of CORE-44.
- 💡 **AX-5 intervals-from-event-pairs**
  - Labelled, nestable intervals from "event A to event B, matched on a field", saved with the layout.
  - Open: time-in-state statistics; use as selection, scope (AX-12) and AX-2 input; simple form of CORE-45 to CORE-47.
- 💡 **AX-6 measurement-as-track**
  - One click plots a kind's period, rate or field against time: a filter plus a function per interval. Extends CORE-41.
  - The rate is AX-23. Open: the period and a field against time on its producer; the one click.
- 💡 **AX-7 series-transforms**
  - Fixed transforms (delta, derivative, integral, moving average, scale, offset); a regex over log text gives a track.
  - Open: the cheap part of CORE-37.
- 💡 **AX-8 threshold-to-state**
  - A state track derived from a numeric one by a threshold or hysteresis; bands shaded on the source. For CORE-45.
- 💡 **AX-9 compare-captures**
  - Two captures stacked or ghosted, aligned on an event, cursors linked; a diff list of missing, extra, changed events.
- 📋 **AX-10 error-overview**
  - Warnings and errors (CORE-57) by severity and kind with counts; a click jumps to each; benign kinds muted.
- 📋 **AX-11 search-ui**
  - A find bar ("n of m", next, previous); search dims, filter hides, one click flips; hits as ruler ticks.
  - Open: the UI of CORE-24, CORE-43 and CORE-46; saved filters; a trigger and a search sharing one definition.
- 📋 **AX-12 analysis-scopes**
  - Search, statistics, export and decoders take "between marker A and B" or the selection; per-window time limits.
- 💡 **AX-13 query-to-track**
  - A query result becomes an event or counter track; "pivot on" a column: a track per value. With CORE-25, CORE-47.
- 💡 **AX-14 reference-diff**
  - Compares an event bit by bit with a reference of its kind, changed bits coloured; "notch" hides noisy bits.
- 💡 **AX-15 selection-compare**
  - Named selections compared side by side in a statistics table the user sets up. With IX-3.
- ✅ **AX-16 dsp-short-time**
  - `eventfull_dsp`: `Fft` (radix-2, in place, twiddles from libm), `Window` (rectangular, Hann, Blackman-Harris),
    `ShortTime`: a frame windowed and transformed, its power per bin as a mean square, one-sided for a real signal,
    centred on 0 Hz for a complex one. no_std with alloc, wasm32; the same bits on every platform.
  - Why: moved from Zyablik's `zyablik_audio_dsp` (fft.rs, spectrum.rs) with its arithmetic unchanged, for the
    spectrogram producer (AX-17); Zyablik switches to it later (P2644#17dec-1459).
  - Where: `eventfull_dsp/src/fft.rs`, `window.rs`, `spectrum.rs`.
  - Tested: `eventfull_dsp/tests/it/main.rs` (tones, Parseval, complex sides, pinned bits).
- ✅ **AX-17 spectrogram-producer**
  - `eventfull_spectrogram`: power spectra of a real or complex series of any numeric element (AX-36) as a grid
    track over one fixed axis `frequency` in hertz, for the heat-map lane: levels in 0.1 dB by default, f32 linear
    power by choice (AX-26). Settings: FFT size, window, overlap, time step (frames averaged), bins per tile, channel,
    precision, space overviews; other settings are another run.
  - Reads the input's chunks (`SeriesInput::visit`, AX-36) and its writer's open frames, live or after the
    recording: a live input is followed to its newest sample, its steps read without a seal (CORE-206). A gap or
    lost samples start a new time grid. Time summaries give mean power and max-hold, frequency overviews the mean of
    neighbouring bins. A tile's summary leaf holds a power of two of steps, at least 16 and at least 256 cells.
  - Threads: `Threads`, a pool of the engine's own kept from batch to batch with each thread's buffers, or a
    `ThreadSource` the application shares. A batch gives each thread 2^16 samples of FFT input.
  - FFT size: `eventfull_benchmarks spectrogram` times the same audio at 256, 1024 and 4096 points. 256 points takes
    0.73-1.07x 4096's time per input sample, against 2.0-3.0x before; rustfft at 50 % overlap on one thread 1.3x,
    the store's work per tile and step (P2646#20dec-1155).
  - Rate: 125 MS/s complex i16, 1 ms steps of 1024 bins, followed live at 1.3-1.5x real time on 8-12 threads
    (`examples/live_rate.rs`). A 212 s mono 192 kHz WAV: 3.7 s (`examples/wav.rs`), writing the grid's tiles most of it.
  - `Producer::begin_on` writes the run through a `Store`, registered before its first byte: the store's readers and
    timeline see the grid grow. `Producer::track` is there from the start, empty until the first time step, so
    `Store::set_current` shows it at once.
    `Producer::catch_up_by` reads a bounded batch, so a caller reports progress and stops between batches.
  - Where: `eventfull_spectrogram/src/settings.rs`, `engine/`, `track.rs`, `producer.rs`.
  - Tested: `eventfull_spectrogram/tests/it/` (every cell, summary level and overview against a naive DFT; a live
    input followed; threads and pieces give the same bits; the axis' scale; a run begun on a store shown as it grows);
    `track::tests` (summary leaf sizes).
- 📋 **AX-18 spectrogram-pipeline**
  - The producer reads and decodes the next batch of samples while the threads compute the last one: a time step's
    cost the larger of the two, not their sum (about 2x at 125 MS/s).

- ✅ **AX-19 spectrogram-engines**
  - `Engine`: a trait for the arithmetic of whole time steps over contiguous samples, driven by the producer's
    `Stepper`. `ExactEngine`: `eventfull_dsp`'s libm radix-2 FFT, the same bits on every platform. `RustFftEngine`:
    rustfft (realfft for a real input), SIMD on x86_64 (AVX, SSE) and aarch64 (NEON), the same windows and scaling.
  - `Settings::engine` (`EngineKind`) picks the engine; the run record's settings name it, so another engine is another
    run. An engine of a newer revision is refused.
  - Agreement: a relative error per bin of at most 1e-6 times the square root of the time step's peak over the bin
    (1e-6 at the peak, 1e-3 at 60 dB below it); measured 1.3e-7 of the peak's amplitude at worst.
  - Rate on x86_64 (Ryzen AI 9 HX 370, AVX), fft 1024, 122 frames a step, MS/s on 1 / 12 threads: exact 133 / 688
    complex, 144 / 753 real; rustfft 641 / 2434 complex, 1091 / 4015 real. The producer at 125 MS/s complex i16 after
    the recording: 1.6x real time exact, 2.1x rustfft; reading the input bounds it (AX-18).
  - Bench: `examples/live_rate.rs` and `wav.rs` take `ENGINE` and print a table of samples a second by engine, input
    and thread count.
  - Where: `eventfull_spectrogram/src/engine/` (`mod.rs` the trait and `Stepper`, `exact.rs`, `fast.rs`), `settings.rs`.
  - Tested: `eventfull_spectrogram/tests/it/engine.rs` (the exact engine's bits pinned; agreement over windows, sizes,
    real and complex input; the same bits on any threads), `main.rs` (the producer on each engine, another run).
  - Open: a wgpu engine on the same trait.
- ✅ **AX-21 burst-detector**
  - `eventfull_bursts`: bursts of one channel of a real or complex series as an events track of a run of its own, a
    span per burst, its `eventfull_core::Burst` item: peak, rise (start to peak), energy (the integral of the square),
    spectral centroid (Hann frames centred every half frame over the burst, signed for a complex input), the largest
    short-term to long-term ratio and `cut`. Fields chosen for AX-1, AX-2 (log-log sizes) and AX-6 (rate).
  - Detection: the envelope is an exponential mean square, the background a slower one, frozen during a burst. A burst
    starts where every criterion set holds its `on`: the level in dBFS and the envelope over the background in dB. It
    ends where one falls under its `off` and stays there for the minimum gap; at the longest burst it is cut and the
    background starts afresh. With a ratio criterion nothing starts until the background has taken its time constant.
  - Reads the input through `eventfull_follow` (shared with the spectrogram later), writes through `Store::begin_run`.
  - Rate: the 7 recordings of P2654 (192 kHz mono, 621 s) in 1.2 s, about 500x real time on one thread, defaults.
  - Where: `eventfull_bursts/src/settings.rs`, `detector.rs`, `producer.rs`; `eventfull_core/src/burst.rs`;
    `eventfull_follow/src/`.
  - Tested: `eventfull_bursts/tests/it/` (clicks counted, features against a naive DFT, gaps, cuts, criteria alone,
    restart, complex centroid, pieces; the producer over two stretches and live, read back).
  - Open: a gap in the events track where the input has one.
- ✅ **AX-23 event-rate-track**
  - `eventfull_rate`: the items of any events track (bursts, decoded frames, edges, log lines) counted per window, as a
    `u32` series track of a run of its own: window `k` spans `[k * step, k * step + window)` of the input's clock from
    tick 0, its sample at its start. Settings: window, step, an optional span; another setting is another run.
  - Filter: a numeric field by dot path, above and below bounds (a burst's peak over a level), decoded by the item
    type's bundle from the input's run. Definitions it leaves out (`exact_units`' `Fixed`) come from the caller's
    snapshot resolver (`ww_snapshots::Resolver`); refused at begin when none puts them back.
  - Counts in buckets of the window and step's greatest common divisor, one window's held: at most 2^16. Reads sealed
    items only, live or after the recording; a window is written once an item starts at or after its end.
  - `eventfull_follow::record` takes a track definition, so a producer over an events track makes its run record.
  - Where: `eventfull_rate/src/settings.rs`, `counter.rs`, `track.rs`, `producer.rs`; the filter in
    `eventfull_field/src/filter.rs` and `field/mod.rs`.
  - Its track is in the run from the start, empty until the first window: bursts over a rate begin right after it.
  - Tested: `eventfull_rate/tests/it/` (counts against a naive count over window shapes, edges, ticks under 0, spans,
    empty windows; bursts filtered on their peak, live, a rerun another run, refusals;
    `bursts_begin_over_a_rate_that_has_no_sample_yet`).
- ✅ **AX-27 result-per-input**
  - A producer's result track takes its identity from its input's: key `TRACK_KEY`, dimensions `input` (the input's
    key), `input.NAME` (each of the input's) and `producer`. Results of two inputs of one label (two sound files'
    `Sound` tracks) are two tracks, not layers of one; a rerun over one input is the same track.
  - Where: `eventfull_store/src/describe.rs` (`derived_dimensions`); the `track.rs` of `eventfull_spectrogram`,
    `eventfull_bursts`, `eventfull_rate`; P2482#18dec-1233.
  - Tested: `eventfull_spectrogram/tests/it/identity.rs`, `eventfull_bursts/tests/it/producer.rs` and
    `eventfull_rate/tests/it/producer.rs` (`*_of_two_inputs_of_one_label_*`).
- ✅ **AX-28 result-instances**
  - Several results of one producer over one input, each a track of its own: the settings of the spectrogram, the
    bursts and the rate take `instance`, a dimension `instance` of the result's identity unless it is 0. Two
    spectrograms of one sound with other settings are two tracks side by side; a rerun of one instance is the same
    track. Instance 0 keeps the identity of AX-27, and a record without the field reads as 0.
  - Where: `eventfull_store/src/describe.rs` (`derived_dimensions`); the `settings.rs` and `track.rs` of
    `eventfull_spectrogram`, `eventfull_bursts`, `eventfull_rate`; P2482#18dec-1924.
  - Tested: `eventfull_store` `describe::tests`, `eventfull_spectrogram/tests/it/identity.rs` (also a record from
    before instances), and the `*_of_two_inputs_of_one_label_*` tests of `eventfull_bursts` and `eventfull_rate`.
- ✅ **AX-30 spectrogram-short-sound-note**
  - A sound shorter than one frame gets a spectrogram grid track without a time step and a note over the samples read:
    "shorter than one frame: 1000 of 4096 samples". The heat-map lane draws the note over its span, so the lane is
    there and says why it is empty.
  - A `TrackNote` (`eventfull_core`) is a describe item of its run, at most `TRACK_NOTE_MAX` bytes of text; a run
    writer gives it with `RunWriter::note` before or after the track is added, and a reader finds it in
    `Described::track_notes`. The note of the highest `revision` (wire `w4.14`) counts.
  - Where: `eventfull_spectrogram/src/producer.rs` (`Producer::end`), `eventfull_store/src/describe.rs`
    (`add_track_note`), `eventfull_view/src/heatmap/mod.rs` (`HeatmapNote`), `eventfull_timeline/src/heatmap.rs`
    (`paint_note`); P2482#18dec-2348.
  - Tested: `eventfull_view/tests/it/heatmap_levels.rs`, `eventfull_timeline/tests/ui/heatmap.rs`
    (`a_noted_empty_grid_draws_its_note_over_its_span`, snapshot `heatmap_noted`).
- ✅ **AX-31 analysis-over-span**
  - The spectrogram, bursts and rate producers take a span of the input on its clock (`Settings::span`). They read
    only the samples or items inside it, and their run's record names it as the input's `TrackRead::range`, so a
    span result is another run than the whole track's, and its lineage knows the span.
  - Where: `eventfull_follow/src/follower.rs` (`Follower::over`, `within`), `record.rs` (the range);
    `eventfull_spectrogram/src/producer.rs`, `settings.rs`; `eventfull_bursts/src/settings.rs`, `producer.rs`;
    `eventfull_rate/src/producer.rs`; P2482#19dec-1229b.
  - Tested: `eventfull_spectrogram/tests/it/span.rs`, `eventfull_bursts/tests/it/producer.rs`
    (`a_span_reads_only_its_samples_and_is_recorded`), `eventfull_rate/tests/it/producer.rs`
    (`a_span_is_recorded_as_the_range_read`).
- ✅ **AX-29 spectrogram-8m-points**
  - A spectrogram's FFT takes up to 2^23 points (`FFT_MAX`), 2^22 + 1 bins a frame of a real input. A batch of time
    steps holds at most 2^24 powers (64 MiB, `BATCH_POWERS_MAX`) and runs on at most one thread a step, so the
    largest FFT computes 3 steps at once on 3 threads; smaller ones take 2^16 samples of FFT input a thread.
  - The heat-map lane pools the bins to its rows as for any grid: a 2^23-point spectrogram draws a row a point.
  - Where: `eventfull_spectrogram/src/settings.rs` (`FFT_MAX`), `producer.rs` (`batch_of`); P2482#18dec-2348.
  - Tested: `eventfull_spectrogram` `producer::tests`; `eventfull_view/tests/it/heatmap_levels.rs`
    (`an_fft_of_the_most_points_draws_its_tone_in_the_pooled_row`).
- ✅ **AX-26 spectrogram-compact**
  - `Settings::precision` (`Precision`): a spectrogram's cells as f32 power or as i16 levels in steps of 0.01, 0.1 or
    1 dB, rounded to the nearest step; zero power takes the lowest value. `Settings::stft` and `averaged` take 0.1 dB
    (`Precision::DEFAULT`), tiles of `fft / 256` bins (`TILES_ACROSS_DEFAULT`) and no space overviews
    (`Settings::overviews`); summaries keep min, max, sum and flags. A record without the fields reads as f32 with
    overviews.
  - Size on P2654's `cube_18_water22.wav` (FFT 4096, step 1024, 8485 steps): 2,764 bytes a step against 28,328 for
    f32 with overviews in tiles of 4, 23 MB against 240 MB.
  - The heat map reads an i16 grid of dB (its unit, `GridShape::unit`): each cell within 0.05 dB of the f32 form's
    level, under one colour step over a shared range; each form's own floor within 0.4 dB on a 6 s test sound.
    `eventfull_benchmarks heatmap-lane` on 45 s: the whole lane in 0.41 s against 1.76 s, pans and zooms no slower.
  - A tile's mean level lies 2.5 dB below its mean power's level for one frame a step; a Welch average spreads less,
    so its floor sits up to 2.5 dB higher than the f32 form's.
  - Open: the track definitions once per store, not once per run.
  - Where: `eventfull_spectrogram/src/settings.rs` (`Precision`), `track.rs` (`level_of`, `db_unit`), `producer.rs`;
    `eventfull_view/src/heatmap/` (`mod.rs` `HeatmapFloor`, `strip.rs` i16 cells); `eventfull_store/src/read/grid/mod.rs`.
  - Tested: `eventfull_spectrogram/tests/it/levels.rs` (each level the rounded level of the f32 cell, the ends; bytes a
    step of noise in each form); `eventfull_view/tests/it/heatmap_levels.rs` (both forms' heat maps at three zooms),
    `heatmap.rs` (`a_floor_of_another_percentile_moves_the_ranges_bottom`).
- ✅ **AX-33 filter-track**
  - An events track of the items of another whose numeric field passes a filter (CAN frames of standard IDs 0x100 to
    0x10F), as a run of its own. Its items keep the input's start, end, flags and payload, so its track has the
    input's item type and kind, and its run carries the bundle of that type. The counterpart of Scopewright's TL-263.
  - A field's path steps through enum variants: `frame.id.Standard` reads a frame's 11-bit ID. An item of another
    variant holds no such field and does not pass (`Reading::Absent`); one that does not decode is counted
    (`Producer::unread`). The rate's filter reads paths the same way.
  - Settings: the filter, a span of the input (items starting in it), the result's instance, its track's label (its
    lane's title, at most `LABEL_LEN_MAX` bytes). A rerun with other settings is another run.
  - The rate, the filter and the histogram implement one trait, `EventsProducer`: a host runs each the same way, and
    `track_of` names a result's track from the store. Each adds its track as it begins, also for an input without
    items, so a producer over the result begins at once. `cause` sorts a producer's error
    into a `Cause` (settings, input, field, unresolved field, fault), so a host answers each refusal alike.
  - `Judge` finds the same items without a run, to dim the others in the lane itself (TL-387).
  - Where: `eventfull_filter/src/producer.rs`, `settings.rs`, `track.rs`; `eventfull_field/src/field/mod.rs`
    (`Field::read`, `Reading`), `filter.rs` (`passes_reading`); `eventfull_follow/src/input.rs` (`EventsInput`),
    `producer.rs` (`EventsProducer`).
  - Tested: `eventfull_filter/tests/it/main.rs` (whole, live, a span, refusals, track identities, a label);
    `track_of` and `cause` in each producer's tests;
    `eventfull_field/tests/it/main.rs` (a variant of one number, of named fields, a filter, refused paths).
- ✅ **AX-34 field-histogram**
  - A grid track of the items of an events track counted per bin of a numeric field and per time window, as a run of
    its own: a heat map of CAN frames by standard ID over time (`frame.id.Standard`). The counterpart of
    Scopewright's TL-264.
  - The windows are a rate's (`Counter`, a channel per bin), so a rate and a histogram of one input line up. Bin `j`
    holds `origin + j * width` units of a scale (`Magnitude`) up to the next; the grid's one axis is named after the
    field. An item outside the bins is counted apart (`Producer::outside`), one that does not decode too (`unread`).
  - Settings: window, step, field, bins, scale, tiles, a span of the input, the result's instance, its track's label
    (its lane's title, as a filter's), whether its lane draws the lowest bin on top (`low_end_on_top`, kept with the
    run for a host that reopens it; TL-270 draws it; a record without it rises). Limits: `BINS_MAX` (2^16),
    `COUNTS_HELD_MAX` (2^24 counts held: a window's buckets times the bins).
  - A window's time step sits at its middle: a heat map draws a step around its tick. The heat-map lane draws a grid
    of `u32` counts on a linear range from none to the most (`LevelRange::of_counts`).
  - Where: `eventfull_histogram/src/producer.rs`, `settings.rs`, `track.rs`; `eventfull_rate/src/counter.rs`
    (`CountSink`, `Counter::of_channels`); `eventfull_follow/src/grid.rs` (`leaf_shift`); `eventfull_view/src/heatmap/`
    (`mod.rs` `holds_counts`, `strip.rs` u32 cells, `colour.rs`).
  - Tested: `eventfull_histogram/tests/it/main.rs` (whole, live, a span and narrow bins, refusals, bins by scale,
    track identities, a label, a record from before `low_end_on_top`); `eventfull_rate/tests/it/counter.rs`
    (`each_channel_counts_as_a_counter_of_its_items_alone`); `eventfull_view/tests/it/heatmap_counts.rs` (each column draws its window's counts).

- ✅ **AX-35 series-operator**
  - A series track made from series tracks, as a run of its own: the counterpart of AX-33's filter for series. Its
    first operation, `Op::Channel(n)`, takes channel `n` of a series of several: a sound's left channel, one value of
    an ADC's or a CSV import's N. Scopewright's Split runs it once per channel.
  - Any series without axes whose samples are in chunks is an input, of any element: integers of any width and sign,
    floats, bits, complex pairs, an offset zero. The samples are copied in their own type, so the result has the
    input's element, unit, period and scale; a media-backed series is refused (`InputError::Media`).
  - The input's stretches carry over: a gap or a restart starts the result's stretch at the same tick, a scale change
    rescales it, samples lost inside a stretch start a new one. A result's stretch starts on its first sample's tick:
    exact from an input stretch's first sample or with a period of whole ticks. A span or a loss starting mid-grid on
    a period of fractional ticks rounds the result's ticks to within one tick of the input's.
  - Live: it reads the samples its caller's reader holds, open frames included (`Store::refresh_held`), so a slow
    series is followed sample by sample; a stretch read in two calls stays one. Settings: the operation, a span of the input, the result's instance, its track's label. A channel is a
    dimension of the result's identity, so each channel of one input is a track of its own.
  - Several inputs: `Producer::begin` takes a list of inputs and `catch_up` a reader per input; `Op::inputs` says how
    many an operation takes. Sum and product of tracks join as `Op` variants over two or more inputs on one clock and
    period, walked in step; the record then names every input. An `Op` of a newer version is refused
    (`SettingsError::Op`).
  - Where: `eventfull_series_op/src/producer.rs`, `op.rs`, `settings.rs`, `input.rs` (`Source`), `track.rs`;
    `eventfull_follow/src/input.rs` (`InputError::Media`).
  - Tested: `eventfull_series_op/tests/it/main.rs` (each channel over a gap and a scale change, every element type,
    live, a span, an empty input, refusals, track identities and a label); `op.rs` (a channel's parts).
  - Open: no test drives samples lost inside a stretch.
- ✅ **AX-36 series-numbers**
  - One place reads a series' samples as numbers, whatever element they are stored in: integers of 1 to 64 bits of any
    sign, bits, f32 and f64, real or complex. The spectrogram (AX-17), the burst detector (AX-21), series lanes and
    the XY view (TL-150) read through it and hold no lists of types of their own.
  - `ChainReader::visit_numbers` gives the numbers stored, as `f64`. `SeriesInput::visit` gives one channel at full
    scale 1 as `f32`: an integer over its range, from the element's zero where it has one, a float as is. It refuses
    bits, which have no scale.
  - Where: `eventfull_store/src/read/numbers.rs`; `eventfull_follow/src/values.rs`, `input.rs` (`SeriesInput`).
  - Tested: `eventfull_follow/tests/it/` (every element, bits refused), `eventfull_spectrogram` and `eventfull_bursts`,
    `eventfull_view/tests/it/xy.rs`.
- ✅ **AX-42 instance-table-export**
  - The instance table (AX-1) as a source of an export: its columns, its rows in the order shown.
  - Where: `eventfull_table/src/export.rs`.
  - Tested: `eventfull_table/tests/it/export.rs`.
- ✅ **AX-41 runs-define-their-types**
  - A run holds the definition of every type its tracks name, so its file alone says what they are. The spectrogram names
    hertz and decibels by their types (`units::Hertz`, `units::Decibel`) and gives its run the bundle that defines them;
    it named them by symbol, without one. The series operator and the filter pass on what their input's run holds.
  - `eventfull_follow` has the units (`hz_unit`, `db_unit`, `carry_units`), the passing on (`carry`) and
    `undefined_types`, which lists what a run names and does not define: for the test of a writer.
  - `eventfull_field::unit_symbol` gives the symbol of a unit by its type, and of an earlier file's by its name.
  - Where: `eventfull_follow/src/definitions.rs`; `eventfull_field/src/units.rs`.
  - Tested: `eventfull_spectrogram/tests/it/levels.rs`, `eventfull_series_op/tests/it/main.rs`; a unit test of the symbols.
- ✅ **AX-37 track-spread**
  - The numbers of a whole track counted: fields of an events track by path, the values of a series' samples, or a
    grid's cells. `Spread` gives least, most, mean, any quantile (the middle, 95 %), and bins on a linear or a log
    scale. NaN, infinities, absent fields and unread items are counted apart.
  - The bins find their own range: a power of two wide, at most `BINS_MAX` (512), the same in whatever order the
    values come. A quantile is known within a 512th of itself, and exactly for whole numbers under 1024.
  - `Counter` reads a bounded piece a call; a stretch of a series whose summaries say it is one number is counted
    without its samples. `Job` runs it on a thread: a report whenever the last one was taken, cancel after a piece, a
    run this process writes followed until it closes. At most `SPREADS_MAX` (64) fields or values at once.
  - `Detail` holds the same numbers along time, in at most `COLUMNS_MAX` (1024) columns whose width doubles as the track
    grows: least, most, mean and rms of samples, items that start in each. Beside it: how long items are and how quiet
    it is between them, the largest sample with those around it, samples at the element's limits, and a grid's mean
    and most at each place of each axis (`PLACES_MAX`, 8192) with the axis against time.
  - Late items (CORE-278) are counted after the run's own (`Counter::read_late`). Once the run is closed the quiet is that
    between all items; while it is written it leaves the late ones out.
  - A bool field counts as 0 or 1, an optional one where it holds a value.
  - `eventfull_field::numbers_of` lists the fields to count, each with its unit. A number of `exact_units` that a file
    keeps by name alone is read by that name, so no item type needs a resolver.
  - Its own crate beside AX-34: a histogram is a run written with bins fixed beforehand, over windows of time.
  - Where: `eventfull_spread/src/spread.rs`, `bins.rs`, `quantiles.rs`, `counter.rs` (`fields.rs`, `samples.rs`,
    `cells.rs`), `columns.rs`, `detail.rs`, `job.rs`.
  - Tested: `eventfull_spread/tests/it/` (each kind against a naive count, a scale change, NaN, empty, damage, dropped
    items, cancel midway, a live run followed, everything along time and along axes); unit tests of columns, bins, quantiles and `Spread`.
  - Open: state tracks; a run another process writes is counted as far as it was held, not followed; an events
    track's open items count once sealed.
- ✅ **AX-43 series-edges**
  - `eventfull_edges`: where one channel of a real series crosses a level, or a bit changes. The result is an events
    track of a run of its own. An instant per edge, its `Edge` item: whether the signal rises, and the part of a tick after the item's
    start, so jitter under a tick is kept.
  - A crossing lies on the straight line between the two samples around it; a bit's edge at its first new sample. An
    edge counts once the signal is past the hysteresis on the other side. It lies at the last crossing on the way.
    A gap, lost samples and NaN start afresh.
  - Settings: the level and its hysteresis in the unit of the track (each stretch's scale taken in), the direction, the
    channel, the instance, a span. Bits take no level, numbers need one.
  - `SeriesInput::of_numbers_or_bits` takes a series of bits; `of` still refuses one, as the other producers need.
  - Where: `eventfull_edges/src/detector.rs`, `place.rs`, `producer.rs`, `settings.rs`, `edge.rs`;
    `eventfull_follow/src/input.rs`, `values.rs`, `follower.rs` (`Sink::stretch`).
  - Tested: `eventfull_edges/tests/it/` (the arithmetic; known jitter over a gap at thirds of a tick, a level in volts on
    stored millivolts, bits, live against whole, a span, refusals).
  - Open: complex input is refused; no test drives samples lost inside a stretch.
- ✅ **AX-44 chart-inputs**
  - `eventfull_chart_inputs`: tracks read as plain numbers for charts of timing and protocols. Times are in seconds
    from an origin tick, and each row has its item's number for a click. Its structs have the fields of those of `ve_chart_kinds`,
    which this repository does not depend on: an app copies one into the other.
  - `read_edges`: the edges of one direction of an edges track (AX-43), or the starts of any events track.
  - `read_exchange`: messages of up to 16 tracks of one clock. A `Source` names the fields of sender, receiver, name, id
    and fault, and which items ask and answer. An answer goes to the latest open question with its partners and id; an
    open question asked again is another try. `Exchange::answer_times` gives the waits.
  - `read_bus`: the frames of a track of spans by address or message id.
  - Each read takes sealed items up to a named limit (`EDGES_MAX`, `MESSAGES_MAX`, `FRAMES_MAX`, `PARTNERS_MAX`,
    `OWNERS_MAX`) and says in `left` how many it left out. It blocks, so a view calls it on a worker thread.
  - Each read takes a `JoinedRun`, so a late item lies where its time puts it; `ItemAt` names the run that holds it.
  - `Field::in_words` reads a field as words: a text, an enum's variant, a number.
  - Where: `eventfull_chart_inputs/src/exchange.rs`, `pairs.rs`, `words.rs`, `edges.rs`, `bus.rs`, `take.rs`;
    `eventfull_field/src/field/mod.rs`.
  - Tested: `eventfull_chart_inputs/tests/it/` (exchanges like USB PD, I2C and CAN with known answer times, a load, jitter
    a day into a recording, spans, limits, refusals); unit tests of the matching; `eventfull_field/tests/it/`.
  - Open: messages of tracks on different clocks; stretches a bus was not recorded in; samples for an eye diagram.
- ✅ **AX-45 chart-inputs-in-steps**
  - `EdgesRead`, `ExchangeRead` and `BusRead` make the reads of AX-44 a step at a time. A view shows what is read so
    far, stops between two steps, and goes on with a new reader of the same run as it grows. No item is decoded twice.
  - `ExchangeRead::exchange` merges and matches the messages anew, so an answer read later still finds its question.
  - `Words::First` takes the first of several paths that an item holds, as an address of 7 bits or of 10.
  - `Step` says how many items a step read and how many sealed ones the next finds. The limits are those of AX-44.
  - Where: `eventfull_chart_inputs/src/take.rs`, `edges.rs`, `exchange.rs`, `bus.rs`.
  - Tested: `eventfull_chart_inputs/tests/it/steps.rs` (a cut at every place against one read, a run that grows between two steps), `exchange.rs`.

## Widget API (`API`)

- 🚧 **API-1 view-context**
  - `ViewContext` shares cursor, hover, skim, selection and window between views; `ViewState` links, pins and syncs to
    it, a view without a time window through a `ViewLink` of its own (TL-150).
  - The view that plays shares a `RunningPlay`: the playhead at its start, the clock and its instant then, the speed, the
    stop or loop. `Shared::playhead` works out from it where the playhead stands now, so a linked view moves at its own
    frame rate, also while the one that plays is hidden. A cursor put by another view ends it.
  - Where: `eventfull_view/src/context.rs`, `running.rs`, `state/mod.rs`; `eventfull_timeline/src/widget/mod.rs`.
  - Tested: `eventfull_view/tests/it/{context,running}.rs`; kittest `eventfull_timeline/tests/ui/transport.rs`,
    `tests/ui/xy.rs` `a_play_moves_the_cursor_without_a_frame_of_the_timeline`; `eventfull_player/tests/it/play.rs`
    `a_linked_view_goes_on_between_two_calls_of_the_player` (by the sound heard, else the wall).
  - Open: the widget's hover and selection through the context; stacked views aligned to the pixel; a table and plots.
- 🚧 **API-2 view-state**
  - `Layout` and named `Layouts` save lanes (`LaneDef`), groups, overlays, the reference clock (`ClockRef`), the window.
  - Where: `eventfull_view/src/layout.rs`, `state/mod.rs`; the bundle by `source_bundle!` in `lib.rs`; wire `w3.1` (CORE-135); `LaneDef::digits`, `digits_from` (TL-45), `cursor_readout` (TRK-2) w2.1, `colour` (TL-161), `form` (TL-162) w3.1, `icons_px` (TL-186) w5.3, `RangeRule::Bounds` (TL-45) w5.22.
  - Tested: `eventfull_view/tests/it/layout.rs`; `tests/it/evolution.rs` (`version_and_bundle_follow_the_source`).
  - Open: formats, colour rules, markers and selections in the layout; picking a layout by a capture's content.
- 🚧 **API-3 navigation-and-events**
  - `ViewState` calls (`set_window`, `fit`, `focus`, `go_to`, `drive`); `TimelineResponse` reports click, cursor, hover.
  - Where: `eventfull_view/src/state/mod.rs`, `transport.rs`; `eventfull_timeline/src/widget/mod.rs`, `transport.rs`.
  - Tested: kittest `eventfull_timeline/tests/ui/transport.rs`.
  - Open: animation; window, selection, hover in/out, double-click, context menu, marker events; visible items.
- 🚧 **API-4 stable-references**
  - `ItemRef` (run, track, ordinal) is stable while its run exists; reads name items by `ItemName` (CORE-73).
  - Where: `eventfull_core/src/ids.rs`, `eventfull_store/src/item_name.rs`.
  - Open: a short string for a view (window, layout, selection) and its parsing back.
- ✅ **API-5 editable-user-items**
  - `Editor` runs `EditIntent`s on user items via the store per actor: undo, `CallHook` veto, snapping, conflicts.
  - Where: `eventfull_view/src/intent.rs`, `src/edit/`; `eventfull_timeline/src/widget/edit.rs`; CORE-125.
  - Tested: `eventfull_view/tests/it/edit.rs`; kittest `eventfull_timeline/tests/ui/edit.rs`.
  - Open: an agent's op from a CLI; items on other clocks (TL-112); background ranges.
- 🚧 **API-7 view-link-maps**
  - `ViewState::link_through` links a view to a context on another clock through a two-way `ClockMap` (a store's
    `ClockGraph::route`, or segments set by hand): cursor, skim, the selection's range and the window cross it both
    ways, a window at the segment's rate. Items and tracks cross as they are. A view keeps its own exact ticks through
    a round trip. A time the map does not reach shows as off the view (`OffMap`), never at the map's edge.
  - For comparing two projects side by side (AX-9): two stacked timelines with linked cursors.
  - Where: `eventfull_view/src/through.rs`, `state/mod.rs`.
  - Tested: `eventfull_view/tests/it/link_maps.rs`; kittest `eventfull_timeline/tests/ui/compare.rs` (two stacked
    timelines on two clocks, a click in either puts the cursor in both).
  - Open: a mark for a cursor off the view; a one-way map (an edit timeline) linking forward only.

## Scenarios (`SCN`)

One app, `eventfull-scenarios`, is eventfull's demo, benchmark and end-to-end test runner. A scenario is a story in
steps; the same steps run in a window or headless with a report.

- ✅ **SCN-1 scenario-frame**
  - A `Scenario`'s steps run in order (`run`, or a `Worker` thread), timed, with metrics and checks as report tables.
  - Once `Worker::wait` says the worker ended, `Worker::send` refuses, also after a panic.
  - Where: `crates/apps/eventfull_scenario/`.
  - Tested: `eventfull_scenario/tests/it/main.rs`.
- ✅ **SCN-2 scenarios-window**
  - The gallery's Scenarios page: scenario, size, seed pickers, Step, Run all, Reset; the stage's store in the timeline.
  - Where: `crates/apps/eventfull_scenarios_ui/src/page.rs`.
  - Tested: `eventfull_scenarios_ui/tests/it/main.rs` (`project_layers_runs_in_the_window`,
    `crash_recovery_runs_in_the_window`).
- ✅ **SCN-3 scenarios-cli**
  - `eventfull-scenarios-run` runs headless without egui, printing tables; `eventfull-scenarios` opens the window.
  - Where: `eventfull_scenarios_args` (`OptionsArgs`); `just scenarios-run`, `just scenarios`.
  - Tested: `eventfull_scenarios_run/tests/it/main.rs`, `eventfull_scenarios_app/tests/it/main.rs`.
- ✅ **SCN-4 project-layers**
  - A result layer over a closed run, undone and redone many times, timed; a second open of the file finds it.
  - Where: `eventfull_scenarios/src/project_layers.rs`.
  - Tested: `eventfull_scenarios/tests/it/main.rs` (`every_scenario_passes_at_test_size`, `a_run_repeats_its_metrics`).
- ✅ **SCN-5 crash-recovery**
  - Cuts a project file at seeded points mid-write; each reopen keeps the closed run whole, the open run a prefix.
  - Where: `eventfull_scenarios/src/crash_recovery.rs`.
  - Tested: `eventfull_scenarios/tests/it/main.rs` (`every_scenario_passes_at_test_size`).
- 📋 **SCN-6 live-follow**
  - A capture up to 10 Gbit/s written live, read by another process at frame rate; reports rate, lag and drops.
- 📋 **SCN-7 motor-zoom**
  - An hour of three phase currents at 48 kHz zoomed in octaves to samples; layout time per zoom, cold and warm.
- 📋 **SCN-8 picture-grid**
  - A picture track beside events, scrubbed and zoomed to thumbnails.
  - Open: waits for TL-38.
- 📋 **SCN-9 bus-scale**
  - 100 CAN tracks of up to 100M frames, panned and zoomed at full zoom-out; from the `widget` and `view-bins` benches.
- 📋 **SCN-10 report-upload**
  - Sends the headless report to a results server.
- 📋 **SCN-11 headless-frames**
  - The window binary draws the scenario page headless after each step; frame and layout time as metrics.
- 📋 **SCN-12 store-read-benches**
  - Moves `eventfull_benchmarks`' store and read benches into scenarios; codec and SIMD microbenchmarks stay.
- 📋 **SCN-13 lane-render-benches**
  - Moves `eventfull_benchmarks`' lane benches into scenarios: layout headless, painting through SCN-11.
- ✅ **SCN-14 review-comments**
  - Two actors, 500 threads on a CAN and video sample: edits, resolve, undo and redo, a rerun under threads, reload, export and CSV import. `crates/apps/eventfull_scenarios/src/review_comments.rs`.
  - Gallery page "Lane and panel" shows the commentary lane and the comments panel over one comment view: `crates/apps/eventfull_gallery/src/pages/comments.rs`.

## Build and CI (`BUILD`)

- ✅ **BUILD-1 test-and-ci-foundation**
  - `justfile`: `test` (nextest, doctests, `fuzz-smoke`, `--changed`), `lint` (checks only), `install`, `deploy`.
  - Where: `justfile`, `Cargo.toml`, `spirit_level.toml`, `.config/nextest.toml`.
- ✅ **BUILD-2 ci-workflow**
  - On pushes to main and `next` and on pull requests, parallel jobs in an Arch Linux container (FFmpeg 9): `just lint`
    (`spl check`, the evolution check, the Windows-only crates), `just test` and `just coverage` (BUILD-10).
  - The setup is shared (`.github/actions/arch`); the cargo cache is saved from main and `next` only.
  - Where: `.github/workflows/ci.yml`, `.github/actions/arch/action.yml`.
- 🚧 **BUILD-3 core-test-depth**
  - Property tests compare segments and the store's operations against naive models (CORE-129).
  - Tested: `eventfull_store/tests/it/segments.rs` (`segments_match_a_naive_model`);
    `eventfull_store_ops/tests/it/model.rs`.
  - Open: Criterion benches on millions of events with a regression check; current benches report numbers only.
- 📋 **BUILD-4 cd-and-downstream-check**
  - Rustdoc built and checked; a check that IOWeaver and RockFace still build against `main`.
- ✅ **BUILD-5 synthetic-workloads**
  - `eventfull_datagen` makes seeded event, span, CAN, series and video workloads; `eventfull_samples` caches each run.
  - Where: `crates/fixtures/eventfull_datagen/src/`; `crates/fixtures/eventfull_samples/src/cache.rs`.
  - Tested: `eventfull_datagen/tests/it/main.rs`; `eventfull_samples/tests/it/cache.rs`.
- ✅ **BUILD-6 time-storage-benchmarks**
  - `eventfull_benchmarks` times start-tick codecs, SIMD bit layouts (AVX-512, AVX2, NEON) and per-pixel lane rendering.
  - Where: `crates/apps/eventfull_benchmarks/src/` (`codec.rs`, `simd.rs`, `render.rs`).
  - Tested: unit tests of every codec, layout and renderer.
- ✅ **BUILD-7 samples-copy-shared**
  - `EventsRun::copied` keeps one copy per cached run in the samples cache (`<run>-copy`, made once, renamed whole);
    the cache keeps `GENERATIONS_KEPT` generations, others go after a day unused.
  - Where: `eventfull_samples/src/cache.rs` (`copy_folder`, `prune`).
  - Tested: `eventfull_samples/tests/it/cache.rs` `copied_leaves_nothing_in_the_temp_dir`;
    `cache::tests::a_temporary_sibling_gone_since_the_listing_is_no_error`.
- ✅ **BUILD-9 allocation-survey**
  - `eventfull_benchmarks alloc-survey` counts allocations and bytes per unit of each store, view and ww_tape path:
    ingest per push and chunk, open, close, reads, segments, lane layout and paint, tape writes and reads.
  - With feature `dhat` it writes a dhat profile per path; `dhat-top FILE` ranks its sites with their callers.
  - Where: `crates/apps/eventfull_benchmarks/src/` (`alloc_survey.rs`, `dhat_top.rs`, `tape_defs.rs`, `allocs.rs`).
  - Tested: run on build-1 (7 Dec 2026), counts matching between the counting allocator and dhat.
- ✅ **BUILD-10 test-coverage**
  - `just coverage`: nextest under cargo-llvm-cov, lcov in `target/coverage/lcov.info`, line coverage per crate as a
    Markdown table (`eventfull-coverage`). CI uploads it to Codecov, puts the table in the job summary, keeps the lcov.
  - Doctests are not measured: cargo-llvm-cov runs them only on a nightly rustdoc.
  - Where: `justfile`, `crates/apps/eventfull_coverage/src/main.rs`, the `coverage` job of `.github/workflows/ci.yml`.
  - Tested: `eventfull_coverage` unit tests and `tests/it/main.rs` (the binary on an lcov file).
- ✅ **BUILD-11 units-in-types**
  - Time quantities carry their unit in their type (spl C0033): exact_units' `Nanos`, `Millis`, `Secs`, eventfull_time's
    `FloatSecs` and `Tick`, `Duration`; names drop the unit. Saved fields keep their wire shape under a waiver.
  - Every crate, 13 Dec 2026; waivers only where a bare number is right (wire shapes, values only printed).
- ✅ **BUILD-12 deterministic-proptest-seeds**
  - Every `proptest!` of the workspace shares one seed and no failure persistence, set once in `.cargo/config.toml`
    (`PROPTEST_RNG_SEED`, `PROPTEST_DISABLE_FAILURE_PERSISTENCE`, `force = false`): a plain `cargo test` or
    `cargo nextest run` is deterministic and leaves no `proptest-regressions/*.txt` in the checkout, not only through
    `just test`. `just explore` sets its own `PROPTEST_RNG_SEED` first, which wins over the config's, to search on a
    random seed instead; it prints that seed so a failure can be replayed (`just seed=N explore`) or pinned as a
    fixed test. Failure persistence stays off either way.
  - Where: `.cargo/config.toml`; `justfile` (`explore`, `seed`).
  - Tested: every crate's proptests (`eventfull_core`, `eventfull_time`, `eventfull_store`, `eventfull_store_ops`)
    pass `just test` the same way on every checkout; `eventfull_core/tests/it/slots.rs` and
    `eventfull_time/tests/it/map_props.rs` no longer set their own seed.

## Event table (`TBL`)

A second view of the same tracks: events as rows. `eventfull_table` shows one events track on egui_tabular (AX-1),
linked to the timeline through API-1; IOWeaver plans this view as VIEW-6 on egui_tabular. The prototype's stub of
the same name was dropped (see below).

- 📋 **TBL-1 event-table-view**
  - Events as a growing table: column decoders per track, mixed track types, filters, sort, stick to the end.
  - Where: AX-1 has one closed track's rows, its fields as columns, sorted by any column (`eventfull_table`).
  - Open: a growing track; several tracks; filters; a "races" column of relations between rows; striping; comments per event or kind; back and forward (TL-27).
- 📋 **TBL-2 track-overview-table**
  - A table and tree of the tracks: sizes, counts, errors, saving state, a blink on new events, data sources.
  - Where: `TrackFacts` (`eventfull_store/src/catalogue/mod.rs`) has kinds, clocks, relations; `EventReads::len` counts.
- 📋 **TBL-3 table-timeline-link**
  - Table and timeline linked both ways through API-1: select, reveal, hover, follow the view; tabs per item kind.
- 📋 **TBL-4 fixed-position-table**
  - One row per kind, updated in place, expanding into fields; changed values coloured, fading; "notch" hides noise.
- 📋 **TBL-5 terminal-view**
  - A byte stream as text in time order across sources, no row cap, each character jumping to its event.
- 💡 **TBL-6 field-drag**
  - Drag a decoded field onto a table, a plot, the track list or the filter box; a path names it. Needs CORE-59.
- ✅ **TBL-7 rows-under-path**
  - `EventTableView::under_path` takes a tool's kind and a path in window points and names the columns and rows whose
    cells it touches as last drawn: each row's event, time and texts as shown. At most `PATH_ROWS_MAX` rows, the rest
    in view counted. The heads are no cells.
  - Where: `eventfull_table/src/path.rs`, `cells.rs`. Tested: `eventfull_table/tests/it/table.rs`.

## Questions (`QRY`)

- ✅ **QRY-1 project-questions**
  - One crate answers questions over a project file, a single tape or an open store: summary, tracks, one track, its type,
    runs, one run, made-from with the reason a result is stale, layers, clocks, storage, items, stats, check.
    `ef` prints the answers as tables or `--json`; `ef mcp PATH...` serves them to agents.
  - It only reads: no lock, no byte changed, also while another program writes. Reads, lists and texts are bounded; a cut
    list gives a cursor. A run named is read with its late items in place, each under the run that holds it. An agent reaches only the paths named at the start, and texts of a file are marked as data.
  - Where: `eventfull_query/src/`, `eventfull_query_mcp/src/`, `eventfull_project_args/src/`, `eventfull_project_cli/src/`.
  - Tested: `eventfull_query/tests/it/`, `eventfull_query_mcp/tests/it/`, `eventfull_project_cli/tests/it/asks.rs`.
- ✅ **QRY-2 range-analysis**
  - Questions over a range: `buckets` (count, least, most, mean, RMS), `histogram` (also of lengths and intervals),
    `spectrum` with its peaks, floor and bands, `search` by level, value or text, `compare` of two tracks, runs or ranges.
    `search` takes a least `gap`: matches nearer to each other are one row, so a click that rings is found once.
  - Times are read and told on any clock of the project, or on the asking program's own (`Source::on_clock`).
    Reads and replies are bounded; a cut answer says where, and a caller sets lower limits or stops a question
    (`Budget`). Live and unsaved data of an open store is included.
  - A range without `from` or `to` goes from the first item shown to the end of the last there is so far, also while a run
    is recorded; `compare` with `align` and times such as `+1s` count from that first item (`TimelineTrack::extent`).
  - Where: `eventfull_query/src/` (`buckets.rs`, `histogram.rs`, `spectrum.rs`, `search.rs`, `compare.rs`, `times.rs`,
    `budget.rs`), `eventfull_project_cli/src/render/figures.rs`.
  - Tested: `eventfull_query/tests/it/analysis.rs`, `eventfull_project_cli/tests/it/asks.rs`.

## Window and home (`SRC`)

A window asks for what it shows, and gets the same answers whether the project lies in its program or on another PC.

- ✅ **SRC-2 marks-contract**
  - A window asks about the project, its clocks, tracks, runs, user items, the items of lanes and the definitions of types. An
    answer comes in pages, all of one version of the project, which each page names; else the ask is refused by name.
  - Each answer, and each lane of items, has a stamp. An ask that names it is answered `Same` while nothing changed.
  - `News` names the tracks and runs that moved, and holds no data. The window asks again with its stamps.
  - `Up` and `Down` are the messages of a link, numbered both ways. Reading one checks it against `limits` before use.
  - The wire line is `w0.0`. Both sides of a link need the same hash of the contract, which their `Hello` names.
  - 📋 The step to `w1.0`, in the release whose windows ask other PCs: `wire = "w1.0"`, the crate in the justfile's
    `saved_crates` with its first snapshot, and `own_snapshot!()` in place of `source_bundle!()`. Then a test that reads
    the bytes this release writes, and each type reviewed for growth once more. Types of `eventfull_core` and `ww_tape`
    that a page carries need one rule: a newer revision of theirs goes only to a side that said it reads it.
  - 📋 Lanes as numbers to draw (`Bins`, `Columns`, `Grid`) in a contract of their own, still `w0.0`.
  - 📋 An ask for what a path of the project holds.
  - Where: `eventfull_marks_api/src/`. Tested: `eventfull_marks_api/tests/it/` (every limit, damaged bytes, messages of a
    later release).
- ✅ **SRC-3 view-source**
  - `ViewSource` is the one trait a window uses: `want` what a view shows, `get` each answer with how fresh it is. An answer
    stays the same `Arc` while nothing of it changed, and so does each lane of it.
  - `Laid` shows an app's own edits of user items over the answers of any source. An edit shows at once and stays over older
    answers. It goes once an answer has it, or on a refusal, together with the edits made on top of it.
  - The app writes by itself: `call` carries bytes only the app knows, and is off without a grant.
  - `Collect` joins pages and refuses any that is not what was asked for: another version, kind, row, hash or size.
  - Where: `eventfull_source/src/`. Tested: `eventfull_source/tests/it/`, and for each source `eventfull_source_testkit`.
- ✅ **SRC-4 home-answers**
  - `Answerer` gives the pages of an answer about an open store. `LocalSource` is a `ViewSource` over them in one program.
  - It starts no thread and reads no clock. A question is a `QuestionWork` that the app runs where it likes.
  - `Home` answers many windows over links. It is a value the app drives: the app hands it messages and the time, and takes
    the next message. Windows and their asks take turns of a page. `HomeLimits` bounds windows, open answers, news and questions.
  - The app says what each window may do now (`Grants`). That is asked before each message, so a narrower `Grant` holds from the
    next answer on. A grant that is taken away closes the link. Questions need the right to all of the project.
  - A window with some lanes gets no name, count, search or error text of another. A lane it may not see is answered as one that
    does not exist. Its versions are a count of its own, so it does not learn how often the rest changes.
  - An ask for items copies nothing of the project's state. The lists keep what they need of it until an entry is made.
  - 📋 To list all runs still takes the store's layers and a row for each: about 50 ms with 10,000 runs.
  - Where: `eventfull_home/src/`. Tested: `eventfull_home/tests/it/` (`grants.rs`, `limits.rs`, `costs.rs`).
- ✅ **SRC-5 far-source**
  - `FarSource` is a `ViewSource` over a link to another PC. The app carries the messages, in any order and more than once.
  - While the link is gone, what was looked at stays and says that it is old. Nothing is queued meanwhile or sent twice. A call
    whose answer was lost ends as `Unknown`. Connected again, a view asks anew with its stamps.
  - The first answers of a project of 10,000 runs take 422 kB and 2 trips; a test holds them under 500 kB.
  - 📋 What was looked at, kept on disk.
  - Where: `eventfull_source/src/` (`far.rs`, `link.rs`). Tested: `eventfull_home/tests/it/` (`far.rs`: every promise of a source
    through bytes, over `MadeLink`, which is late, repeats and reorders by seed; `links.rs`).

## Storage locations (`LOC`)

An app's projects over several drives, as Steam keeps library folders: `eventfull_locations`, shared by Scopewright and
Zyablik (design in tpm `prj/P2482-scopewright/design/libraries.md`; ported from Zyablik's `zyablik_library`, CAT-10 and
CAT-12). A drive is registered once, by writing its marker; every PC then shows it online or offline, with no step per PC.

- ✅ **LOC-1 locations-and-markers**
  - A marker file per app per location (id, name, library): the base, `add` (an empty folder), `remove` (its marker), `forget` (an offline one); online only while the marker is there, an app's gate, free space, the new-projects target with the base in its place.
  - Where: `eventfull_locations/src/` (`marker.rs`, `locations.rs`, `error.rs`, `id.rs`); P2555#19dec-1254.
  - Tested: `eventfull_locations/tests/it/locations.rs` (add, refusals, offline for each reason, gate, free space, target, remove, forget), `zyablik.rs` (Zyablik 0.9.2's markers read unchanged).
- ✅ **LOC-2 mount-discovery-watch**
  - Markers found at mount points (`/run/media/<user>`, `/media`, `/mnt`, `/Volumes`, drive letters), at a mount's root or one folder down: new drives seen, moved ones healed, names followed; `Watch` polls on a thread at the app's interval.
  - Where: `eventfull_locations/src/discover.rs`, `watch.rs`.
  - Tested: `eventfull_locations/tests/it/discover.rs` (plugged, pulled, healed, new, renamed, another library's drive, the watch thread).
- ✅ **LOC-3 locations-finder**
  - `LocationsFinder`: the store's `Finder` over the online locations, a project found by its id after a move by hand, bounded by depth and file count.
  - Where: `eventfull_locations/src/finder.rs`.
  - Tested: `eventfull_locations/tests/it/finder.rs`.
- ✅ **LOC-4 locations-widget**
  - `eventfull_locations_ui`: the app's plain model drawn as a rail of locations (online or why not, free space as a bar, projects and their size) and the picked one's projects with age and size. Out come intents: move, cancel a move after asking, add, remove or forget after asking, send new projects there. Every control that cannot run is off and says why.
  - Where: `eventfull_locations_ui/src/` (`model.rs`, `intent.rs`, `view.rs`, `why.rs`); P2555#19dec-1255b. Zyablik's `library_page` moves onto it in its own repo.
  - Tested: `eventfull_locations_ui/tests/it/widget.rs` by accessible labels (offline with why, a cancel that asks, moves off with why, each intent), snapshot `tests/snapshots/locations.png`.
- ✅ **LOC-5 crash-safe-moves**
  - `ProjectMove`: a project (a folder, or `<name>.wwt` with `<name>.files`) moved to another location, renamed on one file system, else copied, read back by SHA-256, checked by its listing and `ProjectId`; a copy from another library under a new name; cancel before the copy is placed. A move file in the copy and the app's `MoveRecords` let `recover_moves` end or take back a crashed move; Zyablik 0.9.2's move files read unchanged.
  - Where: `eventfull_locations/src/moving/` (`mod.rs`, `record.rs`, `recover.rs`, `files.rs`, `lock.rs`, `watch.rs`); P2555#19dec-1255.
  - Tested: `eventfull_locations/tests/it/moves/` (`crash.rs`: SIGKILL at every step, both shapes, rename and copy, then recovery to one whole project; cancel at every step, refused switch, refusals, differing bytes and id, copy under a new name, taken back, source offline, half-placed; `zyablik.rs`: 0.9.2 move files read and recovered); `lock.rs` (a child not yet at its `exec` keeps no writer out).

## Audio input (`AUD`)

Sound cards as capture sources: data as the hardware gives it, nothing converted or dropped without a mark (design in tpm
`prj/P2555-eventfull/design/capture-sources.md`, pieces 1 and 2).

- ✅ **AUD-1 audio-in-contract**
  - `eventfull_audio_in`: formats (rate, channels and mask, container and valid bits, kind; the container a `Count` bounded to 8, 16, 24, 32 or 64 by exact_units' `OneOf`, so construction and the wire read refuse any other), endpoints with the USB device (`ww_usb_id::UsbDevice`: ids, serial when present, port path, so two cards of one vid:pid differ) and driver, probes (formats accepted one by one, declared ranges, periods, channel names, controls, effects, clock, quirks), state (gain per channel in dB against unity, the `Gain` alias, mute, sessions, consent), blocks, events, refusals; `AudioInput` and `CaptureStream`; the capture ring and `Continuity`, which tells a start offset (positions stamped at a block's end) from a first buffer lost; other endpoints of the same device with who holds them; `FakeInput` behind `fakes`.
  - Where: `eventfull_audio_in/src/`; P2555#19dec-1508.
  - Tested: `eventfull_audio_in/tests/it/` (`fake.rs`: refusals, gaps, flags, overruns, a device gone; `ring.rs`: order, overruns, lost events, no allocation in the writer; `wire.rs`: round trips). Its types are saved data, in the evolution check.
  - Wire `w2.4` (AUD-10): `State::reserved`, the device reservation's `Holder` (application, its device name, priority, process); `Probe::left_out`, what the hardware offers that the contract does not carry, with why; `Refusal::Held`, a holder that did not let go and the programs with the device open; `Notice::Reserved`. `ConsentDenied` covers a device node's permissions too.
- 🚧 **AUD-2 wasapi-exclusive-capture**
  - `eventfull_audio_wasapi`: every capture endpoint (present or not) with its USB device and driver from the device node: the serial from the instance path, the port from the location path (`PCIROOT(0)#PCI(0103)#PCI(0000)#USBROOT(0)-7`); the probe asks each rate, shape and channel mask in exclusive mode; state reads volume per channel, mute, sessions and consent; event-driven exclusive capture on a thread under MMCSS "Pro Audio" into the ring, every buffer flag kept, gaps from device positions, volume and mute changes and a device gone as events. A refused format names every accepted one.
  - Where: `eventfull_audio_wasapi/src/win/`; P2555#19dec-1508.
  - Tested: unit tests of the pure parts (candidates, channel names, codes, device ids, serials and port paths, consent); `tests/it/system.rs` on Windows (endpoint list, an unknown id); the Windows build checked by `just lint`.
  - Hardware run 1 (UMC202HD, 19 Dec 2026): list and state right; the probe accepted nothing because the driver's declared bits (valid bits) were read as containers, so 24 in 32 was never asked. Now either bound may match (`candidates.rs`). Effects come from the endpoint's `FxProperties` registry key (`fx.rs`, `win/fx.rs`); the probe reports the device format and the shared engine's mix format apart; drivers carry their installed name.
  - Hardware run 2 (19 Dec 2026): all six rates accepted, no overrun, stall or timestamp error at 96 and 192 kHz, run over ssh. The first device position was always one buffer. `GetBuffer`'s page allows both readings, so the stream now decides by each block's host time, its read time and the start. While the card's output plays at 48 kHz it takes only 48 kHz; probe, state and the refusal name that endpoint and process.
  - Open: run 3 of `eventfull_audio_check/README.md` confirms the start offset on the card; ✅ once it passes.
- ✅ **AUD-3 audio-check-cli**
  - `eventfull-audio-check`: `list`, `probe`, `state`, `record` (seconds at a rate into WAV exactly as delivered, a report of positions, gaps, overruns, stalls, flags, the start offset and its times, the time between blocks, the device rate by a least squares fit with its error and the run length it needs, the stop cause) and `wav` (a file's format, frames and hash, to compare); `record --out FILE.wwt` records into a project's run (AUD-5) and `run` makes the same report again from the run alone; `--backend wasapi|fake`. `live` prints levels, the clock fit and trouble each second (AUD-8); `gain` and `mute` set the card, `live --try-gain`/`--try-mute` put both back. Nothing else changes the system.
  - Where: `eventfull_audio_check/src/` (the library), `eventfull_audio_check_args`, `eventfull_audio_check_cli`; P2555#19dec-1508.
  - Tested: `eventfull_audio_check/tests/it/record.rs` on the fake (10 s at 96 kHz bit for bit, a cut last block, a skip left unfilled, a start offset and a first buffer lost, the clock fit, flags and overruns counted, a device gone, a refusal; a run's replayed report equal to its recording's); `eventfull_audio_check_cli/tests/it/` (the binary on the fake: list, probe, state, a recording read back by hash from WAV and from a run, a refused rate); the Windows build checked by `just lint` and run under Wine.
- ✅ **AUD-5 audio-recorder**
  - `eventfull_audio_record::Recorder` writes any backend's stream onto a run: samples as delivered (i8, i16, i32, f32, f64; full scale 1 by the track's scale; packed 24-bit samples left-justified in i32), a span per block with device position, frames, performance-counter times and flags, and an event per start offset, gap, overrun, volume or mute change and stop. Missing frames stay a gap in the samples. The run's settings are the source: format with valid bits, endpoint, device, driver, period, volume and mute at the start, the person's note. Its clock is the device's. `Recording` reads it all back, samples byte for byte, and gives the take's span on that clock (`span`).
  - The samples are a series in the project file, the shared chain like any other (CORE-69): a take makes no stream file.
  - An integer sample is stored as its valid bits, shifted down out of its container with the sign kept, in the narrowest of i8, i16, i32 that holds them; the samples' track names `container` and `valid`, and `Recording` rebuilds the device's bytes. Bits set below the valid ones mark their block (`FLAG_PADDING`) with an `Event::Padding` that counts them (`Finished::padded`, the check's `padding` line); floats as delivered. A run of 0.113, its track naming no `valid`, reads as written.
  - Where: `eventfull_audio_record/src/` (`record.rs`, `layout.rs`, `form.rs`, `read.rs`), `eventfull_audio_in/src/recorded.rs` (`Source`, `BlockMark`); P2555#19dec-1508b.
  - Tested: `eventfull_audio_record/tests/it/` on the fake (`formats.rs` every format as its valid bits and byte for byte back, `gaps.rs` discontinuities, overruns, padding bits set and a device gone, `project.rs` a project file opened again, and no file beside it); `form.rs` unit tests (every container and valid width, padding counted, a 0.113 run).
  - Hardware (UMC202HD, 20 Dec 2026): steps 11 and 12 of `eventfull_audio_check/README.md` pass: 300 s at 96 kHz, 28 800 000 frames clean, the run read back with the same run id and hash.
  - Hardware again with the take in the project file (UMC202HD, 20 Dec 2026): steps 11 and 12 pass, 28 800 000 frames clean, the same hash read back; `takes.wwt` alone, 191 582 208 bytes for 230 400 000 bytes of samples.
  - Hardware with the valid bits stored (UMC202HD, 20 Dec 2026): steps 11 and 12 pass, 28 800 000 frames clean, 0 padding, the same hash rebuilt (0x6b81d719fc7c39df); the take 133 906 432 bytes for 230 400 000 of samples, against 191 582 208 with the container; the earlier take reads back with its own hash.
- ✅ **AUD-6 audio-host-map**
  - A recording's run gets a clock map from the device's clock to the host's when it finishes: a segment per stretch whose device positions run on, the least squares line of `ClockFit` through its blocks' host times (each block's end). Each segment's error bound is the farthest any block's host time lies from it as stored, exact from the hull of the pairs, plus a tick for rounding. Positions going back start a new segment; blocks flagged with a timestamp error are left out; under three blocks a stretch gives no map, and the run none (`NoMap`). `Recording::host_map`, `host_time`; `eventfull-audio-check` prints the map.
  - Where: `eventfull_audio_record/src/host.rs` (`HostFit`, the hull), `record.rs` (`Finished`, `RecorderOptions::host`), `read.rs`; `ClockFit` in `eventfull_audio_in/src/clock_fit.rs` (moved there for AUD-8); P2555#19dec-2223b.
  - Tested: `eventfull_audio_record/tests/it/host_map.rs` (300 s at -191.9 ppm in 1 ms steps: one segment within 1 ppm, every block within its bound and the bound tight; a restart; timestamp errors; two blocks; an app's host clock), unit tests of the hull in `host.rs`, `eventfull_audio_check/tests/it/record.rs` (the fake maps exactly).
  - Hardware (UMC202HD, 20 Dec 2026): steps 11 and 12 pass: one segment at -192.2 ppm within 5.8, every block within 0.644 ms (residual 0.289 ms rms), the same map read back from the run.
  - Open: a clock that curves gets one line per stretch and a wider bound: segments cut where the residual grows are planned when a recording needs them.
- ✅ **AUD-7 audio-input-api**
  - `AudioInputApi`: one capture endpoint as a wire_weaver API root, for a host to mount as a device: endpoint, probe, state and notices read; the format, period and hardware setup a recording takes are properties that edit. `notices` names what a person must know before a recording (a gain not at 0 dB, mute, other programs holding the endpoint, privacy denied or unreadable, the same device held at another rate, a format the device did not take) and `NoticeOwned::of_event` while it runs (gaps, overruns, stalls, gain changes, lost events, a stop not asked for); `blocks` tells which keep a recording from starting. `Setup`: per channel the input kind, gain, +48 V and pad as the person set them, kept with the run in `Source::setup`. `AudioInputServer` (feature `serve`) serves one endpoint of any `AudioInput` in the host's process as a mount backend, its probe asked once; what the host's recording tells (`tell`) follows the endpoint's own notices until `forget_told`.
  - Where: `eventfull_audio_in/src/` (`api.rs`, `notice.rs`, `setup.rs`, `serve.rs`, `recorded.rs`); P2482#19dec-1509.
  - Tested: `eventfull_audio_in/tests/it/` (`notice.rs`: each notice on the fake, the rate it plays at, events; `serve.rs`: settings written by path are the ones read, notices follow the format, told notices kept and forgotten, the probe kept; `wire.rs`: a source with its setup).
- 🚧 **AUD-8 audio-input-readings**
  - What the card does and reads, served over `AudioInputApi` (wire `w2.1`, additions only): `set_device_gain` (master or one channel, within the probe's `VolumeRange`, else `GainOutOfRange` or `NoSuchChannel`) and `set_mute`, both `actuate`, on the device's own gain stage (WASAPI `IAudioEndpointVolume`); `reprobe` replaces the kept probe, refused while a stream is open. A stream opened by `AudioInputServer::open` is measured as it is read (`Metered`, `Meter`): `levels` (peak, RMS and the peak held per channel in dBFS over 20 ms, held 3 s, samples at full scale), `counters` (blocks, frames, position, start offset, frames queued in the device, gaps flagged or not, frames lost, overruns, stalls, gain changes, lost events, padding marks, silent blocks, timestamp errors, the stop), `clock` (the device rate by `ClockFit`, the fit AUD-6 maps by: ppm, its error, residual, trusted from when, a history of at most 120 points) and the `live` stream at each window. The samples pass untouched. `AudioInput::set_gain`, `set_mute` default to `Unsupported`; the fake scales its samples by its gain and can refuse changes while open (`fixed_while_open`).
  - Where: `eventfull_audio_in/src/` (`meter.rs`, `clock_fit.rs`, `serve.rs`, `api.rs`), `eventfull_audio_wasapi/src/win/volume.rs`, `input.rs`; P2555#20dec-1447.
  - Tested: `eventfull_audio_in/tests/it/meter.rs` (levels of known samples, the hold, full scale, counters, a +50 ppm clock with its history), `serve.rs` (levels of a served stream drop 6 dB at -6 dB of gain, out of range and missing channels, mute by path heard by the stream, a device fixed while open, the live stream).
  - `eventfull-audio-check live` watches a stream with them each second and tries a gain and mute midway, put back at the end (`eventfull_audio_check/src/live.rs`, `watch`); `gain` and `mute` set the card. Tested: `eventfull_audio_check/tests/it/live.rs`, `eventfull_audio_check_cli/tests/it/` on the fake.
  - It probes again by itself: `AudioInput::watch` tells each change of an endpoint and its device (`ChangeKind`: state, property, device, programs on the same device's output). `AudioInputServer::follow` probes once a burst settled (`Settle`, 500 ms); while a stream is open it tells `Notice::Changed` and probes after the stream closes. `probed` serves when and why. WASAPI: `IMMNotificationClient` and the sessions of the device's outputs (`eventfull_audio_wasapi/src/win/watch.rs`); `eventfull-audio-check follow` prints both. Tested: `eventfull_audio_in/tests/it/watch.rs`, `eventfull_audio_check/tests/it/follow.rs`.
  - `take` (wire `w2.2`) serves the recording that runs or the last one: `Take` with its number (the host counts), length, bytes stored in the project and at most 64 marks, each an event at its frame of the run. The `Recorder` keeps it (`so_far`, `RecorderOptions::number`), reads its size on `measure`, and the host hands it to `AudioInputServer::keep_take`. Padding in blocks one after the other is one mark; past the limit the oldest go and are counted. Where: `eventfull_audio_in/src/take.rs`, `eventfull_audio_record/src/size.rs`; P2482#20dec-1447. Tested: `eventfull_audio_in/tests/it/serve.rs`, `eventfull_audio_record/tests/it/project.rs`.
  - Step 13 of `eventfull_audio_check/README.md` ran on the UMC202HD at 96 kHz: levels and the clock (about -196 ppm) each second, no gap, gain and mute set and put back to 0 dB, not muted.
  - `follow` on the UMC202HD registers, and neither its own probe nor a gain change is told. Open: step 14 with a real change (a plug, a program on the output), which needs someone at that PC.
- ✅ **AUD-9 audio-no-backend**
  - A system no capture backend serves lists nothing and says why: `NoBackend` is an `AudioInput` that refuses every call with `Refusal::NoBackend` (wire `w2.3`), whose `Missing` names the reason: `NotBuilt` with the system and the sound interfaces a backend would use, or `Browser`. `NoBackend::here()` picks the reason of the system the build runs on: macOS (Core Audio), a browser for wasm32; `None` on Windows, which WASAPI serves, and on Linux, which ALSA serves (AUD-10). A host shows it in place of an empty list.
  - Where: `eventfull_audio_in/src/missing.rs`, `refusal.rs`; P2482#21dec-0924. The ALSA backend itself: P2555#19dec-1509.
  - Tested: `eventfull_audio_in/tests/it/missing.rs` (every call refused with the reason, the reason of this system, the refusal over the wire).
- 🚧 **AUD-10 alsa-hw-capture**
  - `eventfull_audio_alsa`: every capture device of every card as `hw:CARD=<id>,DEV=<n>`, listed from `/proc/asound` and sysfs without opening anything: the card's kernel module, a USB card's `UsbDevice` (vid:pid, serial, port path). The probe opens the device (never starts it) and asks each format the contract carries at each standard rate and channel count, valid bits as the card declares them (`msbits`); no `plug` layer, nothing converted. Formats it does not carry (low-justified 24 in 32, 20 and 18 bits, unsigned, big-endian, IEC958, mu-law, A-law, ADPCM, DSD) are `left_out` with the reason. State reads the capture control's gain per channel in dB and mute, the programs with the card's devices open, the reservation's holder and the device node's permissions.
  - A stream takes the card's device reservation (`org.freedesktop.ReserveDevice1` over D-Bus, zbus) from a sound server, waits while the server closes the device, and gives it back on close; a holder that does not let go is refused as `Held` with its name and process. Capture runs on its own thread from the mapped buffer (`snd_pcm_readi` on a card without mmap) into the ring, `CLOCK_MONOTONIC` times per block from the status timestamp; the stop threshold is the boundary, so an xrun never stops the card: overwritten frames are skipped and the next block flagged, its position exact. Gain and mute through the card's mixer (`set_gain`, `set_mute`, changes told as stream events); `watch` follows kernel uevents (plug, unplug), the card's control events (jacks as state) and programs on its outputs. `eventfull-audio-check --backend alsa`, the default on Linux.
  - Where: `eventfull_audio_alsa/src/` (`procfs.rs`, `sysfs.rs`, `uevent.rs`, `id.rs`; `linux/`); P2555#19dec-1509.
  - Tested: unit tests of the pure parts (ids, `/proc` and sysfs over fixtures, uevents, formats and msbits, frame times, ring size); `tests/it/system.rs` (the list, unknown ids, and an ignored capture from the device `EVENTFULL_ALSA_DEVICE` names).
  - Hardware run 1 (gpd-omarchy, ALC245, 21 Dec 2026): steps 0 to 7 of `eventfull_audio_check/README.md` pass: clean at 48 kHz, one flagged gap with its frames for a 0.3 s stop, the reservation taken from WirePlumber and given back, gain and mute put back (30 dB, muted, before and after).
  - Open: probing while a sound server streams from the card is refused as held (the probe never takes the reservation); realtime scheduling of the capture thread (rtkit); a USB card's run.
- ✅ **AUD-12 remote-session-reason**
  - `Endpoint::remote` (wire `w2.5`) says why an endpoint is not the system's own sound card; `Remote::Session` where `eventfull_audio_wasapi` detects a Windows Remote Desktop session (`GetSystemMetrics(SM_REMOTESESSION)`), which Windows gives Remote Audio in place of the PC's own cards. `None` elsewhere, including on `eventfull_audio_alsa`. `eventfull-audio-check` prints it beside the endpoint it names.
  - Where: `eventfull_audio_in/src/remote.rs`, `endpoint.rs`; `eventfull_audio_wasapi/src/session.rs`, `win/session.rs`; P2482#21dec-1723.
  - Tested: `eventfull_audio_wasapi/src/session.rs` unit tests (a remote and a local session); `eventfull_audio_in/tests/it/wire.rs` (the reason over the wire); the Windows build checked by `just lint`.
- ✅ **AUD-13 recorder-routes**
  - `RecorderOptions::route` (`Route`) says which channels a take records and how: `Spread::Together` puts them on one samples' track, `Spread::Apart` gives each its own; a channel `off` is dropped before the store, though the device delivers it. A route with no channel on is refused (`RecordError::NoChannel`). A track of some channels names them in its `channels` dimension and its label (`Sound.ch 2`).
  - `RecorderOptions::begun_by` makes a take begin tracks of its own (`take` dimension, label `Sound take 2`); a later take naming the same number goes on them, and `begun_by(store, run)` reads it back. Without it takes share tracks as before.
  - `RecorderOptions::tracks_of` makes a take go on the tracks of another endpoint: the same device on another port. `endpoint_of_tracks(store, run, source)` reads it from an earlier take and refuses another format (`RecordError::OtherFormat`). The run's source names the real endpoint.
  - `RecordingTracks::samples` lists each samples' track with its channels; `Recording` reads them woven into one stream. `is_samples` tells a samples' track by its key.
  - The blocks track's lane starts hidden (`ShownHint::Hidden`); the timeline's lane menu shows it (TRK-25).
  - Where: `eventfull_audio_record/src/` (`route.rs`, `layout.rs`, `record.rs`, `read.rs`); P2482#22dec-0002b, #22dec-0129, #22dec-0129c.
  - Tested: `eventfull_audio_record/tests/it/routes.rs`.
- 🚧 **AUD-15 listen-before-recording**
  - `AudioInputServer::listen` (API `listen`, wire `w2.6`) runs an endpoint's stream for its levels alone. Each `Listener` reads the newest `Live` when it asks, with its own held peaks and clipped samples (`clear`); nobody waits for one that does not. The stream closes `LISTEN_LINGER` (2 s) after the last one left. A stream that ends by itself gives each listener its last readings, which name the cause.
  - `activity` and `activity_changes` tell closed, listening or recording. `in_use` names the other programs with the device (`users`); without `take_over` a device in use is refused as `Held` with their names. A sound server that holds a card without running it leaves it free.
  - `open` at the format listened to joins the running stream as the recording starts, at its next block: `Started`, `StartOffset` with its position, then the blocks. Counters start from zero and the clock fit goes on. The recording reads the backend's stream itself, so no listener stands before it. A stop hands the stream back to those who listen. At another format the device opens again; refused, the listeners' stream comes back.
  - Gain, mute and a probe that a backend refuses while a stream runs close the listeners' stream, run, and open it again; while recording they stay refused.
  - Where: `eventfull_audio_in/src/` (`listen.rs`, `metering.rs`, `serve/`: `keeper.rs` the thread that has the stream, `recording.rs`, `listener.rs`); `eventfull_audio_check/src/listen.rs`; P2482#23dec-2153.
  - Tested: `eventfull_audio_in/tests/it/listen.rs` on the fake (every end, the hand-over both ways, a refused format, a device in use, 500 blocks with 18 listeners and one stuck equal to those without); `eventfull_audio_check/tests/it/listen.rs`.
  - Open: `eventfull-audio-check listen` on a real card (UMC202HD), listening, recording, stop and unplug.
- ✅ **AUD-16 pipewire-client-names**
  - `State::clients` (wire `w2.7`) names the programs that record through the sound server, from its own list of record streams; `in_use` tells them in place of the server. Without a server's answer it still says "Another program (through pipewire)".
  - Where: `eventfull_audio_alsa/src/linux/shared/mod.rs` (`Served::clients`), `eventfull_audio_in/src/listen.rs` (`users`).
  - Tested: `eventfull_audio_alsa/src/linux/shared/tests.rs`, the unit tests of `listen.rs`.
- 🚧 **AUD-17 shared-capture**
  - An endpoint tells the modes it offers (`Endpoint::modes`, wire `w2.7`): `Mode::Exclusive`, exact samples and the device for one program, and `Mode::Shared`, beside other programs through the system's sound engine, which may resample and apply gain, so the samples are not exact. `Shared` names the engine, the one format a shared stream runs at, and whether opening it switches the device's profile (a Bluetooth headset): `EndpointOwned::quiet_to_open` is false then.
  - `AudioInput::open` stays exclusive; `open_shared` opens beside others. `StreamInfo::mode` and so a recording's `Source`, `State::open`, and the notices `Shared`, `Engine` (the engine's gain or mute) and `NotOffered` say which it was. `State::engine` reads the sound server's gain and mute, which are never set.
  - `AudioInputServer::listen_shared` listens in shared mode whatever a recording asks; `mode` (API, `rw`) is the recording's. An exclusive recording never joins a shared stream: that closes first, and the recording starts at its own position 0. After it the listeners' shared stream opens again, tried every 100 ms for up to 5 s while the system takes the device back; the recording's end does not wait for it.
  - Linux: `eventfull_audio_alsa` through the desktop's sound server (`eventfull_pulse`), float 32 at the source's own rate and channels, 20 ms periods (5 ms at least). A source is an endpoint's by its card and device numbers, never its name; monitors are left out. Of several, the server's default goes first, then one in use. Times are estimates from the source's latency, good to some milliseconds; samples the server drops for a slow reader are not told by the protocol. Without a server: exclusive only, and `open_shared` says so.
  - An input the server has without a card (a filter over a built-in microphone, a Bluetooth headset) is an endpoint of its own, `pulse:NAME`, that offers shared use alone; its gain and mute are read, not set, and its changes are not watched.
  - `eventfull_pulse`: a client of PulseAudio's native protocol, which PipeWire serves, in Rust alone without `unsafe`: at most 1 MiB a message, 256 KiB a block, 1,024 entries a list, memory grows by the bytes that came, an answer within 2 s, no shared memory, no server on another machine.
  - Why a client of its own (25 Dec 2026): `pulseaudio` 0.3.2 (MIT, pure Rust, kept up) allocates by a length the server names, up to 4 GiB, does not bound a message, has no time limit for an answer, drops the events of a killed or moved stream, and has open issues on PipeWire's source states; `pipewire-native` 0.2.0 loads PipeWire's C plugins at run time, by its documentation (source not read); `oxisound-pulse` 0.2.1 has almost no users and was not read.
  - Windows: `eventfull_audio_wasapi` in shared mode, event-driven, at the engine's mix format and period. Bluetooth is known by the device's bus. The first packet's discontinuity flag marks the stream's start, not a loss.
  - `eventfull-audio-check shared` listens beside other programs and prints the levels each second; `list`, `probe` and `state` print the modes, the clients and the engine's gain.
  - Where: `eventfull_audio_in/src/mode.rs`, `serve/keeper.rs`; `eventfull_pulse/src/`; `eventfull_audio_alsa/src/linux/shared/`; `eventfull_audio_wasapi/src/win/capture.rs`; P2482#25dec-2114.
  - Tested: `eventfull_audio_in/tests/it/shared.rs` on the fake (the hand-over both ways, a device that comes back late); `eventfull_pulse/tests/it/` and `eventfull_audio_alsa/src/linux/shared/tests.rs` on a scripted server over socket pairs (hostile lengths, a server that goes away, a source that vanishes); the fuzz target `pulse-messages`, its seeds replayed.
  - A first probe while only this program listens puts its listeners aside, and on Linux has the sound server let go of the card for it; a card somebody uses is not touched.
  - Real run 1 (25 Dec 2026, PipeWire 1.6.12, protocol 35): the example `sources` lists seven sources as `pactl` does; it opens no stream.
  - Open: a shared stream on a real sound server; the Windows part is compiled and its pure parts tested, never run.

## Camera input (`CAM`)

Cameras as capture sources: frames as the camera gives them, nothing converted, nothing lost without a mark.

- ✅ **CAM-1 camera-in-contract**
  - `eventfull_camera_in`: cameras listed without opening them, formats, controls, frames with the driver's time, arrival, number and flags, events and refusals; `Follow` judges numbers, times, lengths and rate once for every backend; a recording's `Source`, marks and events are saved data, wire `w1.0`, one format a recording. `FakeInput` behind `fakes`: pictures with a counter, a known delay, and everything that goes wrong.
  - Where: `eventfull_camera_in/src/`; P2555#31dec-2040b.
  - Tested: `eventfull_camera_in/tests/it/` (`fake.rs`, `follow.rs`, `format.rs`, `ring.rs`, `wire.rs`); its types are in the evolution check.
- 🚧 **CAM-2 v4l2-camera**
  - `eventfull_camera_v4l2`, 64-bit Linux: lists from sysfs, udev and `/proc`; formats, controls and capture through the driver, whose every answer is checked and bounded. `eventfull_v4l2_sys` holds its `unsafe` calls on `rustix`: a frame borrows its mapped buffer until it goes back. `eventfull_sysfs`: bounded reads of sysfs, shared with `eventfull_audio_alsa`.
  - Where: `eventfull_camera_v4l2/src/`, `eventfull_v4l2_sys/src/`, `eventfull_sysfs/src/`; P2555#31dec-2040b.
  - Tested: `eventfull_camera_v4l2/tests/it/` on replies written by hand from the V4L2 documentation; `eventfull_v4l2_sys/tests/it/` on `/dev/null` and pipes; the fuzz target `camera-replies` (`just fuzz-camera-replies`), its seeds replayed as a test.
  - Open: never run on a real camera (CAM-4); buffers are mapped memory only, one plane a frame.
- ✅ **CAM-3 camera-check-cli**
  - `eventfull-camera-check`: `list`, `formats`, `set` and `measure` (rate and jitter by a least squares fit, the time to the arrival, size an hour, frames lost, dropped, refused, cut or damaged); `--backend v4l2|fake`. All but `list` open the camera, a real one only with `--open-camera`; no picture is kept.
  - Where: `eventfull_camera_check/src/`, `eventfull_camera_check_args`, `eventfull_camera_check_cli`; P2555#31dec-2040b.
  - Tested: `eventfull_camera_check/tests/it/` and `eventfull_camera_check_cli/tests/it/` (the binary), both on the fake alone.
- 📋 **CAM-4 real-camera-run**
  - The first run of CAM-2 on a real camera with `eventfull-camera-check`: the formats and controls it tells, ten minutes measured, unplugged while it runs, busy in another program.

## Modules (`MOD`)

A module is a separate program that serves a contract to an app: an export format, a decoder, a machine. One core finds,
trusts, starts, confines and ends them all; what differs is a contract's own.

- ✅ **MOD-1 module-shape**
  - `Shape`: id, label, version, licence, contracts served with their own description as bytes, settings groups, needs (memory,
    threads, GPU, network, devices). `ModuleApi` gives it again from a started module. `Contract`: time limits, safe stop, devices.
  - `Shape::read` takes untrusted bytes: lengths, counts, ids, doubles and misleading characters are refused by name.
  - Where: `eventfull_module_api/src/`; P2555#24dec-1139.
  - Tested: `eventfull_module_api/tests/it/` (`read.rs`, `contract.rs`).
- ✅ **MOD-2 module-kit**
  - `eventfull_module`: `serve!` makes a contract's server from its local trait; `run` serves it on standard input and output.
  - `--shape` writes the shape file beside the program (`<program>.shape`) in one step; `--check-shape` fails when it is missing or
    out of date, for the module's own CI.
  - A shape no host would take is refused before it is written. Errors go to standard error with their causes.
  - The program ends when the app closes its input.
  - Five threads on every PC. Output has one of its own, so reports leave also when long work has used up the memory.
  - Where: `eventfull_module/src/`; P2555#24dec-1139.
  - Tested: `eventfull_module_trial/tests/it/kit.rs`, `support.rs`.
- ✅ **MOD-3 module-finding**
  - `find`: the programs of the module folders (`<folder>/<name>/<program>`), each with its shape or why it has none. Starts nothing.
  - `read_module`: the shape file read up to its limit; the SHA-256 of program and shape file together.
  - `AllowList`: new, overlapping, changed, lacking or allowed. Kept as text by the app; an entry it can't read allows nothing
    and its id stays known.
  - `AllowList::others`: the other files of a module that may run, such as older versions; `forget_others` takes them back.
  - `AllowList::group_owner`: of two ids of the list that begin alike, the longer one owns a settings group, also while its module
    can't be started.
  - Where: `eventfull_module_host/src/{find,shape_file,allow,groups}.rs`.
  - Tested: `eventfull_module_trial/tests/it/find.rs`.
- ✅ **MOD-4 module-running**
  - `start` asks the allow list itself when it is called: nothing an app keeps starts a module any more.
  - Program and shape file are copied to a private folder, the copy is hashed again and run: a file swapped after the check changes
    nothing. A module is one program file, nothing beside it is loaded.
  - Contract, wire line and devices checked, no environment, an empty working folder, own process group, or container and job; another shape than
    its file has ends it.
  - `Running::call`: a time limit per call; an exit of the module ends the wait.
  - `Running::end`: input closed, the contract's time to end by itself, then its group or job is killed. A child in a session of its own may survive:
    closed, or named in `stays_open`. A module that outlived a crashed app on Linux is ended by the app's next `clear_work`, by its
    process id and the time it began. A child holding standard error open doesn't hold up the end.
  - Standard error kept up to 64 KiB, the last bytes, without control characters.
  - Where: `eventfull_module_host/src/{start,end,link,folder,leftover}.rs`.
  - Tested: `eventfull_module_trial/tests/it/{start,end}.rs`.
- ✅ **MOD-5 module-confining**
  - `confine_self`: memory, open files, written file size and core dumps limited on Unix; Landlock rules on files, TCP, UDP and local
    sockets on Linux as far as the kernel has them. A limit that fails is an error.
  - The host gives 32 MiB on top of a module's memory on Linux, which counts whole stacks of threads. An idle module uses under 1 MiB.
  - The rights of root are dropped before the module runs. What a worker's app has open stays open to the worker.
  - `relay_main`: the app's own program confines itself, then becomes the module.
  - Windows starts a module in an app container of its own, without capabilities, and in its job, both there before its first
    instruction. It gets no handle of the app but its three pipes. Where Windows refuses a step, nothing is started.
  - `Container` and `ContainedCommand` give that start to other programs of an app too. The `unsafe` is in the crate win-custody.
  - An app container and no restricted token: every folder a module gets is the host's own, so a rule for the container can open it.
  - A module on Windows still reads Windows itself and as a rule installed programs, and has a small store of its own that goes with it.
  - macOS closes neither files nor network: Apple's calls for that are deprecated or need the program signed for it. The limits are
    set, and the host ends a module whose size grows past its memory (`grows_past`, `EndReason::TooMuchMemory`).
  - Open: the macOS part was compiled and never run.
  - `stays_open`: what this system leaves open, for the dialog that allows a module.
  - Where: `eventfull_module_host/src/{confine/,size.rs}`.
  - Tested: `eventfull_module_trial/tests/it/{confine,hostile}.rs`.
- ✅ **MOD-6 module-settings**
  - `GroupModel::merge`: this use over project over program over the module's defaults, field by field, with the source of each field.
  - A field the module does not have or take is dropped by name, and stays in its text until the person changes that group.
  - `write_toml` keeps comments and unchanged fields; `write_json` holds only what differs.
  - Limits: 128 bytes for a name, 64 KiB for a group's settings, 16 MiB for one merge. No name or error has misleading characters.
  - `GroupTexts`: the text of a group whose module is not installed survives byte for byte.
  - Where: `eventfull_module_host/src/{layers,model}.rs`.
  - Tested: `eventfull_module_trial/tests/it/layers.rs`.
- ✅ **MOD-7 module-hostile**
  - `module_hostile` hangs, crashes, floods, lies about lengths, changes its shape after the start, writes files, leaves a child
    running. The host ends each with a clear reason and no process left but what `stays_open` names.
  - Fuzz targets for the shape and for a module's answers; their corpora are replayed as tests.
  - The tests run on Linux and Windows in CI; macOS is built only.
  - Where: `eventfull_module_trial/src/bin/module_hostile.rs`, `fuzz/`, `.github/workflows/ci.yml`.
  - A module that floods a stream nobody reads loses its link; the reason is in the client's connection events.
  - Open: `EndReason::LinkLost` does not carry that reason.
  - Tested: `eventfull_module_trial/tests/it/hostile.rs`.
- ✅ **MOD-8 module-call-filter**
  - A seccomp filter on a confined module on Linux refuses what Landlock leaves open: local sockets, so no service of the system
    starts a program for it, new processes, programs in memory and listening for connections.
  - With the GPU grant a module can make a program in memory, as the drivers need the call; it stays confined.
  - A refused call gives the module an error. The filter covers x86_64 and aarch64; elsewhere `stays_open` names what is open.
  - What the app has open in a C library is closed to a module (`confine/inherited.rs`).
  - Where: `eventfull_module_host/src/confine/{calls,inherited}.rs`.
  - Tested: `eventfull_module_trial/tests/it/{confine,hostile}.rs`.
- ✅ **MOD-9 module-permissions**
  - A shape asks for each permission with a reason: memory, temporary files, GPU, network, a device. Each is off until the person
    grants it; a module is not started without the ones it requires. It is told once after the start what it got.
  - `PersonsAct`: allowing and granting take one, made in one place by the app's dialog. Taking back needs none and counts from the
    next start.
  - The allow list keeps what was asked and granted, without the module's own texts. `Standing::Changed` says what a new version asks
    for beyond that; asking for less memory or fewer bytes of files is not new.
  - Without the permission for temporary files a module writes nothing. With it the host watches their size and ends a module above it.
  - Where this system can't close the person's files, `start` refuses unless the person granted `unprotected` for that module.
  - The network grant reaches the internet, the devices of the local network and the programs of this PC, and its text says so. Windows
    keeps the programs of this PC closed. A module can't listen. Next: only the servers it named, through the host (P2555#24dec-1449).
  - A permission of a newer kind refuses the shape and says that the app is older than the module.
  - Where: `eventfull_module_api/src/needs.rs`, `eventfull_module_host/src/{grants,allow,start}.rs`; P2555#24dec-1314.
  - The GPU grant opens the nodes that compute and 13 named files the drivers read, not what names the screens. `module_gpu` (feature `gpu-work`, not in CI) computes
    confined on a PC with a GPU.
  - The GPU tests passed on two PCs, one with a Radeon. Not tried: NVIDIA's driver, ROCm and Intel's OpenCL.
  - What a module or its client says with an error is cleaned and cut before it is given (`LinkError`, `Ended`).
  - Tested: `eventfull_module_trial/tests/it/{find,start,confine,hostile}.rs`.
- ✅ **MOD-10 module-progress**
  - A long call reports what it does and how far it is. Its time limit counts from its last report; a call beside it keeps its own.
  - `Running::long_call` runs one at a time; a second is refused with an error of its own.
  - A cancelled call has the contract's `exit_max` to give up its work. The host asks `settled`, and ends a module that goes on
    (`EndReason::IgnoredCancel`) or does not answer that (`EndReason::Unsettled`).
  - The kit runs long work on a thread of its own, so cancel arrives. Reports come from the work itself.
  - The host trusts no report: its text is cut and cleaned, and a few a second are shown.
  - Where: `eventfull_module_api/src/report.rs`, `eventfull_module/src/long.rs`, `eventfull_module_host/src/{end,reports}.rs`.
  - Tested: `eventfull_module_trial/tests/it/{start,hostile,kit}.rs`.
- ✅ **MOD-12 module-credit-sinks**
  - A contract may have credit sinks: `serve!` hands each to the module as a method that reads its items.
  - `Contract::credit` is the buffer of each, 16 KiB unless the contract says more; the host never has more on the way.
  - The items of an open sink come while a call runs. Opening a sink or a stream waits for the calls before it, so a host opens them first.
  - A module's link holds no message back to gather more. Credit comes back at once, which more than doubled the rate into a module.
  - Where: `eventfull_module/src/{serve,run}.rs`, `eventfull_module_api/src/contract.rs`.
  - Tested: `eventfull_module_trial/tests/it/kit.rs`.
- ✅ **MOD-15 last-report-kept**
  - The answer of a long call waits until every listener took its last report, at most 1 s. It waited 1 ms before, so a busy PC lost
    the report.
  - Where: `eventfull_module/src/long.rs`, with its tests.
- ✅ **MOD-14 shared-module-kit**
  - What the kits, the clients and the tests of every contract have in common is there once: what a module says about itself, groups of
    settings, jobs side by side, a work written as one async function, a program called with a limit, a program started in a test.
  - A job whose code panics gives its place free.
  - Where: `eventfull_module_kit/src/`, `eventfull_module_client/src/`, `eventfull_program_testkit/src/`.
  - Tested: `eventfull_module_kit/src/{jobs,talk}.rs`, `eventfull_export_trial/tests/it/`, `eventfull_table_trial/tests/it/`.
- ✅ **MOD-16 module-guide**
  - A guide for authors of step, reader and chart modules: a new crate, settings with units and ranges, the check, the work with
    progress, the tests, the program, the shape file, the module folder, allowing, limits and changing settings later.
  - Three example modules that the guide shows: a running mean over rows, a reader of a made temperature log, and a ladder of
    frames. A test compares the guide's code with them, and CI checks the shape file of each program.
  - Where: `docs/modules.md`, `crates/fixtures/eventfull_example_{step,reader,chart}/`, `.github/workflows/ci.yml`.
  - Tested: `eventfull_example_reader/tests/it/` (the reader, the guide), `eventfull_example_{step,chart}/tests/it/`.
- ✅ **MOD-17 pipeline-contract**
  - A pipeline module takes tracks and settings and gives tracks: `describe`, `check`, `start`, `switch`, `status`, `stop`, and the block feed.
  - `describe` gives each pipeline's inputs, outputs, looks and the definitions of its item types; `check` gives a plan with the definition of every output, or an error with its group, field, line and column.
  - `status` tells how it goes at once and then each change: position, items, refused items, the last error, the share of time at work, and how long the batch at work takes.
  - What a module says is checked against its description before it is used: `Pipelines::read`, `RequestOwned::check`, `PlanOwned::check`.
  - Where: `eventfull_pipeline_api/src/`; P2555#26dec-1138b.
  - Tested: `eventfull_pipeline_api/tests/it/`.
- ✅ **MOD-18 pipeline-kit**
  - A pipeline is one plain struct with `info`, `plan`, `start`, `events`, `samples`, `gap` and `finish`; items and samples of several inputs come in order of time.
  - Banks of digital signals come to `levels` and go out through `Outputs::change` and `lose` (FEED-11).
  - `Outputs` writes items and samples; `hold` says from when on more may come, so what is complete is known while a job is live. `on` says whether an output is asked for.
  - `Windows::new(len, step)` cuts samples into windows across batches, the same for every batch size, and begins anew after a gap.
  - A gap of an input becomes a gap of the outputs, with its number and cause. An input that says nothing holds the others back for a bounded time.
  - `Engine` runs it over any reader and writer of the feed, one batch at a time, without a thread, clock or executor of its own; `wake_at` says when it wants to be called again.
  - Where: `eventfull_pipeline/src/`.
  - Tested: `eventfull_pipeline/src/windows.rs`, `eventfull_example_pipeline/tests/it/`, `eventfull_pipeline_trial/tests/it/live.rs`.
- ✅ **MOD-19 pipeline-program**
  - `eventfull_pipeline_program::run` is the `main` of a module that is a program; its job has a thread of its own, so status, switch and stop are answered during a long batch.
  - `eventfull_pipeline_client::PipelineProgram` calls it and attaches its feed.
  - Where: `eventfull_pipeline_program/src/`, `eventfull_pipeline_client/src/`.
  - Tested: `eventfull_example_pipeline/tests/it/`, `eventfull_pipeline_trial/tests/it/hostile.rs`.
- 🚧 **MOD-20 pipeline-host**
  - `Linked` runs a job in the app, on a thread or in turns of a bounded time; `Remote` runs it in a program over the feed. Both work over the trait `Runs`, which `StoreRuns` implements for a store.
  - `Job` runs a job over all its starts. A program that died or hung is started again: a recorded run from its first item, a live one after the last item whose output arrived, in a new run that shares no item with the one before.
  - The second death at the same item, or one more than the policy allows within its time, ends the job. The error names the track and the item. A panic of a linked pipeline ends the job, and the app lives.
  - `Replacing` runs a changed job beside the old result and swaps the two in one call once the new one is whole. A refused or not allowed change leaves the job at work, with the reason in its view. Changes less than 300 ms apart give one run.
  - Outputs in a store: `replace` shows the new runs, then hides the old ones; `take_back`; `left_over` finds what a crash left by its attachment; `with_room` asks before each write; `hidden_bytes`; `newest`.
  - `lag` says how far a job is behind the newest item of its inputs.
  - Where: `eventfull_pipeline_host/src/`, `eventfull_feed/src/runs.rs`, `eventfull_feed_store/src/runs/`.
  - Tested: `eventfull_example_pipeline/tests/it/`, `eventfull_pipeline_trial/tests/it/{life,live,replace}.rs`, `eventfull_feed_store/tests/it/runs.rs`.
  - Open: the share of a recording that is done, before its end: `Runs` does not say how many items an input has.
  - Open: `replace` is several entries of the project. A crash between them leaves old and new both in view, or a correction hidden under the new run; the same replace again hides the old run but does not bring the correction back.
  - Open: a recorded job that fails or is stopped after a restart lists its last run only, and broken ones stay in the store.
  - Open: an output whose writer went before it defined a track is found only from the next open on.
- ✅ **MOD-21 item-look**
  - `eventfull_look`: how items of a type are shown, as data that travels with the module: line, label, details, class, severity, fields.
  - `Shower` reads an item from its bytes and a bundle, and gives its line, label, class, severity, rows and fields with units. A look that names a field which the type lacks is not used: the item is shown field by field.
  - A run keeps the look of each output as a typed item, at most 64, of 1 MiB and 64 KiB together. The lane reads it from the file alone, after a decoder the app registered.
  - `Outputs` sets the flags of an error and a warning by the look's severities, and the lane reads them, at any zoom.
  - Open: a hidden layer peeked at and lanes of states or icons do not take the flags of a look.
  - Where: `eventfull_look/src/`, `eventfull_pipeline_host/src/looks.rs`, `eventfull_store/src/describe/looks.rs`, `eventfull_view/src/decode/run_look/mod.rs`.
  - Tested: `eventfull_look/tests/it/`, `eventfull_store/tests/it/typed_item.rs`, `eventfull_view/tests/it/run_look.rs`.
- ✅ **MOD-22 pipeline-testkit**
  - `check_pipeline` runs a job over made tracks linked, in short turns and as a program, and compares every item, sample and gap.
  - It also runs copies of the recording with gaps at seeded places, and stops a job after each turn, at most 64 of them evenly spread. Its sentences say what a pipeline does wrong: a random number, a result that hangs on the batch size.
  - `check_module` runs a program against the contract: shape, refusals, plan, tracks, feed, status and finish. `module_fault` gives the fault as a value.
  - Where: `eventfull_pipeline_testkit/src/`.
  - Tested: `eventfull_example_pipeline/tests/it/`, `eventfull_pipeline_trial/tests/it/hostile.rs`.
- ✅ **MOD-23 pipeline-guide**
  - The chapter on pipelines in `docs/modules.md`: items, looks, ticks, holds, gaps, plans, windows, text settings, tests, and what a first pipeline gets wrong.
  - Three examples: pulses joined into bursts with an output that can be off, the level of IQ with a series and items, and names by rules in a text, whose mistakes are told with line and column.
  - Where: `docs/modules.md`, `eventfull_example_pipeline/src/`.
  - Tested: `eventfull_example_pipeline/tests/it/{guide,names}.rs`, `eventfull_example_reader/tests/it/guide.rs`.
- ✅ **MOD-24 block-exports**
  - An export format says per shape which way its samples come: `ShapeKind::Samples` as columns in calls, `ShapeKind::SampleBlocks` as
    recorded blocks over the block feed. Formats that take columns are unchanged.
  - A `BlockFormat` is one async function over a `BlockJob`: `samples` gives stretches of samples at their frames with what is missing before
    them, `OutFile` takes bytes. The same code reads the store directly in the app and the feed in a program.
  - The kit cuts the chosen span, places the runs on the frames of the track, picks channels, scales where asked, and fails on missing
    frames that the request did not count, with their range and why: deleted, damaged, dropped or too large.
  - The bytes come out by numbered calls of `give`, two under way. The app alone opens, writes, syncs and renames files.
  - Both programs hold a few blocks, however long the recording is.
  - `Exporter::over_blocks` checks each answer as for columns: place and size of the bytes, files, order, an end before the last block.
    A module that neither takes nor gives for a minute (`with_idle_max`) is stopped.
  - The first real format is raw IQ, `sigmf`: `.sigmf-data` in ci8, ci16, ci32, cf32 or cf64, or their real and unsigned forms, and
    `.sigmf-meta` after SigMF 1.2.6 with a capture per unbroken stretch. The element of the track says whether samples are I/Q pairs.
  - The check names before the start what SigMF does not keep: a scale, a unit, a rate that is no exact number.
    It leaves out `core:sha512`, which costs about a quarter of the rate.
  - Measured with `eventfull_benchmarks -- export-blocks` on a busy laptop, through a confined module: 242 to 415 MB/s, columns 134 to 191.
    The module holds 16 MiB at most, at 512 MiB and at 2 GiB. Its README has the table.
  - Where: `eventfull_export_api/src/{recorded,grid}.rs`, `eventfull_export_module/src/recorded/`, `eventfull_export_host/src/{blocks.rs,recorded/}`,
    `eventfull_export_program/src/over_link.rs`, `eventfull_export_client/src/program/feed.rs`, `eventfull_export_iq/`.
  - Tested: `eventfull_export_testkit/src/check_blocks.rs`, which every such format passes; `eventfull_export_iq/tests/it/`, read back by the
    Python package `sigmf` where it is; `eventfull_export_trial/tests/it/blocks.rs` through a confined program, honest and hostile.
- ✅ **MOD-26 show-contract**
  - `eventfull_show_api`: how the items of a track are shown, asked in batches. A batch of at most 256 items with their type goes in. For
    each item its label, short label, colour, severity, row, value and card rows come out. A second call sums up a group for its card.
  - A decoder built in, a script and a module speak the same contract. The answer hangs on the items alone, so the app keeps it.
  - Colours are names of the theme's six categories, never values.
  - An answer is not trusted: `cleaned` refuses a wrong number of items or too many rows, and makes each text one line of a bounded length.
  - Where: `eventfull_show_api/src/`; the app's side is TL-375.
  - Tested: `eventfull_show_api/tests/it/`.
  - Open: no kit and no client for modules that are programs yet; `ShowModuleApi` is their contract.
- ✅ **MOD-27 film-export**
  - Frames and sound become an MP4 film with H.264 and AAC-LC in pure Rust. It grows on disk second by second, and `repair` finishes it after a crash.
    Data sound and voice are mixed for players and kept as tracks of their own. `Movie` reads single frames, `copy_with_mix` makes a copy to send.
  - `Offscreen::next_frame` and `FrameRing` draw the frames of a film of a view with one context and at most three textures.
  - Where: `eventfull_export_video/src/`, `eventfull_export_picture/src/png.rs`.
  - Tested: `eventfull_export_video/tests/it/` (read back by FFmpeg, Chromium and Firefox where the PC has them), fuzz target `film-damage` (`eventfull_film_trial`),
    `eventfull_export_picture/tests/it/main.rs`.
- ✅ **MOD-28 own-process**
  - An app that starts and confines a process of its own program itself calls it as any module: `ReaderProgram::over` takes an `OwnProcess`, its
    streams and how it ends (`OwnEnd`). The feed of recordings works over it.
  - Checked as for a started module: contract and wire line when the link opens, the size of each message, the shape, the time for the start and
    each call. It is told that it was granted nothing. After any failure the process was killed and its end waited for.
  - The program serves by `serve_readers_over`, over any two streams: it reads no argument and opens no signal and no socket, so it may confine
    itself first.
  - Left to the app: which program it is, its confinement, its limit of memory, its standard error. `Ended::told` is what the app says of the end.
  - For the app's own program only: no allow list is asked. It takes no `ModuleFile`, so modules of others start only by `start`.
  - Where: `eventfull_module/src/run.rs` (`serve_over`), `eventfull_table_program/src/lib.rs`, `eventfull_module_host/src/own.rs`, `eventfull_module_client/src/program.rs`, `eventfull_table_client/src/reader.rs`.
  - Tested: `eventfull_table_client/tests/it/` (silence, a long first message, an end at the start, a dropped start),
    `eventfull_table_trial/tests/it/own.rs` (real processes), `takes/own.rs` (recordings equal to those of a started module, also served over streams in one process).
- 🚧 **MOD-29 module-menu**
  - `Shape::entries`: a module names entries for the app's menus in its shape file: id, label, help, places, group, what it runs.
  - Places: the menu of modules, a lane or a selection by kind of track, a table by its columns, a device by its API.
  - Runs a work of a contract it serves, or a command of the app with at most 4 KiB of arguments, which the app checks.
  - Read as untrusted: 32 entries, 8 places each, ids once, texts as every other text of a shape. An older shape has none.
  - `menu_entries` leaves out places of a newer kind; an entry with no place left, or that runs a newer kind, is off with its reason.
  - `Effect` of a call is the module's own word: a host never permits anything because of it. An unknown one counts as destructive.
  - Every kit has `Module::entry`; the example step has one, and the guide explains them.
  - `Runs::Call` calls the module by MOD-31. An app says with `AppRuns` that it has the host for it; without that such an entry is off.
  - Open: `Runs::Panel` is read and reported as not available yet.
  - Where: `eventfull_module_api/src/{entry,check_entry}.rs`, `eventfull_module_host/src/entries.rs`; P2555#31dec-1756b.
  - Tested: `eventfull_module_api/tests/it/entries.rs`, `eventfull_module_trial/tests/it/entries.rs`, the fuzz target `module-shape`.

- ✅ **MOD-30 live-source**
  - A source is a pipeline without inputs: `Source` in the kit, `PipelineInfo::source` in the contract. Its items come from outside once.
  - What needs rights is opened by the app, never by the module: an `Opener` of the app gets the value of a setting, and `opened` hands the
    bytes over. One source has 8 of them at most. Options from the module are read by the opener as a type of its own and widen nothing.
  - `PermissionKind::Opener` names an opener and is off until granted. A job starts only where the opener, the setting and its values are
    those the person agreed to for this start; the view shows each with its state.
  - A loss is a gap of cause `SourceLost`, or `SourceLostUncounted` where nobody knows how many: each item left out stands for one such loss.
    The run keeps both causes, and `Status::lost` counts them.
  - Its clocks are in the plan, and no other may come. Without one it gets a clock of the PC, steady also when the time of day is set back.
  - A full store stops the source from being asked, not the stop of the job. A stop ends what is open first, takes the rest, and ends as finished.
  - A source whose program dies goes on in a new run from now on. Where something was open it does not: the person agrees to each start.
  - `Replacing` never replaces a run of a source: a change is a new run, and all runs before stay in view.
  - Where: `eventfull_pipeline_api/src/{info,opened,answer}.rs`, `eventfull_pipeline/src/source.rs`, `eventfull_pipeline_program/src/job.rs`,
    `eventfull_pipeline_host/src/{openers,hand}.rs`; `docs/modules.md`.
  - Tested: `eventfull_pipeline_trial/tests/it/source.rs` in the app and as a program, honest and hostile; `eventfull_pipeline_api/tests/it/`.
  - Open: no opener is here, each app brings its own; `check_pipeline` does not run sources.

- ✅ **MOD-31 module-calls**
  - A menu entry with `Runs::Call` calls its module: one act, answered with one sentence or an error. Its own contract, `eventfull_call_api`.
  - Passed are kinds, spans on the project's reference clock, columns with units, the number of rows and a device's API. Never a name of a
    track, a table, a file or a clock.
  - `Ready::of` checks the entry, the module's list of calls and what was clicked before anything starts; `CallOff` says why not.
  - `Outbound`, `Destructive` and an unknown effect need a `PersonsYes`, good for one call. The effect permits nothing.
  - `Caller` starts the module for each call and ends it after. One call of a module at a time; 10 s without a report end it.
  - A call is never sent again. After a crash, a timeout or a cancel the app says that nobody knows how far it got.
  - `said` and `why` are cleaned to one line of 300 bytes. A shape with such an entry must serve the contract, else it is refused.
  - Open: no app has the menus yet; a call has no devices.
  - Where: `eventfull_call_{api,module,client,program,host}`, `eventfull_module_api/src/check_entry.rs`; `docs/modules.md`, "Write a call".
  - Tested: `eventfull_call_trial/tests/it/` with confined programs, honest and hostile; `eventfull_call_{api,host}/tests/it/`,
    `eventfull_call_testkit`, `eventfull_example_call`, the fuzz target `call-answers`.

## Block feed (`FEED`)

Tracks of a run, live or recorded, go from one program to another as tape blocks. A position is an item's number in its
track of one run. The receiver believes nothing it is sent, and a recording never waits for a feed.

- ✅ **FEED-1 feed-contract**
  - `FeedApi`: `attach` with positions, limits and `delay_max`, a credit sink of frames in, a reliable stream of frames out, `detach`.
  - `Frame`: part of a definition or a block, gap with count and cause, mark, count of late items, end of a track, finish of the feed.
  - An item too large for the other side is left out as a gap of cause `TooLarge`; limits below `Limits::check`'s floors are refused in an attach.
  - Frames are 64 KiB, the credit into a module and the window out of it 1 MiB each.
  - `MemoryLink` (feature `fakes`) delays, cuts and breaks by a seed on a clock the test moves.
  - Where: `eventfull_feed_api/src/`, `eventfull_feed/src/{carrier,memory}.rs`; P2555#24dec-1140b.
  - Tested: `eventfull_feed_api/tests/it/`.
- ✅ **FEED-2 feed-sender**
  - `Sender` cuts what a `Source` supplies into frames; it holds one block at most and goes on from the receiver's positions.
  - It names a time to be polled again only while the carrier has room.
  - `Cutter` encodes items as blocks within the receiver's limits; a sealed chunk goes as it is where it fits.
  - Only the tracks of an output count against the receiver's limit of tracks: an input has as many as were attached.
  - Where: `eventfull_feed/src/{sender,source,cut}.rs`.
  - Tested: `eventfull_feed/tests/it/{sender,order,feed}.rs`; `order.rs` over any order of news, acknowledgements, breaks and resumes.
- ✅ **FEED-3 feed-receiver**
  - `Receiver` checks frames, puts blocks together within the limits, checks blocks against their definitions, and keeps the next item per track.
  - A frame out of place, a block that lies about its items, times or size, and an unknown track are refused by name.
  - A bundle is taken only under the hash of its bytes. After a resume a track and its clock must be defined as before; maps may grow.
  - An output's track names as its owner no run, the output's own or a run among the attach's inputs; another is refused by name.
  - Maps that take the place of another may have 16 MiB per run (`REPLACED_MAPS_MAX`); an author hears it at the map, before it is sent.
  - The definitions of an output count once over all attaches of its run.
  - A track that had no items yet starts at the number a later attach gives as its first.
  - Texts of an output that could read as something else are refused in a definition and cleaned in the reason of an end.
  - Another run of an input starts from its beginning; an output goes on in the same run only. `News::Restart` says that a track's run is over.
  - A map between the same two clocks replaces the one before; of the limit of definitions it takes the last one's bytes.
  - `Late` counts a track's items that came too late: it never goes down within an attach, and is news only when it grew.
  - Where: `eventfull_feed/src/receiver/`, `eventfull_feed/src/{form,error}.rs`.
  - Tested: `eventfull_feed/tests/it/refuse/`, a test per check that breaks it.
  - Open: names inside the bundle of an item type are not looked at; who decodes them has to.
- ✅ **FEED-4 store-cursor**
  - `RunCursor` reads tracks of a run by item number, sealed chunks and open items whose numbers are final, and goes on as the run grows.
  - It looks when the store says that something changed, never by a timer, and keeps no item in the store.
  - Among tracks of one clock, or of clocks with a map, the earliest next start comes first; clocks without a map take turns.
  - A track with items waits for at most as many named gaps or ends as there are tracks, however far behind the others are.
  - A track whose file is gone is refused with the path of the file.
  - `Pressure::RealTime` goes on at the newest item once it is further behind than `behind_max`, and names what it left out.
  - `Store::readers` lists each cursor with its policy, how far it is behind, and what it skipped or lost.
  - `late_items` gives how many items of a track went to the backfill run.
  - Items the memory limit dropped, items the files lack and the end of a track are given as such.
  - The items of a pruned track are named as one range, `CursorHeld::Pruned`, which a feed sends as a gap of cause `Removed`.
  - A writer that goes without closing its run ends the tracks for every reader.
  - A cursor that is stuck costs the writer nothing measurable: 58 ns per item pushed with it and without (release, quiet PC).
  - Time covered is said per track (`RunWriter::cover_track_to`, `end_track`): a mark of one track says nothing of another on its clock.
  - An item at the last tick is read, live and closed; samples past it are refused when pushed. A track that cannot be finished does not keep
    its run from closing.
  - Where: `eventfull_store/src/{run_cursor,readers}.rs`.
  - Tested: `eventfull_store/tests/it/{run_cursor,coverage,last_tick}.rs`, the first has the measurement too; `eventfull_feed_store/tests/it/pruned.rs`.
- 🚧 **FEED-5 store-source**
  - `StoreSource` sends tracks of runs with the definitions they need, clocks and tracks renumbered for the feed; the numbers hold
    over a resume, and a source made after a restart gives the same.
  - Open items go in blocks of their own once the oldest has waited `delay_max`.
  - After each block, and when the run is written further, a mark says up to where a track is complete.
  - `Late` goes out when the late count of a track grows. Late items are in the backfill run and are not sent.
  - A run that was aborted or cut ends its tracks as failed, with the reason.
  - `go_on` is the one reading of an attach's answer: a position in another run is dropped, a track not attached is refused.
  - It takes the cursor's policy; what that skips goes as a gap of cause `FellBehind`.
  - A run that came through a feed goes under the numbers of its first run, holes as gaps with their causes, so a copy of a copy keeps them.
  - The list of a run's numbers is read in pieces within a limit of bytes, and of a live run only what is new. A list that contradicts
    itself is refused (`SourceError::Numbers`).
  - A state track, and a track the store wrote for itself, are refused by name.
  - Where: `eventfull_feed_store/src/{source,steps,define}.rs`.
  - Tested: `eventfull_feed_store/tests/it/{source,feed}.rs`.
  - Open: relation breaks, which only recordings of other programs have, are not told: an author sees the values
    fall, `StoreSink` refuses by name (P2555#24dec-2343).
  - Open: state tracks through a feed (P2555#24dec-2343b).
- ✅ **FEED-6 store-sink**
  - `StoreSink` writes what a feed brings into a run of its own; `close` is told how the feed ended, and one that
    stopped leaves the run aborted, with the reason.
  - `for_module` marks the run as made by a module (`StoreNote::ByModule`), `for_app` only when an input is of such a run. The mark is in the
    run itself: it survives a reopening and goes to backfill runs, straightened runs and copies.
  - The store numbers what it holds, so numbers after a gap differ from the feed's. `stored_item` says which stored item a feed's number is,
    `FeedNumbers` reads the same from the run later, with what was left out and why.
  - That list is a hidden track beside the fed one, written from the first item and before its track, so a run
    that a crash ended has it.
  - Each track states its origin: the rows the app gives, the inputs row among them; one that lacks items adds rows
    with the count of late ones and of those left out. An app gives at most 14 rows, and none under the names the sink writes.
  - Numbers that nobody can know, as the memory limit dropped their list, read as `Forgotten`. A track is refused past 65,536 told causes.
  - Refused by name: a track whose owner is neither this run nor an input, the same track from two source runs, another run of a track after
    `Restart`, and a second, different map between equal clocks. So two live runs that share both clocks stop when one of them refines its map.
  - A module's clock with the key of one in its inputs and another definition is refused (`ClockRefused::OtherInInput`).
    A clock as an input's run defines it is taken whatever other runs say, and a run that does not read is passed over.
  - A module's clocks and maps are its run's own: they replace none of a recording (CORE-235).
  - A module's run is refused past `OUTPUT_BYTES_MAX` (64 GiB as it comes, `with_bytes_max`); the memory on the way is bounded by the window.
  - `late_items` gives how many items of a track the run lacks because they came too late.
  - Where: `eventfull_feed_store/src/{sink,numbers,numbering}.rs`, `RunWriter::{add_feed_numbers_track, mark_by_module}`.
  - Maps of a module's run place only clocks that no recording has: a map that would join others is left out and told
    (`ClockGraph::left_out`), in the inspector too.
  - Where the maps are chosen: `eventfull_store/src/clock_graph.rs`, `eventfull_view/src/inspect/time/maps.rs`.
  - Tested: `eventfull_feed_store/tests/it/{sink,feed,copies,whole_way,numbering,numbers,attack}.rs`,
    `eventfull_store/tests/it/{feed_numbers,module_mark,module_maps,replaced_maps}.rs`.
- ✅ **FEED-7 feed-author**
  - `ReadItems` and `WriteItems` are what an author reads and writes items with; `FeedReader` reads a carrier, `Pump` joins the two.
  - A track begins at a number: a writer that keeps numbers goes on under it, for one that counts itself `Pump` moves the numbers of gaps.
  - `start_samples` takes the time grid of the source, so a change of scale keeps the times.
  - `FeedWriter` writes over a carrier and keeps what is on the way until the other side took it; it says when there is room again.
    `FeedWriter::inputs` is a host's side: any label, as many tracks as were asked for.
  - `halves` shares one carrier between a reader and a writer.
  - `WriteItems::restart` says that a track's run is over: a writer that holds one run of a track refuses there.
  - `StoreReader` reads a store in the same program, without blocks: one kernel gives the same over it and over a feed.
  - `ByTime` gives items of several tracks in order of time by their marks, equal ticks by track number. At its limit of bytes it gives the
    oldest and counts it as out of order.
  - Where: `eventfull_feed/src/{read,write,pump,batch,values,answer}.rs`, `eventfull_feed/src/{writer,by_time}/`, `eventfull_feed_store/src/reader.rs`.
  - Tested: `eventfull_feed/tests/it/{writer,by_time,pump,answer,feed}.rs`, `eventfull_feed_store/tests/it/reader.rs`.
- ✅ **FEED-8 link-carrier**
  - `HostCarrier` and `ModuleCarrier` are the two ends of a feed over a module's link: a credit sink in, a reliable stream out.
  - Each way has a stream of `Taken` beside it: how many frames the other program took, not only received. A count is made when the one before was read.
  - A caller opens all four streams anew after each answer to an attach; nothing of an earlier attach is taken.
  - An author implements `FeedModule` and mounts `Feeds` in its contract.
  - A call beside a full feed takes at most 5 ms in 99 of 100 cases. Measured with a credit of 1 MiB: at most 2.0 ms beside a feed into the
    module, at most 0.94 ms beside one that is full both ways at 1105 to 1237 MiB/s each way.
  - Opening a stream waits for the calls that run, so an app attaches a feed before a long call.
  - Where: `eventfull_module_host/src/feed.rs`, `eventfull_module/src/feed.rs`.
  - Tested: `eventfull_module_trial/tests/it/feed_link.rs`, through a confined module.
- ✅ **FEED-9 hostile-feed**
  - `module_feed_hostile` lies in every field of a frame, in its counts and in its answers, and floods past the window. Each lie is refused by
    name or ends the link with the reason. A flood of frames of any size takes at most 32 MiB of the app's memory.
  - Fuzz targets `feed-frames`, `feed-blocks` and `feed-store`; their seeds are replayed as tests.
  - `feed-store` sends well-formed random news into the sink of a store with recordings, copies the run twice, reopens, and compares all.
    `just fuzz-feed-store` runs for breadth, without a sanitizer; `just fuzz-feed-store-deep` with one, from a part of the same corpus.
  - All three cover banks of digital signals too, with seeds of honest and hostile ones (FEED-11).
  - Where: `eventfull_module_trial/src/{untrusted_feed.rs,untrusted_bank.rs,untrusted_store/}`, `eventfull_module_trial/src/bin/module_feed_hostile.rs`, `fuzz/`.
  - Tested: `eventfull_module_trial/tests/it/{feed_hostile,feed_lies,feed_store}.rs`.
- ✅ **FEED-10 feed-whole-path**
  - `module_feed` takes raw IQ and CAN frames, live and recorded, and gives them back, compared item by item.
  - A module that dies at any frame is replaced by a new one, which takes the run anew; one attached again goes on where each side is.
  - `eventfull_benchmarks block-feed`, three runs: 924 to 1504 MB/s of samples into a module, 500 wanted. A recording keeps its rate
    beside a stuck reader. A live item is there and back within 22.6 ms, 25 wanted; on a PC busy with other work the slowest took longer.
  - Where: `eventfull_module_trial/src/bin/module_feed.rs`, `eventfull_benchmarks/src/block_feed.rs`.
  - Tested: `eventfull_module_trial/tests/it/feed/`.

- ✅ **FEED-11 feed-banks**
  - A bank of digital signals (CORE-284) goes as its levels chunks, as the store holds them. Each says the level of every signal at its start,
    so a receiver knows every signal from the first tick it gets.
  - It goes on by time: `Next::known_to` and `Position::known_to` say up to which tick everything came. A gap of a bank counts no items; nothing
    is known from there to the next block. A mark says that the levels hold.
  - A time nobody has yet, one that goes back, and a hole that no gap tells of are refused by name.
  - What happens at the last tick of a block waits for the next block or mark, as more of that tick may come. Before a gap or an end it comes alone.
    So one frame can give two news: `Receiver::take` returns them as `Taken`, which the compiler warns about when it is dropped.
  - The changes a receiver gives are numbered without a hole, also where a source sends a tick again behind a gap after a new link.
  - A bank whose start went, by the memory limit or a keep rule, begins with a gap and then the levels in force.
  - A module that does not name `Takes::Signals` gets no bank: the request is refused before anything starts.
  - `Attached::wanted` picks signals of a bank; the source sends only those, the others are not known. At most `WANTED_MAX` over all banks.
  - A bank being written gives its open changes once they waited `delay_max`. `BankCursor` of the store reads it, sealed and open.
  - `StoreSink` writes a bank by its time and keeps no list of its numbers; `StoreReader` gives the same batches in the process.
  - A pipeline takes a bank in parts that tile time, each signal a `SignalRead` (`Takes::Signals`), and gives banks (`Gives::Signals`).
    After a gap of an input every signal of its output banks is unknown until the pipeline says it again.
  - A reader module gives banks in its recordings (DATA-10). `BankOut` takes what an author puts into one, for both kits.
  - Where: `eventfull_feed_api/src/{attach,frame}.rs`, `eventfull_feed/src/{levels,bank_place,bank_out}.rs`, `eventfull_feed/src/writer/bank.rs`,
    `eventfull_store/src/bank_cursor.rs`, `eventfull_feed_store/src/{banks,bank_sink}.rs`, `eventfull_pipeline/src/signals.rs`.
  - Tested: `eventfull_feed/tests/it/bank.rs`, `eventfull_feed_store/tests/it/bank.rs`: random banks over links that break, against a naive model;
    `eventfull_pipeline_trial/tests/it/logic.rs`: a decoder in a program gives the steps that a read in the process gives.

## Datasets (`DATA`)

Results that are no recording: a sweep, a limit test, an efficiency map. A row is no time and has no lane.

- 🚧 **DATA-1 tables**
  - Columns of numbers, dates, times on a clock, texts and choices, each with a unit and a role, under conditions such as
    `temperature = 85 °C`. A missing cell stays missing. Whoever shows a table reads it through `TableSource`: a range, every
    nth row, rows picked one by one, or the rows that keep each peak; a read too large is refused, never cut short.
  - What a path under `data/` holds is settled (`stored.rs`): the run, the columns with their tracks, the conditions.
  - `TableWriter` writes a table by rows or blocks; it is listed from its first moment, and says that it ended early when its
    writer went. `write_grid` writes a grid a tile at a time.
  - `TableDraft` and `list_tables` list the tables of one import together. `unlisted_runs` tells what a kill left unlisted.
  - A path in use is replaced only when the caller says so; one undo brings the older table back.
  - One read gives at most 64 MiB of texts; `scan` reads fewer rows at a time there, and a single longer row by fewer columns.
  - A memory project keeps the cells of a draft until it is listed or given up.
  - Open: small tables as one value of their path; `eventfull_benchmarks datasets` measures what that saves.
  - Open: the values of one import take 3 MiB at most, which `list_tables` tells only once every table is written.
  - Open: a limit of the rows between two cells as a table of another writer is opened; `scan` of one may take minutes.
  - Where: `eventfull_dataset/src/`. Tested: `eventfull_dataset/tests/it/`.
- ✅ **DATA-2 rows-are-no-lanes**
  - A table of a project is a run whose rows are only in order. The timeline shows no lane and no time for it.
  - Its clock counts places (`Clock::places`): no rate, no date, no length of time, no map to another clock.
  - Such a track gets no lane, no group and no place among the hidden. `Lanes::rows` lists those a layout names; what is said
    of them is one sentence, `ROWS_NOT_TIME`.
  - `ef runs` and `ef run` list a table under its path with rows and columns, and name a damaged one. `ef run` takes the path.
  - The timeline says the sentence once, in a line under the last lane, while the layout names such tracks; a click lists them.
  - Where: `eventfull_time/src/clock.rs`, `eventfull_view/src/lanes.rs`, `eventfull_query/src/runs.rs`,
    `eventfull_timeline/src/widget/rows_note.rs`. Tested: `eventfull_query/tests/it/rows.rs`,
    `eventfull_timeline/tests/ui/rows_note.rs`.
- 🚧 **DATA-3 table-plots**
  - Any column of numbers against any other or against the rows, described by plain values (`PlotSpec`): linear and log axes,
    a second axis, error bars, other tables underneath. It names the row at a point and all rows in a box.
  - A line breaks at a missing cell, and a log axis says how many values it has no place for.
  - A zoom reads the rows of a range of the axis across, and those just outside (`PlotData::zoomed`, `read_range`). A
    column that rises or falls is searched; any other is read whole, and rows that are no neighbours are never joined.
  - Numbers by the length of an axis in one SI prefix each, fine lines between them (`PlotAxis::fine`), and a frequency
    on a log axis from the start.
  - Open: ticks for rows of long labels, points of a cloud too dense to draw one by one, a whole linear sweep on a log
    axis (its rows are reduced evenly, so the low decades show few until a zoom reads them).
  - Where: `eventfull_dataset_view/src/plot/`. Tested: `eventfull_dataset_view/tests/it/plot.rs`.
- 🚧 **DATA-4 grids-and-cuts**
  - A grid has axes with even or uneven places and real or complex cells. Two axes show as a map with cells of true width; a
    cut along one axis is a table that knows where it was cut.
  - A grid of more cells than points is put together to about the points (`MapData`), each block with its greatest and
    least number. A range of an axis reads its cells alone. A map reads 67 108 864 cells at most and says so.
  - The colours reach from the least to the greatest number, or between two exact quantiles the caller names.
  - Open: a grid kept in a project file, colours, contours.
  - Where: `eventfull_dataset/src/grid.rs`, `eventfull_dataset_view/src/map/`. Tested: `eventfull_dataset_view/tests/it/map.rs`.
- 🚧 **DATA-5 table-families**
  - Tables with the same columns are a family by the conditions that differ, which are its legend. The difference of two
    is read between rows on a straight line, never beyond the ends, and is a table itself. Several reference rows at
    one value are a step.
  - Open: other ways to read between rows.
  - Where: `eventfull_dataset_view/src/family/`. Tested: `eventfull_dataset_view/tests/it/family.rs`.
- 🚧 **DATA-6 table-limits**
  - Limits per column and masks over two columns say which rows lie outside. A value at a limit is inside, a missing one is
    neither, and a table with one does not pass.
  - Open: limits kept with a table.
  - Where: `eventfull_dataset_view/src/limits/`. Tested: `eventfull_dataset_view/tests/it/limits.rs`.
- 🚧 **DATA-7 curve-steps**
  - Pure computation on y over a rising x, evenly spaced or not; a missing cell is NaN and stays missing. Each step takes
    checked settings and gives the new curve with what it took away.
  - Spikes, listed with place and height: a band whose full width at half height is at least one row more than the width
    of a spike survives. Baseline by asls, arpls or a polynomial, regions left out. Savitzky-Golay with derivatives.
  - A periodic ripple in a region, with period and amplitude. Its period may drift on a line where the caller allows it.
    One below the noise is left unless asked for, because the feet of strong bands can look like it.
  - Normalising to a height, an area or the largest value; cutting; resampling. The same bits on every platform.
  - Each step, and the fit, also runs in short turns: a caller sees how far it is and stops it by dropping it.
  - Open: the steps are not yet used by a table or a plot; a long region with drift takes seconds.
  - Where: `eventfull_curve/src/`. Tested: `eventfull_curve/tests/it/` (made curves, properties, numbers of scipy and pybaselines).
- 🚧 **DATA-8 band-fit**
  - Finds bands and shoulders, and fits Lorentz, Gauss, pseudo-Voigt and Voigt bands with an optional baseline by a
    bounded Levenberg-Marquardt: standard errors, correlations, residuals, ratios of heights and areas with their errors.
  - The areas and the heights of two bands have a correlation too, so the error of any figure of both can be taken later.
  - The answer says whether the fit converged, which parameters stand at a bound, whether the noise came from the
    residuals, and when neighbouring residuals move together, which makes the errors too small.
  - A band that falls to height 0 does not end the fit: its place and width, which then change nothing, wait and get no error.
  - Open: not yet used by a table or a plot; parameters of several bands cannot be tied to each other.
  - Where: `eventfull_curve/src/{find,faddeeva,shape}.rs`, `src/fit/`. Tested: `eventfull_curve/tests/it/{find,fit}.rs`.

- 🚧 **DATA-9 step-contract**
  - What makes a better table of a table is a module (MOD-1). It says before it runs which tables come out and whether
    each column replaces one of the input, is taken from it or lies over it. Bands and figures come with errors, and
    what did not show with a limit. A mask, a place or a band is a setting drawn in the plot. A module that breaks the
    contract is stopped with the first thing that is wrong.
  - Findings say for pairs of bands of one fit how the errors of their areas and heights correlate, so an app takes the error of
    a ratio after the step has ended. A pair that is not there is unknown, not 0.
  - An author writes a step as one async function that takes rows, gives rows and rests (`eventfull_step_module`). An app runs it
    by `Stepper`, in itself or as a program, with a limit on what comes out. `check_steps` is the test every module passes.
  - Open: the kept results of an app, the steps themselves.
  - Where: `eventfull_step_api/src/`, `eventfull_step_module/src/`, `eventfull_table_{host,client,program}/src/`.
  - Tested: `eventfull_step_api/tests/it/` (the baseline and fit of `eventfull_curve`, a hostile module), `eventfull_table_trial/tests/it/`
    (`bands.rs`: a ratio of areas from the findings alone).
- 🚧 **DATA-10 reader-contract**
  - The file of another program is read by a module that never opens it: it asks for bytes at an offset. It says which tables
    and grids there are and what it leaves out before any row is read. A file read over and over is stopped.
  - The contract also has recordings: tracks over clocks of their own, a start, a typed value for programs, and how many items the file
    states. Their tracks come over a block feed, one recording after another. `JobCheck` follows calls and frames on both sides: it
    stops a wait for frames that cannot come, more items than stated, and fewer without a reason.
  - An author writes a reader as one async function that asks for bytes (`eventfull_reader_module`). An app reads by `Opening` and
    `Reading`, one call at a time. `check_readers` is the test every module passes; it cuts and damages the files it is given.
  - An author writes a recording by `Desk::open`: samples, items and gaps in pieces of any size. The kit cuts them into blocks, keeps
    the time after a gap, rests while the app has no room, and turns each fault of the author into a sentence. Small reads in a row
    are read ahead, never past what a job may ask for. A program and an app give the same.
  - Digital signals are written as a bank (CORE-284, FEED-11) by `Recording::change`, `lose`, `gap` and `advance`. The signals come in
    any order, each forward in time. At most 64 MiB of changes wait for `advance`; more ends the work with a sentence.
  - Nothing that a module says of a bank is taken on trust: its shape and names, each change's signal and levels, the order of time
    and the count of changes are checked, and each has a refusal of its own (`TrackBreach`, `Breach`).
  - An app takes recordings by `Reading::run`: a `RecordingSink` begins a run for each, or refuses it with a sentence, and hears once
    how the whole job ended. A module that sends no frame it promised is given up after 10 s; the time of the disk does not count.
    A module in the app and a program go one path.
  - `StoreRecordings` is that sink over a store. Its runs carry the name of the import and are shown by nothing until the app makes
    one `ShowPuts`. A job that is not done has its runs taken back; those of an app that was killed are found by the name.
  - `check_recordings` is the test of a reader of recordings. It finds each lie and fault that the repo's own trials make, those of
    digital signals too.
  - A page or its worker reads in turns of about 4 ms (`Opening::in_turns`), by the same code. `just web-test` holds the runs that
    wasm32 makes to the digest that the app and confined programs are held to.
  - `eventfull_benchmarks reader-tracks`, an hour of stereo sound (691 MB) into a run on a quiet virtual machine of 16 cores: 2.2 s
    in the app, 2.4 s in turns, 3.8 s confined, by large reads and small ones alike; 2.5 s by symphonia without a module. A confined
    reader whose sink works on the thread of the job (`store_here`) takes 8.8 s, so an app gives the sink its own thread there.
  - Open: files that belong together, the readers themselves.
  - Where: `eventfull_reader_api/src/` (`recording.rs`, `flow.rs`, `turns.rs`), `eventfull_reader_module/src/` (`bank.rs`), `eventfull_table_{host,client,program}/src/`,
    `eventfull_reader_api/src/sink.rs`, `eventfull_feed_store/src/runs/recordings.rs`.
  - Tested: `eventfull_reader_api/tests/it/` (a made format, a hostile module, each rule broken on both sides, random orders), `eventfull_table_trial/tests/it/`
    (`takes/`: recordings in the app and confined, late counts, gaps, faults of authors, what reads cost; a hostile module, slow disks
    by a clock of the test, jobs that end early, an app killed at each step of an import), `eventfull_takes_trial/tests/it/` (turns, in Node too).
    Digital signals: one digest, made from the rule of the file by a script, holds the app, programs and a page.
- ✅ **DATA-11 shared-table-blocks**
  - Steps and readers describe tables alike and send rows in the same typed blocks, with the same limits, notes and errors.
  - Where: `eventfull_table_api/src/`. Tested: `eventfull_table_api/tests/it/`.
- ✅ **DATA-12 dataset-blocks**
  - A table of `eventfull_dataset` goes into a step and comes back from a step or a reader: columns, conditions and cells, a part at a
    time. A column of times is refused by its name.
  - Where: `eventfull_dataset_blocks/src/`. Tested: `eventfull_dataset_blocks/tests/it/`.
- 🚧 **DATA-13 chart-contract**
  - A module sends a chart as marks on scales: panes, axes, 15 kinds of marks, looks by role, a card per mark. The app draws them.
    It sends no picture, font, colour, link or command. An overlay lies on a chart of the app and must mean the
    same plane, units and scales.
  - A layer has at most one click: show a track, select a row, filter a table, copy a field. Setting a property of a device is
    refused unless a person allowed it, when the drawing comes and again at the click. Never from an overlay. Things are found by key.
  - The app asks for a picture of the tables, tracks and properties a person picked, for the size and zoom of a tile. Rows go in and
    the drawing comes out by the same turns as in a step. A call has 5 s.
  - An author writes a `Chart` as one async function with a `Sheet` for the marks. The kit cuts texts to their limits and checks each
    drawing as an app does before it is sent.
  - Every limit is a constant. A refusal says which mark and why. 100 000 boxes with colours, ids, cards and clicks are encoded,
    checked and converted in about 20 ms.
  - Open: handles that are dragged.
  - Where: `eventfull_chart_api/src/`, `eventfull_chart_module/src/`, `eventfull_chart_{client,program}/src/`.
  - Tested: `eventfull_chart_trial/tests/it/`, fuzz target `chart-drawing`, `eventfull_chart_testkit` (`check_charts`),
    `eventfull_chart_module_trial/tests/it/`.
- ✅ **DATA-14 chart-draw**
  - A checked drawing becomes a chart of `ve_chart`, or layers over one of the app, which says first what its panes mean (`Grounds`).
    An overlay moves no axis of the app, and its marks lie under the app's lines, which win a click.
  - Where: `eventfull_chart_draw/src/`. Tested: `eventfull_chart_trial/tests/it/pictures.rs` (a Smith chart, a ladder, a pack, every mark),
    `overlays.rs`.
- ✅ **DATA-15 chart-host**
  - A tile shows a chart of a module, which may hang, fail or panic: asking and showing return at once. A module draws one picture
    at a time for all its tiles, on one thread, and of the asks of a tile only the newest is kept.
  - The last good picture stays, marked as old after 1 s or once the newest failed. A picture has 30 s in all.
  - A click sets a property only where a person allowed it for charts and for this module, on the picture that is shown and not old, and
    only what the card said. The module hears of no property before.
  - Where: `eventfull_chart_host/src/`. Tested: `eventfull_chart_module_trial/tests/it/{tile,host,program}.rs`.

## Survey of other timelines (13 Oct 2026)

Five families of tools were surveyed for what this list lacked: logic analyzers and waveform viewers, tracing and
profiling, bus and log tools, audio workstations, video editors. It produced IX-1..20, TRK-1..16, MRK-1..13,
AX-1..15, API-1..5, TL-42..62, TBL-3..6 and CORE-52..61. The reports, with a link per finding, are in the project's
research notes; check the named tool again before building an item.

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

On 13 Oct 2026 the storage and timeline items of the consumers' trackers were collected here: IOWeaver and
RockFace `FEATURES.md`, their other trackers and the journal of 1 Jun 2024. The apps' own lines should point to the entry here.

### Related items that stay in the apps

They use the timeline but know a protocol, a device or an app's UI, so they are not tracked here:

- Protocol decoders and what they put on tracks: IOWeaver DEC-1 (decoding core; its "yield before rendering"
  needs nothing from this repo yet), DEC-2 (I2C, CAN); RockFace TL-1 (target state, probe, RTT, defmt tracks), TL-2
  (defmt timestamps and timeshift), TL-7 (split the defmt track), TL-8 (tracks per MCU).
- Reset detection: IOWeaver TL-6; RockFace TL-3, TL-5, TL-6, TL-11.
- Other views fed from tracks: count view (IOWeaver VIEW-3), bus load (VIEW-5), register viewer
  (VIEW-7), widget grid, gauges and LEDs, hex and ASCII viewers (VIEW-11, VIEW-12),
  rerun for 3D data and pictures. The event table and the track overview are tracked here as TBL-1 and
  TBL-2, the plot as TL-20.
- Search and analysis: the engines are here (CORE-24, CORE-41, CORE-43, CORE-46, CORE-47, CORE-38); the app keeps
  what knows a protocol, such as register extractors for I2C, DBC for CAN and the UI around them.
- Recording and replay: IOWeaver DEV-17 (recorded-but-not-pulled data on the timeline), TX-7 (replay onto the
  timeline).

### Consumer notes

- IOWeaver `windows/mdf_importer.rs` still calls `Timeline::try_push_track`, removed with `Timeline` (CORE-5);
  IOWeaver FILE-2 tracks it.

## Dropped and superseded

- ❌ **TL-179 new-segment-fade**: removed. Stepping a live run zoomed in, each new segment landed on pixels the
  segment before held at full brightness and faded in from transparent over 30 ms, so the line blinked on every step.
  A step's segment draws whole in its first frame (`eventfull_gpu/tests/it/live.rs`).
- ❌ **TL-175 stale-list-map**: a list laid out for an older window was drawn by a map to the window drawn;
  the list is now laid out in its frame (TL-181).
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
  the GPU directly; their per-frame allocations (the hatch's bands, meshes grown without a reserve,
  the tessellator's output) are left as they are until then.
- ❌ **CORE-1 Track**: removed with `eventfull_legacy`; events tracks of the store (CORE-19).
- ❌ **CORE-2 Track queries**: removed with `eventfull_legacy`; `EventReads` by range and ordinal, `ItemRef`.
- ❌ **CORE-3 Track mutation**: removed with `eventfull_legacy`.
- ❌ **CORE-8 Event generator**: removed with `eventfull_legacy`; `eventfull_datagen` and `eventfull_samples`.
- ❌ **CORE-9 Ty and BinaryFormat**: removed with `eventfull_legacy`; item types are wire_weaver types (CORE-63).
- ❌ **CORE-10 Instant/Duration**: removed with `eventfull_legacy`; `eventfull_time` (CORE-62).
- ❌ **CORE-18 fill-track generator**: removed with `eventfull_legacy` and the tests that used it.
- ❌ **CORE-12 Count with saturating_add**: `TrackStats` is gone with `eventfull_legacy`.
- ❌ **CORE-13 Lazy stats**: `TrackStats` is gone with `eventfull_legacy`.
- ❌ **CORE-14 timeshift and active_ranges**: both gone with `eventfull_legacy`.
- ❌ **CORE-40 events-vanish-briefly**: the legacy `Track` it was seen on is removed; recheck once RockFace runs on the
  store.
- ❌ **TL-1 TimelineView**: the legacy widget is removed with `eventfull_legacy`; the assembled widget over the store is
  widget-on-store.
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
