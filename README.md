# eventfull

[![CI](https://github.com/vhrdtech/eventfull/actions/workflows/ci.yml/badge.svg)](https://github.com/vhrdtech/eventfull/actions/workflows/ci.yml)
[![codecov](https://codecov.io/github/vhrdtech/eventfull/graph/badge.svg)](https://codecov.io/github/vhrdtech/eventfull)
[![spirit_level](.github/spl-badge.svg)](https://spl.vhrd.tech/tiers/big/)

In-memory event database for timestamped data streams, plus an egui timeline renderer to go with it.

eventfull grew inside [IOWeaver](https://github.com/vhrdtech/io_weaver) (a protocol analyzer and grapher) and was
split out once a second app, RockFace, needed the same storage and timeline widget.

It targets protocol analyzers and debuggers that record millions of events and need fast queries plus a zoomable
timeline. It also targets any app that wants a live or recorded event timeline in egui.

## Crates

<!-- spirit-level:crates -->
| Crate | Layer | Description |
|---|---|---|
| [`eventfull_time`](crates/eventfull_time) | time | Clocks with exact rates and resolutions, ticks, spans, periods, clock maps, epochs and axis anchors for eventfull |
| [`eventfull_dsp`](crates/eventfull_dsp) | signal | Signal processing for eventfull: a radix-2 FFT, windows and the windowed short-time power spectrum, the same bits everywhere |
| [`eventfull_picture`](crates/eventfull_picture) | media | Pictures for eventfull: pixel formats, YUV colour, checked planes and a video's frame index |
| [`eventfull_sound`](crates/eventfull_sound) | media | Sound for eventfull: interleaved sound buffers, their shape, audio stream info and the SoundRead contract |
| [`eventfull_ffmpeg`](crates/eventfull_ffmpeg) | decoders | FFmpeg for eventfull's media contracts: read by range, hardware decode, one read into encoders and files (native) |
| [`eventfull_image`](crates/eventfull_image) | decoders | Still pictures for eventfull: PNG and JPEG decoded to pictures, a still or a folder of stills as a VideoRead, JPEG encoding |
| [`eventfull_symphonia`](crates/eventfull_symphonia) | decoders | Sound files in pure Rust for eventfull: WAV and FLAC through symphonia as a SoundRead, any SoundRead resampled to a player's shape |
| [`eventfull_audio_alsa`](crates/eventfull_audio_alsa) | devices | ALSA hw: capture behind eventfull's audio input contract: the card's own formats only, mmap, xruns as gaps, the device reservation (Linux) |
| [`eventfull_audio_out`](crates/eventfull_audio_out) | devices | Sound out for eventfull's player through cpal: the device's play position as the player's clock, its rate and channels, a lost device |
| [`eventfull_audio_wasapi`](crates/eventfull_audio_wasapi) | devices | WASAPI exclusive capture behind eventfull's audio input contract: probes format by format, device state, an MMCSS capture thread (Windows) |
| [`eventfull_audio_in`](crates/eventfull_audio_in) | model | The audio input contract of eventfull: formats, probes, device state, blocks and events as wire_weaver types, the source traits |
| [`eventfull_core`](crates/eventfull_core) | model | The contract of eventfull: track identity and definitions, runs, run records, user items and ops as wire_weaver types |
| [`eventfull_export_api`](crates/eventfull_export_api) | model | The contract of the export modules of eventfull: formats, requests, blocks of tables, samples, CAN frames and levels, the bytes given back |
| [`eventfull_export_module`](crates/eventfull_export_module) | model | The author's kit for export modules of eventfull: a format and its writer as two plain traits, output files to write and seek in, shared settings, exact numbers as text |
| [`eventfull_module_api`](crates/eventfull_module_api) | model | What a module of eventfull says about itself: its shape, the contracts it serves, its settings groups and needs, checked before use |
| [`eventfull_async`](crates/eventfull_async) | store | Runtime-neutral futures and streams over an eventfull store: wait for changes and for items without blocking a thread |
| [`eventfull_audio_record`](crates/eventfull_audio_record) | store | The audio input recorder: a capture stream's samples, block times and events onto a store run, as the device gave them, and read back |
| [`eventfull_bursts`](crates/eventfull_bursts) | store | The burst detector: bursts of a series (cracks, clicks, hits) as events with peak, energy, rise time and spectral centroid |
| [`eventfull_export_program`](crates/eventfull_export_program) | store | The main of an export module of eventfull that is a program of its own: serves its formats to an app, and writes its shape file |
| [`eventfull_field`](crates/eventfull_field) | store | A numeric field of a track's items read by its path through their type's API bundle, and a filter on it |
| [`eventfull_filter`](crates/eventfull_filter) | store | The filter producer: the items of an events track whose field passes a filter, copied into an events track of a run of its own |
| [`eventfull_follow`](crates/eventfull_follow) | store | A series track's sealed samples followed for a producer: the input's facts, its samples at full scale, the run record |
| [`eventfull_histogram`](crates/eventfull_histogram) | store | The field histogram producer: the items of an events track counted per bin of a numeric field and per time window, written as a grid track of a run of its own |
| [`eventfull_locations`](crates/eventfull_locations) | store | Storage locations of an app's projects over several drives: markers, online state, free space, discovery, a finder by project id, crash-safe moves |
| [`eventfull_module`](crates/eventfull_module) | store | The author's kit for modules of eventfull: a program that serves a contract on its input and output, and writes its shape file |
| [`eventfull_rate`](crates/eventfull_rate) | store | The rate producer: items of an events track counted per time window, written as a series track of a run of its own |
| [`eventfull_selfperf`](crates/eventfull_selfperf) | store | eventfull's own frame times, store read times, memory and ingest rate recorded as ordinary tracks of a run |
| [`eventfull_series_op`](crates/eventfull_series_op) | store | The series operator: a new series track made from series tracks, the samples copied in their own type; first one channel of several |
| [`eventfull_spectrogram`](crates/eventfull_spectrogram) | store | The spectrogram producer: power spectra of a real or complex series as a grid track over frequency |
| [`eventfull_spread`](crates/eventfull_spread) | store | The spread of a whole track: its fields, samples or cells counted into bins, with least, middle, 95 %, most and mean, in bounded pieces on a thread of its own |
| [`eventfull_store`](crates/eventfull_store) | store | eventfull runs on disk: folders of ww_tape piece chains, written, read back and recovered |
| [`eventfull_packets`](crates/eventfull_packets) | tape | Media packets on tape: the packet track, its keyframe index, and FFmpeg's packet source over its mapped file |
| [`eventfull_export`](crates/eventfull_export) | view | Comment threads of an eventfull project written as Markdown, CSV and JSON, and time-only threads read from CSV |
| [`eventfull_export_can`](crates/eventfull_export_can) | view | CAN logs for the exports of eventfull: frames of one or more buses as candump, ASC and pcapng |
| [`eventfull_export_client`](crates/eventfull_export_client) | view | Export modules of eventfull that are programs of their own, called by an app as those built in: started, each call with a limit, ended |
| [`eventfull_export_host`](crates/eventfull_export_host) | view | The app's side of an export of eventfull: tracks read in blocks, the module that writes them, its answers checked, files that are whole or not there, progress, preview |
| [`eventfull_export_json`](crates/eventfull_export_json) | view | JSON for the exports of eventfull: a table as one object with its facts and columns, written in pieces |
| [`eventfull_export_mf4`](crates/eventfull_export_mf4) | view | ASAM MDF 4 for the exports of eventfull: tables, samples and CAN frames in one measurement file, typed, with units and times |
| [`eventfull_export_npy`](crates/eventfull_export_npy) | view | NumPy arrays for the exports of eventfull: samples as an .npz archive in the type they were recorded in |
| [`eventfull_export_parquet`](crates/eventfull_export_parquet) | view | Parquet for the exports of eventfull: a table as typed columns with units and dates, compressed, in row groups |
| [`eventfull_export_sound`](crates/eventfull_export_sound) | view | WAV and FLAC for the exports of eventfull: samples as they were recorded, with date and tags |
| [`eventfull_export_text`](crates/eventfull_export_text) | view | CSV and tab-separated text for the exports of eventfull: a table as lines of cells, its facts above them |
| [`eventfull_export_vcd`](crates/eventfull_export_vcd) | view | A value change dump for the exports of eventfull: the levels of digital signals for waveform viewers |
| [`eventfull_export_xlsx`](crates/eventfull_export_xlsx) | view | XLSX for the exports of eventfull: a table as a sheet of numbers, its facts on a sheet of their own, streamed |
| [`eventfull_module_host`](crates/eventfull_module_host) | view | The host of modules of eventfull: finds them, starts only what the person allowed, confines and ends them, merges their settings |
| [`eventfull_player`](crates/eventfull_player) | view | A media player for eventfull: decode ahead on threads, the sound device as the clock, seek, scrub, J/K/L speeds, reverse |
| [`eventfull_view`](crates/eventfull_view) | view | The view model of eventfull without egui: view state, a shared view context, the saved layout, rows, commands and edit intents |
| [`eventfull_query`](crates/eventfull_query) | questions | Typed questions over an eventfull project or a single tape, with serialisable answers: what it holds, how it was made, what is stale and why |
| [`eventfull_export_picture`](crates/eventfull_export_picture) | ui | A view of eventfull as a PNG or SVG picture, with where it is from |
| [`eventfull_gpu`](crates/eventfull_gpu) | ui | The timeline's lane bodies drawn on the GPU: a surface provider on ve_gpu's wgpu batch |
| [`eventfull_locations_ui`](crates/eventfull_locations_ui) | ui | The storage locations widget of eventfull: drives online or why not, free space, projects per location, moves with progress and cancel |
| [`eventfull_table`](crates/eventfull_table) | ui | The instance table of eventfull: an events track's rows and their fields, shown by egui_tabular and linked to the timeline |
| [`eventfull_timeline`](crates/eventfull_timeline) | ui | egui painters of the eventfull timeline: ruler, event and series rows, and the theme |
| [`eventfull_datagen`](crates/eventfull_datagen) | fixtures | Seeded synthetic event workloads (bursty traffic, jittered and exact periods, sparse events, spans) for tests, demos and benches |
| [`eventfull_export_testkit`](crates/eventfull_export_testkit) | fixtures | What the export formats of eventfull are tested with: the check of the contract, tracks of every shape, golden files |
| [`eventfull_export_trial`](crates/eventfull_export_trial) | fixtures | Tests only: export modules as programs of their own, an honest one and one that never answers, started as an app does |
| [`eventfull_headless`](crates/eventfull_headless) | fixtures | egui_kittest harnesses that render on a CPU rasteriser, so a picture is the same on every PC |
| [`eventfull_module_trial`](crates/eventfull_module_trial) | fixtures | Tests only: the trial module, one that misbehaves on request, and the client that calls them |
| [`eventfull_module_trial_api`](crates/eventfull_module_trial_api) | fixtures | Tests only: a small contract for the kit and the host of modules |
| [`eventfull_sample_decoders`](crates/eventfull_sample_decoders) | fixtures | Decoders of eventfull_samples' tracks for eventfull_view: CAN frames as labels, colour categories and packets; generated video as a frame source |
| [`eventfull_samples`](crates/eventfull_samples) | fixtures | Seeded sample runs of eventfull written to a store in a scratch folder, for the gallery, tests and benches |
| [`eventfull_store_ops`](crates/eventfull_store_ops) | fixtures | Tests only: operations on a store as data, a naive model of what they leave, and a check of a memory store and a file store against it |
| [`eventfull_testalloc`](crates/eventfull_testalloc) | fixtures | Tests only: a counting global allocator over the system's, per thread, so a test sees only its own allocations |
| [`eventfull_testfork`](crates/eventfull_testfork) | fixtures | Tests only: a child process forked and held at a chosen point, holding the parent's descriptors, to force races a fork opens (unix) |
| [`eventfull_scenario`](crates/eventfull_scenario) | scenarios | The frame of eventfull's scenarios: the Scenario trait, its steps, a headless and a threaded runner, the report tables |
| [`eventfull_scenarios`](crates/eventfull_scenarios) | scenarios | eventfull's scenarios: project layers with undo, crash recovery and more, each a story in timed steps |
| [`eventfull_audio_check`](crates/eventfull_audio_check) | apps | Checks of an audio input backend over its contract: endpoints, probes and state as text, a recording to WAV or a store run bit for bit with a report |
| [`eventfull_audio_check_args`](crates/eventfull_audio_check_args) | apps | The command line of eventfull-audio-check: backend, endpoint, the format asked of a recording, its period |
| [`eventfull_audio_check_cli`](crates/eventfull_audio_check_cli) | apps | eventfull-audio-check: an audio input backend's endpoints, probes, state and recordings bit for bit, from the command line |
| [`eventfull_benchmarks`](crates/eventfull_benchmarks) | apps | Benchmarks of event time representations, chunk codecs and lane rendering on generated and real workloads |
| [`eventfull_book_shots`](crates/eventfull_book_shots) | apps | The ww_tape book's data figures: eventfull views rendered headless from the ww_tape examples' tapes |
| [`eventfull_coverage`](crates/eventfull_coverage) | apps | The line coverage of an lcov file per workspace crate, as a Markdown table for `just coverage` and CI |
| [`eventfull_evolution`](crates/eventfull_evolution) | apps | The wire_weaver evolution check of eventfull's saved data, and the save of its snapshots at a release |
| [`eventfull_gallery`](crates/eventfull_gallery) | apps | The gallery's frame: eventfull's UI elements live, a page each under global switches, in eventfull-scenarios' window |
| [`eventfull_project_args`](crates/eventfull_project_args) | apps | The command-line arguments of eventfull-project and the questions they ask |
| [`eventfull_project_cli`](crates/eventfull_project_cli) | apps | eventfull-project: what a project file or tape holds, why a result is stale, and an MCP server for agents |
| [`eventfull_query_mcp`](crates/eventfull_query_mcp) | apps | eventfull_query's questions as MCP tools over any byte stream, for agents |
| [`eventfull_scenarios_app`](crates/eventfull_scenarios_app) | apps | eventfull-scenarios: eventfull's scenarios and UI elements in a window; eventfull-scenarios-run runs them headless |
| [`eventfull_scenarios_args`](crates/eventfull_scenarios_args) | apps | The command-line arguments eventfull-scenarios and eventfull-scenarios-run share: scenario names, size, seed, scratch |
| [`eventfull_scenarios_run`](crates/eventfull_scenarios_run) | apps | eventfull-scenarios-run: eventfull's scenarios headless, timed, printed as tables and written as a JSON report |
| [`eventfull_scenarios_ui`](crates/eventfull_scenarios_ui) | apps | The window of eventfull's scenarios: a gallery page that runs a scenario step by step over the timeline widget |
<!-- /spirit-level:crates -->

## How it works

[docs/how-it-works.md](docs/how-it-works.md) explains the time model, the files of a project, the store and how the
timeline renders them.

## Status

Early and still moving fast: the API changes as IOWeaver and RockFace need it to. See [FEATURES.md](FEATURES.md)
for current status and [CHANGELOG.md](CHANGELOG.md) for what changed recently.

## Using it

```toml
[dependencies]
eventfull_store = { git = "https://github.com/vhrdtech/eventfull" }
eventfull_timeline = { git = "https://github.com/vhrdtech/eventfull" }
```

See [AGENTS.md](AGENTS.md) for how to work on this repo.

```sh
cargo build --workspace
cargo test --workspace
```

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as
defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.

The bundled fonts in `crates/eventfull_timeline/fonts/` are under the SIL Open Font License 1.1.
