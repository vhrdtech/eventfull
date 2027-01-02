# eventfull

[![CI](https://github.com/vhrdtech/eventfull/actions/workflows/ci.yml/badge.svg)](https://github.com/vhrdtech/eventfull/actions/workflows/ci.yml)
[![codecov](https://codecov.io/github/vhrdtech/eventfull/graph/badge.svg)](https://codecov.io/github/vhrdtech/eventfull)
[![spirit_level](.github/spl-badge.svg)](https://spl.vhrd.tech/tiers/big/)

In-memory event database for timestamped data streams, plus an egui timeline renderer to go with it.

eventfull grew inside [IOWeaver](https://github.com/vhrdtech/io_weaver) (a protocol analyzer and grapher) and was
split out once a second app, RockFace, needed the same storage and timeline widget.

It targets protocol analyzers and debuggers that record millions of events and need fast queries plus a zoomable
timeline. It also targets any app that wants a live or recorded event timeline in egui.

Steps on tables and readers of files can be modules of your own: [Write a module](docs/modules.md).

## Crates

<!-- spirit-level:crates -->
| Crate | Layer | Description |
|---|---|---|
| [`eventfull_audio_in`](crates/model/eventfull_audio_in) | model | The audio input contract of eventfull: formats, probes, device state, blocks and events as wire_weaver types, the source traits |
| [`eventfull_call_api`](crates/model/eventfull_call_api) | model | The contract by which a menu entry of eventfull calls its module: what was clicked goes in, one sentence or an error comes out |
| [`eventfull_camera_in`](crates/model/eventfull_camera_in) | model | The camera input contract of eventfull: cameras, their formats and controls, frames with the driver's time and number, typed refusals, as wire_weaver types, and the source traits |
| [`eventfull_chart_api`](crates/model/eventfull_chart_api) | model | The contract by which a module of eventfull puts marks on scales: panes, axes, layers and marks that the app draws, cards and one click a layer, all checked |
| [`eventfull_core`](crates/model/eventfull_core) | model | The contract of eventfull: track identity and definitions, runs, run records, user items and ops as wire_weaver types |
| [`eventfull_curve`](crates/model/eventfull_curve) | model | Steps on curves for eventfull: spikes, baseline, smoothing, ripple, normalising, cutting, resampling, and a fit of bands with errors |
| [`eventfull_dsp`](crates/model/eventfull_dsp) | model | Signal processing for eventfull: a radix-2 FFT, windows and the windowed short-time power spectrum, the same bits everywhere |
| [`eventfull_export_api`](crates/model/eventfull_export_api) | model | The contract of the export modules of eventfull: formats, requests, blocks of tables, samples, CAN frames and levels, the bytes given back |
| [`eventfull_feed`](crates/model/eventfull_feed) | model | A block feed of eventfull: sends and receives the tracks of a run as tape blocks, over any carrier, without I/O or a clock |
| [`eventfull_feed_api`](crates/model/eventfull_feed_api) | model | The contract of a block feed of eventfull: tape blocks between two programs in bounded frames, with their definitions, gaps and marks |
| [`eventfull_look`](crates/model/eventfull_look) | model | How items of a type are shown, as data: the line in a lane, the details, the class, the severity and the fields, without code of the module that made them |
| [`eventfull_marks_api`](crates/model/eventfull_marks_api) | model | The contract between a window and whoever answers it about a project: tracks, runs, clocks, user items, items of lanes and types, checked and within named limits |
| [`eventfull_matches`](crates/model/eventfull_matches) | model | Which items or stretches of a track match a filter: judged in pieces in any order, shared snapshots, verdict, count and next match of any range |
| [`eventfull_module_api`](crates/model/eventfull_module_api) | model | What a module of eventfull says about itself: its shape, the contracts it serves, its settings groups and needs, checked before use |
| [`eventfull_orientation`](crates/model/eventfull_orientation) | model | Orientations for eventfull: how a track's numbers say one, saved with the project, and any such convention turned into one unit quaternion |
| [`eventfull_picture`](crates/model/eventfull_picture) | model | Pictures for eventfull: pixel formats, YUV colour, checked planes and a video's frame index |
| [`eventfull_pipeline_api`](crates/model/eventfull_pipeline_api) | model | The contract of the pipeline modules of eventfull: tracks and settings in, tracks out, recorded or live, over a block feed |
| [`eventfull_reader_api`](crates/model/eventfull_reader_api) | model | The contract of the reader modules of eventfull: the bytes of a foreign file at the offsets a module asks for, tables, grids and recordings given back |
| [`eventfull_show_api`](crates/model/eventfull_show_api) | model | The contract for showing the items of a track in eventfull: a batch of items with their type in, a label, a colour, a row, a value and details for each out, and the summary of a group |
| [`eventfull_signal`](crates/model/eventfull_signal) | model | Digital signals for eventfull: levels, changes in batches, gaps, and the interface every reader of logic goes through, with wires picked and signals joined |
| [`eventfull_sound`](crates/model/eventfull_sound) | model | Sound for eventfull: interleaved sound buffers, their shape, audio stream info and the SoundRead contract |
| [`eventfull_source`](crates/model/eventfull_source) | model | A project as a window sees it, wherever it lies: one trait over whoever answers, the pages of an answer joined and checked, an app's own edits laid over the answers |
| [`eventfull_step_api`](crates/model/eventfull_step_api) | model | The contract of the step modules of eventfull: a table and settings in, tables, bands, marks and notes out, each output column with its relation to the input |
| [`eventfull_table_api`](crates/model/eventfull_table_api) | model | What the contracts of steps and readers of eventfull share: tables in blocks of typed cells, conditions, notes, settings drawn on an axis, errors, limits |
| [`eventfull_time`](crates/model/eventfull_time) | model | Clocks with exact rates and resolutions, ticks, spans, periods, clock maps, epochs and axis anchors for eventfull |
| [`eventfull_async`](crates/store/eventfull_async) | store | Runtime-neutral futures and streams over an eventfull store: wait for changes and for items without blocking a thread |
| [`eventfull_audio_record`](crates/store/eventfull_audio_record) | store | The audio input recorder: a capture stream's samples, block times and events onto a store run, as the device gave them, and read back |
| [`eventfull_bursts`](crates/store/eventfull_bursts) | store | The burst detector: bursts of a series (cracks, clicks, hits) as events with peak, energy, rise time and spectral centroid |
| [`eventfull_chart_inputs`](crates/store/eventfull_chart_inputs) | store | Tracks read as the numbers charts take: edge times, messages between partners with their answers, frames on a bus, each with its item |
| [`eventfull_dataset`](crates/store/eventfull_dataset) | store | Tables and grids that have no place in time: columns with units and roles, conditions, and the traits their rows and cells are read through |
| [`eventfull_dataset_blocks`](crates/store/eventfull_dataset_blocks) | store | Tables of eventfull_dataset as the steps and readers of eventfull send them, and back: columns, conditions and cells in blocks |
| [`eventfull_edges`](crates/store/eventfull_edges) | store | The edges producer: where a series crosses a level, or a bit changes, as events with their direction and the fraction of a tick |
| [`eventfull_feed_store`](crates/store/eventfull_feed_store) | store | Joins a block feed of eventfull to a store: sends the tracks of its runs, and writes what a feed brings into a run |
| [`eventfull_field`](crates/store/eventfull_field) | store | A numeric field of a track's items read by its path through their type's API bundle, and a filter on it |
| [`eventfull_filter`](crates/store/eventfull_filter) | store | The filter producer: the items of an events track whose field passes a filter, copied into an events track of a run of its own |
| [`eventfull_follow`](crates/store/eventfull_follow) | store | A series track's sealed samples followed for a producer: the input's facts, its samples at full scale, the run record |
| [`eventfull_histogram`](crates/store/eventfull_histogram) | store | The field histogram producer: the items of an events track counted per bin of a numeric field and per time window, written as a grid track of a run of its own |
| [`eventfull_locations`](crates/store/eventfull_locations) | store | Storage locations of an app's projects over several drives: markers, online state, free space, discovery, a finder by project id, crash-safe moves |
| [`eventfull_rate`](crates/store/eventfull_rate) | store | The rate producer: items of an events track counted per time window, written as a series track of a run of its own |
| [`eventfull_remote_store`](crates/store/eventfull_remote_store) | store | A project on another PC opened to read: the files of a ww_tape_remote folder as the files of a store |
| [`eventfull_selfperf`](crates/store/eventfull_selfperf) | store | eventfull's own frame times, store read times, memory and ingest rate recorded as ordinary tracks of a run |
| [`eventfull_series_op`](crates/store/eventfull_series_op) | store | The series operator: a new series track made from series tracks, the samples copied in their own type; first one channel of several |
| [`eventfull_signal_store`](crates/store/eventfull_signal_store) | store | Digital signals of an eventfull store: the channels of a series of bits read as level changes, its gaps, damage and live tail as they are |
| [`eventfull_spectrogram`](crates/store/eventfull_spectrogram) | store | The spectrogram producer: power spectra of a real or complex series as a grid track over frequency |
| [`eventfull_spread`](crates/store/eventfull_spread) | store | The spread of a whole track: its fields, samples or cells counted into bins, with least, middle, 95 %, most and mean, in bounded pieces on a thread of its own |
| [`eventfull_store`](crates/store/eventfull_store) | store | eventfull runs on disk: folders of ww_tape piece chains, written, read back and recovered |
| [`eventfull_dataset_view`](crates/view/eventfull_dataset_view) | view | What a table or a grid without time looks like, without egui: plots of any column against any other, maps and cuts, families, limits |
| [`eventfull_export`](crates/view/eventfull_export) | view | Comment threads of an eventfull project written as Markdown, CSV and JSON, and time-only threads read from CSV |
| [`eventfull_home`](crates/view/eventfull_home) | view | An open project answering a window: the marks' asks as pages of one version with stamps, the source of a window in the same program |
| [`eventfull_query`](crates/view/eventfull_query) | view | Typed questions over an eventfull project or a single tape, with serialisable answers: what it holds, how it was made, what is stale and why |
| [`eventfull_query_mcp`](crates/view/eventfull_query_mcp) | view | eventfull_query's questions as MCP tools over any byte stream, for agents |
| [`eventfull_signal_view`](crates/view/eventfull_signal_view) | view | Digital signals as lanes, without egui: logic levels, buses with their values, scopes folded into a strip, jumps between changes |
| [`eventfull_view`](crates/view/eventfull_view) | view | The view model of eventfull without egui: view state, a shared view context, the saved layout, rows, commands and edit intents |
| [`eventfull_audio_alsa`](crates/media/eventfull_audio_alsa) | media | ALSA hw: capture behind eventfull's audio input contract: the card's own formats only, xruns as gaps, the device reservation; shared capture through the desktop's sound server (Linux) |
| [`eventfull_audio_out`](crates/media/eventfull_audio_out) | media | Sound out for eventfull's player through cpal: the device's play position as the player's clock, its rate and channels, a lost device |
| [`eventfull_audio_wasapi`](crates/media/eventfull_audio_wasapi) | media | WASAPI capture behind eventfull's audio input contract, exclusive and shared: probes format by format, device state, an MMCSS capture thread (Windows) |
| [`eventfull_camera_v4l2`](crates/media/eventfull_camera_v4l2) | media | Video4Linux capture behind eventfull's camera input contract: cameras listed without opening one, every answer of a driver checked, frames as sent with the driver's time (Linux) |
| [`eventfull_ffmpeg`](crates/media/eventfull_ffmpeg) | media | FFmpeg for eventfull's media contracts: read by range, hardware decode, one read into encoders and files (native) |
| [`eventfull_image`](crates/media/eventfull_image) | media | Still pictures for eventfull: PNG and JPEG decoded to pictures, a still or a folder of stills as a VideoRead, JPEG encoding |
| [`eventfull_packets`](crates/media/eventfull_packets) | media | Media packets on tape: the packet track, its writer, its reader, its keyframe index and its frame index |
| [`eventfull_packets_ffmpeg`](crates/media/eventfull_packets_ffmpeg) | media | FFmpeg over the packet track: a pump's and an encoder's packets onto it, and its mapped file as FFmpeg's packet source |
| [`eventfull_player`](crates/media/eventfull_player) | media | A media player for eventfull: decode ahead on threads, the sound device as the clock, seek, scrub, J/K/L speeds, reverse |
| [`eventfull_pulse`](crates/media/eventfull_pulse) | media | A small client of PulseAudio's native protocol, which PipeWire serves too: sources listed, one recorded shared, every length from the server bounded |
| [`eventfull_symphonia`](crates/media/eventfull_symphonia) | media | Sound files in pure Rust for eventfull: WAV and FLAC through symphonia as a SoundRead, any SoundRead resampled to a player's shape |
| [`eventfull_sysfs`](crates/media/eventfull_sysfs) | media | What sysfs tells of a device, read with bounds for eventfull's Linux capture backends: its USB identity and the kernel module driving it |
| [`eventfull_v4l2_sys`](crates/media/eventfull_v4l2_sys) | media | The unsafe part of eventfull's Video4Linux backend: the driver's calls over plain bytes, and its frame buffers mapped and lent one at a time (Linux) |
| [`eventfull_call_client`](crates/modules/eventfull_call_client) | modules | Modules of eventfull that are programs of their own, called from a menu: one long call with its reports and its cancel |
| [`eventfull_call_host`](crates/modules/eventfull_call_host) | modules | The app's side of a call of a module of eventfull from a menu: what may be called, what the person is asked, one call sent once, the answer cleaned |
| [`eventfull_call_module`](crates/modules/eventfull_call_module) | modules | The author's kit for the calls of a module of eventfull from a menu: each call as one async function that takes what was clicked |
| [`eventfull_call_program`](crates/modules/eventfull_call_program) | modules | The main of a module of eventfull that is called from a menu and is a program of its own: serves its calls to an app, and writes its shape file |
| [`eventfull_chart_client`](crates/modules/eventfull_chart_client) | modules | Chart modules of eventfull that are programs of their own, called by an app as those built in |
| [`eventfull_chart_draw`](crates/modules/eventfull_chart_draw) | modules | The marks that a module of eventfull puts on scales, as a chart of ve_chart: a chart of its own, or layers over one of the app |
| [`eventfull_chart_host`](crates/modules/eventfull_chart_host) | modules | The app's side of charts from modules of eventfull: drawn and checked beside the pointer's thread, the last good picture kept, clicks asked for their right |
| [`eventfull_chart_module`](crates/modules/eventfull_chart_module) | modules | The author's kit for chart modules of eventfull: a chart as one async function that takes rows and gives marks on scales |
| [`eventfull_chart_program`](crates/modules/eventfull_chart_program) | modules | The main of a chart module of eventfull that is a program of its own: serves it to an app, and writes its shape file |
| [`eventfull_export_arrow`](crates/modules/eventfull_export_arrow) | modules | Arrow files for the exports of eventfull: samples as they were recorded and events with typed columns, runs and gaps told |
| [`eventfull_export_can`](crates/modules/eventfull_export_can) | modules | CAN logs for the exports of eventfull: frames of one or more buses as candump, ASC and pcapng |
| [`eventfull_export_client`](crates/modules/eventfull_export_client) | modules | Export modules of eventfull that are programs of their own, called by an app as those built in: started, each call with a limit, ended |
| [`eventfull_export_host`](crates/modules/eventfull_export_host) | modules | The app's side of an export of eventfull: tracks read in blocks, the module that writes them, its answers checked, files that are whole or not there, progress, preview |
| [`eventfull_export_iq`](crates/modules/eventfull_export_iq) | modules | Raw IQ for the exports of eventfull: samples as they were recorded, one after the other, with a SigMF description beside them |
| [`eventfull_export_json`](crates/modules/eventfull_export_json) | modules | JSON for the exports of eventfull: a table as one object with its facts and columns, written in pieces |
| [`eventfull_export_mf4`](crates/modules/eventfull_export_mf4) | modules | ASAM MDF 4 for the exports of eventfull: tables, samples and CAN frames in one measurement file, typed, with units and times |
| [`eventfull_export_module`](crates/modules/eventfull_export_module) | modules | The author's kit for export modules of eventfull: a format and its writer as two plain traits, output files to write and seek in, shared settings, exact numbers as text |
| [`eventfull_export_npy`](crates/modules/eventfull_export_npy) | modules | NumPy arrays for the exports of eventfull: samples as an .npz archive in the type they were recorded in, a table as an array a column |
| [`eventfull_export_picture`](crates/modules/eventfull_export_picture) | modules | A view of eventfull as a PNG or SVG picture, with where it is from |
| [`eventfull_export_program`](crates/modules/eventfull_export_program) | modules | The main of an export module of eventfull that is a program of its own: serves its formats to an app, and writes its shape file |
| [`eventfull_export_sound`](crates/modules/eventfull_export_sound) | modules | WAV and FLAC for the exports of eventfull: samples as they were recorded, with date and tags |
| [`eventfull_export_text`](crates/modules/eventfull_export_text) | modules | CSV and tab-separated text for the exports of eventfull: a table as lines of cells, its facts above them |
| [`eventfull_export_vcd`](crates/modules/eventfull_export_vcd) | modules | A value change dump for the exports of eventfull: the levels of digital signals for waveform viewers |
| [`eventfull_export_video`](crates/modules/eventfull_export_video) | modules | Frames and sound as an MP4 film that plays anywhere, written as it grows, and single frames read back from it |
| [`eventfull_export_xlsx`](crates/modules/eventfull_export_xlsx) | modules | XLSX for the exports of eventfull: a table as a sheet of numbers, its facts on a sheet of their own, streamed |
| [`eventfull_module`](crates/modules/eventfull_module) | modules | The author's kit for modules of eventfull: a program that serves a contract on its input and output, and writes its shape file |
| [`eventfull_module_client`](crates/modules/eventfull_module_client) | modules | A module of eventfull that is a program of its own, called by an app as one built in: started, each call with a limit, ended; for any contract |
| [`eventfull_module_host`](crates/modules/eventfull_module_host) | modules | The host of modules of eventfull: finds them, starts only what the person allowed, confines and ends them, merges their settings |
| [`eventfull_module_kit`](crates/modules/eventfull_module_kit) | modules | What the authors' kits of eventfull's contracts share: a module's description, settings groups, running jobs, work written as one async function, types that are items |
| [`eventfull_pipeline`](crates/modules/eventfull_pipeline) | modules | The author's kit for pipeline modules of eventfull: items and samples of several tracks in order of time in, items and samples out, the same code in an app and as a program |
| [`eventfull_pipeline_client`](crates/modules/eventfull_pipeline_client) | modules | A pipeline module of eventfull that is a program of its own, called by an app as one built in |
| [`eventfull_pipeline_host`](crates/modules/eventfull_pipeline_host) | modules | The app's side of a pipeline: runs a job on a thread, in short turns on the app's own, or in a program over the feed, from the runs of a store into another |
| [`eventfull_pipeline_program`](crates/modules/eventfull_pipeline_program) | modules | The main of a pipeline module of eventfull that is a program of its own: serves it to an app, runs its one job over the feed, and writes its shape file |
| [`eventfull_reader_module`](crates/modules/eventfull_reader_module) | modules | The author's kit for reader modules of eventfull: a reader as one async function that asks for bytes, says what the file holds, gives rows and writes recordings |
| [`eventfull_step_module`](crates/modules/eventfull_step_module) | modules | The author's kit for step modules of eventfull: a step as one async function that takes rows, gives rows and says how far it is |
| [`eventfull_table_client`](crates/modules/eventfull_table_client) | modules | Step and reader modules of eventfull that are programs of their own, called by an app as those built in |
| [`eventfull_table_host`](crates/modules/eventfull_table_host) | modules | The app's side of steps and readers of eventfull: rows or bytes carried to a module, every answer checked, results bounded, progress and stop |
| [`eventfull_table_program`](crates/modules/eventfull_table_program) | modules | The main of a step or reader module of eventfull that is a program of its own: serves it to an app, and writes its shape file |
| [`eventfull_gpu`](crates/ui/eventfull_gpu) | ui | The timeline's lane bodies drawn on the GPU: a surface provider on ve_gpu's wgpu batch |
| [`eventfull_locations_ui`](crates/ui/eventfull_locations_ui) | ui | The storage locations widget of eventfull: drives online or why not, free space, projects per location, moves with progress and cancel |
| [`eventfull_table`](crates/ui/eventfull_table) | ui | The instance table of eventfull: an events track's rows and their fields, shown by egui_tabular and linked to the timeline |
| [`eventfull_timeline`](crates/ui/eventfull_timeline) | ui | egui painters of the eventfull timeline: ruler, event and series rows, and the theme |
| [`eventfull_call_testkit`](crates/fixtures/eventfull_call_testkit) | fixtures | What modules of eventfull that are called from a menu are tested with: every refusal, one call run whole and stopped at every wait |
| [`eventfull_call_trial`](crates/fixtures/eventfull_call_trial) | fixtures | Tests only: modules of eventfull that are called from a menu, an honest one and one that breaks the contract, and the body of the fuzz target for their answers |
| [`eventfull_chart_module_trial`](crates/fixtures/eventfull_chart_module_trial) | fixtures | Tests only: chart modules of eventfull, honest ones and ones that break the contract, in the app and as programs of their own |
| [`eventfull_chart_testkit`](crates/fixtures/eventfull_chart_testkit) | fixtures | What chart modules of eventfull are tested with: made tables of every kind cut in every way, charts of the app to draw over, runs stopped at every call |
| [`eventfull_chart_trial`](crates/fixtures/eventfull_chart_trial) | fixtures | Tests only: charts written by hand in the chart contract, hostile ones, and the body of its fuzz target |
| [`eventfull_datagen`](crates/fixtures/eventfull_datagen) | fixtures | Seeded synthetic event workloads (bursty traffic, jittered and exact periods, sparse events, spans) for tests, demos and benches |
| [`eventfull_example_call`](crates/fixtures/eventfull_example_call) | fixtures | The example call of the guide to modules: the length of a selection, from a menu entry |
| [`eventfull_example_chart`](crates/fixtures/eventfull_example_chart) | fixtures | The example chart of the guide to modules: a protocol ladder, in the app and as a program |
| [`eventfull_example_pipeline`](crates/fixtures/eventfull_example_pipeline) | fixtures | The example pipelines of the guide to modules: pulses joined into bursts, and the level of IQ, in the app and as a program |
| [`eventfull_example_reader`](crates/fixtures/eventfull_example_reader) | fixtures | The example reader of the guide to modules: temperature logs in a made format, in the app and as a program |
| [`eventfull_example_step`](crates/fixtures/eventfull_example_step) | fixtures | The example step of the guide to modules: a running mean over rows, in the app and as a program |
| [`eventfull_export_testkit`](crates/fixtures/eventfull_export_testkit) | fixtures | What the export formats of eventfull are tested with: the check of the contract, tracks of every shape, golden files |
| [`eventfull_export_trial`](crates/fixtures/eventfull_export_trial) | fixtures | Tests only: export modules as programs of their own, an honest one and one that never answers, started as an app does |
| [`eventfull_film_trial`](crates/fixtures/eventfull_film_trial) | fixtures | Tests only: damaged and cut films, and the body of their fuzz target |
| [`eventfull_headless`](crates/fixtures/eventfull_headless) | fixtures | egui_kittest harnesses that render on a CPU rasteriser, so a picture is the same on every PC |
| [`eventfull_module_trial`](crates/fixtures/eventfull_module_trial) | fixtures | Tests only: the trial module, one that misbehaves on request, and the client that calls them |
| [`eventfull_module_trial_api`](crates/fixtures/eventfull_module_trial_api) | fixtures | Tests only: a small contract for the kit and the host of modules |
| [`eventfull_pipeline_testkit`](crates/fixtures/eventfull_pipeline_testkit) | fixtures | What pipeline modules of eventfull are tested with: made tracks, and the same job run in the app, in short turns and as a program, compared bit for bit |
| [`eventfull_pipeline_trial`](crates/fixtures/eventfull_pipeline_trial) | fixtures | Tests only: a pipeline of eventfull that writes down what it sees and misbehaves on demand, in the app and as a program |
| [`eventfull_program_testkit`](crates/fixtures/eventfull_program_testkit) | fixtures | Tests only: a module of eventfull that is a program, installed, allowed and started as an app does, and the checks of such a program for any contract |
| [`eventfull_sample_decoders`](crates/fixtures/eventfull_sample_decoders) | fixtures | Decoders of eventfull_samples' tracks for eventfull_view: CAN frames as labels, colour categories and packets; generated video as a frame source |
| [`eventfull_samples`](crates/fixtures/eventfull_samples) | fixtures | Seeded sample runs of eventfull written to a store in a scratch folder, for the gallery, tests and benches |
| [`eventfull_signal_testkit`](crates/fixtures/eventfull_signal_testkit) | fixtures | What signals of eventfull are tested with: a naive model of a signal, the promises of SignalRead as tests, a comparison of every answer over random signals |
| [`eventfull_source_testkit`](crates/fixtures/eventfull_source_testkit) | fixtures | Tests only: what every source of a window promises, as tests over a made-up project |
| [`eventfull_store_consumer`](crates/fixtures/eventfull_store_consumer) | fixtures | Tests only: what an application does with a store, compiled and documented at the compiler's default depth of proofs |
| [`eventfull_store_ops`](crates/fixtures/eventfull_store_ops) | fixtures | Tests only: operations on a store as data, a naive model of what they leave, and a check of a memory store and a file store against it |
| [`eventfull_table_testkit`](crates/fixtures/eventfull_table_testkit) | fixtures | What step and reader modules of eventfull are tested with: made curves cut in every way, files cut short and damaged, runs stopped at every call |
| [`eventfull_table_trial`](crates/fixtures/eventfull_table_trial) | fixtures | Tests only: step and reader modules of eventfull, honest ones and ones that break the contract, in the app and as programs of their own |
| [`eventfull_takes_trial`](crates/fixtures/eventfull_takes_trial) | fixtures | Tests only: a reader of recordings of eventfull, which builds for the web too |
| [`eventfull_testalloc`](crates/fixtures/eventfull_testalloc) | fixtures | Tests only: a counting global allocator over the system's, per thread, so a test sees only its own allocations |
| [`eventfull_testfork`](crates/fixtures/eventfull_testfork) | fixtures | Tests only, the unsafe calls of tests: a child forked and held with the parent's descriptors, a limit on the size of files (unix), a handle inherited unnamed (Windows) |
| [`eventfull_audio_check`](crates/apps/eventfull_audio_check) | apps | Checks of an audio input backend over its contract: endpoints, probes and state as text, a recording to WAV or a store run bit for bit with a report |
| [`eventfull_audio_check_args`](crates/apps/eventfull_audio_check_args) | apps | The command line of eventfull-audio-check: backend, endpoint, the format asked of a recording, its period |
| [`eventfull_audio_check_cli`](crates/apps/eventfull_audio_check_cli) | apps | eventfull-audio-check: an audio input backend's endpoints, probes, state and recordings bit for bit, from the command line |
| [`eventfull_benchmarks`](crates/apps/eventfull_benchmarks) | apps | Benchmarks of event time representations, chunk codecs and lane rendering on generated and real workloads |
| [`eventfull_book_shots`](crates/apps/eventfull_book_shots) | apps | The ww_tape book's data figures: eventfull views rendered headless from the ww_tape examples' tapes |
| [`eventfull_camera_check`](crates/apps/eventfull_camera_check) | apps | Checks of a camera input backend over its contract: cameras, formats and controls as text, and a stream's rate, jitter, delay and lost frames measured without keeping a picture |
| [`eventfull_camera_check_args`](crates/apps/eventfull_camera_check_args) | apps | The command line of eventfull-camera-check: backend, camera, the leave to open it, the format asked, a control's setting |
| [`eventfull_camera_check_cli`](crates/apps/eventfull_camera_check_cli) | apps | eventfull-camera-check: a camera input backend's cameras, formats and controls, and a stream measured, from the command line |
| [`eventfull_coverage`](crates/apps/eventfull_coverage) | apps | The line coverage of an lcov file per workspace crate, as a Markdown table for `just coverage` and CI |
| [`eventfull_evolution`](crates/apps/eventfull_evolution) | apps | The wire_weaver evolution check of eventfull's saved data, and the save of its snapshots at a release |
| [`eventfull_gallery`](crates/apps/eventfull_gallery) | apps | The gallery's frame: eventfull's UI elements live, a page each under global switches, in eventfull-scenarios' window |
| [`eventfull_project_args`](crates/apps/eventfull_project_args) | apps | The command-line arguments of ef and the questions they ask |
| [`eventfull_project_cli`](crates/apps/eventfull_project_cli) | apps | ef: what a project file or tape holds, why a result is stale, and an MCP server for agents |
| [`eventfull_scenario`](crates/apps/eventfull_scenario) | apps | The frame of eventfull's scenarios: the Scenario trait, its steps, a headless and a threaded runner, the report tables |
| [`eventfull_scenarios`](crates/apps/eventfull_scenarios) | apps | eventfull's scenarios: project layers with undo, crash recovery and more, each a story in timed steps |
| [`eventfull_scenarios_app`](crates/apps/eventfull_scenarios_app) | apps | eventfull-scenarios: eventfull's scenarios and UI elements in a window; eventfull-scenarios-run runs them headless |
| [`eventfull_scenarios_args`](crates/apps/eventfull_scenarios_args) | apps | The command-line arguments eventfull-scenarios and eventfull-scenarios-run share: scenario names, size, seed, scratch |
| [`eventfull_scenarios_run`](crates/apps/eventfull_scenarios_run) | apps | eventfull-scenarios-run: eventfull's scenarios headless, timed, printed as tables and written as a JSON report |
| [`eventfull_scenarios_ui`](crates/apps/eventfull_scenarios_ui) | apps | The window of eventfull's scenarios: a gallery page that runs a scenario step by step over the timeline widget |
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

The bundled fonts in `crates/ui/eventfull_timeline/fonts/` are under the SIL Open Font License 1.1.
