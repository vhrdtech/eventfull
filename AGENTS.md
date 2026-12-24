# Working on eventfull

Guidance for AI agents and contributors. Read this before changing code.

eventfull is an in-memory event database for timestamped data streams (`eventfull_core`). An egui timeline widget
renders them (`eventfull_timeline`).

It was split out of [IOWeaver](https://github.com/vhrdtech/io_weaver) on 7 Oct 2026 (history kept) because a second
app, RockFace, needed the same storage and timeline. Both apps depend on this repo by git; see *Consumers*.

## FEATURES.md is the source of truth

[FEATURES.md](FEATURES.md) lists every feature with its status, every known bug, and what is planned, with
stable IDs per area (`CORE-1`, `TL-1`, ...).

- **Read the relevant area before starting.** A "new" bug or idea is often already recorded.
- **Name IDs with a short slug when talking to the user** (answers, plans, summaries, tables), never a bare `CORE-3`: write `CORE-3 channel-sink` instead. The slug is 2-4 kebab-case words from the item's title; commit messages, CHANGELOG and code `TODO`s keep the bare ID.
- **Update it in the same commit** as the code: mark items ✅/🚧/🐛 with a pointer to the code. Add bugs you find but don't fix (next free ID of the area), move obsolete items to *Dropped and superseded*, never renumber or reuse IDs.
- Don't track status anywhere else (README checklists, TODO files, Notion). Code `TODO`s that matter reference an ID: `// TODO(CORE-3): ...`.

## CHANGELOG.md records every change

[CHANGELOG.md](CHANGELOG.md) is the history, FEATURES.md the current state; keep both.

- Every change a consumer would notice gets an entry under `## [Unreleased]` in the same commit: `### Added`, `### Changed`, `### Fixed`, `### Removed`. Short, with the feature ID in parentheses.
- Also record: breaking API changes (what IOWeaver/RockFace callers must update), changes to types crossing the egui boundary (`eventfull_timeline`), and dependency bumps that matter (egui).
- Pure refactors and typo fixes don't need an entry.
- A commit that bumps the version (see *Versions*) moves the `[Unreleased]` entries under a new `## [x.y.z] - YYYY-MM-DD` heading and leaves `[Unreleased]` empty, so every version has its own section.
- "What's new" or "what changed since X" is answered from CHANGELOG.md, newest sections first, FEATURES.md for status.

## Layout

Cargo workspace (`crates/*`), edition 2024, one shared version.

- `crates/eventfull_core/` — the contract, wire_weaver types only (CORE-63):
  - `ids.rs` (track identity, run and item ids), `run.rs` (run record, `RunDescribe`, store notes), `media.rs`, `hints.rs` (a producer's hints for a track's lane, its colour family among them).
  - `Project` trait in `lib.rs`, one call per change; `entry.rs` (`Entry`, `Call`), `project.rs` (refusals), `model.rs` (each call's effect and inverse), `layers/` (a track's layers; `put_order.rs` its puts in order), `user.rs` (user items, actors), `wire.rs` (the wire versions a definition reads).
  - Time types are `eventfull_time`'s own; type refs, typed items, dimensions and track kinds are ww_tape's, both re-exported.
  - No I/O. Saved data on wire `w4.0` (*Saved formats*); `own_snapshot!()` embeds the saved snapshot's bundle and its ApiHash.
- `crates/eventfull_time/` — the time types (CORE-62): `clock.rs`, `tick.rs`, `period.rs`, `map/` (clock maps, composition, inverse), `epoch.rs` (epoch chains, wide ticks), `axis.rs` (view anchor, f64 affines).
  - no_std with alloc on exact_units; keep it building for `wasm32-unknown-unknown`. Exact or refused: every rounding is named.
  - Feature `shrink_wrap` derives the wire forms on the types themselves (validate hooks keep the constructors' rules).
    It adds `ClockDef` and `ClockMapDef` for `Clock` and `ClockMap` (`wire.rs`): one time model, no copies. Wire `w1.0`.
- `crates/eventfull_picture/`, `crates/eventfull_sound/` — the decoders' contracts (TL-101), no_std, pure Rust, wasm32: `picture.rs` (`Picture`, formats, colour), `index.rs` (`FrameRef`, `FrameIndex`: `FixedRate`, `FrameList`), `read.rs` (`VideoRead`); `sound.rs` (`Sound`), `read.rs` (`SoundRead`). `crates/eventfull_image/`: stills, pure Rust, wasm32 (TL-108): `decode_picture`, `Stills` (a file or folder as a `VideoRead`), `shape.rs`, `encode_jpeg`; `image` with `png` and `jpeg` only. `crates/eventfull_symphonia/`: sound files, pure Rust, wasm32 (TL-222): `file/` (`SoundFile`: WAV and FLAC through symphonia, `FileSpan`), `reshape/` (`Reshape`: any `SoundRead` at any shape, rubato's sinc resampler). Ticks are 1 ns of the source's media clock. `crates/eventfull_ffmpeg/` implements both over FFmpeg (TL-102), the one native media crate: `source.rs` (open, media clock, seek, `probe`), `feed.rs` (`MediaSource`: a file, a pipe or fed segments), `video/` (`VideoReader`), `sound/` (`SoundReader`, resampling), `hw.rs` (VA-API, CUDA), `share.rs` (a frame shared by reference), `params.rs` (`StreamParams`), `params_in.rs` (them back into FFmpeg's), `held.rs` (`PacketBytes`: a packet's bytes in place), `parse.rs` (FFmpeg's parsers), `source.rs`'s byte rewind and `packet_mux.rs`'s codec tags: its only `unsafe`; `packet_source.rs` (`PacketSource`: a caller's packets, TL-121), `memory.rs` (`MemoryPackets`), `nal.rs` (IDR pictures), `filter.rs` (`FilterGraph`, `SoundGraph`), `pump/` (`Pump`, ranges, the sink traits, `Cadence`: frames at a rate, `packets.rs`: frame types, parameter changes, `from.rs`: a read from a keyframe), `sinks/` (remux, encoders, mux, sound edit, JPEG, raw video and sound, `Threaded`, `PacketMux`: a file from packets; TL-105, TL-111, TL-113, TL-123), `index.rs` (`FrameScan`: the frame index by a packet scan, growing with the file; TL-109), `synth.rs` (feature `synth`). No `ffmpeg-next` type in its API. `crates/eventfull_player/` plays them (TL-104), pure Rust, threads, no runtime: `player.rs` (the clock, seek, scrub, speeds, `drive`), `readers.rs` (picture, sound and thumbnail threads), `audio.rs` (`AudioOut`, `SoundFeed`), `frames.rs` (`FrameSource`), `fake.rs` (feature `fakes`). `crates/eventfull_audio_out/`: `CpalOut`, the player's sound device on cpal (TL-106): `device.rs` (the stream on its own thread, faults), `position.rs` (the smoothed play position, the stall watch). `crates/eventfull_audio_in/`: the audio input contract (AUD-1): `format.rs`, `endpoint.rs` (probes, state), `stream.rs` (blocks, events), `source.rs` (the traits), `ring.rs`, `continuity.rs`, `recorded.rs` (what a recording keeps: `Source`, `BlockMark`), `meter.rs` (a stream's levels, counters and clock as read; AUD-8), `metering.rs` (them shared with readers), `listen.rs` and `serve/` (listening, and a recording that joins it; AUD-15), `take.rs` (a recording so far: number, size, marks), `watch.rs` (changes the system tells, settled into a probe), `clock_fit.rs` (the device rate fitted), `fake.rs` (feature `fakes`). `crates/eventfull_audio_record/`: a capture stream onto a store run and back (AUD-5): `record.rs` (`Recorder`), `layout.rs` (the run's tracks and clock), `form.rs` (samples as stored), `size.rs` (bytes stored), `read.rs` (`Recording`). `crates/eventfull_audio_wasapi/`: WASAPI exclusive capture (AUD-2), Windows only: pure parts at the top (`candidates.rs` the formats asked, `codes.rs`, `fx.rs` the FX keys), `win/` the COM and registry calls (`clock.rs` the performance counter, `device.rs`, `probe.rs`, `state.rs`, `fx.rs`, `volume.rs`, `watch.rs` the endpoint and session notifications, `capture.rs`: the MMCSS thread). `crates/eventfull_audio_alsa/`: ALSA `hw:` capture (AUD-10), Linux only: pure parts at the top (`id.rs` the device ids, `procfs.rs` and `sysfs.rs` the cards, their devices, users and USB ids as the kernel lists them, `uevent.rs`), `linux/` the libasound and D-Bus calls (`card.rs`, `formats.rs` the formats carried and left out, `probe.rs`, `state.rs`, `mixer.rs` gain and mute, `reserve.rs` the device reservation, `watch.rs` uevents, control events, outputs, `capture.rs`: the mmap thread). `crates/eventfull_audio_check/`: checks over that contract for any backend: `choose.rs`, `record.rs` (`record` to WAV, `record_run` and `replay` over a run, `Report`), `clock.rs` (the device rate fitted), `live.rs`, `follow.rs`, `wav.rs`, `stats.rs` (hash, peaks, padding), `show.rs`; its clap types in `eventfull_audio_check_args`, the binary `eventfull-audio-check` in `eventfull_audio_check_cli`. `crates/eventfull_packets/`: the packet track over the store and FFmpeg (TL-124): `defs.rs`, `write.rs` (`PacketWriter`, `PacketTape`, `EncodedTape`), `read.rs` (`TrackFile`: a stream file mapped), `keys.rs`, `source.rs` (`TapePackets`: a `PacketSource`, no copy), `recover.rs`, `place.rs` (the frame index's placement, the keys' probes), `replay.rs`, `frames.rs` (`TapeFrames`: the frame index on demand; TL-125), `synth.rs` (feature `synth`).
- `crates/eventfull_store/` — runs in one project file (CORE-19, CORE-121):
  - `project/` (`ProjectFile`: one `TapeMux`, entries, the model, undo and redo; `hook.rs` the host's veto; `run.rs` a run's tracks through the mux, `resume.rs` recovery and reopen, `memory.rs` memory projects, `run_file.rs`). `layout.rs` (stream files, piece files), `describe.rs` (the run's clocks, maps, tracks and typed items, taken by each chain as definitions and puts). `write.rs` (`RunWriter`: a run in a project, handles parked, close), `series.rs` (a series track's open chunk and summaries over its element's type).
  - `series_writer.rs` (`SeriesWriter`: the project file or a stream file), `read/mod.rs` (`ChainReader`, `RunReader`: pieces, chain check, chunk directory, items, samples, salvage). `read/series_summaries.rs`: zoomed-out series reads, decoded summary blocks kept; `read/series_columns.rs`: series columns for drawing; `read/numbers.rs`: samples of any element as numbers (AX-36); `read/events/mod.rs`: event reads on packed chunks.
  - `read/event_tree.rs`: item tree levels; `read/segments.rs`: segments for drawing; `read/chunk.rs`: a chunk parsed once, items decoded into columns. `read/directory.rs`: the chunk directory, leaf nodes, verdict cells.
  - `read/check.rs`: the one chunk check; `read/residency.rs`: per column, what is in RAM, on disk, unread or damaged; `read/refresh.rs`: a chain still being written followed in place, its dropped first pieces let go; `read/held.rs`: lists whose first items drop, `Held` and `Numbered`; `read/sealed.rs`: where each track's sealed data ends; `read/layout_report.rs`: what a file's bytes are used for.
  - `file_hold.rs` (bytes an open keeps, each place read once), `sources.rs` (piece files opened while read, a bounded set of open files; `MemoryChain`, a memory run's pieces), `chain.rs` (a stream file's chain of pieces and its definitions), `sink.rs` (piece files or memory tapes). `events.rs` (`EventsWriter`: an events track's chunks, to the project file or its own stream file), `live.rs` (open chunks, snapshots, chunk cache).
  - `store.rs` (an open project: runs, puts, subscriptions). `check/` (a project's state against its entries, CORE-207): `scan.rs` (every block, no index), `replay.rs`, `refuse.rs` (a rewrite refused for its state, CORE-210); its command is `eventfull-project` in `crates/eventfull_project_cli/`.
  - `notify.rs` (the change hub), `livelog.rs` (slow tracks' open items as records), `timeline.rs` (the timeline: layers merged on read, track states), `kept_timeline.rs` (its layers and settled tracks kept between questions), `timeline_series.rs` (a series track's layers merged), `through.rs` (a track read through a clock map). `merge.rs` (owners of ticks, the merge cursor), `parts.rs` (part streams, opened runs), `straighten.rs` (a run and its backfill runs as one ordered run).
  - `origin.rs` (origin tracks), `lineage.rs` (stale inputs, overlap join), `repeating.rs` (repeating sequences in a track's items), `verdicts.rs` (chunk verdicts, one table per project file), `head.rs` (a pruned track's head: its stream file without payloads), `threads.rs` (comment threads, anchors resolved). `references.rs` (referenced projects found at open), `contain.rs` (their copies in `refs/`: self-contain, transfer), `attach.rs` (attached files, references read on), `measure.rs` (`Measure`: a growing project's final byte ends, for a copier). Uses ww_tape's API, never its byte layouts.
- `crates/eventfull_query/` — questions over a project, a tape or an open store (QRY-1), no egui, no printing, wasm32: `source.rs` (opened to read only), `question.rs` (`Question`, `Answer`, `questions()`), a module per answer, `page.rs` (cursors), `range.rs` (times as typed), `names.rs` (short ids), `text.rs` (texts of a file cleaned). `crates/eventfull_query_mcp/`: them as MCP tools: `places.rs` (what may be asked), `reply.rs` (size, marks). `crates/eventfull_project_args/` and `crates/eventfull_project_cli/`: the command `eventfull-project`: `registry.rs`, `ask.rs`, `render/`, `check.rs`, `mcp.rs`.
- `crates/eventfull_export/` — comment threads as Markdown, CSV and JSON, and time-only threads from CSV (MRK-4); no egui. `crates/eventfull_export_base/`: the base of every export (CORE-222): `table.rs` (`Head`, `Source`), `value.rs`, `text.rs` (`Wording`: exact text), `loss.rs`, `job.rs` (beside, then renamed), `csv.rs`, `samples.rs`, `sample_format.rs` (`SampleFormat`); `crates/eventfull_export_xlsx/` writes XLSX over it, `crates/eventfull_export_{json,sound,parquet,npy,picture}/` hold the next formats (CORE-226 to CORE-229, TL-61); `crates/eventfull_export_testkit/` has their test tables, samples and golden files. `crates/eventfull_table/`: the instance table (AX-1): `EventTable` as egui_tabular's `TableModel` (`rows.rs`), cells (`cells.rs`), `EventTableView` linked through API-1.
- `crates/eventfull_async/` — futures and a stream over the store's `poll_*` methods, on any executor; no runtime (tokio only in tests). `crates/eventfull_locations/`: storage locations over drives (LOC): `marker.rs`, `locations.rs` (add, remove, forget, online, new projects), `discover.rs` (mount points, heal), `watch.rs`, `finder.rs`. `crates/eventfull_locations_ui/`: their widget (LOC-4): `model.rs` (what the app fills), `view.rs` (rail, projects, moves), `why.rs` (why a control is off), intents out. `crates/eventfull_module_api/` — what a module says about itself (MOD-1), no_std, wasm32, wire `w0.0`: `shape.rs`, `needs.rs`, `check.rs` (`Shape::read`: untrusted bytes), `limits.rs`, `contract.rs` (what differs per contract, never on the wire), `lib.rs` (`ModuleApi`).
- `crates/eventfull_view/` — the view model, no egui:
  - `state/`, `window.rs`, `context.rs` (API-1), `layout.rs` (API-2, wire `w5.0`), `colour.rs` (TL-161), `lanes.rs`, `no_data/` (the card where a lane has no data, TL-325), `reorder.rs` (lanes moved by hand, TL-18), `command.rs` (IX-12), `intent.rs` (edits into ops), `input.rs` (the host's wheel presets, IX-23), `jump.rs` (where a lane's jumps go, TL-27). `axis.rs` (the time axis: pieces, folds), `exact.rs` (exact time: grids, instants, the calendar), `spans.rs` (sorted stretches). `amount.rs` (sizes and sample rates, TL-324), `time_text/` (clock times; lengths of time in `time_text/length.rs`, TL-201): numbers go through exact_units' `Field`, a changing one with its `Held`.
  - `ruler/` (the ruler's layout: ladder, texts, the second clock's comb), `events/` (an event lane's layout: cells, store reads, merge rule, labels). `series/` (a series lane's layout: envelopes, lines, cuts, value ranges; `lane_digits.rs` how a lane writes its numbers; `wrap.rs` angles that wrap). `packets/` (packet rows with time down, groups, the inspector card; TL-99). `decode/` (decoders by item type, fallbacks by field name, text, hex; tooltips; packets; `media.rs` packet tracks' items, registered by default). `frames/` (video from the host, TL-38: `FrameSource` over `eventfull_picture`'s pictures, the picture lane, the frame view, its zoom). `icons/` (icon lanes, TL-162: sampling, `IconRenderer` and its defaults, drawn through `IconPainter`). `xy/` (paths in the plane; `beam/` a path's phosphor light, `tube.rs` the phosphors, `grid/`, `look.rs` all of it as saved; TL-150, TL-329, TL-355). `inspect/` (what the inspector shows, TL-328: `made_from/` how a track came to be, `time/` its clock, maps, layers and holes, `overview.rs` a track in short, `words.rs` what a track is in a few words, `type_tree/` an item type as a tree and as its bundle keeps it, `contents/` what a whole track holds as figures, TL-348).
- `crates/eventfull_dsp/` — FFT, windows, short-time power spectra (AX-16), no_std, libm, wasm32, the same bits everywhere. `crates/eventfull_spectrogram/` — the spectrogram producer (AX-17): `engine.rs` (frames over threads), `track.rs` (the grid over `frequency` in Hz), `producer.rs` (sealed chunks in, a grid track out). `crates/eventfull_follow/`: what producers over a series share: `SeriesInput`, `values.rs` (a channel at full scale 1, AX-36), `Follower` into a `Sink`, `record` (settings with their type, `COMMIT` from `build.rs`; CORE-216), `definitions.rs` (the bundles a run needs for the types it names, AX-41). `crates/eventfull_bursts/`: the burst detector (AX-21): `detector.rs` (no store), `producer.rs` (an events track of `Burst` items). `crates/eventfull_field/`: what producers over events share: `filter.rs` (a field's path and range), `field/` (the field read through the item type's bundle, a snapshot resolver), `units.rs` (a quantity's unit), `known.rs` (a type read by a known bundle of a compatible wire version). `crates/eventfull_rate/`: an events track's items per window as a series (AX-23): `counter.rs` (no store), `producer.rs`. `crates/eventfull_filter/`: an events track's items whose field passes, copied into a track of their type (AX-33). `crates/eventfull_series_op/`: a series track made from series, first one channel of several, samples in their own type (AX-35). `crates/eventfull_histogram/`: an events track's items per bin of a field and per window, as a grid (AX-34). `crates/eventfull_spread/`: a whole track counted into bins and quantiles (AX-37): `spread.rs` (one field's or lane's numbers), `counter.rs` (a bounded piece at a time; `fields.rs`, `samples.rs`, `cells.rs`), `columns.rs` and `detail.rs` (what is counted along time and along axes), `job.rs` (a thread that follows a live run). `crates/eventfull_datagen/` — seeded synthetic workloads (bursty, periodic, sparse, spans, CAN, video frames), libm and eventfull_time only. `crates/eventfull_samples/` writes them to a closed store run for the gallery, tests and benches, once each into a cache every process shares (`cache.rs`); `hosts.rs` two hosts' runs on mapped clocks. `crates/eventfull_sample_decoders/`: the samples' CAN decoders and generated video as a `FrameSource`, for tests, the gallery and benches.
- `crates/eventfull_selfperf/` — own performance as tracks of a run the app lends (TL-69): `lib.rs` (`SelfPerf::attach`, the grid fill, hitches), `tracks.rs`, `host.rs` (the host clock, the `Host` port: `SystemHost`, `ManualHost`), `memory.rs` (resident set). Off by default; warm frames allocate nothing.
- `crates/eventfull_store_ops/` — tests only: a store's operations as data, a naive model, `check` on a memory store and a file store (CORE-129); `seeds/` the fuzz corpus, replayed as a test. `fuzz/`: the cargo-fuzz target `store-ops` (`just fuzz-store-ops`; `just test` runs `just fuzz-smoke`), its own workspace on the nightly the justfile pins. `crates/eventfull_testfork/` — tests only (unix): `HeldChild`, a child forked and held at a chosen point holding the parent's descriptors. It forces the races a fork opens with `unsafe` (fork, pipe, `_exit`). `crates/eventfull_testalloc/`: tests only, the counting allocator of the test binaries.
- `crates/eventfull_book_shots/` — the ww_tape book's data figures (TL-79): `drive.rs` (example_drive's hour), `rf.rs` (example_rf's RF capture), `shots.rs`, `board.rs` (the timeline's painters), `render.rs` (PNG). `just book-shots` writes `shots/`; its tests fail when a committed shot differs from a fresh render. `crates/eventfull_headless/`: `cpu_harness`, egui_kittest on a CPU rasteriser.
- `crates/eventfull_benchmarks/` — benchmarks of time codecs and lane rendering (`cargo run --release -p eventfull_benchmarks -- run DATA_DIR`); a binary, not part of any consumer's build. The scenarios (SCN): `eventfull_scenario` the frame (trait, runner, worker, report tables; no egui), `eventfull_scenarios` one module each, `eventfull_scenarios_ui` their gallery page; binaries `eventfull-scenarios-run` (headless, no egui; `just scenarios-run`) and `eventfull-scenarios` (the window; `just scenarios`), arguments in `eventfull_scenarios_args`.
- `crates/eventfull_gallery/` — the window's frame and the UI elements' pages, opened by `eventfull-scenarios`:
  - `gallery.rs` (switches, the nested page list, the story over a page), `registry.rs` (`Page`, `PageEntry` with its `Story`, via inventory).
  - `pages/` (a module per element, a page per variant, each registered with its story: theme, view model, ruler (`ruler/pages.rs`), event lane, series lane; `panel.rs` what the element pages share; `media.rs` the Media page: a file played by `eventfull_player` on `eventfull_ffmpeg` and `CpalOut`, so the gallery needs FFmpeg's and ALSA's headers).
- `crates/eventfull_timeline/` — the egui painters and the widget over a store (`widget/`); lane bodies go to a `SurfaceProvider` (`surface.rs`):
  - `active.rs` (which of several timelines takes keys) and `kept.rs` (what its painters keep; TL-316), `wake.rs` (the window a thread wakes) and `widget/moved.rs` (a timeline taken to another window; TL-362), `input.rs` (the input map in egui, IX-23), `inspector/` (a track's inspector: windows, rail, sections, `contents/` the count and its figures; TL-345; `storage/` its Storage page, TL-349), `ruler/` (the time ruler's painter, both orientations), `events.rs`, `series.rs` and `packets.rs` (the lanes' texts; the packet card), `icons.rs` (icon lanes through egui's painter, TL-162), `xy.rs` (the XY view; `xy/` its grid painter and controls), `phosphor.rs` (the hook that draws a beam's light, TL-329), `frame.rs` (along and across to screen points), `overlay.rs` (the debug overlay), `cut.rs` (texts drawn shorter), `head/` (a lane's head: grid, icon, light, lines, scale; TL-312). In `widget/`: `head.rs` (what a head says), `fold.rs`, `overview.rs` (TL-313), `info_read.rs` and `info_card.rs` (a track's overview, in its info window and in the inspector; TL-328), `strip.rs` (TL-314, with `window/strip.rs`), `thing/` (the card over heads, groups, the cursor, markers and the project's ends; TL-55).
  - `theme/` (the new UI's colour tokens, sizes and fonts; the fonts and their OFL licences in `fonts/`).
- `crates/eventfull_gpu/` — lane bodies on the GPU, wgpu only (TL-95): `GpuLanes` on vhrd_egui's `ve_gpu::Batch`; `events.rs` (glyphs), `series.rs` (envelopes, traces, lines), `packets.rs` (packet rows, groups), `draw.rs`; `pictures/` (`GpuPictures`: YUV planes as textures, RGB in WGSL; the frame view and its widget `viewer.rs`, picture lanes; TL-38, TL-168); `beams/` (a phosphor beam's light in a float texture, TL-329). Generic GPU pieces go into ve_gpu.

Keep both crates free of app-specific code (IOWeaver protocol types, RockFace-specific UI). A protocol decoder belongs
in the app that knows the protocol and reaches lanes through hooks (an event lane's `look`), not in this repo.

## Consumers

- [IOWeaver](https://github.com/vhrdtech/io_weaver) — protocol analyzer, the original home of this code.
- RockFace — tracer and debugger for embedded firmware, on the same core.

Both take this repo as a `git` dependency (see each repo's `Cargo.toml` file). A change that breaks a consumer's build
is a breaking change: say so in the CHANGELOG and, if practical, open the matching fix there too.

## Saved formats

- The types of `eventfull_time`, `eventfull_core`, `eventfull_view`, `eventfull_audio_in` (a recording's source, blocks
  and events) and the producers' `Settings` (with `eventfull_field`'s `Filter`) are saved data (project and stream files,
  layouts), on a stable wire_weaver line: `[package.metadata.wire_weaver]` and each crate's `VERSION`.
- They change only by wire_weaver's evolution rules (`docs/evolution/rules.md`): fields appended with `#[default]`, variants
  appended, nothing renamed, retyped, reordered or removed without a new wire line. Bump the wire revision and mark
  what is new `#[since = "wL.N"]`. Never write a reader of an older shape: a file of another line is refused, not converted.
- Each track and typed item of `eventfull_core`'s types states `eventfull_core::VERSION` in its `TypeRef`'s `wire`; a reader refuses another line or a newer revision (`Refused::WireLine`).
- Before a saved type lands or changes, review each field for growth: could it become several (make it a list), need a parent, an id or an author (add an optional field), an enum need more variants, a number lack its unit. Adding at the end is additive; turning one into many is a new major line (eventfull's `w2.0` break: one anchor per user item had to become a list). Planned: converters that rewrite the previous line's files on open, and a wire_weaver scout that lists the fields that may need to grow when a new major line appears.
- `just lint` checks each change against `api_snapshots/` (`eventfull_evolution`) and keeps main's snapshots as they are.

## Commands

```sh
just test        # cargo nextest run (unit tests + the kittest suite), then cargo test --doc
just lint        # spl check (rustfmt and clippy among its lints), the evolution check of saved data; checks only, never edits
cargo fmt --all  # fixes formatting, max_width 140 (rustfmt.toml)
just scenarios   # the window: the scenarios and the UI elements' pages; `just scenarios-run` the scenarios headless, with a report
just coverage    # line coverage of the nextest suite (cargo-llvm-cov): lcov and a table per crate in target/coverage/
just snapshots   # refresh the kittest image snapshots after an intended visual change, then commit the PNG files
just install     # nothing put on PATH: a build check with the deploy profile
just deploy      # refuses on local changes, git pull --ff-only, build, test
```

Before declaring a change done: `just lint` and `just test` are green.

Build defaults: `split-debuginfo = "unpacked"` in `[profile.dev]` (test inherits it),
and `[profile.deploy]` (release plus incremental) for `install`/`deploy`.

CI: `.github/workflows/ci.yml` runs on pushes to main and `next` and on pull requests: one parallel job each for `just lint`,
`just test` and `just coverage` (Codecov upload, table in the job summary), the standard workflow of every repository. Arch Linux
container for FFmpeg 9, setup shared in `.github/actions/arch`. A new check goes into the recipe, not the workflow.

## Code conventions

- No `unwrap`/`expect` on data that can come from a caller (bytes from a track, user-supplied timestamps). Internal
  invariants (e.g. indices this crate itself produced) may assume they hold.
- `eventfull_core` has no UI dependency and no I/O; don't add either. `eventfull_timeline` depends on `egui` (in
  `[workspace.dependencies]` so IOWeaver/RockFace pin the same version) and vhrd_egui's `ve_theme` for its windows.
- Big data stays fast: lanes draw from `EventReads::segments` and series summaries, a bounded number of shapes
  regardless of track length. Don't reintroduce an O(track length) pass per frame.
- Native build steps allowed (spl `no-sys-crates`):
  - `cc` for blake3 through ww_tape (set `pure` so it compiles nothing) and for winit's android-activity and wayland-backend.
  - `pkg-config` (khronos-egl, wayland-sys, x11-dl: native windows and GL), `objc-sys` (winit on macOS), and `rayon-core` and `wasm-bindgen-shared` (a `links` key only, pure Rust). `ffmpeg-sys-next` in `eventfull_ffmpeg` only: the system FFmpeg, linked (no pure-Rust H.264 or HEVC decoder exists), bindings by `bindgen` through `clang-sys`; a build needs clang and FFmpeg's development files. `alsa-sys` on Linux: the system's libasound, never bundled; in `eventfull_audio_out` through cpal for playback (ALSA, PipeWire through its plugin), in `eventfull_audio_alsa` through the alsa crate for `hw:` capture; a build needs ALSA's development files.

## Tests

- Pure logic: unit tests beside the code and integration tests in each crate's `tests/it/`.
- UI: headless egui_kittest tests in `crates/eventfull_timeline/tests/ui/` (ruler, theme, widget) and `crates/eventfull_gpu/tests/it/`
  (lane bodies with their texts). They lay a lane out with `eventfull_view` over `eventfull_samples` runs and paint it.
- Painters and the GPU batch leave no shapes in the AccessKit tree: assert on the layouts and on pixels read back.
- Image snapshots (`tests/snapshots/`) render on a CPU rasteriser on every PC (`eventfull_headless::cpu_harness`, `gpu_harness`).
- The CPU rasteriser is llvmpipe, which `.config/nextest.toml` lists for these tests, else lavapipe; never the GPU, whose rounding differs.
- A bug fix starts with a failing test when the bug can be reproduced in one. Known bugs are `#[ignore = "ID: ..."]` tests; run them with `--run-ignored only`.

## Commits

Conventional Commits with a scope: `feat(core): ...`, `fix(timeline): ...`, `build: ...`, scopes `core`,
`time`, `timeline`, `gpu`, `view`, `build`. Short imperative summary, blank line, body with what and why; reference feature IDs
(`feat(core): channel-based TrackSink for non-blocking submission (CORE-3)`).

## Versions

- Session commits add CHANGELOG entries under `[Unreleased]` without bumping; a change of saved data bumps its wire version only. Docs and refactors never bump.
- A release is one `release: x.y.z` commit and its tag: the bump, `[Unreleased]` as its section, `just release-files`'s
  snapshots (`perch release` does all three). Minor for Added/Changed/Removed, else patch; major only on the owner's say.
