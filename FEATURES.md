# eventfull features and roadmap

This file is the single source of truth for what eventfull does, what is broken and what is planned, for humans
and AI agents alike. [CHANGELOG.md](CHANGELOG.md) records what changed and when; this file records the current
state.

Split out of [IOWeaver](https://github.com/vhrdtech/io_weaver) on 7 Oct 2026, with git history
(`crates/eventfull_core`, `crates/eventfull_timeline`). This repo already existed (Aug 2024 - Apr 2025, as a
standalone prototype) before IOWeaver absorbed it by squashed `git subtree add`; that older history has been
grafted back on as real ancestry (`git replace --graft` + `git filter-repo`), so `git log` now traces continuously
from the original prototype through the IOWeaver years to today. Status below was set by reading the code at the
split commit, not by re-auditing every function; treat items without a bug marker as "believed working, used daily
by IOWeaver" rather than "verified here".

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
- Items are grouped by area. Each area lists what works first, then open items by priority.
- When finishing work, update the item in the same commit: mark it ✅, add a pointer (module, function) and move
  it up to the done items of its area. Don't delete done items. Items that turn out obsolete go to
  [Dropped and superseded](#dropped-and-superseded) with a one-line reason.
- A bug you find but don't fix gets an entry (🐛 on the feature, or a new item) with what triggers it.
- Small code-level gaps stay as `TODO` comments; only those that limit users or block a feature get an item.
- Items that came from the [survey of other tools](#survey-of-other-timelines-13-oct-2026) end with a class in
  italics: *expected* (users will assume it is there), *differentiator* (few tools do it well) or *delight* (not
  expected, liked once seen), and name the tools it was seen in. *Expected* ones are 📋, the rest 💡 until picked.

## Crates

| Crate | Role |
|---|---|
| `eventfull_core` | The contract: track identity and definitions, runs, run records, the store journal, user items and ops, anchors, markers, media refs, as wire_weaver types with a versioned schema snapshot. No I/O. |
| `eventfull_time` | Clocks with exact rates and resolutions, ticks, spans, periods, clock maps with error bounds, epochs and axis anchors. no_std with alloc, builds for WASM. |
| `eventfull_picture` | The picture contract of decoders: pictures in checked planes (I420, NV12, gray, RGB, RGBA), YUV colour, a frame index, `VideoRead`. no_std, builds for WASM. |
| `eventfull_sound` | The sound contract of decoders: interleaved sound buffers, their shape, audio stream info, `SoundRead`. no_std, builds for WASM. |
| `eventfull_ffmpeg` | FFmpeg behind the media contracts (native, the one crate linking it): `VideoRead` and `SoundRead` over any file, frames and sound of any range, hardware decode on VA-API and CUDA, a probe. |
| `eventfull_store` | Runs on disk: a producer run as a folder of ww_tape piece chains, written deterministically, read back by range, recovered after a crash, salvaged after damage. |
| `eventfull_view` | The view model without egui: view state, a shared view context, the saved layout, lanes, commands and edit intents. |
| `eventfull_datagen` | Seeded synthetic workloads (bursty traffic, jittered and exact periods, frames, sparse events, spans) for tests, demos and benches. No dependencies. |
| `eventfull_samples` | Seeded sample runs written to a store in a scratch folder: an events track of any items on a clock of choice, frame 2's CAN run and a decoder naming its frames. |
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
| `eventfull_timeline` | egui painters of the timeline: ruler, event and series lanes, debug overlay, text cuts, theme. The assembled widget over the store comes with widget-on-store (P2555#14nov-2105d). |

## Core storage (`CORE`)

- ✅ **CORE-4 Segmentation**: `EventReads::segments` groups items too close together to tell apart, so a zoomed-out
  view draws a bounded number of segments instead of every item; lanes must not bypass it (see AGENTS.md)
  (`eventfull_store/src/read/segments.rs`, P2555#17nov-2314b): any window, no levels kept, the same live and finished;
  the legacy defects S1 to S13 (tpm P2555 design/ram-store.md) are fixed there. Segments are aligned blocks of items,
  answered from summaries when zoomed out (CORE-81).
- ✅ **CORE-7 Repeating sequence detection**: `RepeatFinder` is fed a track's items one by one (batch and live are
  one code) and finds repeated runs: any period up to `depth`, the longest stretch winning, at least two whole
  cycles (`eventfull_store/src/repeating.rs`, tpm P2555#17nov-2314c). A repeat carries its sequence and cycle count
  (`eventfull_core::RepeatedSequence`); held payload bytes are bounded by `RepeatOptions::history_bytes_max`, past
  which the finder decides early and marks the repeat (`RepeatEnd::Limit`). O(depth) per item, counted by
  `RepeatFinder::steps` (tests bound the steps; the time budget is bench `repeating`); `push_gap` and
  suspect items as gaps end the open repeat, `peek` shows it. The search is greedy from the left (module docs).
  `find_repeats` and `write_repeats` wrap it; a bad depth, items out of order or a destination that can't take spans
  are `Refused::Repeat`.
  Defects R1 to R10 of the legacy code (tpm `prj/P2555-eventfull/design/ram-store.md` §4) each have a test; writing
  the result as a derived unsaved run waits for the RAM store (RS3).
- ✅ **CORE-62 time-types**: crate `eventfull_time`. Clocks with key, origin, exact rate and resolution
  (`clock.rs`); `Tick`, `Ticks`, `At`, half-open `TickSpan` (`tick.rs`); exact `Period` and `SeriesTiming`
  (`period.rs`); `ClockMap` of strictly increasing `MapSegment`s with `Ratio64` slopes and error bounds, exact
  inverse, outward span images, composition that refuses or refits a slope past u64, `MapPath` (`map/mod.rs`);
  `EpochChain` and `WideTick` (`epoch.rs`); `AxisAnchor` and `Affine` (`axis.rs`). Replaces CORE-10 once the
  store uses it. Feature `shrink_wrap`: the wire forms on these types, `ClockSpan`, and `ClockDef` / `ClockMapDef`
  records for `Clock` and `ClockMap` (`wire.rs`), refusing on read what the constructors refuse (CORE-63).
- ✅ **CORE-63 core-contract**: `eventfull_core` as wire_weaver types only. Track identity (key plus dimensions, the
  same `TrackId` as ww_tape, `ids.rs`); track kinds are ww_tape's `TrackKind`, `EventsDef`, `Ends`, `GridDef`,
  `SeriesGrid`, `Items`, `Element`, `ElementDesc`, `SampleShape` and `SeriesSummarySpec`, re-exported; `RunRecord` with settings, inputs and an application value, `RunId` as SHA-256 of the record plus a
  nonce and its place in ww_tape's result id; the `Project` trait and its entries (CORE-117, `entry.rs`);
  `UserItem`s with `Anchor`s on the pointed-at clock and an optional exact item, `Marker`, `Label` (`user.rs`); `MediaRef` and `Frame` (`media.rs`); the time types are `eventfull_time`'s, and `TypeRef`,
  `TypedItem`, `Dimension`, `track_id` and `track_key` are ww_tape's, all re-exported. Wire
  version `w1.0`, saved data (CORE-135), checked by `just lint` against `api_snapshots/`; `own_snapshot!()` embeds
  the saved bundle of the crate's version and its ApiHash, which `type_ref` names. `just api-save` writes the snapshots
  through `eventfull_evolution`, which depends on no eventfull crate and so builds when a version bump leaves
  `eventfull_core` without its snapshot (`crates/eventfull_evolution/src/main.rs`).
- 🚧 **CORE-104 run-facts**: what is said about a run after its record lives in the run's own chain, as `Entry`
  records (CORE-117) on the store's facts track (`u32::MAX - 2`, `facts.rs`). Every close writes `Abort` or
  `Recovered` where they apply, then `Closed` (`write.rs` `Ending::facts_of`); `InputRead::last_close` names the close
  record an input was read up to. The store journal's entry types left the contract for `eventfull_store::journal`.
  Open: puts, withdrawals, `began` and `last_close` are not written yet; the journal goes with the project file (tpm
  P2555 `project-file.md`, piece C).
- ✅ **CORE-117 core-project**: the `Project` trait (`lib.rs`), a `#[ww_trait]` with one method per change to a
  project, each taking the payload of the `Call` of its name. An `Entry { wall, actor, open, call, inverse }` holds a
  call; `Call::track` puts a call about one run on its facts track, an undo on the track of what it names, the rest on
  the project track (`entry.rs`). Run calls: began, tracks added, put, withdraw, cut, keep, abort, closed, recovered,
  delete and restore. Project calls: create, opened, saved as, attach, relink, detach, user items, map segments, pins,
  store transactions, restore points, prune, compact, mirrors, combine, undo, redo, revert. `Refusal` says why a call
  is refused (`project.rs`). `ProjectModel` applies calls in memory and gives each its inverse (`model.rs`).
  `RunDescribe` holds a run's whole id, record, store notes and manifest; the store writes it in every piece
  (`describe.rs`). Tested: every call round-trips in an entry and matches a trait method by name; any calls in any
  order, then one and its inverse or its undo, give the state before (`tests/it/entries.rs`, `model.rs`).
- 🚧 **CORE-119 put-layers**: `ProjectModel::layers` gives a track's layers from puts (`layers.rs`): a put is above
  the puts its `over` reaches, through withdrawn ones too; puts that don't reach each other are both layers, ordered
  by wall, run and ordinal, each marked `concurrent`; an unranged put hides the puts it reaches. An undone withdrawal
  puts the tracks back on the put withdrawn, in its place. Tested: puts and withdrawals in any interleaving match a
  stack per track (`tests/it/layers.rs`). Open: the store's timeline, coverage, stale and catalogue read layers from
  the journal until the project file (tpm P2555 `project-file.md`, piece C) writes puts.
- 🚧 **CORE-120 owner-reads**: `ChainReader::open_as` with `TrackOwner::Of(owner)` reads one owner's tracks of a
  chain shared by many runs, as a project file holds them (`describe.rs`, `read/mod.rs`): track definitions of other
  owners are passed over (`Described::others`), and with them their chunks, summaries and records; `RunDescribe`,
  `HintedTrack` and `LineageOff` are taken only for the owner's run. `TrackOwner::Piece` (`ChainReader::open`) reads
  the pieces' own tracks. Tested: one file of two pieces written by `TapeMux` with a track per owner, each reader in
  prefix and salvage mode gets only its items (`tests/it/owners.rs`); describe items by run (`describe.rs`). Open:
  the project file's writer (tpm P2555 `project-file.md`, piece C).
- 🚧 **CORE-121 project-file**: a project is one file `<name>.wwt` written by one `TapeMux` (`project/mod.rs`):
  `ProjectFile::create`, `open`, `close`; the file's kernel lock refuses a second writer; project calls are applied
  to the `ProjectModel`, then written as `Entry` records on the project track, read back at open in file order. A call about one run goes on that run's facts track (`TrackOwner::Entries`,
  `ChainReader::entry_order` give every entry track in file order). An
  open writes nothing until its first call, which writes `Opened` first. Tested: entries survive close and reopen; an
  open without a call leaves the bytes unchanged; a second writer and a refused call; run calls over three tracks replay in order (`project/tests.rs`). `RunWriter::begin_in` writes a run into the project: its
  clocks and events tracks defined through the mux with the run as owner, describe items held for its pieces
  (`ItemCarry::Owner`), chunks sent by each track's `ChunkSender` with their summary leaves and read back live by
  placement (`project/run.rs`, `PieceHome::File`); `Began`, `TracksAdded`, `Closed` on its facts track. Tested: two
  runs written at once read back by owner, live and after close (`tests/it/project.rs`). Maps, hints, state and
  series tracks, the live log, lineage and late items go there too. Each reader's newest checkpoint is a state of its
  own (`lineage_now`), carried into every piece the mux starts: tested on a piece read alone. `Store::open(path)`
  is an open project: puts and withdrawals give each track's layers (`Store::put`, `layers`); a series of its own
  goes to a stream file `<name>.files/<run>-<track>.wwt`; a memory project keeps its pieces in a bounded ring
  (`ProjectFile::memory`, `project/memory.rs`). `ProjectFile::open` recovers each run left unclosed
  (`project/resume.rs`): the live log's items sealed, its stream files closed, `Recovered` and `Closed` entries.
  `RunWriter::reopen_in` writes a closed run on after a `Reopened` entry, its tracks retaken under their file
  numbers (`track_number`). `RunFile` holds a run alone in a project. Tested: the store's suites on the project
  file, a kill at every block boundary, reopen of events, series and backfill runs (`tests/it/recover.rs`,
  `reopen.rs`). `Store::open_read` opens a project file another process writes, to read: no lock, every write
  refused (`Refused::ReadOnly`); one ww_tape_fs `ChainFollower` walks the file as it grows and hands each block to
  whose it is by owner (`follow.rs`): entries to the project's model (runs begun, closed, reopened; puts), a run's
  chunks, live log and state records to its follow, shown as a `RunSnapshot` while the run is written and read from
  the file once closed; a thread woken by inotify (`Follow::Watched`) or `Store::refresh` reads on and raises the
  subscriptions. The thread waits without the follower's lock (ww_tape_fs `FollowWake`): a refresh waits only for
  a read in progress. Tested: `tests/it/follow.rs` (sealed chunks, a block cut by the end of the file, state tracks,
  a reopened run, writes refused, a watched store's subscription), `store.rs` unit test (a refresh while the
  thread waits), `tests/it/procs.rs` (a reader in another process
  follows each item; a writer killed with SIGKILL loses only what its log had not written). An open reads past a
  damaged entry block (`ProjectFile::lost`) and recovers what it can of each run, the rest a hole (`holes`); a
  file torn before its first entry opens as the project its head names. `ProjectFile::close` ends the runs still
  written. Tested: three runs, a backfill and a straightened run with puts and a cut, killed at every block, keep
  every whole entry; closed and reopened with no new piece; a plain ww_tape reader splits the file by owner. A run is
  deleted only once closed (`Refusal::Open`). A track is put into
  the file when defined (`TapeMux::put_definitions`): one with no data reads back present and empty. A memory project
  of puts alone keeps its bound. Open: CORE-122, CORE-123 (tpm P2555 `project-file.md`).
- ✅ **CORE-126 store-memory**: `Store::memory(options, MemoryBound)`: a store over a memory project
  (`ProjectFile::memory`), the store's runs, puts, timelines, snapshots, run reads, reopens, backfill runs and
  straightens as in a file (`store.rs`). `RunReader` reads `ProjectPieces`, a project file or a memory project's
  pieces (`sources.rs`, `RunReader::open_memory`); `Store::path` is None in memory. A straighten in memory sorts its
  origin stretches in memory (`origin.rs`). The bound counts a backfill run's pieces with its run's. No other
  process opens a memory store, and nothing recovers it. Tested: the store's integration tests in `store.rs`,
  `runs.rs`, `timeline.rs`, `timeline_series.rs`, `straighten.rs` and `reopen.rs` run one body on both backings
  (`on_both!`, `common::At`); `memory::the_bound_counts_the_pieces_of_a_backfill_run`.
- ✅ **CORE-130 live-series**: a series' open frames, those its writer holds until a seal, are read in the writer's
  process: in `RunSnapshot::series` (`OpenSeries`), and through the timeline, whose series merge, samples, summaries
  and columns read them after the chain's chunks (`open_series.rs`, `ChainReader::set_open_series`). Summaries and
  columns leave them uncovered, for the caller to read samples. The writer keeps them in shared blocks of 4096
  scalars, so a reader copies at most one block; a seal writes its chunk before it lets the frames go, and a timeline
  takes the frames before it opens the chain, so no frame is missed or read twice. A push raises subscribers. A
  stream file puts its series' definition at once, so a reader knows the series before its first chunk. Tested:
  `tests/it/live_series.rs` on both backings (a reader thread beside the writer), `store::a_subscriber_sees_a_series_seal`.
- ✅ **CORE-131 events-own-file**: an events track in a stream file of its own, `<name>.files/<run>-<track>.wwt`, as a
  high-rate series has (`EventsOptions::chain`, `EventsChain::Own`; `events.rs` `OwnEvents`): its chunk payloads
  aligned to 4 KiB, written from its handle's thread, its item tree built there, one per piece, as the project file's
  mux builds one. What bulk items take, such as media packets: the project file stays small and the track's file goes
  alone. Counted in `RunOptions::own_chains_max` with the series; a state track is refused one; a memory project keeps
  the track in its pieces. Its open items never go to the live log: a crash keeps its sealed chunks. Late items go to
  the backfill run's own stream file of the track, with no tree. A recovery closes the file after its last whole
  block; `reopen_in` takes it again at the track's next ordinal. `RunReader::sealed_ends` (`read/sealed.rs`) gives
  each producer track's `SealedEnd`: items sealed, the newest start and the latest end, for a step that resumes from
  them. `RunReader::streams` and `RunClosed::streams` hold every stream file, series and events. Items up to 16 MiB
  round-trip. Tested: `tests/it/events_stream.rs` (aligned payloads and tree blocks over several pieces, 16 MiB items,
  live reads in the process, a cut at every block boundary of the stream file keeping every sealed item and its sealed
  end, reopen after a close and after a stop, the backfill run's stream file, refusals, memory). A store open to read
  follows each stream file the run's manifest names while the run is not closed (`follow.rs` `StreamFollow`): its
  chunks join the track's sealed chunks, its definitions merge into the run's as a closed run's reader merges them,
  and damage in it ends that track alone. Tested: `tests/it/events_stream.rs` (followed while written and after a
  reopen, damage in the stream file).
  Its payloads are stored raw, never lz4, so a `MappedTape` reads each item in place (`events.rs` `payload_codec`).
  A track added again is refused before its stream file is touched. A reopened run that lost a track's definition (its
  stream file cut before it) makes the file anew when the producer adds the track again (`write.rs`
  `add_stream_track`); `own_chains` counts the stream files of the tracks taken again. Tested: `tests/it/events_stream.rs`
  (payloads raw though they compress, a track added again, a stream file cut to its piece head, a stop before the
  first chunk).
- 🐛 **CORE-144 compact-follower-flake**: eventfull_store `tests/it/compact.rs` `a_follower_in_another_process_follows_a_compact` fails now and then under host load: `no entry found for key` at `hidden_removed` (`state.runs[&run]`), after about 0.05 s where a pass takes 0.16 s. Seen 3 times in 8 runs on gpd-omarchy with other builds running, on origin/next 5da93c27c too; not in 12 runs on a quiet host. The follower's project state lacks a run the predicate indexes; which call and why is not known yet: reproduce under load with a backtrace.
- 🐛 **CORE-132 follow-series**: a store open to read shows no series track of a run another process writes, in the
  project file or a stream file: the follower's `RunSnapshot` holds events tracks only (`follow.rs`
  `RunFollow::snapshot`). The run's series read once it is closed.
- ✅ **CORE-133 prune-track**: `Store::prune_track` removes the stream file of one track of a closed run and keeps
  the run, its record and the track's head (`head.rs`): the file's bytes without its chunks' payloads, a value of the
  project file's `heads` bytes track, named by a `PruneTrack` entry (`Call::PruneTrack`, `TrackHead`). The host's
  hook is asked of the entry before anything is written: its head encoded and its value's id, length and hash known
  (the heads track is defined at open), so a veto, or an adjust that changes the prune (`PRUNE_ADJUSTED`), leaves the
  project file as it was. Then three steps, each synced: the head, the entry, the file removed; an open removes the
  file of a pruned track still there. A
  reader opens the head as the file (`ProjectPieces::Head`), every chunk's verdict `Pruned`: summaries, series
  columns, the item tree and event segments read as before, each leaf block or chunk whole; items and samples are a
  named hole (`TrackState::Pruned`, `HoleWhy::Pruned`), never a failure. Refused while the run is written, for a track
  of the project file, twice, and on a store open to read; a pruned run is not reopened. A follower sees it at its
  next refresh. A pruned chunk is not bad: residency and explain count it apart (`Residency::Pruned`,
  `ResidencyColumn::pruned`, `ChunksExplain::pruned`), verify finds no damage, and the debug overlay draws it faint,
  never in the error colour. Tested: `tests/it/prune.rs` (every other stream file and track byte-equal, the project file appended
  to, a cut at every block boundary of the prune with and without the file: whole or pruned, never lost summaries;
  a veto and an adjust leave the project file byte-equal).
- ✅ **CORE-134 project-compact**: `Store::compact` removes the bytes of every hidden run (`Store::delete_run`) and
  reports them (`Compacted`: the runs, the project file's length before and after, the stream files' bytes,
  `bytes_freed`). The project file is copied without the hidden runs' definitions, items and chunks, its blocks
  relayed whole where nothing of theirs is in them, and ended by the `Compact` entry naming them; the copy is a part
  file beside the project (`layout::compact_part`), synced and renamed over it, then their stream files are deleted
  (`compact.rs`, `project/compact.rs`). Their entries stay; `restore_run` refuses them from then on
  (`Refusal::Removed`). A kill leaves the old project or the compacted one: an open removes a part file left and the
  stream files of removed runs. A reader opened before reads the file it opened; a store open to read sees another
  file at the path at its next refresh and follows the new one from its first block (`follow.rs`). Refused while a
  run is written (`RunRefused::Writing`), while a reader holds a hidden run (`RunRefused::Held`), on a store open to
  read, for a memory project (`Refused::InMemory`), and as a plain `call` (`Refused::OwnApi`); the host's hook is
  asked first (`COMPACT_ADJUSTED`). Tested: `tests/it/compact.rs` (the bytes gone and the kept runs read the same,
  before and after a reopen; readers through the compact; the refusals; a kill at every block boundary of the copy
  and with every subset of the stream files deleted; a follower in this process and in another).
- ✅ **CORE-135 saved-format-w1**: the types of `eventfull_time`, `eventfull_core` and `eventfull_view` are saved data
  on wire_weaver's stable line, wire `w1.0` (each crate's `[package.metadata.wire_weaver]` and `VERSION`), changed
  only by its evolution rules (AGENTS.md *Saved formats*). `just lint` runs `eventfull-evolution check`
  (`crates/eventfull_evolution/`), which fails on a change the wire version is not bumped for or a crate back on w0,
  and keeps the snapshots on main as they are; the crate version stays the release's, and `just api-save` saves the
  new version's snapshots after the release's bump. Every piece of a project file and of a stream file names its
  format, a `FileFormat` item of `eventfull_core::VERSION`, put before the store's records (`project/mod.rs`
  `put_format`, `chain.rs`, a compact's copy). An open, a reader, a refresh and a follower refuse a file of a newer
  revision or another line, or one of the store's that names none, with `Refused::FileFormat` and a message, before
  they take anything; the file stays as it was (`describe.rs` `format_refused`). Tested: `tests/it/format.rs`.
- ✅ **CORE-136 track-gaps**: a track of a run says it recorded nothing over a stretch, its source lost there (a
  capture stopped while the stream went on, a stream that dropped): a `Gap` entry in the project file (`Call::Gap`,
  `Project::gap`, wire `w1.1`), durable at the call, kept by recovery and a reopen, never undone; the model joins a
  track's gaps in order (`RunState::gaps`, `Store::gaps`). `EventsWriter::gap(to)` seals the open items and says the
  gap from their end to `to`; `gap_over(span)` says a given span, refused before the sealed end
  (`Refused::GapOverItems`); an item starting in the latest gap is refused (`ItemRule::InGap`). The timeline takes a
  run's gaps out of its layer's reach (`timeline.rs` `push_reach`), so a put of the run covers none of it: a layer
  below shows through, else a hole `HoleWhy::Gap` (`gap_holes`). `PacketWriter::gap()` (`eventfull_packets`
  `write.rs`) marks the stream lost: its next packet ends a gap from the sealed packets' end on the packet track and
  its keys track; a stretch no longer than one unit of the stream's time base says nothing, as a packet's end and the
  next packet's tick round to nanoseconds apart. `PacketTape::gap()` does it for every stream. `TapePackets` seeks
  into a gap land after it and never before a gap at or before the target (`source.rs`); `TapePackets::gaps()` lists
  them. A series' gap (`SeriesWriter::gap`) still starts a new grid only, with no hole. Tested: `eventfull_store`
  `tests/it/gaps.rs` (holes, a layer below, a reopen, a follower while written), `eventfull_packets` `tests/it/gap.rs`
  (seeks, no gap where no packet was lost, a child killed by SIGKILL at 10 seeded points around a gap: after recovery
  and a resume every sealed packet and the gap kept).
- ✅ **CORE-137 retaken-track-entry**: a writer killed after a track's definition and before its `TracksAdded`
  entry left a track the project did not name: a recovery or reopen took it again, and a put over it was refused
  (`Missing::Track`). The retake now names every such track in a `TracksAdded` entry (`project/resume.rs`
  `name_tracks`). Tested: `tests/it/recover.rs`
  (`a_track_defined_before_a_kill_without_its_entry_is_named_by_the_recovery`: a stream file's track, the project
  file cut at each block boundary between, a put before and after a reopen that writes to it).
- ✅ **CORE-148 record-before-began**: a writer killed as it began a run left a `Began` entry whose run record the file did not hold: the open ended the run by its entries, and `Store::run_record` refused it as `Unreadable` from then on, so a consumer listing its runs by their records failed on every later open (P2644#3dec-0428). A run's describe items, its record among them, now go into the file before its `Began` entry, checked against the model first with nothing written (`project/mod.rs` `ProjectInner::begin`). A kill between leaves describe items no entry names, never read. Tested: `tests/it/recover.rs` (`a_project_of_many_runs_killed_at_every_block_keeps_every_whole_entry`: at each block boundary every run the open names reads its record), eventfull_packets `tests/it/recover.rs` (every run a cut file names is reopened).
- ✅ **CORE-139 head-project-id**: `ProjectFile::read_id` reads a project file's id from its start alone, at most
  `HEAD_BYTES_MAX` (64 KiB), no lock taken: the first piece's head names the project, and the file format item after
  it is checked first (`Refused::FileFormat`; `Refused::NotAProject` for a file whose head names no project). A file
  whose writer has put its head and not yet its format reads as that project. An open and an open to read take the
  id the same way (`project/mod.rs` `head_project`). A catalogue's lookup costs a few hundred bytes where
  `Store::open_read` reads every entry and run. Tested: `tests/it/read_id.rs` (a written project, one with a run
  being written, every refusal, a file cut inside and past its head, a stream file, a missing file).
- 🐛 **CORE-141 follow-memory**: what a store open to read keeps while followed. A reader's chunk lists (`Held`)
  grow as they fill, not by 1,024 chunks per track: a reader of a short run of 3 tracks holds 20 KB, not 550 KB.
  The process keeps one index of a growing project file, the newest, not up to four of its older lengths. A store
  followed through 600 refreshes holds about what one opened once on the same bytes holds (`tests/it/follow.rs`).
  A follower lets go of a run's chunks, logged items and state records at its close, and a reopen takes them again
  from the project file's index: a closed run leaves its definitions, 35–70 KB in the test, not 100 bytes per chunk.
  A run's reader keeps the project file's pieces without their index entries (ww_tape `PieceInfo::without_entries`),
  and the process's index is found again for the same bytes, read while a writer wrote them or not. A catalogue of a
  copy of a broadcast of 263 closed runs kept 3.2 GB (12 MB a reader); it keeps 21.5 MB.
- 🐛 **CORE-147 run-defs-once**: a run keeps one copy of its definitions, and nothing that grows with the other runs. A
  reader of one run's tracks in a project file passes the other runs' track definitions without listing them. Tested:
  `follow::a_catalogue_refreshed_while_runs_are_appended_stays_flat`.
- 🐛 **CORE-146 refresh-growth**: what a store open to read keeps as a writer appends runs between its refreshes. The
  process keeps one index of a project file, the newest, also when the reader that took the older one doesn't write the
  file. A run's reader keeps the hashes of the definitions it took, not the file's definitions as the index of its open
  had them, and the follow lets go of a closed run's shared definitions. Tested:
  `read::project_index::tests::the_index_of_a_grown_file_takes_the_place_of_the_older`,
  `follow::a_catalogue_refreshed_while_runs_are_appended_stays_flat`.
- 🐛 **CORE-145 followed-state-race**: a store open to read shows the project's state as of its last whole refresh.
  A refresh applies the entries it reads to the model one by one, and a compact empties the model first; the state
  and its version are shown only once the store's runs are in step with them, so a run the state names is one
  `Store::read_run` finds. Tested: `store::tests::a_followed_state_shows_only_runs_the_store_holds`;
  `compact::a_follower_in_another_process_follows_a_compact` under load.
- 🐛 **CORE-142 write-open-cost**: what an open to write pays after a writer stopped. The open takes over the blocks
  after the last close of the project file's last piece, so its close closes that piece even when the open made no
  call: the next open takes over nothing. The project file is cut every `PROJECT_CUT_BYTES_DEFAULT` (64 MiB, the
  default of `ProjectOptions::cut`), so a writer stopped mid-piece leaves at most about that much to take over. On a
  copy of a broadcast's 877 MB project file left unclosed (`eventfull_benchmarks store-open-write`, page cache warm):
  the first open 1.56 s and its close 230 ms, every open after it 94–115 ms.
  Tested: `tests/it/project.rs` (`an_open_closes_the_piece_a_stopped_writer_left`,
  `a_stopped_writer_of_a_cut_project_leaves_one_piece`, `a_project_is_cut_by_size_by_default`).
- 🐛 **CORE-140 follow-open-cost**: what a reader pays to open a project. Each run's reader takes its share of the
  project file's index, read once per file and kept for the process (`read/project_index.rs`). A store open to read
  follows the file from its newest checkpoint and takes what lies before from that index: definitions and entries, then
  the runs not closed; each shared definition is decoded once for all runs. On a copy of a broadcast of 264 closed runs
  and an 877 MB project file (`eventfull_benchmarks store-open-file`, page cache warm): `Store::open_read` 2.0–3.3 s →
  90 ms (35 ms with the index kept), a timeline of all 47 tracks 13.3 s → 230 ms, every run's open 11.7 s → 0.4 s.
  `store-open-runs`: a run's open 0.6 ms at 50 runs and at 500; `Store::open_read` of 500 runs 910 → 40 ms. A stream
  file of a run not closed is followed from its newest checkpoint, or the close of a piece just cut, what lies before
  taken from its pieces' indexes: 60 fps packets of 12,500 bytes (`store-open`, load average 40) 1 h (2.7 GB) 1.5 s →
  129 ms, 4 h (10.9 GB) 10.2 s → 0.6 s while written, 13.2 s → 168 ms once its writer was killed. A store open to write:
  CORE-142.
- ✅ **CORE-129 store-model-test**: operations on a store as data (`eventfull_store_ops`: runs begun, events tracks
  added, items pushed at any start, seals, closes, reopens, cuts, snapshots, reads), a naive model of the items they
  leave, and `check`, which applies them to a memory store and a file store in step and compares each snapshot and
  timeline read with the model. A proptest makes random sequences (`tests/it/model.rs`); the cargo-fuzz target
  `store-ops` (`fuzz/`, `just fuzz-store-ops`) makes them from bytes, its seeds replayed in `tests/it/seeds.rs` and a
  short run in `just test` (`just fuzz-smoke`). Found CORE-127 and CORE-128.
- ✅ **CORE-125 user-layer**: markers, labels, pins and manual map segments as `Project` calls on the project track.
  Undo, redo and revert are one stack in file order across the project track and every facts track (tpm P2555
  `project-file.md`, piece E).
  - Model (`model.rs`): `apply` takes each entry's actor. An undo, a redo or a revert applies the named entry's
    inverse; that entry leaves force, and the one it named comes back, down the chain.
  - Stack: `undo_next` takes the actor's newest edit in force, a revert included. `redo_next` takes its newest undo
    since its last edit.
  - Refusals: `OtherActor` for an undo of another actor's entry, which is a revert. `ChangedSince` where a later
    entry in force changed the same item, pin, segment, put, cut, run, file or mirror.
  - Items: `item_version` gives the entry that last put an item, for `EditIntent`'s stale check (API-5);
    `items_on` lists them by track.
  - Pins: checked like a put, a layer above every put (`layers.rs`, `Shows::Pin`); a pinned run is not deleted.
  - Map segments: those of two clocks don't overlap (`MapOverlap`); `ProjectState::with_manual` overrides an
    estimated map (`ClockMap::with_manual` in eventfull_time).
  - Store: `ProjectFile::undo`, `redo`, `undo_next`, `redo_next`, `call_of`, `item_version`; `Store::call`, `undo`
    and `redo` raise the subscriptions. `CallHook` (`project/hook.rs`) accepts, adjusts or vetoes every call made
    through the project, undos too (`Refused::Vetoed`); a writer's own calls don't pass it.
  - Tested: a put, a delete and a marker undone in all six orders; any undo and redo steps walk the edits' states
    (`tests/it/undo.rs`). Undo and redo across reopens, a revert under another actor's change, a hook's snap and
    veto (`eventfull_store` `tests/it/user_layer.rs`); a pin on the timeline (`timeline.rs`).
  - The widget's edits, drawings, conflicts shown in place and `based_on` copies are API-5.
- ✅ **CORE-124 store-undo**: `Store::undo_entry` and `Store::redo_entry` make an undo or redo of a named entry on the
  project track and raise the store's subscribers, so a timeline follows an undone put (`store.rs`; test
  `store::an_undone_put_goes_and_a_redo_brings_it_back`). The actor's stack is `Store::undo` and `redo` (CORE-125).
- 🐛 **CORE-123 follow-past-damage**: a store open to read stops following its project file at the first block
  that doesn't check, also in bytes the writer finished: ww_tape_fs's `ChainFollower` waits there for good, so no
  entry or chunk after it is read until the store is opened again, and `Store::follow_damage` names the rest of the
  file. The folder store's follower passed such a block once its piece was finished. Needs a `ChainFollower` that
  steps over a bad block a later good block follows. Tested: `tests/it/follow.rs`
  `damage_in_a_finished_chunk_is_passed_and_the_rest_read` (ignored).
- 📋 **CORE-122 recovery-relation-breaks**: a recovery at a project's open that meets a damaged chunk whose
  relation values the live log continues has no `Breaks::Accept`: the folder store refused it until a break was
  accepted (`recover_with`), the project file's open does not ask. Open: decide the refusal at `ProjectFile::open`
  and the accepted break's flag on the recovered chunk.
- ✅ **CORE-11 Pre-existing clippy warnings** (`cargo clippy --workspace --all-targets -- -D warnings`, carried
  over from IOWeaver): fixed while bumping `egui` for TL-10, since clippy now gates that port too. Included a
  real bug, not just style: `Track::sink_blocking()`'s dispatcher future was constructed but never `.await`ed
  inside the spawned task, so the dispatcher never ran and `TrackSink` sends were silently dropped (`track.rs`
  `sink_blocking`). The rest were style-only (missing `Default` for `Timeline`, a double-dereference,
  `sort_unstable_by_key`, `Track::len` without `is_empty`, `same_item_push`, a `let...else` that could be `?`)
  (`timeline.rs`, `track.rs`).
- ✅ **CORE-15 repeats compare flags**: `RepeatOptions::compare_flags` makes flags part of the match
  (`eventfull_store/src/repeating.rs`).

Collected on 13 Oct 2026 from the consumers' trackers (see
[Where the collected items come from](#where-the-collected-items-come-from)); none of it is started here unless
the note says so.

- ✅ **CORE-19 save-load-file-format**: runs as ww_tape v2 files. A run is a folder
  `<run id>/events/<seq>.wwt` (all event and span tracks and slow series, CORE-69) and `<run id>/<track id>/<seq>.wwt` per high-rate series track,
  each a chain of tape pieces (`crates/eventfull_store/src/layout.rs`). `RunWriter` writes each chain's describe
  set (producer, bundles, clocks and maps from `eventfull_time`, ww_tape track definitions, the run record as a typed
  item, the aligned layout in series chains), events chunks sealed by item count and payload bytes with ww_tape's
  time and payload codecs, each piece's item tree, series chunks in ww_tape's sample codecs (delta for fixed point by
  default) sealed by bytes and at every new grid (gap, restart, change of scale), each chunk head carrying its grid, series
  summaries per piece, on across a change of scale, cuts by size or chunk count, a finish complete or aborted with an
  `Abort` reason (`write.rs`, `series.rs`, `describe.rs`). `ChainReader` finds pieces by tail or checkpoint, checks
  the chain (whole, head cut, open), keeps a chunk directory, reads items by range and samples by index with their
  grids up to the first damage and says where it stopped, opens piece files only while it reads them, at most
  `OPEN_FILES_MAX` per run (`sources.rs`), with a salvaging mode that reads on after damage and marks suspect
  items; `RunReader` opens every chain of a run and names a chain the run's manifest lists but the folder
  lacks; every chain's describe set carries that manifest in its `RunDescribe` (`read/mod.rs`). Tested: a piece cut at every byte
  reads its longest good prefix, for events and series; deterministic mode writes the same bytes twice; a run of
  events and two series round-trips (`tests/it/`). A sealed events chunk's `ChunkLoc::unit` is its unit hash as
  the writer stated it in the index, also for a followed run (`live.rs`, `events.rs`, `follow.rs`).
- ✅ **CORE-68 store-track-handles**: a write handle per track. `RunWriter::add_events_track` returns an
  `EventsWriter`, `add_series_track` a `SeriesWriter`; each owns its track's open chunk and is used from its own
  thread, so worker threads write their tracks at once. A seal copies the items out under the track's short lock,
  encodes them outside any lock, writes the chunk with its item tree or summaries under the shared chain's lock,
  then swaps them into the sealed list under the track's lock (`events.rs`, `series_writer.rs`, `write.rs`). A
  dropped handle goes back to the run (`RunWriter::events`, `series` take it again, waiting while the run
  seals that track); `finish(&mut self)` refuses with `Refused::TrackHeld` while one is out and changes nothing, so the
  caller retries or aborts; `abort` always ends the run, handles still out keep what they sealed and refuse later
  calls with `Refused::Ended`. A track is added only after everything that can refuse it passed; one whose first
  writes fail stays as a dead track that doesn't block the finish. Readers: `LiveRun::snapshot` takes the tracks no
  writer holds first (`LiveTrack::try_snapshot`, `snapshot_ready`) and waits only on the busy ones, a plain lock
  (`live.rs`). Items taken out to be sealed count as sealed for the live log, so a track turning slow during a seal
  doesn't log them again. Describe records are written as what changed between piece heads, the whole set only at a
  piece head (`describe.rs`, `chain.rs`); the manifest is split into records of 2048 tracks. ww_tape doesn't copy the
  additions (its describe copies and the next piece's head copy repeat the last whole set): a generic ww_tape reader
  misses them and a damaged addition has no copy, until ww_tape gets describe additions. Deterministic mode: the same
  calls in the same order give the same bytes, from one thread or several taking turns. Tested: 8 threads writing 8
  tracks beside a reader, two overlapping readers beside a writer, handles parked and taken again during a seal, an
  abort with a handle out, a track whose chain can't be made, threads taking turns writing the same bytes
  (`tests/it/handles.rs`, `tests/it/determinism.rs`). Measured (`eventfull_benchmarks store-live`, 24 cores): 16
  writers append at 43 ns/item together; a reader at 60 frames per second waits 10 to 21 us for a busy track with 1
  and 4 writers, and up to 0.23 ms with 16, while a seal under the shared lock takes up to 2.3 ms. A reader
  snapshotting back to back sees rare waits up to 1 ms with 16 writers, alongside stalls up to 0.18 ms of its own on
  tracks no writer held.
- ✅ **CORE-69 slow-series-shared-chain**: a series gets a chain of its own only when its declared rate (clock
  rate over period, times its frame's bytes) reaches `RunOptions::own_chain_bytes_per_s` (1 MiB/s by default),
  or by `SeriesChain::Own`; the others (`SeriesChain::Shared`, or `Auto` below the rate, at an unknown rate or past
  `own_chains_max`) store their chunks,
  and summaries in the shared chain with the events tracks, their summaries ended in each piece at a cut
  (`series_writer.rs`). `RunOptions::own_chains_max` (128) limits only own chains, replacing
  `series_tracks_max`. `RunReader::chain_of` finds a track's chain. Tested: 10 000 slow series and 4 fast ones
  write with the shared chain and 4 own chains open and read back; slow series round-trip across cuts, each piece
  reading alone (`tests/it/handles.rs`, `tests/it/series.rs`).
- ✅ **CORE-65 tape-provisions-swap**: `eventfull_store` on ww_tape's format provisions revision (wire_weaver
  f331f97). Sticky records of events tracks are ww_tape's `EventRecord` (end and flags with the payload,
  `ChainReader::sticky_event`); each chain's first piece id is `PieceId::first_of(the run's tape id, chain)`, chain 0 for events
  and the track id for a series; blocks carry a `BlockId`; a prefix read takes a piece's describe set from its copy
  when a block of the head's set is damaged (`TapeReader::describe_set`); records are read through `Block::decode`;
  a salvaging walk passes over gaps and stale blocks and lets a replacing copy of a chunk win (`write.rs`,
  `read/mod.rs`). Floats default to `Codec::ALP` (`series.rs`). Sticky records and describe sets are superseded by
  CORE-74.
- 📋 **CORE-64 run-single-file**: a writer option that puts a run's events and series into one file (aligned
  when it holds series, small blocks filling the gaps), and conversions both ways: concatenating a chain's pieces,
  and one pass copying each track's blocks into a chain of its own (time-storage Q43).
- 📋 **CORE-20 track-compression**: compressed storage modes, float XOR, delta, delta-delta; live XOR-diff for
  analog tracks (IOWeaver TL-1 and TL-15, N#36, N#162).
- 📋 **CORE-22 per-record-metadata**: a fixed number of bytes per record for metadata, such as the decoded
  message type; and metadata kept as a plain `Vec` instead of a `Track` (EF sub-tracker, N#66; `track.rs:221` and
  `track.rs:699` TODOs).
- 📋 **CORE-23 aggregate-operators**: generic min / max / avg / sum / count over a track or a time range (EF
  sub-tracker).
- 📋 **CORE-24 query-filter**: a generic filter operator over the data structure, expressions only (EF
  sub-tracker); a query language or syntax on top of it (N#110). Search by number, exact or in a range, trying
  the number kinds asked for (u8, u16, ...) and ignoring a set of known ids (IOWeaver ANA-4, N#96), filtered-only
  views (N#92) and click-to-filter-out (N#73) are its first users. CORE-46 is the search over sequences.
- 📋 **CORE-25 sql-query**: SQL query support (EF sub-tracker).
- 📋 **CORE-26 dynamic-segmentation**: when an iteration visits more than k × the view width in pixels, add a
  segmentation step at the nearest round window size, instead of only the windows given to
  `enable_segmentation` (N#36 "Performance"). Related: CORE-4. The store port takes any window, so this goes
  away with widget-on-store.
- 🚧 **CORE-27 sub-ns-timebase**: a picosecond time base and an initial offset for FPGA captures and RF samples,
  or processing that doesn't depend on the time base at all; several time bases per piece (IOWeaver TL-14, N#116,
  N#36; RockFace TL-13, RF N#199). Time types done in CORE-62 (any exact rate, epochs for long captures); tracks
  on them come with the store.
- 🚧 **CORE-28 clock-domains**: tracks belong to a clock domain; domains shift relative to each other, and one
  track can be stretched to fit the start and stop points of another, with a warning when the stretch looks too
  large (N#36). Clock sync between devices without external wires feeds the same model (N#131, for CAN and
  rePort). The widget side is TL-23. Time types done in CORE-62 (clocks, maps with error bounds, composition);
  map tracks, manual segments and path search come with the store.
- 🚧 **CORE-29 wall-clock-timestamps**: clock timestamps instead of `Instant`, and the time calculation in
  general; say so when time jumps after a clock change (RockFace TL-4, RF N#44). RockFace BUG-5 "timestamps drift
  over long periods" is probably the same ground (`time.rs:56`, `time.rs:71` TODOs). Time types done in CORE-62
  (the wall clock is a clock, a jump is a new map segment, a backward step a gap); the store side comes later.
- 📋 **CORE-30 track-clear-rewind**: clear all tracks and rewind to 0, keeping the last run when one is running
  (RockFace TL-12, RF N#186).
- 📋 **CORE-31 track-error-notes**: a place on a track for errors that are about the track and not one event
  (a decoder output that failed to serialize, a broken import row), so apps stop logging them and dropping them
  (IOWeaver `decoder_core/src/writer.rs:167` and `csv_importer/i2c.rs:469` TODOs).
- 📋 **CORE-32 timing-instrumentation**: time injection, segmentation and rendering, and graph the numbers (N#66).
  Feeds TL-34.
- 📋 **CORE-41 kind-statistics**: per kind of event (a CAN id, a higher-level protocol id, an I2C address): a
  running total since the start of the capture, since the last device reset or since a chosen time mark (N#87
  "Count of kind"), the count in the previous N seconds, the time of the previous and the next one, and the
  frequency, shown or graphed (N#89; journal 1 Jun 2024). Builds on CORE-23.
- 📋 **CORE-43 triggers**: trigger on some amount of events within a window (N#93) and on a sequence of events
  (N#94); "configurable triggers that catch rare events and show them clearly" was already in the 2024 log
  collector concept (tpm `ideas/P2405-logweaver/notes.md`).
- 📋 **CORE-45 state-tracks**: read a sequence of input signals as a state and inject it as events, such as
  power and sleep states from the power rails (N#53 "State decoder / observer"); a track kind for state
  transitions to hold them (N#36). Drawn by TL-39.
- 📋 **CORE-46 structural-search**: search for a sequence across the events of one or several tracks, such as
  `read(0x13) == 0x21; delay(1ms); write(0x14, 0x00)`. Extractors: register read / write with an optional address
  and value or bitmask, positive or negative pulse with an optional duration, positive or negative edge,
  sequences, OR / AND / XOR, and sources mixed (a write on I2C, then a transmit on USART, then an IRQ pulse). Open:
  a strict syntax that covers all cases, and whether it reads as expressions or as function calls (IOWeaver ANA-2,
  N#30). The extractors that know a protocol come from the app; the engine is here.
- 📋 **CORE-47 virtual-events**: events generated from configurable conditions or a structural search and written
  to a track, to look at them on the timeline (IOWeaver ANA-3, N#45). Needs CORE-46.
- 📋 **CORE-48 late-events-backfill** (the app side): after a lost connection, load everything the device recorded meanwhile and
  put it into the past of a live track (N#103 "Real time reload of missed events"); the same for a recording
  pulled from an SD card later, with the ranges that exist on the device but are not pulled yet shown on the
  timeline (IOWeaver DEV-17, N#71; TL-26 draws them).
- 📋 **CORE-49 import-export-formats**: export tracks to CSV, XLS, JSON, RON, Matlab (N#107) and import existing
  formats for analysis or to add to a capture (N#106), VCD / GTKWave among them (N#129). IOWeaver has importers
  for CSV (CAN, I2C) and MDF of its own; what is generic about them would move here. Not the native format, which
  is CORE-19.
- ✅ **CORE-50 bucket-downsampling**: min, mean and max per bucket of a series, in levels of 16 times more samples
  each, not wall-clock tiers: `ChainReader::series_summaries` reads the stored summary nodes of one level over a
  range of samples (min, max, sum, sum of squares, clipped count, flags, mean and max of |IQ|^2 per channel); a
  stretch too short for the level gives its highest node. `series_level` picks the level for the samples of a
  pixel. Blocks are found by binary search, so the cost follows the nodes returned, not the track's length
  (`crates/eventfull_store/src/read/series_summaries.rs`). Tested: every node of every level equals a naive model
  of its samples, in own and shared chains across cuts; a read of the last minute and of 10 h at 100 Hz return
  nodes and blocks of the same order (`tests/it/fixed_rate.rs`). For any element, f32 included; tpm_mesh_dash's
  load history (APP-23 there; tpm P2555 `#7oct-1749`) is a series track. Related: CORE-23, TL-20. A reader keeps
  the summary blocks it read decoded, up to `SERIES_BLOCKS_KEPT` (32 MiB), and `SeriesReads::visit` hands out
  nodes borrowed from them; `series_columns` folds the nodes of the level a column holds into columns on that
  level's node grid, a power-of-two count of nodes wide (up to twice the columns asked), each the exact fold of the
  samples it names, unmoved by a pan and nested across zooms (`read/series_columns.rs`,
  P2555#19nov-0130). Summary blocks have verdicts in the run root's table, checked before a kept copy and by verify.
  A kept block also keeps its nodes merged in aligned groups of 2, 4 and 8 (`ChannelStats::merge`, made at first
  use), and a column of whole blocks folds one group, so a warm read folds about one node a column; neighbouring
  blocks are read at once and decoded column by column (P2555#19nov-0757). 1 h of 48 kHz x 3 i16, 2000 columns, every
  octave of window (`series-sweep`): warm 0.08 to 0.29 ms (2.3 ms before at 16 392 nodes), cold 0.6 to 7.3 ms.
  Tested: `series_verdicts.rs` (a kept block reads no file, a block gone bad is bad for every reader, one wrong read
  is no damage, columns are exact folds on a grid that does not move and nests, a rescaled series, columns fold
  merged groups as their nodes, nodes are what ww_tape decodes, neighbouring blocks read at once, columns over a
  bad chunk lose only its nodes, in prefix and salvage). Float columns take infinities as the nodes hold them: an
  infinity is the column's extreme and makes its sums infinite, a NaN makes the sums NaN, and `clipped` counts both;
  this is the contract, not skipped (`float_columns_fold_infinities_and_nan_as_the_nodes_hold_them`).
- 🚧 **CORE-51 sync-track**: a track usable from a plain thread, without tokio: the store's sync API (tpm P2555
  `#7oct-1749`, same consumer as CORE-50; P2555#13nov-1920). `RunWriter` keeps each events track's open chunk in a
  `LiveTrack` (`crates/eventfull_store/src/live.rs`): items may come out of order by start, sorted into the open chunk;
  the oldest `chunk_items` final items are sealed (CORE-85), written while readers still see them
  open, then moved to the sealed list in one short critical section. `LiveRun::snapshot` copies each track's
  sealed list (shared segments) and open chunk (shared until it changes); a `RunSnapshot` is read without the
  writer's locks, sealed chunks through a `ChunkCache` of chunk bytes as read (`events.rs`, `write.rs`). Tested
  against a naive model at every step (`tests/it/live.rs`). A store open to read follows the runs another process
  writes in its project file (`follow.rs`, CORE-121), waiting at a block the end of the file cuts
  (`tests/it/follow.rs`). A `Store` (`store.rs`) opens on two roots
  (runs, user), journals the start and finish of each run and backfill run per session
  (`<runs>/journal/<session>.wwt`), and registers its own runs and their backfill runs before their folders
  are made. `Store::subscribe` gives
  coalesced changes from a flag per subscriber (`notify.rs`), with a waker for repaints (`tests/it/store.rs`). The
  live log (`livelog.rs`, `RunOptions::live_log`) writes slow tracks' items to record blocks within the latency
  (50 ms by default, `RunWriter::tick`); followers show them open, and `ChainReader::unsealed` reads them from a
  run whose writer stopped (`tests/it/livelog.rs`). Two processes (`tests/it/procs.rs`): a reader follows each
  item (31 ms worst measured), a writer killed with SIGKILL loses only what its log had not written. A reader at 60
  frames per second leaves append time unchanged (`eventfull_benchmarks store-live`). Recovery of a stopped writer's
  run and `Store::memory` are CORE-72.
- 🚧 **CORE-72 store-on-ww-tape-writer**: eventfull_store writes through ww_tape's own writer (P2555#16nov-1143). Each
  chain is a ww_tape `PieceChain` (`chain.rs`), cut by its `cut_due` and `cut_now`, closed by `close_as`; the chain
  keeps only what it wrote of the describe state. Recovery (`recover.rs`): `RunWriter::recover` and `Store::recover`
  (journalled finished, not complete) end a run whose writer stopped, a user's command, never automatic. A writer holds
  `<run>/writer.lock` while it lives (removed at the finish), so a run another process still writes is refused
  (`RunRefused::Writing`). Each unfinished piece is resumed by ww_tape, refused (`RunRefused::WouldDrop`, nothing
  written) where that would drop more than one block cut off by the end or zeros; the describe state is read back from
  the shared chain's records; the live log's items past each events track's last chunk are sealed into a new piece with
  summaries of its own; every chain closes after a `Recovered` fact, not aborted. A run cut inside its first describe set has no
  run record and is refused. Tested: a run cut at every block boundary and inside the next block recovers exactly what a
  prefix read took; an own series chain across cuts; damage with data after it; a live writer; a store recovering
  another session's run (`tests/it/recover.rs`). Still to come: describe changes as ww_tape describe additions (waits on
  ww_tape merging an addition without re-encoding the whole set, P2401#16nov-2024). The memory store moves to the
  project file (tpm P2555 `project-file.md`): one memory sink per file there.
- 🚧 **CORE-48 late-events-backfill**, store side: an item that starts before its track's newest sealed item goes
  to the run's one backfill run, made with the first one, whose run record names the live run as its input; it
  takes every item, however late (CORE-71, `write.rs`). The timeline reads a run with its backfill run as one
  layer, late items in place (CORE-70).
- ✅ **CORE-66 run-pointers**: current pointers of whole runs in the store journal (R2). Each session
  appends to its own journal file, made at its first entry, each run headed by a format entry; the store reads
  every file from where it stopped and merges them so the largest `(lamport, session, place)` wins per track and
  per run status, in any read order (`journal.rs`). A later start makes a collected run live again (a
  deterministic rerun). `Store::set_pointer` sets the layers of many tracks, `Store::set_current` makes a run the
  one layer of every track it holds (a rerun); both refuse a run that is deleted, not whole, missing a track, or
  aborted unless `Aborted::Allow` (`pointers.rs`). Run records list each track read with its identity and range
  (`TrackRead`); `Store::run_record` reads one back. Run ids are the record hash plus a nonce, 0 in
  deterministic mode (`RunOptions::live`). Snapshots read the journal, carry the pointers and drop layers of
  runs gone (`StoreSnapshot::missing`); subscribers get `Change::Journal` (`tests/it/runs.rs`). Layers with
  ranges are merged on read by the timeline (CORE-70).
- ✅ **CORE-67 run-gc**: `Store::delete` marks a run deleted, from any opener at any time; `Store::gc`
  removes deleted runs' folders, keeping one a pointer names, one this process holds or writes, and every input,
  at any depth, of a run kept or not deleted (`GcReport`, `Kept`). What gc can't read stops it: a journal that
  is damaged, unopened or says what this build doesn't know, a run record on its way that doesn't read. A run may
  not read a deleted run; a deleted run kept as an input can't be rerun or pointed at.
  `Store::collect_forced` removes one anyway on request, the journal records who read it, and
  `Store::missing_inputs` names what a run lacks. Every open holds `store.lock` shared; gc needs it exclusively
  and refuses while another opener has the root (`RunRefused::InUse`). Holds are counts in the process
  (`holds.rs`): reads, snapshots (live runs included), followed runs and writers with their inputs. gc decides
  under the state lock, works on files outside it, and compacts the journal into its own file after a folder sync
  (`gc.rs`). Anchors keep no run (R3).
- ✅ **CORE-70 timeline-layers-merge**: `Store::timeline` gives the timeline, every track's current layers merged on
  read (`timeline.rs`). A layer reaches its range, else what its run's record covers, else the run's extent of the
  track (growing while live); the newest layer reaching a tick owns it, found by one sweep over layer edges, and an
  item shows when its run owns its start (`merge.rs`). A read is a `Cursor` handing out `Batch`es: a chunk is
  decoded once its first start is due, about one per source at a time; a run's backfill runs are sources of its
  layer, overlapping chunks merging like layers (`parts.rs`). Every layer has a `TrackState`: present, partial (a
  backfill run gone) or missing (gone, no track, unreadable, another clock, unknown clock); a missing run owns its
  range, else the covers or per-clock extent the store journals at its finish (`JournalKind::Extent`, journaled only
  from files read whole and with at most `StoreOptions::extent_clocks_max` clocks, 4096 by default; readers take up
  to `EXTENT_CLOCKS_MAX`, 65 536, whatever the writer's setting; gc splits its times entries by bytes), else every tick, so older data never shows
  through it. A read reports `Hole`s (missing, backfill, damaged chunk cut to the ticks its layer owns) in start
  order with the items and goes on with what is whole; a part that fails to load ends the batch and is tried again
  by the next, parts out of order fail the read. An instant range holds the items containing its tick. Tracks hold
  their runs; a timeline reads a run when a track of it is first built. `Timeline::coverage`, `stale` (direct
  inputs, exact to track and range read; no pointer and unknown range are their own answers) and `join` (an overlap
  join of two runs as a cursor, refused for a missing run or two clocks) (`lineage.rs`). `set_pointer` refuses
  tracks and ranges on another or an unknown clock. A backfill run is known by the note the store writes into its
  files (`StoreNote::Backfill`), never by its record's shape; it is kept and deleted with its run
  (`Kept::Backfill`), and alone once its run is collected or gone. Opened runs kept LRU (`RUN_READERS_MAX`); one not
  finished while its files are unchanged, checked once per timeline. Property tests against naive models with spans
  and backfill runs, a fresh process reading the same timeline (`tests/it/timeline.rs`). Series tracks merge their
  samples by CORE-116.
- ✅ **CORE-71 backfill-any-order**: a run has at most one backfill run, and no item is too late (`ItemRule::TooLate`
  and `BACKFILL_DEPTH_MAX` are gone). The backfill run's tracks keep the reorder window, but their sealed chunks may
  overlap in time and come in any order of start, each sorted inside; its tracks write no ww_tape item tree, which
  takes items in order of start only (`events.rs`). The run's own tracks stay strictly ordered. A live track's
  `ChunkList` says whether its chunks overlap and sorts them by start once per snapshot for a read; streams give a
  run's open items where their first start falls (`parts.rs`). `TrackSnapshot::items` and `ChainReader::items` read
  overlapping chunks in order of first start and sort: at a bad chunk they give the items starting before it. A merge
  decodes a sealed chunk once, from its first item that may show (ww_tape's lower bound where the ends allow), as
  columns, each allocated once for the items up to the range's end and shrunk only when mostly unused, and makes each
  item when it hands it out. It allocates at most about `StoreOptions::read_alloc_bytes_max` (256 MiB
  by default), counted as allocated: held and parked chunks, and one decode's block and lz4 column. Past it the chunk whose next item comes last is let go, its place kept, and decoded again
  from there when due (`merge.rs`, `read/mod.rs` `decode_items`). `Cursor::stats` counts chunk decodes, items decoded,
  bytes read and decompressed, bytes held and the largest decode's buffers. A small range read decodes every chunk
  reaching into it, about the overlap depth, each read and its lz4 payloads column decompressed whole; `TimelineTrack::overlap_depth` says how deep a track's chunks overlap. Nested backfill runs written by v0.10.x still read (`timeline.rs`).
  Property test: items in any order and lateness read back in order, live and from the files; a heavy-overlap read
  stays within the byte budget, and 1000 overlapping chunks decode each item once, for all and for a small range
  (`tests/it/timeline.rs`). `eventfull_benchmarks store-overlap`, 1 M items and 1 M late ones (overlap depth 244):
  132 ns per item with the default budget, one decode per chunk, against 104 ns straightened; a 4 MiB budget decodes
  chunks again (0.22 decodes per item, 46 us per item). `eventfull_benchmarks store-live` shows the ordered path
  unchanged: append time per item equal to main's within run-to-run noise. `Store::straighten`, a call the application makes on the
  user's command, writes a finished run's events tracks merged with its backfill runs as one strictly ordered run:
  the run's record, an id hashed from the record and the note (a second straighten returns the run), its clocks, maps and track definitions, and `StoreNote::Straightened`.
  It refuses unless every chain of the run and its backfill runs reads whole (`RunRefused::NotWhole` names the
  file). Aborted or recovered sources may be straightened: an aborted one makes the new run aborted, with `STRAIGHTENED_FROM` and
  their reasons; else a recovered one makes it close after a `Recovered` fact. The pointer rule for aborted runs applies to it. Nothing is deleted and no pointer moves. The new run replaces the events tracks only, and item ordinals
  change: each events track gets two origin tracks typed by `eventfull_core`'s embedded bundle, one `OriginStretch`
  per stretch of items from consecutive items of one run, in order of the new ordinal (`StoreNote::OriginMap`) and of
  the source (`StoreNote::OriginBySource`, sorted in batches spilled to the root's `scratch` folder), so a reference
  taken before resolves after (`Store::item_straightened`) and back (`Store::item_origin`) by a binary search over
  chunks, decoded chunks and probed first stretches cached under `StoreOptions::origin_cache_bytes_max` (`origin.rs`); a straightened run
  that doesn't read whole is refused (`RunRefused::NotWhole`), never answered "no such item". A completed
  straighten journals `JournalKind::Straightened`, kept by gc while the new run lives, so a reference resolves after
  the sources are deleted and collected. `set_current`
  of it moves the events tracks' pointers (`Straightened::events`); origin tracks take no pointer
  (`RunRefused::OriginTrack`) and are read through the run; series tracks and their
  pointers stay on the run (`Straightened::series_left`), and delete refuses while a pointer names the run. A
  straighten that stopped or failed leaves a part run under its id: the next straighten of the run removes it, under
  its writer lock, with its scratch folder, and writes it again; gc removes scratch folders left by straightens that
  stopped (`GcReport::scratch_removed`)
  (`straighten.rs`, `tests/it/straighten.rs`).
- ✅ **CORE-85 final-items**: an events track's reorder window W is set per track (`EventsOptions::window`, the run's
  `RunOptions::window` by default, 64). An open item is final once W later items exist, at once when W is 0; an item
  starting before the newest final one goes to the backfill run, one at or after it goes in after every item with
  its start, so a final item never moves. W is at most `REORDER_WINDOW_MAX` (4096); a backfill run's track seals by
  count and bytes past W like any other. A state track is read by tick and has no stable items; a put before its
  newest stays in the run and is counted late. `TrackSnapshot::stable_items()` counts the sealed and final open items, stable in the
  writer's process; `durable_items()` those also in the files (live log records written), which a crash keeps. A
  follower's are the sealed ones (and a state track's), a backfill run's open items are never final. Late items are
  counted per track (`late_items()`, `RunFinished::late_items`), in memory only (`events.rs`, `live.rs`;
  `tests/it/window.rs`: stable prefixes nest under random interleavings, the late boundary, state tracks, the
  largest window, a backfill run's byte cap, a follower, a crash with a record waiting; `live.rs` unit test: the
  durable count across the log's switch-off; `tests/it/live.rs`: a naive model at every step).
  Relations design: tpm `prj/P2555-eventfull/design/relations-format.md` (*The stable prefix*).
- ✅ **CORE-73 provisional-item-names**: an item gets an `ItemRef` only once its chunk is sealed; one still open,
  in a run or its backfill run, gets a `ProvisionalItem` (`item_name.rs`). `TimelineItem::name` and the join's
  results are an `ItemName` (sealed or provisional); `TimelineItem` carries no raw ordinal. A provisional names the
  item for the read that gave it, has no conversion into an `ItemRef`, is no wire type, and no place that keeps a
  reference (anchors, `based_on`, origin tracks, origin lookups) takes it; a straighten refuses an item still open.
  `Store::resolve` finds it again by its start, its place among the open items with that start and a check of its
  end, flags and payload: the `ItemRef` once sealed, a fresh provisional while open, or gone. A sealed late item's
  `ItemRef` names its backfill run, which `Store::item_straightened` resolves after a straighten.
- ✅ **CORE-74 tape-format-1**: eventfull_store on ww_tape format 1 (tpm P2555#17nov-1455). Each chain holds the run's
  ww_tape `Definitions` beside its writer, under the same lock (`chain.rs`); the writer puts a definition before the
  data that needs it, so a piece holds only the tracks it has data of, with their clocks, maps and bundles. The run
  record, manifest, notes and abort reason are typed-item puts in every piece. The producer and layout are writer
  options (own series chains aligned). An events track
  with `TrackRepeat::State` puts each item (instants, no flags), and each new piece puts its item in force again;
  `ChainReader::state_at` reads it. Every reader shows its items: a live snapshot and a follower as open items, the
  timeline from the files as an open part (suspect where a lost put may have ended a state), a straighten as puts. A push of the payload in force at a later tick writes nothing: the state keeps
  its first tick. The live log counts on the reserved clock `u32::MAX`; the journal defines its
  entry type. A prefix read takes each piece's definitions from its index (`TapeReader::definitions_at`) and passes
  over a bad block of puts as damage (`read/mod.rs`): a `state_at` read that a lost record of the track may change is not `whole`. A run of another ww_tape format (v0.12.1 and earlier wrote format 2) is
  refused by name and version (`RunRefused::OtherFormat`) by reads, pointers, timelines and gc, never shown as holes. A track
  with no data is defined in no piece: the manifest lists it, a timeline layer and a pointer take it as present and
  empty, and a straighten numbers the clocks its files define anew, by key. Tested: `tests/it/chains.rs`, `tests/it/recover.rs` (state tracks
  across cuts and recovery), the whole store suite. Live in-process reads take a chunk's offset from what ww_tape's
  `write_chunk` placed (ww_tape TAPE-2).
- ✅ **CORE-81 tape-layout-change**: eventfull_store on ww_tape 046e724, the format change of TAPE-7, TAPE-8 and
  TAPE-9 (still format 1: piece head rows of 96 bytes, finish rows of 136, index entries of 120, track owners and
  hashes, relations). Tracks are written with the piece's owner (zeros) and no relations yet (relations: CORE R2 of
  the relations design). A run v0.12.17 or earlier wrote reads as a piece head or finish whose CRC holds but that
  doesn't read: refused by name (`RunRefused::OtherLayout`, `Refused::OtherLayout`) by reads in either mode,
  pointers, timelines and gc, never read in part; before, a prefix read showed no tracks and a salvage read the old
  bytes as data. Such data is written again, not converted. Where ww_tape now does what the store did weaker: a
  salvage read takes neither of two good blocks of one seq with other bytes (ww_tape's Resync `FileError::Conflict`):
  both are damage, the chunk taken first is let go (`read/mod.rs`); before, the open failed. A straighten verifies every
  finished piece (`ChainReader::verify_pieces`, ww_tape's `TapeReader::verify`: content hash, index against the
  walk, relation order) before it copies, where it looked only at damage and the chain's ends. The journal's lock is
  ww_tape's writer lock (one writer per file); the store's own `try_lock` beside it now collided with it. Tested:
  `runs.rs` (`a_run_of_the_layout_before_the_format_change_is_refused_by_name`, fixture `tests/fixtures/v0_12_17`),
  `salvage.rs` (`a_salvage_takes_neither_of_two_chunks_of_one_seq`), `straighten.rs`
  (`a_run_whose_piece_does_not_verify_is_not_straightened`). Open: two chunks of the same items found twice are
  deduplicated by first item, the first kept, where ww_tape's range hash tells a copy from another chunk by its unit
  hash; a salvaged chunk's unit hash is not its intact copy's, so that check needs the chunk's intactness first.
- ✅ **CORE-82 open-chunk-reparse-check**: on ww_tape 046e724, `eventfull_benchmarks read-path` "newest 2000 items
  from a new snapshot per frame", `reads().iter_items` over the open chunk cost 33 to 39 ns/item against 14.5 to
  17.7 on v0.12.17. Not a parse: the open chunk is columns in memory that no ww_tape read touches, and a snapshot and
  its reads take about 2 us. The open items' path (`ItemsIter::next`, `next_held`, `open_item` and helpers in
  `read/events/mod.rs`) was the same code, no longer inlined once the crate graph changed (bisected to c5514b6); marked
  `#[inline]`: 21 to 25 ns/item against 41 to 50 before and 15 to 24 on v0.12.17 (A/B, load 28, 19 Nov 2026).
- 🚧 **CORE-83 relation-contract**: eventfull_core's part (R2) of the relations design (tpm
  `prj/P2555-eventfull/design/relations-format.md`, rev 3). `InputCheckpoint` (with `OpenRead`, `RangeHashed`): one
  reader of a run's input read up to a point, an item of the run's lineage track: the source run and track id, the
  reader's number, the whole chunks read (`first..end`), their range hash (ww_tape `TapeReader::range_hash` from
  `TrackHash::START`, with the chunks stated and read, or why none), the tail read past them, the late items found
  there and the source's own, whether it was written at the finish (CORE-87). `LineageOff`: a run that read inputs
  without its lineage. `RunRecord::aliases`: the ids a copied run had, a `#[default]` trailing field,
  so older records read with none. A checkpoint or relation target names `(run, track id)`: exact for runs eventfull
  writes (owner zeros), absent for a ww_tape file whose tracks carry owners (a typed error when resolved, R3). Late
  notices are a runtime type of the store (R3), not wire. Tested: `eventfull_core/tests/it/round_trip.rs`
  (`input_checkpoints`, `a_run_record_reads_across_its_aliases`). Next: R3 in eventfull_store (W per track,
  `stable_items`, relation values and breaks, range-index search, lineage track and checkpoints, late notices).
- 🚧 **CORE-87 input-lineage**: a producer reads its inputs through its run's writer and the run keeps their lineage
  as it goes (R3-3, relations-format.md *Lineage as the decoder goes*). `RunWriter::open_input` gives an
  `InputReader` (a reader number per call): the source's items by ordinal up to its final items, past them only with
  `InputOptions::past_stable`, which a run whose relation values (stored or for an index only) point into that source
  is refused (`InputRefused::PastStable`, either order). `RunOptions::lineage` (on by default): the store-owned events
  track `LINEAGE_TRACK` gets an `InputCheckpoint` per reader with something new at every piece cut, after
  `checkpoint_chunks` source chunks (64, at least `CHECKPOINT_ITEMS_MIN` items), after `checkpoint_interval` of the
  writer's clock (10 s), and at the finish (`at_finish`). A checkpoint states what was read, never what output was
  derived from: whole chunks `first..end`, their hash (`RangeHashed::Folded` with the chunks stated by the source's
  writer at seal), the tail read past them, the late items found and the source's own late count. Off, the run notes
  `LineageOff` when it opens an input.
  `run_lineage` reads it back: per reader how far it is covered and whether reads after are known
  (`ReadsAfter::Unknown` after a crash). Code: `crates/eventfull_store/src/input.rs`, `write.rs`
  (`Core::write_checkpoints`). Tested: `tests/it/input.rs`, `input::tests`. The fold reopens the source's piece:
  reads 64 items at a time stay flat without lineage; with it they grow with the source for chunks of 64 items and
  less (bench `inputs`) until a chunk's stated unit hash comes with its place (ww_tape `Placed`). The reverse lineage
  map and aliases (`claims.rs`): `Store::read_by` gives the runs whose lineage names a run's track as read (a run
  begun here from each input it opens, `StoreWriter::open_input`), by its id or an alias, and apart the runs whose
  records only declare it; `Store::claim` and `claim_record` give the run claiming an id or a target's record,
  `Claim::None` or `Claim::Ambiguous`, never one picked. Learned at registration and, once per run, for the runs the
  journal names (a run another process writes again until it finishes); no run folder is listed per query. Tested:
  `tests/it/claims.rs`. Verification (`checkpoints.rs`):
  `Store::verify_lineage(run, ChunkChecks)` checks each checkpoint against the run claiming its source: `StatedEqual`
  by the source's index (`Overview`), `ProvenEqual` once each unit hash is proven from its bytes (`Strict` verifies
  the source's pieces whole), `Changed { proven }`, `Damaged` (a piece that doesn't verify, a chain with a piece
  lost), `Absent` (`Gone` with its head pieces or the whole run as the journal says, `Unresolved`, `Ambiguous`,
  `ForeignOwner`); `Unchecked` ranges: `NotRead` (between checkpoints), `LineageGone` (with the run's own head
  pieces), `LineageDamaged` (across lineage items that don't read). The lineage track is read a chunk at a time:
  items that don't read, undecodable ones and readers at or above `INPUTS_MAX` are `LineageFault`s, and the
  checkpoints after them stand. Reads after the last checkpoint and stale reads past the final items are reported
  apart, never acted on. A source track with an owner is refused as an input (`InputRefused::ForeignOwner`). Named
  limits: `ALIASES_MAX` aliases per record (`RunRefused::AliasesAboveMax`), `CLAIMANTS_LISTED_MAX` claimants listed
  with the count of all. Tested: `tests/it/checkpoints.rs`, `checkpoints::tests`, `input::tests`.
- 🐛 **CORE-90 collected-source-forgotten**: a checkpoint whose source run was collected reads as `Unresolved`, not
  gone: gc compacts the journal to a snapshot that leaves collected runs out (`journal.rs`, `snapshot_entries`), so
  the store no longer knows the run existed. Shown in `tests/it/checkpoints.rs`
  (`a_source_the_store_knew_is_gone_never_unresolved`).
- ✅ **CORE-88 index-only-late-refusal**: a track with a relation the store can't build yet (values for an index
  only, `RelationValues::IndexOnly`, until R4) is refused when it is added, with `DescribeError::RelationNotBuilt`;
  it was accepted and then failed the chain's next describe flush and every later write. Code:
  `crates/eventfull_store/src/describe.rs` (`check_alone`). Tested: `tests/it/relations.rs`
  (`a_relation_not_built_yet_is_refused_when_its_track_is_added`).
- ✅ **CORE-84 fork-held-locks**: a child process forked at the wrong moment (an application spawning a process, a
  test harness running a test binary) held copies of every descriptor until it execs, and with them every `flock`
  (P2555#18nov-2253). The project file is the only lock now (CORE-121): ww_tape_fs locks it by the kernel's lock on
  the open file and gives the lock back in a forked child, so an open right after the writer is dropped recovers
  the run while the child lives (`tests/it/recover.rs` `a_child_forked_without_exec_holds_no_project_lock`).
- ✅ **CORE-86 count-over-lost-chunk**: `EventReads::count` says lost chunks' ordinals apart from `items`, the
  items held (what a walk and segments give): `lost` and `lost_spans` for those certainly inside the range,
  `lost_at_ends` for stretches at its ends whose items may start inside or outside (P2555#19nov-0157; the directory
  keeps its gaps, `read/directory.rs` `gaps_in`, and counts those between the range's end chunks without a walk;
  `lost_stretches` is exact, `lost_spans` lists the first `LOST_SPANS_MAX`). A lost last chunk, which leaves no gap,
  comes from the reader (`ChainReader::lost_tail`): lost to the furthest end its item tree, an index entry or a chunk
  head names. Damage after the track's last chunk that no head or index ties to a block is `tail_damage`, apart: the
  track may go on there, and it never counts as lost items; `tail_damage_places` counts them all, the list holds the first
  `LOST_SPANS_MAX`. A block that fails its whole-block check (an index, a summary) can't be tied to its kind: ww_tape
  gives no read of such a block's head, so its bytes count as `tail_damage` unless an index lists them. Count reads at most the two end chunks and a damaged one fails it with
  its damage, whose `ordinals` name the chunk's items (`Damage::with_ordinals`, set where a chunk entry is known; the
  directory keeps its 64 B entry by building the damage on demand); `node` reads the chunks of its two end leaf blocks, up to 8 an end at 256 items a chunk. Tested:
  `read::events::tests` `a_lost_chunk_is_never_a_smaller_count`, `a_lost_last_chunk_is_never_a_smaller_count`,
  `lost_spans_are_bounded_and_counted`, `tests/it/salvage.rs` `another_tracks_lost_chunk_is_never_a_tracks_lost_items`,
  `a_salvaged_chunk_of_another_track_is_never_damage_after_a_tracks_end`, `tail_damage_lists_the_first_places_and_counts_all`,
  `tests/it/recover.rs` `a_lost_last_chunk_before_the_live_log_costs_no_item`, `count_and_node_read_only_the_end_chunks`,
  `a_damaged_end_chunk_fails_count_and_node`.
- ✅ **CORE-89 follower-lost-tail**: a followed run's snapshot count says the follower's damage after a track's last
  chunk as `tail_damage`, as a reader of the files does: the walk stops at a block that doesn't read and the rest of the
  file is damage no block is known to own (`follow.rs`, `TrackSnapshot::reads`). Tested: `tests/it/follow.rs` `a_followers_count_says_the_damage_after_a_lost_last_chunk`.
- 🐛 **CORE-75 live-hammer-append-slower**: on ww_tape format 1, `eventfull_benchmarks store-live` with one writer and
  a reader snapshotting without pause appends at 233 to 337 ns per item, against 167 to 170 ns on v0.12.1 (gpd-omarchy,
  load 5 to 6, 17 Nov 2026). Every other case, 4 and 16 writers included, is within noise. Suspected: ww_tape's
  `write_chunk` and `write_block` read back and decode each block they are handed, under the shared lock; looked at in
  ww_tape, nothing to change here. On ww_tape 99ed211 (no re-decode in `write_chunk`), load 1.0 (1 min) and 6.7
  (5 min), 17 Nov 2026: one writer with the hammering reader 159 to 296 ns against 238 to 328 on v0.12.1, no longer
  slower; one writer without a reader 130 to 162 ns against 107 to 109, to be measured again at a lower 5-min load.
- ✅ **CORE-76 series-chunk-grids**: on ww_tape 99ed211 (TAPE-3) each series chunk's head carries its samples'
  `SeriesGrid` and scale, and a series track is a stream track with no records: no segment puts, no state policy
  (`series_writer.rs`). A gap starts a new grid more than a period after the last sample, else
  `SeriesError::GridTooClose`. `ChainReader::series_timeline` builds the grids from the chunk heads alone and names
  each chunk whose head doesn't read or that the timeline refuses as `Damage` (`read/mod.rs`). `samples` stops at (prefix) or
  leaves out (salvage) such a chunk. Tested:
  `tests/it/series.rs` (grids, gaps, a damaged head, an overlapping chunk), `tests/it/fixed_rate.rs`.
- ✅ **CORE-77 packed-event-reads**: reads of an events track on its packed chunk bytes, nothing decoded ahead
  (tpm P2555#13nov-1920c). `EventReads` (`read/events/mod.rs`), from `ChainReader::event_reads` or
  `TrackSnapshot::reads`: lower bound, last at or before (CORE-55), get by ordinal, times or payload alone, counts
  in a range by two lower bounds, iteration either way, `scan` a decoded group at a time, and the summary node of
  any ordinal range from group headers and group flag ORs. A chunk is checked and parsed once and kept parsed up to
  a byte budget. The stored item tree reads by level with `ChainReader::event_tree` (`read/event_tree.rs`), the
  stored-tree walk shared with series summaries. A track whose chunks overlap (a backfill run's) is refused
  (`Refused::UnorderedTrack`), as is a track of another kind. A bad chunk, or one whose head differs from its
  directory entry, is `StoreError::Damaged` for each query that reaches it, in either read mode; lost chunks are gaps
  every query steps over. A state track's suspect items stay suspect. Nodes are `EventSummary`, not ww_tape's type.
  Tested against a naive model: `tests/it/event_reads.rs` (equal starts, long spans, negative and extreme ticks,
  chunks of 128 to 4096, reorder window, live snapshots, damage, gaps, a stopped writer's log, a state track),
  `read/events/mod.rs` (entry and head that differ); on 10 M events by `eventfull_benchmarks event-reads`.
- ✅ **CORE-79 store-read-path**: the store's read path without repeated work (tpm P2555#18nov-0015b, RS7; verdicts
  P2555#18nov-1114). A `ChunkCache` holds each chunk as a `ParsedChunk`, its CRCs checked once and its columns parsed
  over its bytes (`read/chunk.rs`), counted as its block plus its lz4-decoded payloads; `TrackSnapshot::items`, a
  snapshot's `EventReads` and the timeline's snapshot parts read it without checking its CRCs again
  (`ChunkCache::checks`, `EventReads::parses` count). Chunk items decode a group of 128 at a time with payloads walked
  in order. `iter_items` (batches of 16 doubling to 1024), `iter_times` and `scan` hold their chunk, parsed once past
  the budget. The chunk directory (`read/directory.rs`) is shared per chunk list or per chain reader and track, kept at
  each seal in segments of 64, a failure kept. It carries level-0 item tree nodes (`LeafNode`, 2048 items: the stored
  tree's for a chain, the writer's split at chunk edges for a snapshot), so `EventReads::node` reads chunks only outside
  whole nodes; `EventReads::leaf_edge` puts a slice edge on a node edge. Every read that takes a chunk's items
  (`EventReads`, `ChainReader::items`, the timeline cursor's snapshot and chain parts, the cache, followed runs) goes
  through one check (`read/check.rs`): CRCs, head against index entry, columns. What it finds moves the chunk's verdict
  forward (unverified, intact, failed, salvaged, damaged) in one table per run root, known by the runs folder's device
  and inode, kept for the process's life (`verdicts.rs`, `VerdictTable::of_root`, `Store::verdicts`), keyed by run,
  track, first item and backing, shared by every store of the root, every reader by the index (`RunReader::open` in
  Prefix and `RunFollower::new` alone too), snapshot and opened run, across a live run's hand-over to its files; a
  salvaging reader and a `ChainReader` of bytes keep a table of their own. Verdicts are of the piece files read: a
  reader takes each piece file's device, inode, size and change time at open, and files replaced, gone or written again
  in place (only an unfinished piece may grow) start a new generation of verdicts and marks, unverified, the store's
  stale open files closed (`VerdictTable::generation`, `OpenFiles::look`); a reader opened before keeps its own and its
  old entries (a chunk it hasn't read answers damage, never the other recording's items), and `VerdictTable::forget` is
  public for a restore byte for byte. The readers of one generation read one index: a verdict keeps the entry it was
  first judged by, and a reader whose entry differs is refused (`Refused::EntriesDiffer`). A copy that fails is let go
  (`check::Keep`: a verify keeps no copy) and the piece read once more; a read not made is no damage. A failing check
  that doesn't salvage records failed; a salvaging read records salvaged, or damaged when nothing was salvageable. What
  a read answers follows from the verdict and its mode alone (`Verdict::answer`: prefix reads stop at failed and past,
  salvaging reads only at damaged), so the order of reads never changes an answer. A damaged verdict is final; damaged
  bytes stay in the file as they are: the store never repairs, rewrites, truncates or drops a damaged chunk; it reports
  it and reads around it. Verdicts are in memory only, kept for every chunk seen until the run is deleted, collected or
  straightened or its folder is made again (`VerdictTable::forget`): `VerdictTable::run` lists a run's, and
  `ChunkVerdict::record` gives `eventfull_core::ChunkVerdictRecord` for an application's own track. Two chunks claiming
  one first item share a verdict. The rule: a query says of a chunk only what reads found out about it, never something
  that depends on its range; damage once found shows at every zoom and in every reader of the table.
  `ChunkChecks::Overview` (default) takes unverified chunks, a chunk written here too, from the nodes, counted in
  `EventSummary::unread` and `EventCount::unread` (`EventReads::count` follows `node`'s rule); `ChunkChecks::Strict`
  checks the unverified ones first; `EventReads::verify` is a check now: it reads every chunk of a range again from its
  backing, an intact one too, so bytes gone bad after a good read are found, keeping nothing parsed
  (`check::Copy::Backing`). `len`, `extent`, `latest_end` and the ordinals are index facts, read from entries alone.
  Iterators look at a held chunk's verdict before each item, `scan` at each batch, the timeline cursor at each decode
  group of 128 items. `items()` and column reads take the chunk directory without its leaf nodes, built at the first
  `node`. Ranges of chunks are judged a segment of 64 verdicts at a time from per-segment counts. A snapshot copies only
  the open items changed since a copy no snapshot holds, and a seal drops the copies (`live.rs` `OpenCopy`). Memory per
  chunk of 4096 items: a 64 B entry, 20 B of place, items and verdict cell, 2-3 leaf nodes of 48 B, block summaries over them
  (CORE-81, at most two 48 B entries per leaf node), and 21 B in the
  table until the run is forgotten; a root's table goes once its path names another folder. Left: new reads over a finished run check those chunks again (no parsed cache on
  `ChainReader`); a short run of payloads in the middle of a chunk is looked up item by item, as ww_tape's payloads walk
  only from the first item. Series reads answer by the same verdicts (`read/series_reads.rs`, `SeriesReads`): `samples`
  go through the one check, which for a series chunk wants a samples column; summaries judge only the chunks of their
  range, at every level, as samples do: a stop where samples stop, the unread ones counted (`SummaryRead::unread`) or
  checked first (`Strict`); a node over a chunk found bad (salvaged too) or refused by the timeline is left out
  wherever the chunk lies, its part of the range uncovered, so nodes and uncovered parts tile the range; an overview
  reads no chunk, heads included: summary blocks and verdicts only. Samples, `Strict` and `verify` read their range's
  chunks and build the timeline up to the range's end (the heads before it, never their bodies; a grid is judged
  against the chunks before it), each head once per reader; `verify` checks now. The timeline records its findings as
  verdicts: a head that doesn't parse and a refusal of one, the chunk's bytes through the one check first, fail the
  chunk for every shape and reader, so a range strict or verify found clean stays clean until its bytes change. A salvaging summary covers only samples a
  chunk it found holds. `series_timeline` damage is of heads alone. Tested:
  `tests/it/damage.rs` (`agreement`: the review's probes, held chunks, verify and the cache, two stores of one folder),
  `tests/it/verdicts.rs` (the fourth review's probes: unread counts, tables outliving stores, readers on a folder alone,
  a symlinked root, a run folder made again, bit rot found by verify), `tests/it/series_verdicts.rs` (summaries and
  samples agreeing, strict, verify, a lost head, a chunk a salvaging reader finds damaged, a restored copy, the sixth
  review's edge nodes, salvaged chunks, heads hurt in flight, refused chunks, no samples column, a run written again,
  three channels; the seventh's overview reading no chunk, refusals and bad heads unread until found; the eighth's
  strict and verify finding a refusal before any samples read; a proptest of every series shape, a refused chunk and
  clean ranges staying clean), `tests/it/live.rs`, `tests/it/store.rs` (damage
  kept across hand-over and reopen), `read/events/tests.rs` (proptests: every query shape against every other, a mode
  per reader, wrong entries in real index bytes, a store's run through snapshot, hand-over and reopen; walks holding a
  chunk while another reader finds it bad; prefix and salvage reads in either order; transient failures; damage final),
  `merge.rs` (a held part found bad), `verdicts.rs`, `read/directory.rs`, `read/chunk.rs`, `write.rs`, `live.rs`; timed
  by `eventfull_benchmarks read-path` and `series-read`.
- ✅ **CORE-149 times-apart**: a read of item times takes no payload (tpm P2555#2dec-2351). A chunk of 128 KiB or more
  gives a times-only read (`iter_times`, `scan`, `times`, `start`, `lower_bound`, the segments' cut) its head and time
  columns alone (`ChunkTimes`, `read/events/timed.rs`). They come from the times the `ChunkCache` keeps apart from the
  bodies under their own budget (`ChunkCache::times_budget_bytes`, `StoreOptions::chunk_times_bytes`, 32 MiB), else
  from the body held, else from a prefix of the block: its head and the payload segments of its time columns, each
  checked against its CRC (ww_tape READ-9). A prefix that doesn't read sends the read to the body through the one
  check. Times kept apart answer as the chunk's verdict does; strict checks read a chunk not yet checked whole first.
  On lagoda1337's broadcast (zyablik zoom bench) pans at 988 s to 7910 s spans went from 350 to 2916 ms to 18 to
  20 ms. Tested: `tests/it/times_apart.rs` (bytes fetched, the cache's two budgets, rotten payload and time segments,
  strict checks).
- ✅ **CORE-80 residency-read**: what of a track is where, for the thin strip along a lane (tpm P2555#18nov-2042, the
  store half): `EventReads::residency(ticks, columns)` and `SeriesReads::residency(samples, columns)` give per column
  the chunks in RAM (a chunk cache, the reads' own parsed chunks, pieces in memory, the open items), on disk and
  checked, on disk and unread, and found bad (`ResidencyColumn`, worst first by `state()`), in `read/residency.rs`.
  Reads nothing: the chunk directory, the verdict table every read records in and what is held; O(log chunks) a
  column, a sixty-fourth of the range's chunks (`Directory::tally` from per-segment counts) and the chunks held there.
  A view compares `residency_version()` (the track's verdict changes, the cache's and the reads' kept chunks) and asks
  again when it differs; a new snapshot's reads, again. Tested: `tests/it/residency.rs` (a finished run, a live run
  through the cache and its open items, pieces in memory, no piece read, a proptest against a model of reads, rot,
  verify and new reads), `series_verdicts.rs` (`series_residency_shows_what_reads_found`), `read/directory.rs`.
- ✅ **CORE-91 group-sums-apart**: the sums of each chunk's ordinal-aligned blocks of 128 items are kept apart from
  the chunk bodies, in a store per verdict table (`read/group_sums.rs`: 32 bytes a block, at most
  `StoreOptions::group_sums_bytes_max`, itself at most `GROUP_SUMS_BYTES_MAX` of 64 MiB, least recently used out,
  `Store::group_sums` counts it), filled by the writer at seal and by the first parse of a chunk read from files, served
  only while the chunk's verdict answers items (strict reads check a chunk first; a block over chunks no read checked
  counts them unread). A cut of blocks between 128 and 2048 items reads no chunk body, warm or cold, whatever the chunk cache holds;
  `node` takes whole blocks of 128 from it too, counting their chunks unread; a lower bound past a chunk's last start
  reads no chunk (tpm P2555#19nov-1104). Tested: `read::events::tests::a_cut_of_128_item_blocks_parses_no_chunk_after_the_first_frame`,
  `tests/it/live.rs` `a_live_cut_of_128_item_blocks_parses_no_chunk`, `read::group_sums::tests`, `tests/it/verdicts.rs`
  `segments_from_kept_sums_count_unchecked_chunks_unread`, `the_kept_sums_stay_under_the_store_setting`. Bench: `read-path`
  `sweep` with `SWEEP_BUDGET` below the window.
- ✅ **CORE-94 read-explain**: what a read stands on, for the debug overlay (TL-68) and tests, in `read/explain.rs`.
  `EventReads::explain(ticks)` and `SeriesReads::explain(samples)` give the range's chunks (`ChunksExplain`): ordinals,
  ticks, source and offset, bytes, raw-over-stored ratio, state (RAM, disk, unread, damaged) and, for a chunk the
  reads hold parsed, its codec; the unread, lost and damaged stretches with their places; the open items; for a series
  the summary blocks per level. Stretch lists stop at `EXPLAIN_STRETCHES_MAX`, beside the full count; chunks are
  grouped per column (CORE-96). Reads nothing: the directory, the verdicts and what is held. `EventReads::counters()`
  gives parses, bytes
  fetched, summary pieces and kept bytes, a failed check's fetch counted too; `Answered::of_segment` and
  `SeriesColumns::answered` name the level that answered (items, sums of 16 or 128, item tree, entry, series nodes and
  their group). Tested: `tests/it/explain.rs`, `series_verdicts.rs` `a_series_explain_lists_chunks_and_summary_blocks`.
- 🚧 **CORE-92 async-handles**: track handles for async code (tpm `prj/P2555-eventfull/design/async-handles.md`).
  Built, the reader half: `Subscription::poll_changed` (a `Look`: changes or the store gone; a subscription's flag
  keeps one task waker, woken at the next raise, `store/src/notify.rs`) and `Subscription::poll_items` (an `ItemsWait`:
  reached, closed below the count with its count, no such track, read the files, writer gone, store gone) over
  `core::task` only. A live track keeps its own item waits (`TrackWaits`) and, per `Count` (sealed, stable, durable;
  `LiveTrack::counts`), the lowest count waited for in an atomic: a push below every one costs three loads and takes no
  store-wide lock. A wait is woken only when its count is reached (at a push, a seal, or a write of the live log, after
  the run's shared lock is let go), its run closes, its writer is dropped or the store goes; it leaves the
  subscription's flag alone. A poll reads no file: a run closed here answers from its counts at the close, kept in
  memory; one the store holds no count of answers `ReadFiles`. Waits on followed runs and on backfill runs not made yet
  are looked at after each refresh. The crate `eventfull_async` wraps them as runtime-neutral, cancel-safe futures
  (`changed`, `items`) and a stream (`changes`); a dropped future lets go of its task. Reads stay synchronous.
  Planned: the writer half, a writer thread per chain with room per track and `try_push` (tpm P2555#19nov-1314), and a
  cursor stream (P2555#19nov-1315). Tested: `eventfull_async` `tests/it` (hand-polled wakes, a wait woken only at its
  count, two waits at their own counts, a seal, drops, the latest task, a close, a dropped writer, the store gone; tokio
  with pushes from the test's thread), `store::tests` (a change and a push inside a poll's window by a pause point, a
  durable wait woken by a tick's log write with the shared lock free, a reached wait off the list),
  `notify::tests::a_stored_task_is_woken_once_at_the_next_raise_and_let_go`. Bench: `eventfull_benchmarks blocking`
  (push cost per item wait on its track).
- ✅ **CORE-93 hub-raise-per-subscriber**: a raise of the store's hub while every subscriber's flag is raised already
  costs one atomic load and allocates nothing: the hub counts the flags that are clear (`store/src/notify.rs`). Before,
  every push collected and visited every subscriber: 3.5 us a push at p50 with 256 subscribers that never look, 190 ns
  with none (`eventfull_benchmarks blocking`). A take counts its flag before clearing it, so the count is never too low
  and no raise skips a clear flag. Tested: `notify::tests::a_raise_with_every_flag_raised_visits_no_subscriber`,
  `a_dropped_subscriber_whose_flag_was_clear_leaves_no_count`, `a_take_held_after_its_swap_loses_no_other_subscribers_raise`
  (a pause point inside a take), `no_subscriber_sleeps_with_an_unseen_raise_while_others_look` (8 threads looking beside 2 raising).
- ✅ **CORE-95 read-time-counters**: the time the store's reads spend in piece file reads and in parses (a chunk block
  checked and split, items decoded, a run of items for an event read, a summary block decoded or its nodes taken,
  samples decoded), with the reads' bytes and counts, summed over the process while a `Counting` from
  `count_read_times(clock)` lives (`read_times.rs`, `ReadTimes::now`, `since`). Opening a chain counts as reads only.
  Time comes from the `LiveClock` given, so tests set it. Off by default: a relaxed load per read or parse; on, two
  clock reads and three atomic adds. What a frame's store read and parse time is in the self-performance tracks
  (TL-69). Tested: `read_times.rs` tests, `tests/it/read_times.rs`.
- ✅ **CORE-97 chain-refresh**: `ChainReader::refresh` follows a chain still being written, in place, without
  opening it again (tpm P2555#19nov-1515), in `read/refresh.rs`. It walks the piece being written on from where its
  good bytes ended, as `RunFollower` does, and takes what an open takes: chunk and summary blocks, definitions, records,
  live log items; a block cut by the end of the file waits for the next refresh. `PieceSources::rescan` finds new
  pieces, read by their own index. Kept caches grow with the new chunks:
  the chunk directory and its leaf nodes (`Directory::add_nodes`), the series timeline on its next read. `Refreshed`
  names the tracks that changed and whether definitions did. A refresh after one more chunk reads 161 bytes with 100 or
  10 000 chunks before it; its allocations and time don't grow with the run (about 50 us and 85 allocations after
  10 000 one-second seals of 4 series and 1 events track). `PieceFiles::rescan` looks only at the next piece names, never
  lists the folder. A new piece relinks the chain's pieces, once per piece. A series timeline
  read takes the kept chunk list as it is, sorted, and `SeriesTrack::refresh` (eventfull_view) reads only the samples
  past those it saw. `ChainReader::samples` looks only at the chunks holding its range (`SamplesRead::chunks_visited`),
  so a followed lane's time doesn't grow with the run either. `ReadMode::Salvage`, a source gone, a chain that no longer links up in the order read, a
  block the walk can't place or a chunk older than its track's newest read the chain again whole
  (`Refreshed::reopened`). Tested: `tests/it/refresh.rs` (a live writer cutting pieces and adding a track, a copy grown
  97 bytes at a time: each step equal to a fresh open; bytes read; salvage; the same allocations, bytes allocated and
  bytes read after 100 and 3000 seconds of many pieces), eventfull_view `tests/it/follow.rs` (`SeriesTrack::refresh`:
  the same allocations and bytes read after 100 and 3000 seconds, on `eventfull_samples::series::LiveSeries`),
  `read::directory::tests::nodes_added_in_steps_are_those_added_at_once`.
- ✅ **CORE-98 memory-run**: a run kept in memory, bounded by bytes, for the self-performance recording (TL-69, owner
  decision Q253): `RunWriter::create_in_memory(run, options, MemoryBound { bytes_max })` (32 MiB default,
  `MEMORY_BYTES_DEFAULT`, at least `MEMORY_BYTES_MIN`, 1 MiB, else `Refused::MemoryBoundTooSmall`). No folder
  (`RunWriter::dir()` and `RunFinished::dir` are None, `RunWriter::id()` names the run), no writer lock, no verdict
  files, no live log and no checkpoint index blocks (what they recover after a crash goes with the process). Its one
  chain holds every track: every `SeriesChain` goes to the project's pieces; a late item goes to the run's backfill
  run in the same memory project, and a closed run reopens there (CORE-126). Its pieces are ww_tape `MemPieces`
  (`sink.rs`: `RunTapes`, `RunSink`, `RunSource`, `SinkError`; a piece reserves its cut and a quarter), cut at
  `RunOptions::cut` bytes, an eighth of the bound or `MEMORY_PIECE_BYTES_MAX` (1 MiB), whichever is least. At each
  cut the oldest whole pieces are dropped while the pieces hold more than the bound (`chain.rs`, `Ring`), so held
  bytes stay at most the bound plus the piece being written. What the writer and each reader keep per chunk, block,
  record or piece goes with its piece: live chunk lists, directories, verdict cells and group sums, the chunk cache,
  series blocks and relation caches. The bound does not cover what stays per track or definition, the caches' own
  bounds, open chunks, snapshots a caller keeps, nor the pieces a reader not refreshed since a drop still holds
  (`MemoryBound` docs). `RunWriter::memory_held` counts what is held and dropped; `memory_first_tick` names the first
  tick each track, or any track, still has. Ordinals count from a track's end, never lowered: a track whose chunks
  were all dropped keeps its count and its reads' `end_ordinal` (its `extent` is of items held: None), and
  `Dropped { items, last_tick_dropped, first_tick_held }` names what went, up to the start of its last dropped item
  (`TrackSnapshot::dropped`, `ChainReader::dropped`, `EventCount::dropped`, `ChunksExplain::dropped`); a reader takes
  its base from the first held piece's head. A read through an older snapshot of a chunk no cache holds answers
  `StoreError::NoLongerHeld { piece }`. A reader in the process reads it through `RunWriter::memory_chain`
  (`MemoryChain`, a `PieceSources` in memory whose source `i` is piece `i`, `PieceSources::first` the first held);
  `refresh` drops the dropped pieces in place (`read/refresh.rs`, `drop_front`), also when it fell behind the whole
  chain, at the cost of the segments dropped (`Held`, `Numbered`, `Pyramid::drop_before`). It reads the chain again
  whole only when it can't number the pieces held as an open would, holds live log or lost state records, or a
  source was cut back below its walk. A refresh takes what it found only at its end: one that fails leaves the reader
  as it was; a source failing while a new piece is indexed fails the refresh, never turns into damage. What a refresh
  keeps to undo is the walked piece's changed fields, not its entries. `verdict_cells` counts the verdict cells a
  writer or reader holds. Measured with the review's probe (writer and a reader refreshed each frame, 150 s, release, load about
  20; resident set above the baseline, heap growth per GiB dropped; no reopen in any run):

  | Bound | Rate | Resident set | x bound | Heap per GiB dropped |
  |---|---|---|---|---|
  | 8 MiB | self-perf | 39.8 MiB | 4.98 | 0.67 MiB |
  | 32 MiB | self-perf | 74.0 MiB | 2.31 | 0.75 MiB |
  | 128 MiB | self-perf | 189.3 MiB | 1.48 | 0.96 MiB |
  | 8 MiB | high | 28.1 MiB | 3.51 | 0.68 MiB |
  | 32 MiB | high | 64.0 MiB | 2.00 | 0.67 MiB |
  | 128 MiB | high | 185.9 MiB | 1.45 | 0.72 MiB |

  The heap grows only by the entry ww_tape keeps per piece cut (CORE-99). Before, at 32 MiB and the high rate, the
  resident set reached 13.7 times the bound in 20 minutes. Open: CORE-99, CORE-100, CORE-103. Tested: `tests/it/memory.rs`
  (held bytes within the bound and a piece, drops counted; a reader refreshed across drops never read again and equal
  to a fresh open at each step; a refresh that drops costs what a cut costs, with the bound and 8 times it; a bound
  below the least refused; a drop lets go of the writer's and a reader's verdict cells; a chain
  without its first pieces; the live chunk cache, also letting go of dropped pieces; the live lists after drops and
  `NoLongerHeld`; a track wholly dropped keeps its count and end ordinal in the writer's reads, a follower and a fresh
  open; a refresh meeting a read error, at any read with pieces cut every 4 chunks, leaves its reader whole; a
  reader behind its whole chain drops it in place; records of dropped pieces go; late items and own chains refused),
  `tests/it/refresh.rs` (a piece cut back under a reader; a reader opened on a long piece refreshes as one opened
  early), `live::tests` (a list cut short at the front),
  `verdicts::tests` (a drop lets the oldest cells go), `read::directory::tests`, `read::pyramid::tests`,
  `read::held::tests`.
- 🐛 **CORE-99 memory-run-piece-entries**: a run in memory still grows by about 0.7 KB per piece dropped, 0.7 MiB per
  GiB, past its bound: ww_tape's `PieceChain` keeps a `ChainPiece` with its track starts for every piece ever
  finished and has no way to let them go (tpm P2646#20nov-1222). Verdict cells, group sums and the caches, which grew
  the same way before, now go with their piece.
- ✅ **CORE-103 memory-run-quiet-definitions**: a fresh open of a run in memory keeps the definition of a track whose
  chunks were all dropped, as a follower does: since ww_tape 5d71ea7 each new piece starts with the definitions of
  the tracks it carries (`chain.rs`, `cut`). Test: `a_track_wholly_dropped_keeps_its_definition`.
- ✅ **CORE-127 reopened-backfill-read**: a run reopened in the store reads its backfill run's items while it is
  written, before a late item of the new session takes the backfill run again; the timeline used to show them only
  once closed (`timeline.rs`, `add_backfills_after`). Found by the model test (CORE-129). Test:
  `reopen::a_reopened_run_reads_its_backfill_run_before_its_next_late_item`.
- ✅ **CORE-128 backfill-track-numbers**: a late item of a reopened run reaches its backfill run under a track number
  and clock number of the backfill run's own; it was refused `TrackNumberTaken` when the two runs numbered their
  tracks differently (`Shared::backfill_track`). Found by the model test (CORE-129). Test:
  `reopen::late_items_of_a_reopened_run_reach_its_backfill_run_under_its_numbers`.
- 📋 **CORE-109 records-blocks-as-events**: an events track a writer puts in records blocks, not chunks (example_drive's
  `log` and `temp`, a slow track), reads as events: `ChainReader` keeps records only of state tracks, so
  `event_reads` gives such a track no items. The book's drive-hour shot leaves `log` and `temp` out until it lands
  (TL-79, TL-39).
- ✅ **CORE-110 lone-tape-prefix**: `ChainReader` in `ReadMode::Prefix` reads a lone tape, a closed piece a bare
  `TapeWriter` wrote without a piece head (example_rf's RF capture), as a chain of one piece by its index
  (`read/mod.rs` `is_lone`). A headless piece beside chain pieces, or one with a lost head, reads only in Salvage.
- ✅ **CORE-111 track-catalogue**: `Catalogue` gives `TrackFacts` per track identity a view shows (current pointers,
  plus tracks of runs being written that no pointer names): label, path, display name, dimensions, clock, kind,
  relations. Facts come from the newest layer whose run defines the track. Definitions are kept per run
  (`Store::described`, `LiveRun::described`, followed runs' shared). `Tracks::has_path` follows clock maps either way.
  The version moves only on a structural change; item changes allocate nothing (`catalogue.rs`, LP-1 of P2555 lane
  placement). Tests: `tests/it/catalogue.rs`.
- ✅ **CORE-112 producer-hints**: a producer gives a track `TrackHints` (place `Auto`/`ByPath`/`Beside`/`Over`,
  shown or hidden, size class) with `RunWriter::hint` before adding it. They are written as a `HintedTrack` describe
  item with the track's definition, so no reader sees the track without them; once per track. A backfill run's copy
  of the track takes them too. `TrackFacts::hints` gives them, the default when none (`eventfull_core` `hints.rs`,
  `describe.rs`, LP-2 of P2555 lane placement). Tests: `tests/it/catalogue.rs`, `round_trip.rs`.
- ✅ **CORE-113 live-series-changes**: a series track of a run written in this process has a version, moved at each
  chunk it seals into the files, and `Store::subscribe` reports it as `Change::Track` as an events track's items
  (`LiveRun::series_sealed`, `series_writer.rs`). `HeldRun` derefs mutably, so a reader of a run being written follows
  it in place (`ChainReader::refresh`). Tested: `tests/it/store.rs` `a_subscriber_sees_a_series_seal`.
- ✅ **CORE-114 series-only-run-clock**: fixed, a closed run of series in chains of their own and no events track
  listed no track in the catalogue: `Store::described` took each series' definition from its chain but not its
  clock, which only that chain defines. Now it takes the clock too. Tested: `tests/it/catalogue.rs`
  `a_closed_run_of_one_series_shows_it`.
- ✅ **CORE-116 series-layers-merge**: a series track's current layers merged on read (`timeline_series.rs`). A
  series layer without range or covers reaches its run's samples, first tick to last. `TimelineTrack::series_merge`
  cuts each layer's stretches to the ticks it owns (`LayerStretch`: source run, samples, period, owned span), marks
  a seam where a stretch follows another layer's span or a hole, and reports a missing layer's ticks as holes. A
  layer whose series holds another element or channel count than the newest is `Missing::OtherShape`.
  `series_merge_with` takes a run's newer stretches, for a run followed while written. `TimelineTrack::series`
  reads samples, summaries and columns over the merge, each stretch from its run's chain; a column whose nodes
  reach past its stretch's samples is left empty and its samples uncovered. Warm column reads allocate nothing.
  The view lays a lane out over the merge (`SeriesTrack::open_merged`, chains by source through `SeriesChains`),
  each stretch from its layer's chain, a line broken and `SeriesLane::seams` marked where layers meet; the GPU lanes
  draw a seam as a solid line. The widget draws every series track over its current layers (`widget/reads.rs`), a
  run being written among them followed in place and its layer merged again at each change. Tested:
  `tests/it/timeline_series.rs`, view `tests/it/series_layers.rs`, widget `a_rerun_layer_draws_over_its_ticks`.
- ✅ **CORE-143 series-chunk-seams**: fixed, a series track written a run per chunk drew a seam and broke its line at every chunk's edge (P2644#2dec-1513b). `TimelineTrack::series_merge` marks a seam only where a layer cuts a run. Where two runs abut, the first's samples ending at the edge and the next's starting there with none missing, the stretch joins the one before (`LayerStretch::joins`). The view draws joined stretches of one scale as one line and one envelope, with no seam or cut. A rerun over part of a run still has a seam at each end. Tested: eventfull_view `tests/it/series_layers.rs` `chunk_runs_join_with_no_seam`, eventfull_timeline `tests/ui/widget.rs` `a_series_of_chunk_runs_draws_no_seam`.
- 📋 **CORE-100 memory-run-cut-cost**: a refresh at a cut of a run in memory costs about 250 us, at a drop about
  600 us at the high rate (load about 20): ww_tape's `TapeReader::open` and `definitions_at` of the new piece (its
  describe set read and decoded again), `FileBlocks` reading each block whole, and freeing what a drop lets go on the
  reader's thread. Tens of microseconds needs ww_tape to open a piece without its definitions or look them up by
  hash, and the frees off the follow.
- ✅ **CORE-101 producer-joins-run**: a producer adds its tracks to a run another part of the app made, with the
  regular calls only (TL-69): `RunWriter::clock_number` finds a clock equal to its own, `next_track_number` gives a
  number no track has, and `SeriesWriter::gap` before the first sample moves the tick the track was added with, so a
  producer declares its tracks before it learns its first tick. Tested: `tests/it/handles.rs`
  (`a_producer_finds_a_clock_and_a_free_track_number`), `tests/it/series.rs` (`a_gap_before_the_first_sample_moves_its_tick`).
- 🚧 **CORE-105 no-finished-state**: a run is never finished, only closed; a writer may reopen it and write on
  (P2555 removed-ranges, *No finished state*). `RunWriter::close(CloseAs)` closes every chain, `CloseAs::Closed` or
  `CloseAs::Aborted { why }`, said, not obeyed; `RunClosed` lists the closed pieces (`write.rs`). `RunWriter::reopen`
  and `Store::reopen` take a closed run again (`recover.rs` `reopen`): each chain cuts at its first write, so a session
  that writes nothing adds no piece; each events track goes on at its next ordinal with its chunks listed, its backfill
  run is reopened for late items, each series is parked until told when its next sample is
  (`SeriesWriter::continue_grid`, `gap`, `restart`; else `Refused::NeedsTime`). A run whose writer stopped is recovered
  first. A close puts a `Declared` item for each track with no data, so its definitions outlive the close (`chain.rs`
  `declare`); a damaged block holding that item loses the track, and the reader reports the damage. Facts are records of `facts::FACT_TRACK` in every chain a close ends, read in chain order: an `Abort` or
  `Recovered`, then `Closed` (`write.rs` `Ending`); `ChainReader::last_close` gives the last session's. Recovery closes
  after a `Recovered` fact, not aborted; pointers refuse such a run unless `Aborted::Allow`, and a straighten of one
  stays recovered. The last close decides (CORE-138). A writer is a runtime fact: the `writer.lock` file stays, its lock is taken with a short retry and
  let go at the close; `Change::Run { writer }`, `StoreSnapshot::closed`; delete, gc and straighten probe the lock
  (`Inner::writer_on`). `RunFollower` walks on from a close when its piece grows or a next one comes; the watcher keeps
  a stamp of each closed run and follows it again, or says it grew, when the stamp changes (`follow.rs`); counts kept
  at a close answer waits only while the run's stamp holds (`store.rs` `locate`); the timeline's reader cache checks
  every run's files (`parts.rs` `Stamp`). Tested: `tests/it/reopen.rs`, `runs.rs`, `follow.rs`, `store.rs`,
  `straighten.rs`. Open: WRITE-9's cuts with definitions.
- ✅ **CORE-138 aborted-last-close**: a run's aborted and recovered marks follow its last close
  (`RunState::aborted`, `recovered`, `ended_aborted`; `model.rs`): an `Abort` or `Recovered` entry sets one, a
  `Reopened` entry clears both. Puts (`Store::read_checked`) and a straighten's end (`straighten.rs` `end_of`) read
  them, so an aborted or recovered run reopened and closed cleanly takes a put without `Aborted::Allow`. `abort` keeps
  the last reason. A fold of the entries, so files written before read the same. Tested: `tests/it/reopen.rs`
  (`a_reopened_run_closed_cleanly_takes_a_put`, `a_reopened_run_aborted_again_refuses_a_put`), core `tests/it/model.rs`.
- 🐛 **CORE-106 reopened-series-codec**: a series in the shared chain reopened takes `default_codec`, not the codec its
  chunks were written with (`series_writer.rs` `SeriesTrack::reopened`). Samples read, as the codec is per chunk; the
  producer's choice is lost. Needs the last chunk's codec from the chain reader.
- 🐛 **CORE-107 delete-reopen-race**: a delete in one process can race a reopen in another: delete probes the writer
  lock, then journals `Deleted`; a reopen that takes the lock in between writes into a run gc removes later.
  `Store::reopen` checks `Deleted` only in its own journal. Needs the delete to hold the writer lock while it journals.
- 🐛 **CORE-108 idle-poll-cost**: an idle watcher's poll grows with the closed runs of its roots: it lists each
  chain directory of every closed run to see whether a writer reopened it (`follow.rs` `Watcher`, `parts.rs`
  `Stamp::of`). About 11 ms per poll at 1000 runs. Needs a cheaper sign of a reopen than listing every chain.
- ✅ **CORE-96 explain-levels-memory**: the explain (CORE-94) answers for a range at a view's resolution and says
  what it holds in memory, for the debug overlay's layout and memory styles (TL-76). `EventReads::explain(ticks,
  columns)` and `SeriesReads::explain(samples, columns)` group the chunks by the column they start in
  (`ChunkGroup`: count, ordinals, ticks, items, bytes, sources, states, bytes held, the chunk itself when alone), so
  every chunk of any range is in one group; `ChunksExplain::largest` is the track's largest chunk. `levels`
  (`LevelBlocks` per `Rung`, finest first): an events track's sums of 16 and of 128 (an entry per group: how many of
  its chunks have them), its item tree's levels, a series track's stored levels, each block held or not and stamped
  by the last read that took it (`SeriesReads::stamp`); a level lists its blocks one by one while they are no more
  than the columns, else joins them per column. Memory held has one definition, each byte once (`held_bytes`,
  `memory` per column, `track_held_bytes` for the whole track): what the parse budget counts, sums kept apart, item
  tree blocks, series blocks kept; the sums levels add none. Work grows with the columns, not the range: binary
  searches, the directory's prefix sums, verdict counts per 64 chunks, one look per chunk held (0.44 ms at 100 000
  chunks, 500 columns). Reads nothing, makes no sums, stamps nothing. Tested: `tests/it/explain.rs`
  (`an_explain_gives_the_summary_levels_and_the_bytes_held` against the reads' own counters,
  `an_explain_covers_a_long_run_at_the_columns_resolution`, `sums_entries_say_how_many_of_their_chunks_hold_sums`),
  `series_verdicts.rs` `a_series_explain_lists_chunks_and_summary_blocks`.
- ✅ **CORE-81 segments-from-summaries**: `EventReads::segments` zoomed out answers from block summaries, reading no
  chunk (tpm P2555#19nov-0008). A segment is the coarsest ordinal-aligned block of `2^k` items narrower than the
  window, or one item; strict end segments are clipped to the range's items. An overview zoomed out reads no chunk:
  its cut stops at leaf blocks of 2048 items and its end segments are whole blocks that may reach past the range.
  Zoomed in it cuts like strict but reads only the range's chunks, those of items reaching in included; chunks without leaf nodes are `Segment::Entries`,
  flags unknown. Cuts nest across windows; items reaching in are found lazily.
  The directory keeps summaries of aligned blocks over the leaf nodes (`read/pyramid.rs`); `node` takes at most two
  blocks per size (`EventReads::pieces_taken`). A cut looks at no more than `2 (C + 2 + L)` blocks per size
  for `C` columns and `L` items wider than a column (`Segments::visits`), and reads chunks only for 2048-item blocks
  it cuts (in an overview only the range's chunks). 10 M items, 1600 columns, whole run: 86 ms before, 0.45 ms after.
  Under a leaf block a parsed chunk keeps the sums of its ordinal-aligned blocks of 128 and 16 items (count, first and
  last start, latest end, flags OR; `read/chunk.rs`, counted held), so the cut decodes items only under 16
  (`Segments::items_decoded`); the walk for items reaching in looks only at chunks without leaf nodes (tpm
  P2555#19nov-0442). 100 M items, 2000 columns, 1 to 50 000 items a column: 0.11 to 0.52 ms warm, was up to 2.1 ms.
  Zoomed out, a leaf block over a salvaged chunk is given from its summary, reading no chunk.
  Tested: `tests/it/segments.rs` (a naive model at two windows and two ranges: nesting, pan invariance, overview
  against its own naive model, no chunk read; zoomed in, strict's cut and only the range's chunks, an item reaching in alone; counts of blocks
  looked at and chunks read; reaching found lazily; items decoded under a leaf block; lost ordinals),
  `read/events/tests.rs` (damage in every shape and mode, no leaf nodes, damage outside the range with and without them, a salvaged chunk, a lone item of a damaged chunk),
  `live.rs` (`the_cache_counts_block_sums`).
- 💡 **CORE-42 time-density-index**: an index that keeps a time and the number of events around it, assuming
  lookups of a time window are cheap (journal 1 Jun 2024, written with Arrow in mind). Segmentation (CORE-4)
  already holds counts per window; check what this would add.
- 💡 **CORE-44 causality-analysis**: "probably caused by / probably causes", with a confidence where possible;
  use differences to tell going up from going down, and all permutations when the structure is unknown. With
  user events (TL-25) marked several times as positive and negative, let the system work out the most probable
  cause (N#90, N#95; journal 1 Jun 2024).
- 💡 **CORE-33 contiguous-array-iteration**: return contiguous arrays instead of one element at a time and compare
  the speed; vectorization should give a large gain (N#66).
- 💡 **CORE-34 parallel-segment-inject**: segment and inject data on several tracks at once (EF sub-tracker).
- 💡 **CORE-35 bit-tracks**: tracks of 1-bit and 2-bit values (EF sub-tracker).
- ✅ **CORE-36 periodic-data-tracks**: fixed-rate series ingest (tpm P2555#13nov-1920b). A `SeriesWriter` takes
  whole frames in a driver's batches (`push_samples`, `push_flagged` with a flags word for the summaries), seals
  1 MiB chunks, and feeds ww_tape's summaries once per chunk while it is in cache. A series in its own chain stores
  raw samples by default, so sealed chunks are its device format, read in place (`series_writer.rs`, `series.rs`).
  Tested: a 48 kHz and a 100 kHz series in one run read back exactly with exact sample times
  (`tests/it/fixed_rate.rs`). Measured on build-1 (`eventfull_benchmarks series-ingest`, load 1.4, 16 Nov 2026)
  into tmpfs: complex i16 raw 1.35 GB/s without summaries, 0.90 GB/s with every summary, on ww_tape's
  single-pass summary kernels (wire_weaver STD-133, cd108b96b, rerun at load 1.4; before them 0.33 GB/s). Into build-1's virtio disk
  ingest runs at 156 to 436 MB/s, as fast as plain writes of incompressible bytes there (102 to 426 MB/s; the disk
  is shared and noisy): btrfs `compress=zstd` makes `dd` of zeros (807 MB/s) no measure of the disk. With one piece
  and no sync until the finish, pushes take 2.1 s for 2 GiB and the final sync 10 s. Open: no direct I/O and no sync off the writing
  thread; sealed chunks are not yet handed to live readers in place.
- 💡 **CORE-37 expression-tracks**: for tracks that support it, a math expression that produces another track;
  compiled to wasm, a JIT-able scripting language or Python (N#36 "Expressions").
- 💡 **CORE-38 event-compacter**: group similar events, show the first few, then "… N similar", then the latest
  (P2555 backlog). `repeating_sequences` (CORE-7) is the existing piece; IOWeaver ANA-1 wants it wired to a view.
  The patterns to recognise, from N#147: polling (R→R→R→R, W→R→W→R or RS→RS→RS until a different value is read)
  and keep-alive (the same loop that ends in a different write: nothing new was read and something else was done).
- 🔍 **CORE-39 arrow-storage**: "refactor to Arrow" was planned for Oct 2024 (Roadmap v2) and never done; the
  storage went its own way since. Check whether it is still wanted before closing.

From the [survey of other tools](#survey-of-other-timelines-13-oct-2026): what the widget items below need from
the storage.

- ✅ **CORE-55 last-at-or-before**: a cheap query for the last event of a track at or before a time. It feeds the
  value-at-cursor readout (TRK-2), replay (IX-15) and every "state at time T" view of an app (Foxglove "message
  latching", rerun). *expected* `EventReads::last_at_or_before` (CORE-77).
- 🚧 **CORE-53 parent-child-events**: an event can have a parent and sub-spans: transaction > frame > field > bit, a
  defmt span and its log lines, the address / data / ack parts of one I2C transfer with their own times. Drawn by
  TRK-8 (Ellisys, Total Phase, Tracy, PulseView decoder stacks). *expected* Store side (R3-2 of the relations
  design): `EventsWriter::push_related` gives one u64 per relation with stored values (`push` is refused on such a
  track); a relation that never decreases is checked against both neighbours at the item's place; values ride in
  the live log and in relation columns (`events.rs`, `live.rs`, `livelog.rs`, `relations.rs`). Lookups by value
  (`read/relations.rs`: `Relations::find`, `children`, `parent_item`, `value`, `enclosing`) cover the run and its
  backfill run, search a monotone relation per stretch between breaks and scan the rest up to
  `RELATION_SCAN_CHUNKS_MAX` chunks, past chunks whose value bounds or times can't hold the answer
  (`ChunkLoc::values`). A lookup names items as reads do: an `ItemRef` for a sealed chunk, provisional for an open
  item. Recovery refuses a track whose last chunk's monotone values don't read (`Refused::RelationUnread`) unless
  the caller accepts a break (`recover::Breaks::Accept`, `recover.rs`). `Store::context_at` reads `context`
  relations (no values) from the one run of the store claiming the target's record, its own or an alias
  (`Store::claim_record`, CORE-87), refused when several claim it (`Refused::AmbiguousTarget`). Next: the widget's
  nested lanes.
- 📋 **CORE-52 event-links**: a typed link from one event to another, on any track: request to response, write to
  ACK, IRQ to handler to log line, a decoded event to its source bytes. Drawn by TL-52 (Perfetto flows, Trace
  Compass arrows; Tracy users have asked for it since #149). *differentiator*
- 📋 **CORE-54 bucket-representative**: a segment of a zoomed-out window carries a representative event (the
  longest or the most severe, never just the first) and rate, not only a count; bucket widths snap to a fixed
  ladder so results are reused while a zoom animates; track data is prepared off the UI thread and the last
  result is kept for drawing (Perfetto mipmaps, Tracy). Extends CORE-4; drawn by TL-42. *expected*
- 📋 **CORE-57 severity-model**: severities beyond the user flags (note, warning, error) with a group (checksum,
  malformed, sequence, timing), so errors can be summarised, counted and muted per kind (Wireshark expert info).
  Used by AX-10. *expected*
- 📋 **CORE-56 retention-ring-buffer**: for long live captures keep the last N seconds or bytes and drop the oldest,
  with a pre / post window kept around a trigger (CORE-43); the evicted range and any range where data was lost
  are recorded so TL-26 can draw them (CANoe global buffer, SystemView overflow). Today the storage only grows.
  *expected*
- 💡 **CORE-58 several-timestamps-per-event**: one event holds device time and host receive time, and has a
  sequence index; any of them can drive the axis (TL-58) (rerun timelines, Foxglove timestamp source, SystemView
  target / recording time). Related: CORE-28, CORE-29. *differentiator*
- 💡 **CORE-59 decoder-field-schema**: a decoder describes its events to the library: named fields with a path
  that addresses one (the thing dragged in TBL-6), a kind key ("same CAN id"), label variants from long to short
  (TL-43), and a "boring" mark on fields and events (TL-57). Today decoders are three function pointers (TL-2).
  *differentiator*
- 💡 **CORE-61 view-time-duration-filter**: hide events shorter than a minimum on one track, at query time, without
  touching the data and adjustable after the capture (Saleae's glitch filter must be set before capturing, a
  standing complaint). *differentiator*
- 💡 **CORE-60 capture-filter**: drop events on ingest by a filter. Low priority: every tool that has both says
  keep everything and filter the view (Wireshark, Total Phase). *expected*

## Timeline widget (`TL`)

- ✅ **TL-10 egui 0.33 -> 0.36**: bumped `egui` in `[workspace.dependencies]` (part of vhrd_egui PLT-1
  one-egui-version). Only API change needed was dropping `ui.visuals_mut().clip_rect_margin = 0.0` (the field
  was removed in 0.36; it's zero by default since 0.36's `Window` margin rework, so no visual change)
  (`lib.rs`). Also cleaned up the pre-existing clippy backlog in both crates since clippy now runs against this
  bump too (see CORE-11), including some `eventfull_timeline`-local warnings (too-many-arguments, a redundant
  closure, a collapsible `if`, an identity op, two more let-and-returns, a needless borrow, an unneeded `..`
  pattern) that weren't previously tracked here.

- ✅ **TL-11 kittest-suite**: headless egui_kittest tests of the painters in `crates/eventfull_timeline/tests/ui/`:
  ruler, event and series lanes, overlay and theme, laid out by `eventfull_view` over `eventfull_samples` runs, checked
  by pixels read back and image snapshots on a CPU rasteriser. The suite on the legacy `TimelineView` (pan, zoom, lanes,
  hooks, segmented groups, float plot, hover dimming, three snapshots) is removed with it; the assembled widget gets
  a new suite in widget-on-store (P2555#14nov-2105d).
- ✅ **TL-13 random-lane-order**: fixed in the legacy widget, which drew host-ordered lanes; it is removed. Lanes from
  track identities in a stable order come with widget-on-store (P2555#14nov-2105d).
- ✅ **TL-92 widget-on-store**: the timeline over a store (P2555#14nov-2105d): `eventfull_timeline::widget::Timeline`
  keeps the track catalogue (CORE-111) and lays out the visible lanes on a worker thread, two draw lists taking turns,
  while a frame draws the last one finished (`widget/worker.rs`). Lanes are rebuilt only when the catalogue's version
  or the layout moves; the scroll keeps the first lane in view by its track. Lane bodies go through the surface seam
  (`surface.rs`, `SurfaceProvider`); texts over them stay on egui's painter. A warm pan allocates nothing on the
  worker. Hovering a mark lists its first 16 items (start, end, flags) in a tooltip, read on the worker. Items are
  decoded by `Timeline::set_decoders` (TL-90): labels through the lane's `look`, a lone item's colour category, and
  tooltip lines; each track's decoder is chosen once per epoch. Event lanes read from a `BinCache` per track kept on
  the worker across epochs (TL-91). The worker measures labels from its own glyph widths, never waiting on egui's
  context lock (`widget/glyphs.rs`). Input: primary drag pans, right-drag zooms, double-click fits the run. Tests:
  `tests/ui/widget.rs`. The GPU provider is TL-95. The hovered mark is its lane's focus (`Surface::focus`): the
  provider veils the lane outside it in the background colour, and its other labels fade (`surface::dimmed`). A lane
  group on a clock without a map to the view's (TL-23) is laid out on its own axis: the view's span and its offset
  from the run's start (`Frame::run`), counted from the group's first item, kept once found (`worker.rs`,
  `own_axes`). Its comb row draws that clock's own time (`ruler::own_comb`), its head names the clock. A series of a run
  being written is read from the run's files as far as they hold it, and followed in place at each change
  (`reads.rs`, `followed_track`, CORE-113): a track whose chain changed takes its new samples, one whose chain was
  read again whole is opened again. The first frame's bin build runs under a budget per list (TL-94).
  - Bench `eventfull_benchmarks widget` (gpd-omarchy, load 2.3, 24 Nov 2026), p95 of a pan frame, UI and worker list:
    a 10 M event track 0.24 and 0.08 ms; a 10 h series, 3 channels at 48 kHz, 0.27 and 0.62 ms; 100 tracks of 100 k
    events, all visible, 2.70 and 5.12 ms. All within 16.7 ms. First build: 10 M events 113 ms over 22 frames, 100
    tracks 1.29 s over 35 frames; the series' first list 2.7 s (TL-98: 2.68 s on a 64 KiB-block store). UI frames allocate (egui's tessellation,
    1.3k to 8.9k a frame); the worker's warm list allocates nothing (`tests/ui/widget.rs`).
- 🚧 **TL-98 series-first-list**: the widget's first draw list over a 10 h series (3 i16 channels at 48 kHz) at full
  zoom-out (`eventfull_benchmarks widget`, `CASE=series`); the lane stays empty until it is done.
  - Profiled (samply, 24 Nov 2026): 98% was `ChainReader::open` of the series chain, three times a list. Summary
    blocks of 2 KiB made 360 035 index entries an hour of samples beside 989 chunks; every open read and sorted them.
  - Done: summary blocks up to `RunOptions::summary_block_bytes` (64 KiB; `write.rs`), 11 286 entries an hour;
    `Store::described` of a closed run kept with the store's opened runs (`parts.rs`, `RunIndex::described`), two
    opens a list. 10 h on gpd-omarchy (load 7 to 38): first list 5.47 s before, 2.68 s after; pan worker p95 2.56
    ms before, 1.16 ms after.
  - Open: 88% of what is left (4 h, build-1) is `ChainReader::series_timeline` reading every chunk's head for its
    grid, one read a chunk (10 000 at 10 h). Index entries carry no grid or scale. Waits for ww_tape to mark in an
    index entry where a grid starts (tpm P2646#24nov-1210); then the timeline comes from the index at open.
- ✅ **TL-95 gpu-lane-bodies**: lane bodies are drawn on the GPU only, through wgpu (P2555#23nov-2029): `eventfull_gpu::GpuLanes`, the
  `SurfaceProvider` on vhrd_egui's `ve_gpu::Batch`. An event lane's glyphs are rects, segments, diamonds, hatches and a gradient for a dropped
  stretch's open end (`eventfull_gpu/src/events.rs`); a series lane's envelopes are range columns mapped to points on the CPU, so a log axis
  draws as a linear one does, its traces and dashed lines segments, its rings rounded rects (`series.rs`). One batch a provider frame, one
  paint callback; `surface::paint_lane` draws a lane on its own (gallery, book shots). Texts stay with `eventfull_timeline`'s egui painters
  (`events::paint_texts`, `series::paint_over`), drawn after the bodies. Without a wgpu render state (eframe's glow) `GpuLanes::new` refuses
  with `NoWgpu`, and the gallery says so. A warm frame allocates nothing in the provider (`tests/it/allocs.rs`). The lane-body snapshots
  render on llvmpipe through `eventfull_headless::gpu_harness` (`crates/eventfull_gpu/tests/`): frame 2's match the egui pictures within
  their tolerance; frame 1's within 0.6 % of pixels past 8 levels; frame 4's up to 2.3 % at 1x and 3.9 % at 2x, nearly all of it the 2 point
  rings on samples (an exact circle against egui's polygon) and, before TL-96, the edges.
- ✅ **TL-96 envelope-edges-hairline**: fixed: an envelope's edges were ve_gpu's one-pixel hairline at any scale, where egui's painter
  drew them a point wide, so at 2 pixels a point they were half as thick. Now `EDGE_PX` (1 point) is the edges' stroke, drawn as egui
  strokes a line by ve_gpu's column edges of a width (vhrd_egui GPU-7; `crates/eventfull_gpu/src/series.rs`). Snapshots `*_2x` and the
  book shots refreshed.
- ✅ **TL-97 overlay-lane-painting**: `Timeline` draws an overlay lane's layers (TRK-18) in its one rect, LP-6 of P2555 lane
  placement (`widget/layers.rs`). A lane with a series draws every track over the whole lane: series as channels of one lane in
  colours past the layers under them, on the union range of their value type (`Extents::merge`), a second type on its own range
  with its scale at the lane's far edge; event tracks as bands (`eventfull_gpu` `events::bands`). Event tracks alone get a row
  each, never interleaved. Each layer is a `Surface` of its own with its `surface::Layer`, more instances in the same paint
  callback; only the host draws the zero lines and the cursor's line. The head lists a chip per track with its value at the
  cursor (a series' first two channels, an event track's items there); a click makes a chip's track the one hover reads
  (`Timeline::active_layer`, `set_active_layer`). Cursor values of series layers stack under each other's. A warm pan over an
  overlay lane allocates nothing on the worker. Tests: `tests/ui/widget.rs` (rows, bands, shared and own ranges, chips, warm
  pan), `eventfull_gpu` `lib.rs` (bands, zero line). Open: layers pinned to another run (TRK-19).
- ✅ **TL-99 packet-rows**: with time down, an events track's items as packet rows and a selected row's inspector card
  (tpm P2555#18nov-1722b, element E14, frame v02).
  - Decoding: `Decoder::packet` fills a kept `decode::Packet`: direction, id, length, name or note, fields with unit,
    bit range (of the bytes shown raw) and raw value, and the data range shown raw. `Decoder::packets` says a track's
    items read as packets. Without one, the fields fallback gives the type's name and its top-level fields; text and
    hex give the length, the text and the bytes.
  - Layout: `eventfull_view::packets::layout_into` reads, merges and bins as an event lane does, with the row rule
    (S8, `RowRule::Line`: starts under 16 points apart merge, counted from each start) or the glyph rule
    (`RowRule::Glyph`, a crowded row shows no texts). A row: tick, Δ, direction, id, length, decoded line cut to its
    room, raw bytes (8, then `… +N B`); parts drop by width (raw under 520, fields under 240, Δ under 200, length under
    160). A group: band, bracket, a density bar per 2 points, count, ids with counts read from its first 32 items,
    warnings, `over` its length when tall; items on one tick say so. Errors are rows and groups of their own on top;
    a normal row under one shows no texts, a group's line steps past it. A warm layout allocates nothing.
  - Card: under the selected row, over the rows below (S9's default); over the row at the lane's foot. Header with the
    exact time, a line per field (name, value, unit, bits, raw), the bit diagram of up to 16 data bytes coloured by
    field with each byte's hex, else hex lines of 16 bytes with offsets.
  - Settings: `LaneDef::look` (auto: packets with time down where the decoder gives them; glyphs; packets) and
    `LaneDef::rows` (S8).
  - Drawing: bodies on the GPU (`surface::Body::Packets`, `eventfull_gpu/src/packets.rs`), texts and the card on egui's
    painter (`eventfull_timeline/src/packets.rs`). The widget gives a packet lane a 384 point column
    (`PACKET_COLUMN_PX`); a click selects a row and a second click lets go (`Timeline::selected`); hover reads the row.
  - Gallery page "Packet rows" (`pages/packets.rs`). Decoders of the samples' CAN frames: `eventfull_sample_decoders`.
  - Bench (`eventfull_benchmarks widget`, 10 M frame CAN track, a 384 x 960 point column): worker p95 0.23 ms at full
    zoom-out, 0.27 ms in a 10 s window, 0.32 ms in a 5 ms one (rows apart), against 2 ms; UI p95 0.21 ms.
  - Tested: `eventfull_view` `tests/it/packets.rs`, `eventfull_gpu` `tests/it/packets.rs` (snapshots `v02_zooms_*`,
    `v02_card_*`), `eventfull_timeline` `tests/ui/widget.rs` (rows, selection, warm pan without allocations),
    `eventfull_gallery` `tests/it/packets.rs`.
  - Open: the focus veil is not drawn on packet lanes. S9's time-stretched inspector is TL-100.
- 📋 **TL-100 time-stretched-inspector**: S9's alternative card for a selected packet row: the time axis stretched
  open under the row so the card takes room in time instead of lying over the rows below.
- ✅ **TL-63 ui-gallery**: a native window to look at the new UI elements live instead of at snapshots:
  `eventfull_gallery`, opened by `eventfull-scenarios` (`just scenarios`; its own binary went in SCN-2). A left list of pages, each registered by
  itself with `inventory` (`PageEntry`); a top bar of switches every page honours: light or dark, horizontal or
  vertical time, UI zoom (100, 125, 150, 200 % of the display's native scale, applied from the first frame; the
  pixels per point beside it), the build badge (version, SHA, debug or
  release; `ve_basics::build_info_label`), and frame times (last, median, worst of the last 240 frame intervals and
  CPU times, fixed-width, refreshed 10 times a second: `frames.rs`) with a switch to repaint continuously. Pages: Theme
  (the swatch board, every font at its sizes, a 1 px grid and a 1 px checkerboard, checked by pixels read back at
  1, 1.25, 1.5 and 2 pixels per point and at every zoom on native 1 and 2: `pages/theme.rs` tests), View model (two `ViewState`s linked by one `ViewContext`, driven by the mouse, printed in exact ticks) and
  Ruler (TL-47 live, `pages/ruler/`): a ladder of twelve rungs from the wall scale alone through cursor, selection,
  markers, the other styles, a mapped and an own-origin clock, folded and true-time idle and extreme clocks to a device
  drifting through a map of 480 segments (its rate in ppm on a strip, magnified 1x, 100x or 10 000x); style, dates,
  the ruler's size, the fade and the fold knobs apply to all, pan and zoom linked or each alone, only rungs in view laid out.
  Switches, page and window size are kept between runs.
  Since TL-115 the pages are one per element variant, each with its story.
- ✅ **TL-115 gallery-stories**: every gallery page shows one element variant alone, under a story for an engineer new
  to eventfull: the problem, what the page sets up, what to try, how the element solves it (`Story` on `PageEntry`,
  drawn by `gallery.rs`; `tests/it/pages.rs` fails a page without one). The list nests group, element, then its pages
  simplest first (one `order` per page). Ruler: a page per rung, rung 11 a page per extreme (`pages/ruler/pages.rs`);
  event lane, series lane, packet rows and debug overlay: a page per panel; theme: swatches, fonts, pixel grid. A page
  shows only the knobs its element takes. Text switch (1x, 1.15x default, 1.3x, 1.5x, kept as a percentage) scales
  egui's text styles and the theme's four text sizes (`Theme::text_scaled`). Every page but Live is a kittest snapshot
  below the switches (`tests/it/snapshots.rs`).
- ✅ **TL-117 comb-pans-as-one**: a pan by part of a pixel moves a ruler's comb by the same whole device pixels:
  ruler lines round relative to a point fixed to time (`TimeAxis::pan_anchor`) on the device pixel grid
  (`eventfull_timeline::frame::PixelGrid`), not each to its own nearest point. Tested by
  `tests/ui/ruler.rs` `a_sub_pixel_pan_moves_the_comb_as_one` at 1x and 1.25x. Ruler hairlines are whole device
  pixels wide, 1 px up to 1.99x (`PixelGrid::width`; `ticks_are_whole_pixels_at_every_zoom`).
- 🐛 **TL-116 fixed-card-line-pitch**: the packet card's field and hex lines are 17 and 18 points apart
  (`eventfull_view::packets::card` `FIELD_LINE_PX`, `HEX_LINE_PX`), whatever the theme's label size; at the gallery's
  1.3x and 1.5x text the lines overlap. The pitch should come from the theme's label size.

Collected on 13 Oct 2026 from the consumers' trackers (see
[Where the collected items come from](#where-the-collected-items-come-from)); none of it is started here unless
the note says so.

- 🚧 **TL-20 analog-track**: a quick plot of numeric tracks exists (Oct 2025, f32 only, see TL-8). Open: auto and
  manual limits, scaling, styling, a plot on a track or on a separate canvas, other plot kinds (enum states, angle
  arrows / 2D orientation, FFT), a "quick graph" button on any numeric value, several values on one chart
  (IOWeaver TL-4 and VIEW-8, N#161, N#50, N#36; RockFace TL-9, RF N#134, N#133, N#154, N#171, N#173, N#177; journal
  1 Jun 2024).
- 📋 **TL-15 pan-zoom-controls**: drag pan and pointer-anchored zoom are in `ViewState` (`pan_px`, `zoom_about_px`); the widget binds them in widget-on-store. Open:
  keyboard shortcuts, buttons, trackpad gestures and a proper time strip (IOWeaver TL-2, N#158, launch).
- 📋 **TL-16 resize-tracks**: the user resizes a lane; plain scaling for most tracks, a changed layout for tracks
  with richer data (IOWeaver TL-3, N#159, launch). Needs TL-6.
- 📋 **TL-17 track-side-panel**: a side panel listing the tracks next to their lanes (IOWeaver TL-1, N#36).
- 📋 **TL-18 reorder-tracks**: reorder lanes by drag and drop (IOWeaver TL-1, N#36). Needs a stable order first,
  TL-13.
- 🚧 **TL-19 track-groups**: collapsible groups of tracks (IOWeaver TL-1, N#36). Groups by path prefix and from
  the layout, folded or open, in `eventfull_view::lanes` (`tests/it/lanes.rs`); drawing them waits for the widget.
- 📋 **TL-21 overview-track**: a small track with handles over a longer time span, to see and move the visible
  window (IOWeaver TL-5, N#164).
- 📋 **TL-22 time-modes-indicator**: time shown as human-readable time, ms or ns; an indicator with T+hh:mm:ss.zzz
  since the capture start, M+ since a marker, and the clock since the last reboot (IOWeaver TL-1, N#36).
- 🚧 **TL-23 clock-domain-ui**: a horizontal separator with drag handles between clock domains, no dragging a
  track out of its domain, show the time base of a track and highlight the tracks on the same clock (N#36). The
  storage side is CORE-28. `eventfull_view::lanes` puts each clock with no map path to the view's reference clock
  in a lane group of its own; the widget lays it out on that clock's own axis from its first item, under a comb row
  of its own time (TL-92). Open: drag handles on the separator, the tracks on one clock highlighted.
- 📋 **TL-24 comments-annotations**: a comment pinned to an instant or a range, colours on events, jump between
  comments, measurements, text boxes and arrows; overlays pick a position that doesn't collide with others
  (IOWeaver TL-7 and TL-8, N#78, N#127, N#66).
- ✅ **TL-25 user-event-injection**: the user drops an event on the timeline by click or key, to help find causes
  (IOWeaver TL-9, N#95). A marker, note, flag, label or grade by its edit key, a span by Alt-drag (API-5,
  `eventfull_timeline` `widget/edit.rs`; kittest `tests/ui/edit.rs`).
- 📋 **TL-26 capture-ranges**: draw the active ranges of a track, capture / no-capture and error ranges, and
  connect / disconnect as cut ends of the track (N#66, N#36; RockFace SRC-1, RF N#181). The data is already there
  (`set_active`, CORE-3; see CORE-14).
- 📋 **TL-27 jump-navigation**: jump to the next / previous / first / last event by button and arrow keys, a
  short toast saying how far the jump went, jump here from a list view or a search, Go To (N#36 "Navigation";
  IOWeaver ANA-5, N#121). Also by kind: jump to a similar event (N#86), to the previous / next of the same kind
  (N#88), of the same transaction, the same id or length, the next error, the next event on a different track
  (N#64 "Buttons to go backwards/forwards").
- 📋 **TL-28 highlight-and-dim**: dim parts of a track or whole tracks, highlight single events, groups and time
  ranges, driven by search results or by a decoder's results in another track; blink on a search result (N#36
  "Highlight"; IOWeaver ANA-6, N#124). Hover dimming is done (TL-92, `Surface::focus`).
- 📋 **TL-29 rollback-slider**: a handle that sets a virtual end of the capture and hides everything after it,
  with pause and resume, and a switch back to real time; needs the data processing behind it (N#36 "Rollback";
  IOWeaver TL-10, N#133, for CAN).
- 📋 **TL-30 density-view**: density of event clumps as a count, brightness, colour or a tiny histogram, and a
  density mode on the vertical axis like a chart (IOWeaver TL-13, N#97, N#36). Or encode it into the vertical
  line itself with dots or stripes, and spread the clump out when zoomed all the way in or when there is room;
  where decoded numbers exist, draw the clump as a candle like on a trading chart (N#97; journal 1 Jun 2024).
- 📋 **TL-31 transpose-waterfall**: tracks run from top to bottom (waterfall); a table mode that removes the gaps
  between events; sub-track columns with headers and resize handles (IOWeaver TL-11, N#160, N#36).
- 📋 **TL-32 striping**: alternating stripes in the timeline (IOWeaver TL-12, N#63).
- 📋 **TL-33 timing-overlay**: timing requirements drawn on top of the signals of a track (IOWeaver TL-1, N#36).
- 📋 **TL-34 debug-overlay**: piece ranges, data sizes, overlapping events in another colour and their count in
  the track stats, the segmentation level in use and the number of elements in view, stats of the hovered track
  (N#36 "Debug" and "Performance"; RockFace `main_window/status_bar.rs:27` TODO). Numbers from CORE-32.
- 📋 **TL-35 hover-snapping**: widen the hover window when nothing else is around, snap better to single events
  or raise their minimum width to 3-4 px, show some of the real data when hovering a group (in a scroll area),
  and no tooltips at all when more than a few events overlap (N#66, N#36).
- 📋 **TL-39 builtin-track-renderers**: ready-made rendering for the kinds every app has, so each app doesn't
  write its own: bytes of a stream (USART), text and log lines with level and module, state transitions (CORE-45),
  notes at a time. Protocol frames (CAN, I2C) stay with the app's decoders (N#36 list of track kinds; RockFace
  LOG-8 plain-text track, RF N#120).
- 🚧 **TL-40 colour-by-event-type**: ask a track for the colour or the type of an event, so a track can be
  coloured by event kind and not only by flags (N#36 "Color coding"). Errors and warnings already propagate up
  through the flags of a group (CORE-4). `Decoder::category` gives an item's category from its payload (TL-90); the
  store widget sets it on lone items' marks (TL-92).
- 💡 **TL-41 hdr-charts**: HDR output for charts and FFTs (N#143).
- 💡 **TL-37 phosphor-glow**: float tracks drawn like an oscilloscope's phosphor (IOWeaver TL-16, N#163; EF
  sub-tracker).
- 🚧 **TL-38 media-tracks**: pictures, video frames, a 3D orientation view (a rotating model) and stack traces
  as track content (N#36). Built, the video part's first piece (P2555#30nov-1937): the host implements
  `eventfull_view::frames::FrameSource` (a frame index by ordinal with presentation spans and keyframe flags, and
  decoded YUV pictures, full size or thumbnails); eventfull decodes nothing. `FixedRate` answers the index for a
  constant rate, exactly (60000/1001 fps on a 1 ns clock). `PictureLane` lays frames out at zoom, a tile per power
  of two of frames so a pan keeps them; `FrameView` shows the cursor's frame and holds the last picture while the
  next decodes. `eventfull_gpu::GpuPictures` uploads I420 or NV12 planes once per picture `Arc`, converts BT.601 or
  BT.709, limited or full range, in WGSL, and refuses without wgpu (`NoWgpu`); `paint_frame_view`,
  `paint_picture_lane`. The source's clock must be the view's: a single asset's media clock is the run's clock.
  Tested: eventfull_view `tests/it/frames.rs`; eventfull_gpu `tests/it/pictures.rs` (colours read back, snapshots on
  llvmpipe, play on a manual clock read back from the frame's counter); gallery page Video. Not yet (P2555#13nov-1920d):
  the frame index and video as store tracks, the picture lane as a lane of the timeline over such a track, the media
  clock and its map, thumbnails as results, jumping from a frame to the source file.
- 🚧 **TL-101 media-contracts**: the decoders' contracts, piece 1 of the decoders plan (P2555#30nov-2129), so a
  crate that decodes or shows pictures needs neither the store nor the view. `eventfull_picture`: `Picture` and
  its types moved from `eventfull_view::frames`, `PixelFormat` with `Gray`, `Rgb`, `Rgba`, `Matrix::Bt2020`,
  `FrameRef`, `FixedRate`; `VideoRead` (frames of a span every frame or per slot of a `FrameRate`, in the source's
  planes or scaled; `frame_at`, the frame-exact seek), `VideoInfo`, `HwDecode`. Ticks count the source's media
  clock, 1 ns. no_std, pure Rust, builds for wasm32. `GpuPictures` draws BT.2020 (gray, RGB and RGBA: TL-108). Tested: eventfull_picture `tests/it/` (a `VideoRead` over generated frames), eventfull_gpu
  `tests/it/pictures.rs`. `eventfull_sound`: `Sound` (interleaved f32, checked), `SoundShape`, `AudioInfo`;
  `SoundRead` streams a span's sound resampled to a shape (`SoundStream`) and reads samples by index at the
  stream's own rate, silent outside the sound. Tested: eventfull_sound `tests/it/` (a `SoundRead` over a ramp).
- 🚧 **TL-102 ffmpeg-reader**: FFmpeg behind the media contracts, piece 2 of the decoders plan (P2555#30nov-2129b):
  `eventfull_ffmpeg`, the one crate linking FFmpeg (`ffmpeg-next`, system libraries), its range reader moved from
  zyablik's `zyablik_media` and made generic. `VideoReader` implements `VideoRead`: seek to the keyframe before a
  span, stepping back further where the index points past it, and to the first byte of an MPEG-TS or MPEG-PS file for
  a read from its start (a seek there by time lands after its first IDR picture), and back again where a seek lands
  past the last keyframe and decodes nothing; every frame or one per slot of a rate; the decoder's
  I420 or NV12, or scaled to I420, NV12, gray, RGB or RGBA through the filter graph with each frame's matrix and
  range; frames lent without a copy (`Frames::next_frame`) or as pictures, one `Arc` per frame. Hardware decode on
  VA-API or CUDA with a fallback, also where the device fails as it starts (TL-110), frames copied to memory;
  `devices()` lists a device only where it decodes a probe clip (TL-110). `SoundReader` implements `SoundRead`:
  resampled with a pre-roll, silence over gaps and outside the sound. `probe()`, `runtime()`, feature `synth`. No
  `ffmpeg-next` type in the API. Tested: eventfull_ffmpeg `tests/it/` (zyablik's read cases: frame-exact seek by
  stamped index, rates, scaling, the tone's phase over any span, a jump, VA-API against the CPU; the contracts).
  Benchmark: eventfull_benchmarks `media-read` (1080p60 H.264, per device). The writers are TL-105, the frame index
  TL-109.
- 📋 **TL-103 windows-decode**: hardware decode on Windows: D3D11VA in `eventfull_ffmpeg`'s `hw.rs` (NVDEC through
  CUDA as on Linux), a cross-build check with a pinned prebuilt FFmpeg, a run on a Windows PC (decoders plan piece
  9). `HwDecode::D3d11va` opens no device until then (`TODO(TL-103)`).
- 🚧 **TL-104 media-player**: the player, piece 6 of the decoders plan (P2555#30nov-2130c): `eventfull_player`, pure
  Rust, generic over `VideoRead` and `SoundRead`. A picture reader, a sound reader and a thumbnail reader on threads,
  bounded queues ahead of the playhead (`PlayerSettings`, each limit a named constant). The clock: the sound the device
  heard, from its own record (`AudioOut::heard`, TL-118), else the wall clock times the speed (muted, no
  sound, a lost device, a speed other than 1). Seek and scrub by generation. A scrub while paused shows a stand-in at
  once (`OnScreen::stand_in`): the fast video's picture where it covers the tick, else the keyframe before it, standing
  for the frames up to the tick. The exact frame decodes once the playhead stood still `scrub_settle_ms` (120 ms) on the
  wall clock, so a drag decodes only stand-ins and the frame where it stops; `Player::settles_in` tells the host when
  to repaint. The frame view replaces a stand-in with the frame's own picture (`FrameSource::full_picture`). The J/K/L ladder: muted above 1, keyframes only above `FAST_ABOVE` (a fast video there: TL-129), reverse by group of
  pictures. `PlayerFrames` is the `FrameSource` (frame on screen, thumbnails); `Player::drive` puts the view's
  playhead (`PlaySource::Host`). Tested: eventfull_player `tests/it/` (generated sources and `FakeAudioOut` on a
  manual clock: the picture within one frame of the sound heard through play, pause, seek, scrub, every speed, mute,
  a lost device, the end; no thread outlives the player; FFmpeg's synthetic recording frame-exact by stamp). The real
  device is TL-106, the gallery's media page TL-107. A variable-rate source plays on TL-109's scanned index; the
  extent and the readers follow an index that grows (`play.rs`, `synth.rs`). Not yet: reverse and fast play measured
  on a real recording.
- ✅ **TL-105 ffmpeg-write**: one read of a file into many outputs, piece 3 of the decoders plan
  (P2555#30nov-2130), generic forms of zyablik's proxy writer. `eventfull_ffmpeg::Pump` reads a file once: packets
  to `PacketSink`s, frames decoded on a device or the CPU (in memory either way) to `FrameSink`s, a cancel flag;
  `Pumped` says where the video and sound end and where the video was decoded. Sinks: `Remux` (streams copied),
  `VideoEncoder` (an encoder by name with options, a size, every frame or a rate, a GOP), `ImageWriter` (JPEG of
  keyframes or every frame, named by ms), `RawVideo` (frames of a shape at a step), `RawSound` (f32 or s16),
  `SoundEncoder` (FLAC or any encoder by name). At a rate, slot `i` holds the frame on screen at `i / rate` from
  tick 0; sound starts at tick 0, silence over gaps. `FilterGraph` (a `-vf` spec over frames, times kept) and
  `Filtered` (a sink behind a graph). No `ffmpeg-next` type in the API. Tested: eventfull_ffmpeg
  `tests/it/write.rs` (zyablik's five proxies of the synth recording in one pump, read back: counts, sizes, scene
  levels, the tone; a jump, each audio format, 96 kHz, cancel, a filter graph, VA-API against the CPU byte for
  byte).
- 🚧 **TL-106 audio-out**: the player's sound device, piece 7 of the decoders plan (P2555#30nov-2130d):
  `eventfull_audio_out::CpalOut` implements `AudioOut` on cpal (ALSA on Linux, PipeWire through its ALSA plugin;
  WASAPI; CoreAudio). It opens the default device or one by id (`output_devices`) in the device's own rate and
  channels, f32 where offered, else converted. The play position: each callback's buffer and its playback timestamp
  on a line of frames heard over time, nudged by each callback, restarted on a jump, never back; silence the feed
  did not fill is not counted. A lost or changed device, a stream error or no callback for `STALL_MAX_S` is an
  `AudioFault`; starting waits at most `START_WAIT_MAX`. The stream lives on its own thread. Tested:
  `src/position.rs` (sound heard per generation, latency, jitter, jumps, silence, stalls on a given clock); `tests/it/device.rs` (the synth tone
  through the player into the default device: the device is the clock, it keeps the wall's pace within 30 ms;
  skipped with a note on a PC without a device); played from the gallery's media page (TL-107). Not yet: a run on Windows and a Mac (piece 9).
- 🚧 **TL-107 gallery-media-page**: the gallery's Media page, piece 8 of the decoders plan (P2555#30nov-2130e):
  `eventfull_gallery::pages::media`. A path field and Open (or drop a file on the window; `EVENTFULL_GALLERY_MEDIA`
  opens one at start; no file picker: eframe has none without a new native dependency) opens a file through
  `eventfull_ffmpeg` (VA-API, else the CPU) and `eventfull_player` on `eventfull_audio_out::CpalOut`, falling back to
  no sound with a note. The frame view and the picture lane's thumbnails come from `PlayerFrames`; the timeline shows
  the playhead `Player::drive` puts there (Space, J, K, L, follow by pages or centre, mute). A click or drag on the
  picture strip seeks or scrubs. Tested: `tests/it/media.rs` (the synthetic recording with `FakeAudioOut`: the playhead
  and the frame on screen move only as the sound is taken, a click on the strip seeks, a file that is no media says so);
  by hand on gpd-omarchy (`--run-ignored only plays_a_long`): a 1 h 720p25 H.264 file played on PipeWire with the
  tone heard on the sink's monitor, VA-API, picture and playhead in step, a click seeking. Not yet: the frame view and the thumbnails looked at by eye (no screenshot reached the session), variable-rate
  files (the page plays them on the stream's average rate: it does not scan them into TL-109's index yet), a lane of the file's own tracks beside the strip.
- ✅ **TL-118 one-sound-clock-record**: the player's clock on a sound device is the sound heard from the device's
  own record (`AudioOut::heard`, `Heard`), counted per feed generation from the `Taken` that `SoundFeed::fill`
  returns. It was the feed's samples taken less the device's latency, two records a callback changes one after the
  other: a read in between put the clock one period ahead, the next one back by the period less the time passed
  (0.625 ms on a 512-frame period read every 10 ms). The playhead is the furthest sample of the generation heard:
  a device clock that steps back holds it until it passes it again, a stalled one holds it, a jump ahead moves it.
  Tested: eventfull_player `tests/it/play.rs`
  `a_buffer_the_device_took_but_did_not_book_moves_no_clock`, `a_device_clock_that_steps_back_or_stalls_holds_the_playhead`
  (`FakeAudioOut::take`, `book`, `set_latency`);
  eventfull_audio_out `src/position.rs` (generations); `tests/it/device.rs` 20 runs in a row under a build.
- ✅ **TL-120 packets-out**: whole packets and stream parameters, caller sinks, a run from a keyframe: piece E3 of
  zyablik's media on tape (P2555#1dec-0820c). Built: `Pump::open_source` demuxes a `MediaSource`, a file or a byte
  stream (a pipe, or `MediaSource::segments` fed one segment after another). `SourcePacket` gives pts and dts as the
  file has them and on the media clock, duration, `FrameType` (`Idr` from the H.264 or HEVC units, `I`, `P`, `B` from
  FFmpeg's parser, `Sound`, `Other`), side data and its stream's `StreamParams` (codec, extradata, time base, picture
  or sound, colour, as plain data). `PacketSink::stream` gets each stream's parameters before its first packet and
  again where they change: in the container's parameters, or a picture size the parser reads from a new SPS. Tested:
  eventfull_ffmpeg `tests/it/packets.rs` (the same packets and parameters from a file, a pipe and segments; IDR and
  recovery-point keyframes in MPEG-TS and MP4; a size change between two parts fed as segments). Caller sinks:
  `VideoEncoder`, `SoundEncoder` and `ImageWriter` hand `EncodedStream` parameters and `EncodedPacket`s (each with
  its frame's start on the media clock) to a `PacketOut`, `RawVideo` hands `RawFrame`s to a `FrameOut`, `RawSound`
  numbered samples and silence to a `SampleOut`; the file sinks are their default outs (`EncodedFile`, `JpegFiles`,
  `RawVideoFile`, `RawSoundFile`). A `PacketOut` chooses where the codec's setup goes (`Setup`).
  `VideoEncoderOptions::restart` opens a fresh encoder at every multiple of a length on the media clock. Tested:
  `tests/it/outs.rs` (one pump into file and caller sinks, the same bytes). `Pump::run_from` reads a span from the
  IDR at or before its start to a `SpanEnd` another thread may move; `FrameSink::span` tells each sink the span and
  takes where it needs video until (a restarting encoder encodes the stretches starting in its span whole), and
  `Pumped::until` says where the read stopped. Sound is placed on a grid of samples from tick 0, a fresh resampler
  starting at the start of its period, with 1.25 s of preroll and 0.25 s of postroll, so spans joined anywhere write
  what one `run` writes. Tested: `tests/it/from.rs` (spans joined at IDR pictures in MPEG-TS at 48 kHz and anywhere
  in MP4 at 44.1 kHz equal one read: thumbnails, every frame, 16 kHz sound bit for bit, a restarting x264's packets;
  an end moved during a read, also behind what was given).
- ✅ **TL-121 packet-source**: decode from packets a caller holds, with no copy: piece E4 of zyablik's media on tape
  (P2555#1dec-0821). A `PacketSource` gives packets in decode order with their streams' `StreamParams`, seeks through
  its own index and says when it is still being written; `MediaSource::Packets` opens `Pump`, `VideoReader` and
  `SoundReader` over one as over a file, hardware decode and fallback included. `PacketBytes` wraps any owner of the
  padded bytes (a slice of a ww_tape `MappedTape` with its hold, an `Arc<[u8]>`) in a read-only FFmpeg buffer: the
  decoder takes a reference, frame threads keep the owner alive, the last reference drops it. Parameters become
  FFmpeg's codec parameters (`params_in.rs`); a change of them drains the decoder and opens it again. A growing source
  is followed by the pump and read to its current end by the readers. `MemoryPackets` keeps a pump's packets as a
  `PacketSink` and gives them back as a `MemorySource`. Tested: eventfull_ffmpeg `tests/it/held.rs` (the file's frames
  bit for bit and its sound from MPEG-TS and MP4, also on NVDEC on alma-1b's GTX 1080 Ti; no packet's bytes allocated
  again on the way to a 4-thread decoder; a seek from the keyframe the index names; a source waited for while written;
  a size change between two parts), `src/held.rs` unit tests (padding, in place, owner dropped once); eventfull_player
  `tests/it/synth.rs` (held packets play frame-exact against their sound). Not yet: VA-API not checked (no device on
  alma-1b). The packet track and its `PacketSource` over `MappedTape`: TL-124.
- ✅ **TL-123 mux-from-packets**: a container written from stream parameters and packets, stream copy: piece E5 of
  zyablik's media on tape (P2555#1dec-0821b), for `zyablik export source`. `PacketMux::create` writes the header from
  `StreamParams` (codec tags a container does not take reset, as FFmpeg's stream copy does); `packet` takes a
  `HeldPacket` and hands its `PacketBytes` to the muxer by reference; the muxer's own bitstream filters convert
  Annex B and ADTS where MP4 needs it and back. Decode timestamps that go back, or a pts before its dts, are refused with
  `PacketsError::Timestamps` naming the packet and stream. A change of setup goes into MPEG-TS (new extradata as side
  data) and is refused by MP4 (`PacketsError::Changed`). `PacketMux::copy` reads a `PacketSource` from the keyframe at
  or before `from` to `to` (packets shown before `to` and the references they need), waits while the source grows, and
  with `CopyStart::Zero` makes `from` the file's 0: MP4's edit list then plays from the frame on screen at `from`.
  `Remux` writes through it. Tested: eventfull_ffmpeg `tests/it/mux.rs` (a file's packets into MP4 and MPEG-TS demux
  to the same packets, bytes and times, and ffprobe reads both; MPEG-TS into MP4 and back keeps times, frame types and
  frames; a span plays frame-exact in MP4 and from its keyframe in MPEG-TS; a source written in batches followed to its
  end; timestamps going back refused by packet; a size change into MPEG-TS and refused by MP4; no Rust-side copy of
  packet bytes, FFmpeg holding several by reference).
- ✅ **TL-124 packet-track**: a stream's packets on tape, decoded in place: piece E6 of zyablik's media on tape
  (P2555#1dec-0821c), crate `eventfull_packets` (the store never links FFmpeg). A packet track is an events track in a
  stream file of its own, window 0, an `eventfull_core::Packet` an item: its start the decode tick, its frame id the
  stream and its presentation tick (`Packet::frame`), its bytes padded for FFmpeg. The stream's setup (`StreamSetup`:
  parameters and origin) rides on a writer's first packet and where parameters change; each packet names the item
  carrying its setup and the IDR picture its group starts at. A video stream's keys track, in the project file, holds
  a `Key` per keyframe at its presentation tick; `PacketWriter` pushes a key only once its packet's chunk is sealed.
  `PacketTape` writes a pump's streams, `EncodedTape` an encoder's packets. `TapePackets` is a run's packet tracks as
  a `PacketSource` in decode order across them: each packet a `PacketBytes` over the mapped stream file, a seek to the
  IDR picture at or before a tick through the keys, a run followed while written (in the process or by a store open
  to read). `Keys` merges the run's and its backfill run's keys minus cuts; `find_frame` resolves a frame id.
  `Recovered` makes the two files agree after a stop: keys past the packets kept are cut (`Call::Cut`, frontier the
  keys recorded then, `ProjectState::removed_late` for the backfill run's), and a resumed writer pushes the keys of
  kept keyframes the keys track lost. eventfull_view decodes `Packet` and `Key` items by default (`decode/media.rs`):
  `IDR 12.3 kB`, coloured by frame type, timestamps, group and setup in the tooltip. Tested: eventfull_packets
  `tests/it/` (the demuxer's packets back from MPEG-TS and MP4, the file's frames and sound decoded from the tape, keys
  resolving every frame id, seeks at IDR pictures, packets in the mapped file, followed in the process and from a
  store open to read, resumed after a close and a stop equal to one write, keys agreeing with the packets kept for a
  cut at every block boundary of both files, an encoder's packets); eventfull_view `tests/it/media.rs`.
- ✅ **TL-125 packet-frame-index**: a video packet track's frame index read on demand from its keys
  (P2555#2dec-0540), `eventfull_packets::TapeFrames`, a `FrameIndex` for the player. The index is the one a scan of
  every packet gives (zyablik's `FrameIndexing`): each frame held by its presentation tick until a later packet
  decodes after it or more than 32 are held, a packet without a frame skipped, a frame not after the last placed left
  out (`place.rs`). `PacketWriter` runs that placement as it writes and gives a key an ordinal (`Key::ordinal`, core
  wire `w1.2`) where a placement started afresh at its packet agrees with the whole one: a probe beside the writer's
  placement until both hold the same frames, the same frames placed from the key's tick on; past 1024 packets, at a
  gap or at `PacketWriter::finish` without an answer, none. A key is pushed once its probe's packets are sealed, so a
  stop never keeps an ordinal the packets kept do not give. `TapeFrames` reads the frames between two such keys
  alone, a few groups kept, the frames after the last one once and on while the run is written (`refresh`, `follow`);
  `Recovered` replays from the last key with an ordinal, which gives the lost keys theirs and the resumed writer its
  placement. A track whose first packets were dropped counts from its first packet kept. Tested: eventfull_packets
  `tests/it/frames.rs` against `synth::scan`, the scan as zyablik has it (clean and faulty streams: no frame, late,
  a tick twice, held past 32, crossing a key, leading a key; an MPEG-TS recording on tape; a run followed while
  written, by `refresh` and by the thread; a writer stopped and resumed), `place.rs` unit tests. Differs from
  zyablik's scan in one place: a frame's duration takes the time base of the setup in force, where zyablik's takes
  1/30 s for every packet that does not carry the setup; only the last frame's span shows it. Measured
  (`eventfull_benchmarks packet-index`, gpd-omarchy, 2 Dec 2026, page cache warm): one hour at 60 fps, 216000 packets
  of 4096 bytes (915 MB), an IDR picture every 2 s: the scan of every packet 2149 ms, which a seek at a tick waits for
  up to that tick; on demand, open 3.4 ms, open to the first frame 3.2 ms, open to a seek at the middle 2.7 ms, a seek
  spread over the hour reading its group 76 us, a seek in a group kept 0.4 us.
- 🚧 **TL-130 picture-lane-keys**: a picture lane that never reads on the UI's thread, and zoomed out tiles by keys
  (P2644#2dec-1402). `FrameIndex` answers from memory: `poll_frame`, `poll_ordinal_at`, and its keys (`KeyRef`: frame 0
  and the keyframes it places without a read; `keys_len`, `poll_key`, `poll_key_at`). `TapeFrames` answers them from
  its anchors, kept groups (1280, least recently used dropped) and tail; a group they miss goes to its reader thread
  (`start_reader`, a ready callback after each read, joined on drop), and the blocking calls read with a file of their
  own outside the index's lock. `FrameSource` gives its `index()`; `PictureLane` asks only the `poll_` calls: zoomed
  out to a key or more a tile it tiles at every 2^n-th key, placed from the keys, else by frames as before, the tiles
  whose frames are read counted (`reading`). `FrameView` holds its picture while the cursor's frame is read;
  `Player::extent` is taken from memory. Tested: eventfull_view `tests/it/frames.rs` (a source whose blocking calls
  panic still lays out; key tiles keep their place under a pan; once read, the frames as from memory),
  eventfull_packets `tests/it/frames.rs` (the poll calls read nothing; the reader reads what they miss). Measured
  (`eventfull_benchmarks picture-lane`, build-1, 2 Dec 2026, page cache warm): four hours at 60 fps, an IDR picture
  every 2 s, a 1500-point lane, an index opened anew: a window of 4 s by frames, first layout 31.8 us, its 5 groups
  read in 3.6 ms, then 2.5 us; 600 s by keys, 8.4 us cold and 0.8 us warm; the whole video 7.8 us and 1.0 us, no
  group read; no read on the calling thread. Before, on the real 4.4 h broadcast, a cold layout took 235 ms at 600 s
  and 2.33 s whole.
- 🐛 **TL-122 player-before-first-frame**: the player shows no frame at tick 0 of an MPEG-TS file, whose sound starts
  21 ms before its first picture: `on_screen` is `None` until the clock reaches that picture. Seen with
  eventfull_player `tests/it/synth.rs` on a `.ts` recording.
- ✅ **TL-108 still-images**: stills without FFmpeg, piece 10 of the decoders plan (P2555#30nov-2130g):
  `eventfull_image`, pure Rust (`image` with `png` and `jpeg` only: zune-jpeg decodes), builds for wasm32.
  `decode_picture` (PNG or JPEG bytes as gray, RGB or RGBA; JPEG colour BT.601 full); `Stills` (`VideoRead` for a file
  or a folder's PNG and JPEG in name order, each shown for a `hold`, decoded on demand and kept, `Scaled` shapes
  scale and convert to every `PixelFormat`); `encode_jpeg(picture, quality)` in memory for gray, RGB and RGBA
  (alpha dropped), what zyablik's face crops need. `GpuPictures` draws gray, RGB (uploaded as RGBA) and RGBA with alpha.
  Tested: eventfull_image `tests/it/` (PNG and JPEG decode, JPEG round trip within 12 per channel, a folder read by
  span, rate and shape), eventfull_gpu `tests/it/pictures.rs` (colours read back; a PNG and a JPEG in the frame view).
- ✅ **TL-109 frame-index**: a video's frame index by a packet scan, piece 5 of the decoders plan
  (P2555#30nov-2130b). `eventfull_ffmpeg::FrameScan` reads the video stream's packets without decoding: each frame's
  start, keyframe flag and byte offset, put in presentation order. A frame is final once a packet decoded later has a
  decode time past its start (else after `REORDER_FRAMES_MAX` frames). `ScannedIndex` answers `FrameIndex` while the
  scan fills it. A file still being written grows the index: `read_on` meets the end, opens the file again, seeks back
  to the last packet read and goes on; `finish` completes it. `scan(path)` indexes a closed file. `FrameIndex` moved to
  `eventfull_picture` beside `FrameList` and `IndexedFrame`, the item of piece 15's frame index track
  (`eventfull_core::media::Frame` plus its tick); the player takes any `FrameIndex`. Tested: eventfull_ffmpeg
  `tests/it/index.rs` (a variable-rate recording in MP4 and MKV against its decoded frames' starts, spans and keyframe
  flags; a jump; MPEG-TS and MKV indexed while they grow, equal to the whole file's index), eventfull_player
  `tests/it/synth.rs` (a variable-rate recording frame-exact on its scanned index). Benchmark: eventfull_benchmarks
  `frame-index` (a 4 h 720p variable-rate MP4, 648000 frames: 3.3 s on gpd-omarchy). Not yet: the index as a store track (piece 15,
  P2555#13nov-1920d), the gallery's media page scanning the files it opens (TL-107).
- ✅ **TL-110 vaapi-decode-probe**: a GPU decoder that opens but does not decode is not offered and not kept.
  The case: VA-API's V4L2 request driver for Apple's AVD (Asahi Linux on an M1) opens and decodes a file from its
  start, but fails ("cannot decode into the already-exported surface layout", `Input/output error`) at the first
  picture of a fresh decode from a later keyframe of an H.264 stream with B-frames and container-held headers: every
  seek, and a file cut at such a keyframe. `devices()` encodes a 16-frame clip with libx264 (B-frames, headers
  apart) and counts a device only where its decode from the second keyframe gives the CPU's pictures
  (`video/probe.rs`; without libx264 no GPU counts). A `VideoReader` whose device fails before its first frame
  reopens on its fallback and starts the read again; a `Pump` whose device fails within its first 64 packets decodes
  them again on the fallback, frames already given dropped. Either reports it once as a `Fallback`
  (`VideoReader::take_fallback`, `Pumped::fallback`); a device that has given frames fails as before, no retry.
  Tested: eventfull_ffmpeg `tests/it/read.rs` and `tests/it/write.rs` (a reader at a later keyframe, a pump of a
  cut file: on the M1 both fall back with the CPU's frames; elsewhere nothing falls back).

- ✅ **TL-114 ffmpeg-codec-name**: `VideoReader::codec` names the stream's codec as FFmpeg does (`h264`, `hevc`,
  `av1`), so a caller can key what it learns about a decoder by codec. Tested: eventfull_ffmpeg `tests/it/read.rs`.

- ✅ **TL-113 ffmpeg-threads**: a decode on every core. `VideoOptions::threads` (`DecodeThreads`) sets the CPU
  decoder's threads: frame threads, slice threads or both, a count or one a core; one by default; a GPU's decoder
  takes none, and the fallback keeps the setting. `Threaded` runs a frame sink on a thread of its own behind a
  bounded queue; a frame goes to it by a new reference to the decoder's buffers (`share.rs`), never copied, and the
  sink's error or panic comes back to the pump. `Pumped::decode_threads` reports what the decoder ran. Tested:
  eventfull_ffmpeg `tests/it/write.rs` (zyablik's five proxies of a recording with B-frames byte for byte the same on
  4, 3 frame, 3 slice and one-a-core threads, and with every sink threaded behind queues of 1 and 8; a threaded
  sink's error and panic reach the pump). Benchmark: eventfull_benchmarks `media-read` on a 180 s 1080p60 H.264
  file, 14 cores: 464 fps on one thread, 1822 fps on one a core (3.9x).
- 🚧 **TL-136 pan-cost**: a pan of the timeline settles a frame after the last move wherever its lanes show few items a
  point (P2644#2dec-2245). Below a leaf block of the item tree a lane's cell is cut in two where its halves stand
  apart by more than a merge reaches and the block is sparse, under `BINS_FROM_ITEMS_PER_PX`: a sparse track zoomed in
  reads about the items it shows, not the 2048 of a leaf block and their chunks, and a burst stays one group. On a
  4.4 h broadcast with every lane in view, a pan at spans of 15 s to 8 min settles in 18 to 54 ms, from 120 to 330 ms.
  Tested: eventfull_view `tests/it/events.rs` `a_sparse_track_zoomed_in_reads_about_what_it_shows`,
  `a_pan_never_changes_a_glyph_or_its_label`, `frame2_zooms_around_the_error`. Open: at spans of 15 min to 2 h a pan
  still takes 0.2 to 0.7 s; a keyframe or packet track's times come only from chunk bodies that hold its payloads,
  more than the 64 MiB chunk cache keeps.
- 🚧 **TL-132 zoom-cost**: a zoom step on a 4.4 h, 60 fps broadcast shows its picture lane in about 0.1 s
  (P2644#2dec-2002b). A picture lane whose frame step reaches a key tiles by keys. A keyframe tile decodes its
  keyframe alone (`VideoRead::keyframe_at`); the tiles of one group of pictures decode from one seek
  (`VideoRead::frames_at`), the player's thumbnail reader batching them, and an exact read skips the non-reference
  frames it never shows. `Timeline::lane_times` gives each lane's layout time to a host's benchmark. Tested:
  eventfull_view `tests/it/frames.rs` `tiles_whose_frame_step_reaches_a_key_stand_for_keys`, eventfull_ffmpeg
  `tests/it/read.rs` `a_keyframe_reads_alone_and_ticks_of_a_group_read_from_one_seek`, eventfull_player
  `tests/it/play.rs` `thumbnails_of_a_group_decode_in_one_read_and_a_keyframe_alone`, eventfull_timeline
  `tests/ui/widget.rs` `the_list_drawn_times_each_lane`. Open: a packet lane of the whole broadcast takes 7 s to
  build its bins; tiles of single frames, at spans under 10 s, take 0.7 s.
- ✅ **TL-131 series-hover**: a tooltip over a series lane gives the time under the pointer and each channel's value
  there, written as the cursor's: exact with its unit, after the channel's name, both samples where it falls between
  two (P2644#2dec-1403). The worker lays out the lane under the pointer with `SeriesLaneInput::hover`, the pointer's
  tick of the view's clock; `SeriesLane::hover` holds the value and `Timeline::pointed_values` hands it to a host.
  Tested: eventfull_view `tests/it/series.rs` `the_value_at_the_pointer_is_the_cursor_s_there`, eventfull_timeline
  `tests/ui/widget.rs` `hovering_a_series_shows_each_channel_s_value` (the tooltip's lines in the window).
- ✅ **TL-133 event-layers**: fixed, an events lane drew and counted only the items of the run the catalogue names for its track, the newest layer's: a track written a run per chunk lost every other chunk's items (P2644#2dec-1512). The worker lays an events lane out over the track's current layers. Each stretch of ticks a run owns (`TimelineTrack::coverage`) is an `EventLayer`: that run's reads and the ordinals of its items starting there, numbered on from one layer to the next (`eventfull_view::events::EventLayers`). `events::layout_layers_into` and `packets::layout_layers_into` lay a lane out over them, each layer's cells and segments apart, so a group never crosses a layer's edge. Hover, `LaneDecoder` and the packet card read through the same numbering. Each layer has a cache of bins, the layers spending one budget; a layer showing part of its run reads the store's segments. A layer of a run being written is taken again after each change, and a put ends the worker's epoch, so a new layer shows. A track no put shows is its run alone, as before. Tested: eventfull_view `tests/it/event_layers.rs` (every chunk run's items from bins and from segments, ordinals on across a chunk's edge, a layer cut short draws its own items, warm frames allocate nothing), eventfull_timeline `tests/ui/widget.rs` `a_track_of_chunk_runs_draws_every_runs_items`.
- ✅ **TL-134 lane-notes**: resting the pointer on a lane's name shows what its host says of the track: `Timeline::set_lane_notes` takes a `LaneNotes`, a function of the track's facts, called only while that head is hovered (P2644#2dec-2042c). The tooltip gives the track's name, then the note. Each head of a track lane is a widget named by the track for assistive tools; `Timeline::head_rect` gives where it was drawn (`widget/heads.rs`). Tested: eventfull_timeline `tests/ui/widget.rs` `a_lane_s_name_shows_the_host_s_note` (a note shows on its head, none on a track without one, none off the heads).
- ✅ **TL-135 lane-resize**: a drag on a lane's lower edge in the heads sets its size across the time axis, `LaneDef::across_px` of the layout, whole points from 16 to 800; with time down, the column's right edge (P2644#2dec-2042d). A double-click on the edge gives the lane back its default size. `TimelineResponse::resized` says each change, `done` on release, so a host keeps the size it ends at. The edge grabs 3 points either side and shows the resize pointer (`widget/heads.rs`). Tested: eventfull_timeline `tests/ui/widget.rs` `a_drag_on_a_lane_s_lower_edge_sets_its_size` (the layout, the lane on screen and the reports; the reset).
- ✅ **TL-137 lane-name-fit**: a lane's name ends in `…` before the value axis' texts of a series lane, or at the head's edge, instead of running under them or past the head (`widget/mod.rs` `elide`, `series::value_axis_room`). Tested: `widget::elide_tests`.
- ✅ **TL-138 lanes-behind**: the window shows a chip at each edge across with lanes past it: "+N lanes ⌃" at the top of the heads for the lanes scrolled past, "+N lanes ⌄" at the bottom for those still to come ("‹ +N lanes" and "+N lanes ›" with time down) (P2555#3dec-1011). A click scrolls a page that way, the lane the edge cut coming in whole (`Arrangement::page_back`, `page_on`). The UI says lanes, never rows or columns: a track is the data, a lane its drawn strip. Tested: eventfull_view `tests/it/arrange.rs` `a_page_back_ends_with_the_last_lane_the_near_edge_cuts_and_stops_at_the_start`, eventfull_timeline `tests/ui/window.rs` `the_near_chip_brings_back_the_lanes_scrolled_past` (both orientations); gallery page Lanes past both edges.
- ✅ **TL-139 view-width**: a button at the readout bar's right end shows the window's width ("150 ms ⌃"); a click lists the standard widths, 1 µs to a week (`eventfull_view::VIEW_WIDTHS`), and picking one zooms to it about the cursor where the window shows it, else about its middle (`ViewState::set_span_s`) (P2555#3dec-1011b). Follow keeps the window through it. A width outside the view's limits is listed disabled, its tooltip naming the limit (`ViewState::shows_span`). The readout bar's "view" field is gone: the button shows it. `window::open_width_menu` opens the menu for a key or a host (`window/width.rs`). Tested: eventfull_view `tests/it/window.rs` `a_standard_width_zooms_about_the_cursor_else_the_middle`, eventfull_timeline `tests/ui/window.rs` `the_width_button_lists_standard_widths_and_zooms_about_the_cursor`, `a_width_the_view_does_not_show_is_listed_disabled_with_the_reason`; gallery page Standard view widths.
- ✅ **TL-140 timeline-follow**: follow keeps the cursor at a set place on screen as playback or live data moves (P2555#3dec-1010). The window's ruler head has a follow button after the A B C switch: off, on (filled), or let go (accent outline) after the person's pan or drag; a click turns follow on, off, or takes the view back (`ruler::show_head_follow`, `FollowButton`). A triangle handle on the ruler's edge at the lanes marks the place, a fraction of the window (`Transport::follow_place`, default the middle); a drag along the ruler moves it and shows a dashed line across the lanes (`window/follow.rs`). `Follow::Place` replaces `Follow::Centre` and is the default. The host says which time to follow: the playhead through `ViewState::drive` while playing, or its own time, such as live data's newest tick, through `ViewState::follow_to`, playing or not. A zoom (`zoom_about_px`, `zoom`) and the width menu (TL-139) keep follow and, while follow moves the window, zoom about the handle; any pan or scrub of the person lets go while follow is on, paused too (Q170). Tested: eventfull_view `tests/it/transport.rs` (`follow_turns_pages_or_holds_the_playhead_at_its_place`, `the_follow_place_stops_at_the_edges_and_refuses_nan`, `a_hosts_follow_time_moves_the_window_playing_or_not_until_a_pan_lets_go`), eventfull_timeline `tests/ui/transport.rs` (`the_follow_button_turns_follow_off_and_takes_the_view_back_after_a_pan`, `a_drag_on_the_handle_moves_where_follow_holds_the_cursor`, `a_zoom_keeps_follow_about_the_handle`); gallery page Following the playhead.
- ✅ **TL-141 offsets-from-play-start**: while the transport plays, offsets that count from the cursor (S26's default) count from where play began, so the offset comb holds still under the moving playhead instead of sliding across the page with it; zoomed in, that slide crossed a page per span and made the offsets unreadable (P2644#3dec-1003b). `ViewState::played_from` is the cursor when play started or the person last put it (a seek while playing starts it again; a speed change keeps it), none while paused; the timeline passes it as `RulerInput::played_from`, the layout's `reference` is then `Reference::PlayStart` and the head reads "offset from play start". A pinned reference and the window start stay as set. Tested: eventfull_view `tests/it/ruler.rs` `offsets_count_from_where_play_began_while_playing`, `tests/it/transport.rs` `the_view_keeps_where_play_began` (own clock and host playhead); eventfull_timeline `tests/ui/transport.rs` `the_offset_comb_holds_still_while_playing`.
- ✅ **TL-142 packet-lane-time**: a packet lane draws each packet alone at its frame's presentation tick, so an IDR picture sits on its key in the keys lane; with B-frames it decodes frames before it shows (P2555#3dec-1028). `Decoder::moves` and `Decoder::shown_at` say where an item shows when that is not its start; `EventLaneInput::shown_at` moves each item drawn alone there before labels are placed, keeping its length; groups stay where their items start. The tooltip gives the presentation time first, the decode time under it. The lane's menu, a secondary click on its name (`widget/lane_menu.rs`), switches to decode order: `LaneDef::time`, `ItemTime::Shown` or `Start`, saved in the layout (wire `w1.3`); disabled, saying why, on a lane whose items show at their start. Stored items are unchanged. Packet rows with time down still draw at the decode tick. Gallery: "Packets on one clock" over `SampleStore::with_video`. Tested: eventfull_view `tests/it/media.rs` `packets_draw_at_their_presentation_ticks`, eventfull_timeline `tests/ui/widget.rs` `a_packet_sits_on_its_key_and_the_menu_draws_decode_order`.
- ✅ **TL-143 lane-info**: an i button at the end of each lane's name opens a window with its track's full definition (P2555#3dec-1028b): kind and item type, label, dimensions, id and number; clock, rate, a series' period, scale and unit; items or samples, their first and last ticks, size on disk and chunks; each run with its state, items and span; the producer, commit and inputs of the run shown; the host's note and what wrote the run. The widget's worker writes an `eventfull_view::sheet::Sheet` for each open window (`track_sheet` over `RunFigures`, the chunk directory's sizes, nothing read a lane does not); `eventfull_timeline::card::sheet` draws it (`widget/info.rs`). A window first opens beside its button. `LaneNotes` now gives a `LaneNote`: `text`, whose first line shows on the name, and `written_by` rows for the window. The name's tooltip stays compact: name, kind and item type, the note's first line. `Timeline::toggle_info`, `info_open`, `info_button`, `sheet`. Gallery: "Lane info". Tested: eventfull_timeline `tests/ui/widget.rs` `the_i_button_opens_the_track_s_definition`, `a_lane_s_name_shows_the_host_s_note`.
- ✅ **TL-144 rich-tooltips**: every tooltip and the info window draw as one card (P2555#3dec-1028c): a title with its colour swatch and the item's number, a line with its time, then rows of name and value in groups under headings, names dimmed, values in mono with their units dimmer, a swatch of a category's colour or a size bar beside a value. `eventfull_view::card` holds the shared shape (`Row`, `Mark`, `Size`, `size_fill_permille`: a step per doubling up to 16 MiB); `Tooltip` gains `title`, `heading` and `row(..).unit(..).mark(..)` in its kept buffer, so a warm hover still allocates nothing; `Sheet` rows are `SheetRow`s. `eventfull_timeline::card` draws them: `Card`, `items` (an item's card; a group's count and a row per item), `values` (a series lane), `summary` (a lane's name), `sheet`. Packets read as `IDR frame`: Frame (type, size in kB with a bar, keyframe), Stamps, Stream; keys, field decoders and the text and hex fallbacks give titles; the samples' CAN frames give the message, Frame and Signals with units. Gallery: "Item tooltips", each example before (plain lines) and after (the card). Tested: eventfull_view `tests/it/media.rs` `a_packet_track_reads_as_frame_types_and_sizes`, `decode::tests::tooltip_rows_carry_headings_units_and_marks`, eventfull_timeline `tests/ui/widget.rs` `a_hovered_packet_shows_its_card`.
- ✅ **TL-145 shift-fast-wheel**: holding Shift makes the wheel scroll the lanes or pan time five times as far, on the axis it was turned on, in both orientations (P2555#3dec-1301b). Before, Shift turned the wheel sideways, as egui does by default: egui folds a Shift-held wheel into its x delta, so the window keeps the axis of the last raw wheel event and turns the delta back (`window::unshifted`); `arrange::Wheel::fast` and `FAST_WHEEL` scale it (`arrange/mod.rs`). The controls table in `window/mod.rs` and the Window gallery page say so. Tested: eventfull_view `tests/it/arrange.rs` (`the_wheel_scrolls_lanes_and_sideways_scrolls_time`, `the_wheels_axes_turn_with_the_window_when_time_runs_down`), eventfull_timeline `tests/ui/window.rs` `shift_keeps_the_wheels_axis_and_moves_five_times_as_far`.
- ✅ **TL-146 viewer-layout**: the window wins vertical room and its overview takes the pointer (P2555#3dec-1259). The toolbar row is gone: the overview's head cell holds the name "eventfull" and the orientation switch, beside the strip on the top row, stacked over the strip where it runs down the side, which now starts beside the lanes (`arrange::Arrangement::overview_head`, `overview_down`, `Hit::OverviewHead`; `window/chrome.rs` `brand`). The project's title or source, such as zyablik's broadcast URL, is the name's tooltip. The overview's window box takes a drag: inside it pans, either end moves that end of the window (a zoom about the other), a click beside it centres the window there (`window/overview.rs`, `OVERVIEW_LABEL`). The marker lane or column takes no room while no marker exists (`arrange::Input::markers`); its content stays owed to E7. `theme::install_tooltip_delay` sets a context's tooltip delay to `TOOLTIP_DELAY_S`, 0.2 s; the gallery installs it. Tested: eventfull_view `tests/it/arrange.rs` (`without_a_marker_the_marker_lane_and_column_take_no_room` and the frames' parts); eventfull_timeline `tests/ui/window.rs` (`the_overview_box_pans_on_a_drag_and_zooms_on_a_drag_of_either_end`, `time_running_down_the_overview_box_drags_along_its_height`, `the_name_shares_the_overviews_row_and_its_tooltip_shows_the_title_soon`, `without_a_marker_the_ruler_sits_right_under_the_overview`); gallery page Before the first marker.
- ✅ **TL-147 lane-sizes-per-orientation**: a lane keeps one size for time across and one for time down, each with its own default, and lanes of default size fill the window (P2555#3dec-1259b). `LaneDef::down_px` (wire w1.4) beside `across_px`, read and set through `LaneDef::size_px` and `set_size_px` by the layout's orientation; `lanes::build` takes the one for the way time runs. A drag on a lane's edge sets only that way's size and `LaneResize::orientation` tells the host which (zyablik keeps both under `zyablik.lanes`). The defaults stay per orientation (rows 32 or 72 points, columns 110 or 384); `LaneSize::grows` marks a default size, and the arrangement grows such lanes alike into the room left across, up to `arrange::GROW_MAX` (4) times and to whole points (`arrange/place.rs` `Placed::grow`). Tested: eventfull_view `tests/it/arrange.rs` `lanes_of_default_size_grow_to_fill_the_window_across`, `tests/it/layout.rs` round trip; eventfull_timeline `tests/ui/widget.rs` `a_lane_keeps_its_size_for_each_way_time_runs`; gallery page Lane sizes per orientation.
- ✅ **TL-148 kept-looks**: an event lane decodes each sealed item's payload once for its labels, colour category and shown place, and keeps them for its next layouts, so a drag's frames read no payload again (P2555#2dec-2351). `ItemLooks` (`decode/looks.rs`) keys an item by its layer and its ordinal in that run, sealed items only, in two generations of `LOOKS_ITEMS_MAX` (4096) items; `LaneDecoder::with_looks` uses it, `EventLayers::sealed_at` names the place. The timeline worker keeps one per lane beside its bins and lets it go when a layer's run or the decoders change. On lagoda1337's broadcast (zyablik zoom bench) pans at 494 s went from 70 to 18 ms. Tested: `tests/it/decode.rs` `kept_looks_decode_each_item_once`, `decode/looks.rs`'s generations.
- ✅ **TL-149 vertical-text**: with time down a packet row's decoded line wraps over the lines free before the next item instead of ending in "…" on one line (P2555#3dec-1301). It breaks after a field, else at a space, else on a char (`packets/text.rs` `wrap`), at most `WRAP_LINES_MAX` (8) lines past its first, kept clear of the next mark's line and of error rows (`Placing::free_lines`); only its last line is cut. Its first line keeps its place after the length; further lines start under the id, past Δ and the direction (`Row::more`, `more_at`, `last_line`). A row with a second line free shows its fields even where the column alone would drop them (below `FIELDS_FROM_PX`). Error rows wrap too, up to the next mark of either pass. A warning or error row's fill, the selected outline and the hit test cover every line; the card goes under the last. Event lanes' labels are unchanged: they choose among their decoder's shorter labels and never cut. Tested: eventfull_view `tests/it/packets.rs` `a_row_wraps_its_line_until_the_next_item`, `packets::text::tests::a_text_wraps_after_fields_then_spaces_then_chars`; eventfull_gpu `v02_*` snapshots; gallery page Text wrapped to the next row.
- ✅ **TL-129 player-fast-video**: above 2 times the player shows every frame of a fast video, a low-rate proxy of the
  same picture on the same clock, so fast play moves on evenly where the source alone shows one keyframe per stride
  (P2644#2dec-1403). `FastVideo` in `PlayerInput`, or `Player::give_fast` later, in place of an earlier one; it reads
  on a reader thread of its own (`ReaderKind::Fast`), forward and in reverse by group of pictures. Each of its
  pictures stands for the source's frames its own frame spans (`OnScreen::last`, `OnScreen::stands_for`), so
  `PlayerFrames` answers the frame view with it. Past the fast video's frames the player shows the source's keyframes,
  and moves back to the fast video where the playhead crosses into it; at 1 and 2 times, on a seek and once paused it
  shows the source. `PlayerSettings::fast_above` (was `keyframes_only_above`). Tested: eventfull_player
  `tests/it/fast.rs` (every fast frame on screen at 4 and 8 times forward and back, standing for the clock's frame; the
  source at 1 and 2 times; keyframes past the fast video's end and the fast video again on the way back; the source's
  frame once paused and at the start; a fast video given later takes over and one given after it replaces it, the
  earlier reader ending).
- ✅ **TL-127 tape-seek-cost**: a seek of a run's packet tracks costs no look at the store where nothing changed for them
  (P2644#1dec-0821c). `TapePackets` keeps each video lane's `Keys`, read at the first seek. A seek looks at the store
  again only where its subscription shows a change of its tracks, a run or the project. A change of a keys track reads
  only the keys added since (`Keys::read_on`); a run's or the project's change, which may be a cut, reads them whole at
  the next seek. `TapeFrames::refresh` reads on the same way, so a followed capture reads each key once. Measured
  (`eventfull_benchmarks packet-seek`, alma-1b, 2 Dec 2026), a seek to its first packet on a closed run at 60 fps with
  an IDR picture every 2 s: one hour (1800 keys) median 4334 us before, 122 us after; six hours (10800 keys) 10117 us
  before, 178 us after. Before, every seek took the store's snapshot for each lane and decoded every key. Tested:
  eventfull_packets `tests/it/follow.rs` (keys read on at each of two stops of a written run equal the keys read whole;
  seeks while it grows and after its close land where a seek of the closed run lands).
- ✅ **TL-128 series-look**: a host names a series track's channels, gives its unit, how its channels share the lane
  and its value scale, for numbers that carry none of their own (P2644#2dec-1403). `SeriesLook` per track label from
  the host's function in `Decoders::set_series_looks`; the widget's worker applies it to `SeriesLaneInput` (`unit`, `names`,
  `channels`, `value`). A lane of one channel is named by it, and the value at the cursor starts with it
  (`low -31.7 dB`). Tested: eventfull_view `tests/it/series.rs` `channel_names_name_lanes_and_cursor_values`.
- ✅ **TL-126 synth-closed-gop**: the synthetic recording's encoder closes every GOP by default (P2555#2dec-0723).
  With B-frames and a container whose headers go in extradata (MP4, Matroska), libx264 left later keyframes as
  open-GOP recovery points, not IDR pictures: only the file's first frame could start a decode. `eventfull_ffmpeg`'s
  `H264Shape::closed_gop` sets `AV_CODEC_FLAG_CLOSED_GOP` (`Flags::set_flags` overwrites rather than ORs, so it is
  combined with `GLOBAL_HEADER` in one call); `synth::WriteOptions::closed_gop` (default `true`) carries it to
  `Recording`'s writer, `false` kept for callers that still want open GOP. Tested: eventfull_ffmpeg
  `tests/it/packets.rs` (an MP4 file's keyframes all IDR by default; `closed_gop: false` keeps the old recovery-point
  shape), `tests/it/from.rs` (a resume from a middle IDR picture in MP4 writes what a read from 0 writes);
  eventfull_packets `tests/it/round_trip.rs` (the keys track lists an IDR at every GOP of an MP4 recording, and a
  seek to each lands on it, not only the first).

From the [survey of other tools](#survey-of-other-timelines-13-oct-2026): drawing.

- 📋 **TL-112 user-items-other-clocks**: user items anchored on a clock other than the view's reference clock are
  not drawn or edited by the timeline: the time axis converts only its own clock. Needs the clock maps the lanes
  use (`widget/edit.rs` `place_on`).
- ✅ **TL-111 ffmpeg-render**: what a clip's render needs from one read of a file. `Pump::run_ranges` reads ranges
  in their order, each sought to the keyframe before it (further back where the index points past it), and gives the
  frame sinks the ranges back to back on an output clock from tick 0: the first frame is the one on screen at the
  range's start, given from it; a frame across the end is given to the end; sound is cut to the sample, on the range's
  grid of samples. `SoundGraph` runs FFmpeg's sound filters from an `-af` spec on the media clock;
  `Filtered::with_sound` puts one before a sink. `SoundEdit` resamples the sound to a shape and lets a closure change
  its samples (a mute, a tone) before the sink behind it. `Mux` writes encoded video and sound into one file, the
  sound held until the first video frame (at most 10 s). `VideoEncoder` and `SoundEncoder` share the encoders with it.
  Tested: eventfull_ffmpeg `tests/it/render.rs` (three ranges of a stamped recording with B-frames: stamps, times and
  sample counts exact; sound only; a sound graph muting 1 s to 2 s; an edit's silence exact to the sample; a mux of
  two ranges read back: stamps in order, the tone). Not yet: hardware encode through VA-API (frames uploaded to the
  device).
- 🚧 **TL-42 aggregation-glyphs**: one visual language for "this is several events, zoom in": a minimum width, a
  pattern, and the count printed in place of the name; a merged bubble lists the first values and the count. The
  representative is the longest or most severe (CORE-54); errors never merge into normal events; a lone event
  never disappears (1 px minimum); the collapse decision doesn't flicker at the screen edges; double-click a
  group zooms to fit it (Tracy, Perfetto, Saleae, Vampir, vis-timeline). Supersedes the ad-hoc part of TL-30 and
  TL-3. *expected*
  Event lanes (E3, frame 2): `eventfull_view::events` merges store segments under 3 px when one neighbour is under
  4 px and draws errors in their own pass on top: a store group whose flags hold an error is an error mark on its
  pixel, labelled by the names of the error bits in its flags ("CRC, form", `FlagTable`), counted only where its
  items were read, while the normal glyph under it counts its items. Wide groups get a density
  histogram on a grid of ticks fixed by the scale, a block or a hatch (OQ1, a setting). Heights rise by the
  log of the count, one item lowest, a step each decade up to the lane's `CountScale` (S31: 10^4, 10^6 the pick,
  10^9), saved in `LaneDef::scale`; a count past it draws full with a chevron (`GroupMark::over`). Panning never
  changes what is shown of the same items: groups never cross a cell line (aligned blocks of the item tree whose
  starts lie within `CELL_PX`, 256 pt, `events/cells.rs`), a lane reads every cell it meets whole, so a group the
  edge cuts counts the whole group, the merge and glyph rules run in ticks, and a glyph and its label are laid out
  whole and cut by the lane's edge (`Mark::reach`, `Label::reach`); labels are placed within their cell from the
  cell alone (`a_pan_never_changes_a_glyph_or_its_label`). A long burst shows as several groups, one per cell. A
  frame finds the cells from the item tree and makes one `EventReads::segments` call over them at a point's ticks,
  bounded by `SEGMENTS_PER_PX_MAX` and `EDGE_SEGMENTS_MAX`, and reads the payloads of the items it labels.
  `eventfull_timeline::events` paints it in both orientations; the gallery shows it on its Event lane page. Holds
  and double-click to fit are not done.
- 🚧 **TL-44 instant-glyphs-and-holds**: a zero-duration event is a fixed-size diamond or triangle whatever the
  zoom, filled when several coincide; an unchanged value between two samples is a hold bar (Blender dope sheet,
  Godot, Tracy messages). Settles the minimum-width question of TL-35 and TL-9. *expected*
  Instants are diamonds of 4 px half size, 5 px for errors (`eventfull_view::events`); hold bars are not done.
- 🚧 **TL-43 label-fitting**: the decoder offers several label lengths ("0x123 [8] 01 02..", "0x123", "123") and
  the widget draws the longest that fits, more detail as the event gets wider; the full text is always on hover;
  one key cycles the amount of text on the canvas: none, labels, labels and values (Tracy name shortening, Sonic
  Visualiser; Perfetto #142 is the complaint). Needs CORE-59. *expected*
  Event lanes fit the decoder's longest label clear of the edges, the next glyph and error labels, which win
  (`eventfull_view::events`, `ItemLook`); the key cycling text amounts is not done.
- 🚧 **TL-45 analog-drawing-rules**: per pixel column a min-max line with an inner mean or RMS band, then a line
  with a dot per sample once samples are about 4 px apart (the dots say "these are real samples"); hover reads
  min / mean / max of the bucket when zoomed out. Step or linear interpolation, a gap policy (connect never,
  always, under a threshold), Y range that follows the visible window or is locked, log scale, reference lines,
  off-scale values hidden, clipped or overlapping. The value axis in the header is the control: drag pans, wheel
  zooms, double-click autoscales, right-click picks units; tracks with the same unit share a scale unless
  unlinked. Stack and fit commands, a normalised overlay, a derivative view, a min / max band (Audacity,
  Joulescope, Vivado, iZotope RX, Vampir, Grafana, asammdf, After Effects). The drawing side of TL-20; data from
  CORE-50. *expected*
  Series lanes (E4, frame 4): `eventfull_view::series` folds the summary level of at most a point's samples into
  min-max columns with a mean, and draws a line through the samples with a dot each from 6 px apart. A restart is a
  cut. Reads are bounded by `NODES_PER_PX_MAX` and
  `RAW_SAMPLES_PER_PX_MAX`. Columns lie on one grid from sample 0, a power of two wide, half a point to a point
  (`column_width`): the store's (`ChainReader::series_columns`) zoomed out, the same folded from samples below the
  coarsest summary node, so a pan never changes a column and a coarser column is the finer ones under it. NaN and infinite samples stay out of envelopes, lines and ranges: they are counted and marked at the
  lane's edge (`EdgeMark`). Each lane clips what it draws and marks samples past its range. A growing track's range
  follows `RangeRule`, a setting: widen with a mark where it widened (the pick), or fixed. Channels overlay or get
  a lane each (S5). The value at the cursor is the sample on its tick, or the two it lies between, marked, written
  exactly (`CursorValue`). `eventfull_timeline::series` paints it in both orientations; the gallery's Series lane
  page shows frame 4 live. The value axis is one per lane over every stretch, never flattened per scale: linear or log
  (`ValueScale`, saved in `LaneDef::values`; lanes sharing a scale share a `ValueAxisState`). Log is symmetric about zero,
  linear within its floor, so zero and negative values stay on the axis: the floor is the decade under the smallest
  magnitude away from zero of any scale's data, 1 to `LOG_DECADES_MAX` (6) decades under the top; ticks are decades with
  SI prefixes, every second, fifth or tenth labelled when crowded. A change of the track's scale (an autoranging meter
  going from mA to µA, with or without a restart) is a dashed mark saying what a count is worth before and after
  (`SeriesLane::rescales`). The lane's head is the axis' control (`value_axis_control`): double-click fits the range to
  the window's data on either scale, right-click opens linear, log, fit and whole track, L toggles linear and log
  (`tests/it/series.rs` in the gallery, `autorange_*` snapshots). Hover readout, drag and wheel on the axis, units on
  right-click and the other rules are not done.
- 📋 **TL-46 state-track-rules**: value to label and colour maps, thresholds that turn a number into named states,
  equal consecutive values merged, a hold / timeout policy (a state stops being drawn when no update came for
  too long), an "unknown" look, pending states, a light background for a lifetime, labels that can be hidden to
  compress lanes (Grafana state timeline, Foxglove State Transitions, SystemView). Details for TL-39 and CORE-45.
  *expected*
- 🚧 **TL-47 ruler-design**: two tiers, a coarse row that stays readable ("12:03:14", "T+5 s") over a fine row of
  offsets ("+250 ms"); the leftmost label is the absolute time of the window and ticks are offsets from it;
  digit grouping for full precision ("1:23 456,789,012 ns"); the largest unit that needs no fractions; hover
  shows the exact time; several rulers stacked (since capture start, wall clock, since a marker, device uptime,
  sample or event index), each with a unit menu on right-click; named zoom presets in 1-2-5 steps on keys
  (Tracy, Surfer, GTKWave, Pro Tools, Gantt timescales, SystemView). The "proper time strip" of TL-15 and the
  cure for TL-7. *expected* Started (E2, frame 12): `eventfull_view::ruler` lays out the ruler along a `TimeAxis`
  in three styles (A instrument scale, the default; B vernier; C compact; S2 in `Layout`): wall time and offsets
  from the cursor as two scales on one ladder, tick life, labels fitted per orientation with the prefix shown
  once, the cursor flag (the tick in full, exact where its decimal ends), the selection's exact Δ and rate, markers, and a second clock's comb through its map. Offsets
  count from the cursor else the window start, the window start, or a pinned tick (S26, `ViewState`). Time is
  exact: each clock's `Grid` holds its ticks and every ladder step down to its tick (attoseconds at most), and a
  rounded text starts with "~"; above a day, clocks on the Unix epoch read UTC dates (no leap seconds; "18 Nov 2026" by default, ISO as
  the S29 setting's other value, `RulerInput::date`), stepping 2,
  5, 10 and 15 days from each month's first, then months and years. Layout
  cost: `eventfull_benchmarks ruler`. Labels and landmarks fade with their position over `LABEL_FADE_PX` (24 pt) toward the ends and
  toward what takes their room, and the edge label cross-fades with the last tick label: panning never pops a label. The ruler has
  its own size (S30, an app setting: `RulerSize` 85, 100, 115, 125, 150 %, `LabelFit::scale`, `Theme::ruler_sized`): text, combs and
  thickness grow together, rounded to whole points. A device comb through a map of many segments keeps one level along the axis, that of its
  most compressed segment, and names only real jumps; `ClockComb::rates` gives each segment's rate in ppm. `eventfull_timeline::ruler` paints it with time across or down, with the A B C switch in its head cell
  (`tests/ui/ruler.rs`). The head names the first wall label's time in full, decimal zeros dropped (`head_time`): in
  the tick font where the label font is too wide, then over lines broken at a space or before the decimal point, beside
  the switch in a short head; never cut (`the_head_shows_the_full_time`). Hover readout, stacked rulers and zoom
  presets are not yet in it.
- ✅ **TL-68 debug-overlay**: a switchable overlay over series and event lanes showing what the store did to draw
  them, from the store's explain (CORE-94) and the lane's own layout, never a read of its own: chunk lines (piece
  changes stronger); a strip of the level that answered each cell or column (items, sums of 16 or 128, item tree,
  entry; series level and node group) and the cell or column grid; a strip and wash of unread, lost and damaged
  stretches with their places. No overlay text covers the lane's data: the lane's facts (layout time, parses, bytes
  read, pieces, kept bytes, cold or warm; chunks, stretches, levels) make a one-line readout strip beside the lane
  (`overlay::readout_strip`, `paint_readout`), and the labels of the chunk and bands under the pointer (items, bytes,
  ratio, codec, place) a hover readout (`overlay::hover`). Lines too dense to draw and lists cut short are counted in
  the facts. `OverlaySettings` (off by default; boundaries, levels, timings, damage switch alone), saved
  with the layout as `Layout::overlay` and switched by command `view.debug_overlay`,
  `eventfull_view::overlay` (`layout`, `events`, `series`), `eventfull_timeline::overlay::paint`, both orientations.
  Gallery page Debug overlay (`pages/overlay.rs`), frame 2 at three zooms and frame 4's phase currents. Tested:
  `eventfull_view` `tests/it/overlay.rs` (the overlay changes no read count of the lane, cold and warm, three zooms),
  `eventfull_timeline` `tests/ui/overlay.rs` (snapshots `overlay_{h,v}_{light,dark}`), gallery `tests/it/overlay.rs`.
  Seen with it: frame 2's whole-run lane parses all 21 chunks cold (TL-65).
- ✅ **TL-76 overlay-styles**: the debug overlay (TL-68) in three styles, `OverlayStyle` in `OverlaySettings` (saved with
  the layout, command `view.debug_overlay_style`): facts, the first version; layout, under the lane on its time axis a
  chunk band (a box per chunk, or per chunks starting in one point merged and counted, filled by its mean bytes over the
  track's largest chunk, so a chunk's height does not move with pan and zoom; RAM, disk and damaged filled, unread
  outlined) with the pieces over it, and a pyramid band (a lane per summary level, coarsest on top, tree levels with one
  block in view folded into one lane; a box per block filled by the share held, merged boxes dotted, a bar when read
  this frame, the level that answered marked and two lanes thick); memory, the running total of bytes held along the
  lane against a fixed scale of the track's held bytes. Names and scales are in the lane's head (`paint_lane_head`), the
  legend in the readout strip; the facts stay in the readout in every style; hovering a box gives its numbers. Built
  from the explain (CORE-96) at a column a point and the lane's own reads (`EventLane::read`, series read stamps), never
  a read of its own; boxes on whole points, a block the lane cannot place counted in its caption. Each part switches
  alone (`chunks`, `pieces`, `pyramid`, `memory`). Layout: `eventfull_view::overlay::LaneBands` (`overlay/lane.rs`);
  painter: `eventfull_timeline::overlay::split_lane`, `paint_lane`, `paint_lane_head`, `lane_hover`, sizes
  `Sizes::overlay_*_px`, colour `Colors::held`; both orientations. Gallery page Debug overlay: style and part switches,
  bands under each lane. Tested: `eventfull_view` `tests/it/overlay_styles.rs` (exact boxes, levels, states, memory
  against the reads' counters; a run of 1 200 000 frames covered whole with merged boxes counted; the answering tree
  level on its own lane; fill stable across zooms; no read in any style; a one point pan moves the bands one point),
  `commands.rs` `the_debug_overlay_style_is_a_layout_setting`; `eventfull_timeline` `tests/ui/overlay.rs` (snapshots
  `overlay_{layout,memory}_{h,v}_{light,dark}` with the long run, `lane_hover_reads_the_box_under_the_pointer`); gallery
  `tests/it/overlay.rs` `the_styles_switch_and_the_bands_follow_pans_and_zooms`.
- ✅ **TL-64 ruler-level-flip**: the labelled wall level flipped (500 ms and 1 s) while panning a short ruler. Where the
  window sat entered three ways: the fit sampled the window's start, no step of the level, whose text can be longer;
  the scale was the window's end minus its start, whose rounding moves with the pan; and a window across a coarser
  boundary writes longer labels. The level now follows from the scale and the room only: the scale is the span over
  the length, and the sample is the longest label of windows across the boundaries of every rung up to
  `CROSSING_SPANS_MAX` (20) spans, at boundaries of no longer rung. `RulerLayout::wall_level` names it
  (`the_labelled_level_holds_while_panning`).
- 🐛 **TL-65 event-lane-cost**: an event lane's first frame on a new reader misses its 2 ms budget for 2000 points
  between about 100 and 2000 items a point (`eventfull_benchmarks event-lane`, 19 Nov 2026, store 0.12.30, 120 M
  frames, load 4 to 7; cold 2.8 ms at 100, 12 ms at 500, 47 ms at 2000). Warm frames take 0.4 to 0.8 ms, 0.7 ms at
  2000 a point. Cold, the store's segments read parses every chunk of the window (P2555#19nov-0709); the lane adds
  0.1 to 0.3 ms to the store's read. The lane makes one segments read a frame and finds errors from the
  groups' flags. Zoomed out the store's overview segments read no chunk: whole blocks of `LEAF_ITEMS` or more; a chunk known from
  its directory alone is hatched as unknown and labelled "flags unread" or "?" (`Mark::flags_known`, `group_texts`),
  as is a count from chunks no read has checked, "unchecked" (`Mark::unread`, `Mark::checked`).
- ✅ **TL-72 cut-text-tooltips**: a text drawn shorter than it is shows its full form on hover. Painters fit texts with
  `cut::fit` and answer each cut text as a `Cut`; `cut::show` gives each a tooltip and its shown text to assistive
  technology. Cut: a ruler head's clock name and prefix (the prefix's tooltip is `RulerLayout::prefix_full`, the
  first label in full), a second clock's head, a lane head's name, an event label the lane's edge cuts. Vertical heads
  are as wide as the ruler, so names there are cut. A head too short for the prefix above a switch at its foot
  drops the prefix, which the wall labels name (`every_cut_text_on_the_rulers_shows_its_full_form`, every ruler page).
- ✅ **TL-77 ruler-head-cuts**: ruler heads cut timestamps with an ellipsis although the cell had room. The head
  put an ellipsis after every prefix, which since TL-72 reads as a cut, and cut a clock's name beside the switch.
  Now a head cuts a text only where it is wider than the cell (`HeadPlan` in `ruler.rs`: one room and one font for
  the cut and the painter). A name that does not fit beside the switch sends the switch to the foot.
  `ruler::head_need` is the head's least length along the axis for its texts: its name and the longest prefix the
  clock's labels leave out, so it does not change on a pan or zoom. The gallery's heads grow to it, 140 to 320 pt (200 on
  the ruler page) across, 40 (64) to 120 pt down (`panel::HeadFit`); a vertical head is as wide as its ruler and
  cuts what is wider. Captions are clipped to their cell, so a wrapped one no longer covers a head's hover
  (`no_ruler_head_cuts_a_text_that_fits`: every ruler page, style, size, orientation, window and zoom).
- ✅ **TL-73 dead-ruler-switch**: the ruler style switch was drawn on the gallery's lane pages but took no click.
  Only `ruler::show_head`, which takes the style to set, draws the A B C switch; `paint_head` draws none, so an
  app cannot draw a switch that does nothing. The lane pages keep the style (`a_lane_page_switch_picks_the_ruler_style`).
- ✅ **TL-74 hatch-per-renderer**: a hatched glyph rasterised differently on a GPU (RADV) and on the software
  renderer, so event lane snapshots failed on one PC: anti-aliased lines from fractional points under a scissor.
  `events::hatch` fills bands of whole pixels as one unfeathered mesh, cut to the rect rounded to pixels, edges
  clear of every pixel centre (`a_hatch_covers_whole_pixels`). The bands take their phase from the whole glyph, so a
  glyph the lane's edge cuts keeps its hatch on a pan (`a_hatch_moves_with_its_glyph`). Unknown (unread, past the
  read bound) leans the other way, across a hatched group's own lines. Since TL-95 the hatch is ve_gpu's, in WGSL, with the same
  whole-pixel bands and phase (`eventfull_gpu/src/draw.rs`).
  `event-lane` times whole warm frames since 19 Nov 2026: layout, the painter's egui frame and tessellation, without
  the GPU (load 8 to 12): 0.3 to 0.9 ms up to 2000 items a point, but 3.8 to 5.4 ms at 5000, where 2560 marks a lane
  take 1.6 to 2.8 ms to tessellate beside 1.8 ms of layout, and 0.8 to 3.9 ms at 50 000.
- ✅ **TL-66 gpu-lanes-measure**: `eventfull_benchmarks gpu-lanes` draws series and event lanes headless three ways and
  times each frame: through the painters' egui shapes, through egui with each envelope's columns as one mesh, and
  through wgpu directly in an egui paint callback (`src/gpu_lanes/`: instanced columns and shapes, antialiasing in
  `lanes.wgsl`, texts left to egui). On a Radeon 890M, 19 Nov 2026, a frame of 1, 10 and 100 series lanes takes 8.1,
  50 and 478 ms through egui's shapes, 1.5, 16 and 129 ms as a mesh, 0.33, 1.3 and 13 ms direct; event lanes 0.19,
  0.72, 6.9 ms against 0.13, 0.40, 2.9 ms. `gpu_lanes::tests` hold the pictures together: at most 1 % of pixels apart
  for series, 0.5 % for events. The mesh path became the series painter (TL-71) and left the bench. Dense event
  scenes (`Kind::Dense`) fill lanes to about 1000 egui shapes (histogram and hatched groups of a busy CAN bus) or
  200 (rounded span bars); the event mesh path puts a lane's rect-like shapes in one mesh. On the Radeon, 50 lanes
  of 1000 shapes take 10.0 ms through egui's shapes, 10.8 ms as a mesh and 3.8 ms direct; 50 lanes of 200 spans
  7.9, 7.9 and 0.8 ms. Numbers, llvmpipe and the recommendation: tpm `prj/P2555-eventfull/design/wgpu-rows.md`.
  Since TL-95 the bench times `eventfull_gpu`'s lanes on ve_gpu's headless harness alone; the egui paths left with the egui painters.
- ✅ **TL-67 value-map-parse-per-call**: fixed. `ValueMap::across` wrote both range bounds as decimal text and parsed
  them on every call, 91 ns a call; the series painter's three calls a column took 2.9 of a lane's 3.6 ms of shapes.
  `ValueMap::new` parses them once (`ValueMap::bounds`): 1 ns a call, 0.44 ms of shapes a lane (`gpu-lanes`).
- ✅ **TL-70 point-columns-vanish**: fixed. An envelope column a point long could vanish: the painter widens a
  short column to a point, but egui pulls a segment's ends in a quarter pixel and rounds them to pixel centres, so a
  point long segment could round to no length, which egui draws as nothing. A flat stretch showed only its mean
  line (`frame4_cursor_h_light`, `frame4_off_range_h_light`). Such a column now fills its one pixel on every way of
  drawing the band (`series::Band`): the quad covers the pixel, the strip keeps the column's direction so its caps
  cover it, and the per-column segment path draws the pixel as a mesh, since egui turns a rect that thin back into
  a segment (`series::tests::every_column_covers_a_pixel`).
- ✅ **TL-71 series-envelope-mesh**: (the quads and strips gave way to TL-83's pixel rects; the mesh left with the egui painters, TL-95) a series lane's envelope band is one egui mesh (`series::Band`): a quad a
  column where a column's stroke is a whole number of pixels wide (1, 2, 3 pixels a point, `series::quad`), else
  egui's own feathered strip of eight vertices a column (1.25, 1.5 pixels a point, `series::strip`). Only egui
  options the painter does not follow (no feathering, no rounding to pixels, a line under 0.9 of the feathering)
  keep a line segment a column. The picture is the segments' pixel for pixel, but for TL-70's one-pixel columns: every series snapshot at 1, 1.5 and
  2 pixels a point, both orientations (`frame4_cursor_h_light_2x`, `frame4_series_v_dark_2x`); the strips are
  egui's tessellation vertex for vertex at 8 scales from 0.95 to 3.3, those columns aside (`series::tests`). One lane of `gpu-lanes`, 19 Nov 2026, Radeon 890M, load
  8: shapes 0.28 ms, tessellation 0.74 ms, frame 2.0 ms; 8.1 ms before TL-67 and this.
  `series-lane` times whole frames since: layout, painting and tessellation take at most 1.55 ms a lane against its
  3 ms budget (10 h at 48 kHz, whole run, vertical overlay: 0.49 + 0.22 + 0.34 ms).
- ✅ **TL-75 snapshots-per-host**: fixed. The snapshot tests drew on whatever adapter egui_kittest found: lavapipe
  where Mesa's Vulkan CPU driver is installed (build-1), else the GPU (RADV on gpd-omarchy). A GPU rounds blending
  and edge coverage otherwise, so `frame4_series_h_light` and `_h_dark` (envelope columns blended over each other)
  and `frame2_unread_flags_h_dark` and `_v_dark` failed on gpd-omarchy. The harness takes a CPU rasteriser only,
  llvmpipe first (`LIBGL_ALWAYS_SOFTWARE=1`, set for this crate's tests alone in `.config/nextest.toml`), and fails
  without one (`tests/ui/main.rs`, `cpu_harness`). llvmpipe and lavapipe draw every snapshot alike.
- ✅ **TL-78 dropped-stretch-lanes**: an event lane and a series lane over a run kept in memory mark what its bound
  dropped (CORE-98): `EventLane::dropped` and `SeriesLane::dropped` are a `DroppedMark` (`eventfull_view` `dropped.rs`)
  from the axis' start to the start of the last item dropped (`Dropped::last_tick_dropped`), with the number of items
  dropped. Its end is open, as that item may run past its start: the stripe fades out over its last 8 points,
  unhatched. Time the run still holds is never marked, also for a track whose items were all dropped. The painters
  draw it hatched on the stripe colour across the lane, named "N dropped" where the text fits, never as empty or zero
  (`eventfull_timeline` `events::dropped`). The marks come from `ChainReader::dropped` and `EventReads::dropped`, so
  any lane over any memory run shows them; the gallery's Live page only uses them. Tested: eventfull_view
  `tests/it/dropped.rs`, eventfull_timeline `tests/ui/dropped.rs` (pixels; a quiet track wholly dropped), on
  `eventfull_samples` `LiveSeries::in_memory` and `second_without_events`.
- ✅ **TL-79 book-shots**: the ww_tape book's data figures are eventfull screenshots, so they never drift from how
  eventfull looks (`eventfull_book_shots`). example_drive records the drive's hour at full rate; `ChainReader::from_bytes`
  reads its four pieces as ww_tape wrote them. Each shot stacks panels of a compact ruler over the `mode`, `can0` and
  `phase_a` lanes, from the timeline's painters, 880 points wide at two pixels a point, in the light and the dark
  theme: `drive-hour`, `fault` (40 ms and 6 ms up to minute 52) and `summary-zoom` (the hour, the second before the
  trip, 4 ms at the peak). `rf-minute` draws the RF capture's `iq` at 1/100 of its rate (`rf.rs`), I and Q apart
  (TL-82): the minute, 200 ms and 3 ms around the burst at 7.3 s. Windows leave each label room to show whole.
  They render on the CPU rasteriser (`eventfull_headless`), lossless PNG at best compression, 68 to 321 KB each. `just book-shots` writes them
  and `shots/manifest.toml` (the ww_tape commit of Cargo.lock) to `crates/eventfull_book_shots/shots/`, and ww_tape's
  book copies them. Tested: `tests/it/shots.rs` renders each twice to equal bytes, under 400 KB, and against the
  committed pixels; the manifest names the ww_tape commit built. Waiting: the log and temp lanes (CORE-109, TL-39),
  autorange on a log axis (TL-45), damage once lanes show lost data (TL-81).
- ✅ **TL-80 flags-unread-without-flags**: fixed. A `can0` group read from chunk directory entries alone (a tape
  whose writer kept no item tree, as example_drive's) was labelled "flags unread" and hatched, though the track's
  definition says it has no flags. `Segment::Entries` now carries `flags`: 0 where the definition has none
  (`EventReads::with_flags`), None only where the track carries flags (`segments::entries_of_a_track_without_flags_have_them_known`).
- 📋 **TL-81 lost-data-in-lanes**: event and series lanes mark stretches whose chunks are lost or damaged, as a reader
  sees a damaged tape (ww_tape's damage page: a flipped bit loses a second of `phase_a`). Today only the debug
  overlay (TL-68) shows lost and damaged washes. The book's damage shot waits for it (TL-79).
- ✅ **TL-82 complex-series-lanes**: a series lane draws a complex element (`ComplexI16`, `ComplexF32`) as two
  values per channel, I and Q, in lanes of their own by default (`Channels::Auto`), named `I` and `Q`. Zoomed out
  from the per-component minimum, maximum and sum the summaries keep, zoomed in from the samples
  (`series/read.rs` `node_values`; `SeriesTrack::channels` counts the values).
- ✅ **TL-83 band-column-moire**: fixed. An envelope's band drew each column a point wide at partial alpha, but
  the store's columns are 0.5 to 1 point apart, so neighbours overlapped once or twice in turn: at 2 pixels a point
  the band showed light stripes every 13 to 26 points. The band is now one mesh of whole-pixel rects
  (`series::pixels`): columns in one pixel fold together and each reaches to the next one's pixel, so every pixel
  is covered once at any scale (`series::tests::each_band_pixel_is_covered_once`).
- ✅ **TL-84 envelope-edge-lines**: an envelope's band has its extremes drawn as lines, 1 point wide at 0.8 of the
  channel's colour (`series::envelope`). A short burst one column wide stands out of the band as a spike, where the
  band alone showed it as a faint hairline (the book's `rf-minute` shot: five 2 ms bursts in a minute).
- 🚧 **TL-85 window-arrangement**: the window's parts with time across (frame 1) or down (frame v01), one arrangement
  for both orientations (tpm P2555#18nov-1722, element E13, and the arrangement part of E7).
  - Layout: `eventfull_view::arrange::arrange` places the toolbar, readout bar, overview strip, ruler, marker column
    (marker lane across), lane heads and lane bodies in screen points from the window's top left (`Area`). Across: the
    header column (232, 170 or 128 points by width) left of the rows. Down: the ruler (160, 150 or 76 points by
    style) and the marker column on the left, the head band over the columns (group tier 22, track tier 54, 66 over a
    lane with a value axis), the overview down the right edge.
  - Slots: every lane, group lane and clock comb in order across (`Slot`), scrolled across and held to the content
    (`Scroll`), with the counts past either edge for the "+N lanes" chips. Across, every group has its row; down, the
    outermost groups sit on the group tier over their columns and a folded group is a 30 point column. A lane group on
    a clock without a map starts with its comb (TL-23). Inner open groups have no head down yet (TL-86).
  - Settings in `Layout::arrangement` (`WindowSettings`): orientation (S1, `Orientation` now a wire type), the overview
    down the side or on top (S11), the marker column by width, names or numbers (S12). The narrow ruler (S3,
    `NarrowRuler`) is the app's: compact under 900 points when set.
  - Input: `hit` names the part, slot or group head under a point with its along and across; `wheel` maps the wheel
    to the lanes across and the wheel sideways or Shift+wheel to time, its axes turned with the window (frame v10, TL-119). `readout` gives the readout bar's fields
    (cursor, selection, its extent and rate, the host's own), dropped by need to the bar's length; the view's width is the width button at its right end (TL-139).
  - Painter: `eventfull_timeline::window::show` paints the chrome over an arrangement (the overview's head cell with
    the name and the orientation switch (TL-146), ruler and its A B C head, marker column, group and lane heads, cursor and selection across the lanes,
    overview strip with the window's box, readout bar, the "+N lanes" chips, the scroll bar) and takes the frame's
    input: the switch, the ruler style, a group head's click to fold, the wheel, drags, a click for the cursor
    (TL-119). Lanes come from the host through `LaneContent` (head, body, overview content), so packet lanes (E14) and
    list mode (E16) fill the same slots. Sizes from the theme (`window::sizes`; vertical ones new in `Sizes`).
  - Gallery: page Window (group Assembly) shows frame v01's window over the CAN and phase samples, turned by its
    overview row's switch or the gallery's, with switches for S3, S11 and S12.
  - Tested: `eventfull_view` `tests/it/arrange.rs`; `eventfull_gallery` `tests/it/window.rs`; `eventfull_timeline` `tests/ui/window.rs`, snapshots
    `v01_window_{wide,narrow}_{light,dark}` and `frame1_window_wide_{light,dark}` with event and series lanes.
  - E7 still owes: the readout's item counts and selected item, the marker lane's content (a click to place a
    marker, a drag to move it; until then the lane takes no room without a marker, TL-146), the overview's content
    (TL-51).
- ✅ **TL-119 window-pointer-input**: the window's pointer as in a video editor, one table for both orientations
  (`eventfull_timeline::window`'s module docs; frame v10's table in tpm P2555 `design/ui-prototype.md`).
  - Wheel: over the lanes, the ruler, the marker column or the heads, a wheel turned up or down moves what it
    scrolls up or down, a wheel turned sideways or with Shift held moves it sideways (`arrange::wheel`, `Wheel`'s
    `orientation`). Time across: up and down scroll the lanes, sideways scrolls time. Time down: up and down scroll
    time, sideways scrolls the lane columns. Ctrl+wheel and pinch zoom about the pointer. A delta both ways goes the
    larger way only.
  - Cursor: a primary drag on the lanes, the ruler or the marker column moves the cursor continuously (a scrub), as
    does a click on the ruler; a drag from within 4 points of the cursor's line keeps its distance, and the pointer
    turns to a resize arrow over the line. Each move is `CursorBy::Pointer`, so a host's player seeks with it.
    `ViewState::scrub` lets follow go of the window, as a pan does (IX-14).
  - Pan: a middle-drag on the lanes or the ruler, the wheel along time (sideways or Shift+wheel with time across,
    up and down with time down). Right-drag zooms and a
    double-click fits the run, as before. A plain drag's meaning as a setting is IX-11.
  - The "+N lanes ⌄" ("+N lanes ›" with time down) chip is a button: a click scrolls a page on, the first lane the far
    edge cuts at the near edge (`Arrangement::page_on`); hover outlines it and its tooltip says what it does. Its
    twin at the near edge brings back the lanes scrolled past (TL-138). The
    scroll bar takes a drag on a 12 point strip along the lanes' edge and thickens while hovered.
  - Fixed: the widget's lane anchor undid every scroll the window asked for, so Shift+wheel never moved the lanes in
    an app. With time down the wheel turned up or down scrolled the lane columns sideways and the wheel sideways
    scrolled time up and down; its axes now turn with the window.
  - Tested: `eventfull_timeline` `tests/ui/window.rs` (wheel in both orientations, scrub, line grab, middle-drag, chip,
    scroll bar through the widget); `eventfull_view` `tests/it/arrange.rs` (the wheel table in both orientations, a
    page on).
- 📋 **TL-86 vertical-inner-group-heads**: with time down, an open group inside another has no head of its own: its
  columns sit under the outer group's tier. Nested group heads, as stacked tiers or a prefix in the track tier, come
  with nested lanes and path groups (E8).
- ✅ **TL-87 lane-layout-allocs**: a warm frame's lane layout and its store reads allocate nothing (tpm
  P2555#23nov-2000). Measured before: an event lane's worst warm frame 22 163 allocations, 8.2 MiB, of which layout
  1390; a series lane's 6787, 21.5 MiB, of which layout about 6800 and 4 MiB, and a raw window of 4 samples 2 MiB a
  frame from a 1 MiB chunk read again.
  - Store: a chain reader keeps the chunks its reads parse in a `ChunkCache`, keyed by run, chain, files, piece and
    offset, so the readers of one run share one parsed copy (a decoder's and the UI's). Readers a store opens use the
    store's cache (`StoreOptions::chunk_cache_bytes`); `RunReader::open` and readers of a run kept in memory use the
    process' cache (`ChunkCache::process`, 64 MiB until `set_budget`), and so do readers of pieces of no known
    run, under a place of their own. A limit drops only the cache's copies, never a run's data. A hit allocates
    nothing (`read/kept.rs`).
  - A verify and a strict check read the backing and keep nothing. Pieces given as bytes (`PieceBytes`) are parsed in
    place, not copied; a run kept in memory still copies a block once per parse until ww_tape freezes closed pieces
    (P2646#23nov-1608). `ChainReader::visit_samples` decodes each chunk's part into the caller's buffer.
  - `eventfull_view::Texts`: a lane's texts in one buffer kept across frames.
  - Series lane: `series::layout_into` refills a kept `SeriesLane`. Columns, points and ticks are flat lists named by
    ranges, texts in its `Texts`, the layout's buffers in a private scratch. The store reads into kept values
    (`series_columns_into`, `series_visit_into`). The store's grid stays the largest power of two at or under a
    point's samples, from sample 0; the layout folds the grid's neighbouring columns whose middles fall in one point
    into one (`read::Columns`): one column a point, min of mins, max of maxes, the mean of all their samples, and a
    pan by whole points moves no column. The band reaches each column to the next, so it has no gap at 2 pixels a
    point. Column sums are taken in stored steps and scaled once per scale, so a pan never moves a column's mean.
  - Event lane: `events::layout_into` lays a lane out again into the `EventLane` it keeps, its room kept: bars and
    texts in lane-owned buffers (`EventLane::bins`, `EventLane::text`), the decoder writes into `Texts`, the store's
    segment walk and scans hold their buffers in place. A warm layout with its store reads allocates nothing at any
    zoom (`tests/it/event_allocs.rs`); before, 783 to 1609 allocations a layout and up to 1259 a store read on the
    `event-lane` bench of 12 M events.
  - `EventReads` keeps no parsed chunks or budget of its own: the chunks it parses go to its reader's `ChunkCache`
    and are looked up there, so the reads of a run share one copy and the cache's least recently used go first past
    its budget. A reader of pieces of no known run keeps them in the process' cache under its own verdict table's
    number. Residency's RAM is what the cache keeps; `EventReads::without_cache` reads with none. On the bench, 2000
    and 5000 items a point now allocate nothing warm too (4 and 12 before, the reads' own 64 MiB spent).
  - After, on the benches (`event-lane` 120 M events, `series-lane` 10 h of 3 channels at 48 kHz): a warm layout
    and its store read allocate nothing at every zoom, both orientations. What a warm frame still allocates is egui's
    painting and tessellation (TL-88): event lane 98 to 20 888, series lane 43 to 80 (6787 before). Tested by
    `tests/it/event_allocs.rs` and `tests/it/series_allocs.rs`.
- 📋 **TL-89 summary-blocks-in-cache** (tpm P2555#24nov-1211): decoded series summary blocks are kept per chain reader, up to
  `SERIES_BLOCKS_KEPT` (32 MiB) each, outside the store's `ChunkCache`. So the RAM of many runs read at once grows by
  32 MiB a chain reader, while parsed chunks share one budget. Keep them in the `ChunkCache` too, one budget for
  every decoded block (`read/series_summaries.rs`, `SeriesBlocks`).
- ✅ **TL-90 decoders-by-item-type**: what a lane shows of an item comes from a decoder registered for its type
  (`eventfull_view::decode`, tpm P2555#14nov-2105d). Replaces the legacy `BinaryFormat` and `user_type_id` hooks (TL-2,
  TL-4).
  - `Decoders` keys decoders by `ItemType`: the crate id and the type path a track's `TypeRef` names, not its bundle's
    ApiHash, so a store an older build wrote, whose tracks name an older bundle, decodes too (by wire_weaver's
    evolution rules). An app's `Decoder` gives an item's labels longest first, its colour category from the payload
    (TL-40) and tooltip lines.
  - No decoder: the type's fields by name, decoded by `ww_self`'s dynamic decoder from the bundle the run carries
    (`Decoders::for_track_in`, TL-93), else a bundle given to `Decoders::add_bundle` with the track's hash, else the
    newest given of the type's crate (W1; ww_self had it, nothing new in eventfull). Else UTF-8 text, else hex.
  - `LaneDecoder` reads payloads in place by ordinal: `look` for `EventLaneInput`, `category`, and `tooltip` over an
    item or a group's first 16 items (`TOOLTIP_ITEMS_MAX`). `Send + Sync`; a warm call allocates nothing, except the
    fields fallback, which builds a value tree per call.
  - Gap: the store keeps a run's bundle hashes, not their bytes, so the host passes the bundles it knows. Keeping the
    bytes of `Describe::Bundle` in `Described` would let the fallback read any run's types (TL-93).
- 📋 **TL-93 bundles-from-the-run**: `Described` drops the bytes of a run's `Describe::Bundle` records and keeps only
  their hashes. Keep the bytes and give them by hash from `ChainReader`, so `Decoders` reads the types of any run, not
  only those whose bundle the host has (TL-90).
- ✅ **TL-91 view-bin-cache**: the view cache of bins of an events track, part 2 of the rendering design (tpm
  P2555 `time-storage.md`, E7 widget-on-store). `eventfull_view::events::BinCache` (`events/bins.rs`).
  - Bins of count, flags OR, first and last start, latest end and ordinals, on a global grid of the view's clock:
    level `shift` has bins of `2^shift` ticks, levels a factor of two apart, a frame at the level of 2 to 4 bins a
    point (`level_shift`). Kept sparse in tiles of 256 bins, built only for what a frame asks.
  - A tile is built from the nearest finer level kept (joined, the parts it lacks from the store), else from the
    store: items walked under 8192 a bin (`with_walk_below`), else a lower bound and `EventReads::node` per bin
    holding items, which still decodes the bin's two end leaf blocks. Every bin is exact whatever built it.
  - Tiles unused past the timeout go at `set_now` (time from the host); at most `TILES_MAX` kept, the request being
    served never cut. New items drop the tiles reaching past the last sealed item's start (`EventReads::open_first`),
    dropped first items the tiles holding them; another track or clock, or `clear`, empties the cache.
  - `events::layout_into(reads, input, Some(&mut cache), lane)` reads a window of at least 4 items a point from
    the bins, within 512 points past each edge; sparser windows, and any store error, read the store's segments as
    before. A frame keeps the level of 2 to 4 bins a point and reads the level of 1 to 2, joined from it and kept
    too; neighbouring bins without errors in one histogram bar and one cell are joined, as the merge would join
    them. A warm frame over kept bins allocates nothing.
  - Tested: `eventfull_view` `tests/it/bins.rs` against a naive model of counts, flags and extents per bin, for every
    source; pan reuse, timeout, growth of a live run, a lane from bins against one from the store.
  - Bench `eventfull_benchmarks view-bins` (build-1 at load 18, 24 Nov 2026): 100 lanes of 2000 points over a 10 M
    event track at full zoom-out, labels on, one thread: a warm frame 11.2 ms median (11.1 ms thread CPU), within
    16.7 ms, allocating nothing; from the store's segments 43 ms. A pan by a tenth of the window builds no tile, 15 ms.
    Labels were half of it until each text was measured once (`labels.rs`).
  - The first frame builds every tile from the items: 19 s for the 100 lanes, the chunks parsed and walked (TL-94).
- ✅ **TL-94 bins-first-build**: a lane's first frame over a 10 M event track built its bins from every item, about
  190 ms a lane on `view-bins`, where the store's overview reads tree nodes only. Now a `BinCache` takes a build
  budget (`set_budget`, in items walked and bins searched at `SEARCH_BIN_COST`): a tile is built whole once started,
  none is started past the budget, and a lane whose tiles are not all built draws the store's segments and says
  `EventLane::bins_pending`. The widget's worker shares one budget over a list's lanes (`TimelineOptions::
  bin_build_cost`, `BIN_BUILD_COST_PER_LIST`) and lays the request out again while a lane is pending; `settled`
  waits for it. Tested: `eventfull_view` `tests/it/bins.rs` `a_budget_spreads_the_first_build_over_layouts`,
  `tests/ui/widget.rs` `a_small_bin_budget_builds_over_several_lists`.
- ✅ **TL-69 self-perf-tracks**: eventfull's own performance recorded as ordinary tracks and shown under the app's
  lanes on the same axis, so a hitch lines up with what the data did (`eventfull_selfperf`, tpm P2555#19nov-1515).
  - Producer: `SelfPerf::attach(&mut RunWriter, &Settings, host)` declares its clock and five tracks in a run the app
    lends it, with the regular calls (CORE-101), and keeps only their handles. It creates no run, writes no file and
    does not ask what kind of run it was lent. `close` seals and gives the handles back; the app finishes the run.
    `tracks()` names the track ids; `counts()` the flushes, points, hitches, cut points, refused frames and writes.
  - Input: one `Frame` a frame to `SelfPerf::frame`: the UI pass's ticks, layout time, cache and group sums bytes,
    items ingested, the slowest lane.
  - Tracks: `selfperf.frame` (UI pass, interval, layout, the recorder's own time), `selfperf.store` (read and parse
    time, CORE-95), `selfperf.memory` (resident, caches, group sums), `selfperf.ingest` (items a second), sampled and
    held on a 1 ms grid; `selfperf.hitch` events for a pass over budget or a late frame, naming the slowest lane.
  - Clock: the host clock (key 0x4057, 1 GHz, a tick a nanosecond of `CLOCK_MONOTONIC`), read through the `Host`
    port: `SystemHost` in an app, `ManualHost` in tests, where the same frames give the same run bytes.
  - Bounds: warm frames allocate nothing; one call fills at most `frame_points_max` points, the rest counted as cut;
    frames out of order are counted and left out; a write the store refuses is counted and stops the recorder. Cost:
    the `eventfull_benchmarks selfperf` bench, numbers in its README.
  - Off by default: `SelfPerf::off()`, no run lent, declares and counts nothing. The gallery's Self-performance switch
    makes a run in memory (CORE-98) bounded by the `self_perf_bound_mib` setting, 32 MiB by default, a new one each
    time it goes on, and shows what it holds of the bound and what was dropped. The Live page follows its chain.
  - Tested: `eventfull_selfperf` `tests/it/record.rs`, the gallery's `tests/it/live.rs`.
- 📋 **TL-51 overview-content**: what the overview (TL-21) draws and does: density or a min / max envelope of a
  chosen track, the worst flag per column, markers and chapters, search hits as ticks, capture gaps and loaded
  ranges, the cursor; click centres, drag moves, drag an edge zooms, double-click fits. It can be a zoom
  scrollbar with draggable ends when a few pixels high, a fully interactive second timeline when tall (DaVinci
  Resolve's cut page), or a 2D minimap with tracks as rows for 50+ tracks (Pro Tools Universe). The top peaks get
  a label ("burst: 4.2k frames/s", "first error") and jump on click; hovering shows a small card with a miniature
  of that window, the time and the highest-priority events there; a stacked histogram by severity or kind is one
  of its layers (lnav, Wireshark's scrollbar, klogg, YouTube "most replayed", Premiere, iZotope RX, Kibana).
  *expected* for the strip, *differentiator* for the layers
- 📋 **TL-53 colour-rules-and-modes**: the user switches the colour mode per track at run time: by kind (hash of
  the kind key), by flags, by duration, by a numeric field with a scale, with a legend and with severity winning
  a merge. On top, user rules: an ordered list of (name, filter expression, colours), first match wins, each can
  be switched off, imported and exported, and the event says which rule coloured it; Ctrl+1..9 colours the
  selected kind for the session (Wireshark colouring rules, Tracy, Vampir, Ellisys, klogg). Builds on TL-40 and
  CORE-24. *expected*
- 📋 **TL-55 tooltip-rules**: a delay, flipping at the screen edges, pin a tooltip to keep it open and copy from
  it, duration and delta to the previous event of the kind always present (vis-timeline, Trace Compass, Ellisys).
  With TL-35 and TL-14. *expected*
- 🚧 **TL-59 themes-and-accessibility**: palettes for colour-blind users, UI scale, a black-and-white mode for
  print, the overview window and selection readable in both themes, high-DPI (Surfer's Petroff themes, GTKWave;
  the Pro Tools overview is unreadable in dark mode). *expected* Started: `eventfull_timeline::theme` holds one
  `Theme` with a light and a dark value per colour token, the sizes, and JetBrains Mono NL and IBM Plex Sans
  bundled (`src/theme/`); text inks reach 4.5:1 on bg and surface (`tests/ui/theme.rs`). Colour-blind and print
  palettes are not yet in it.
- 📋 **TL-60 smooth-feel**: animated zoom and reveal so the eye keeps its place; while new data is computed the
  last result is drawn stretched and a small "still computing" mark shows; a drag needs a few pixels before it
  starts; handles have distinct hit zones, cursors and hover states (Perfetto, Tracy, Sonic Visualiser; Audacity's
  manual warns about its own ambiguous label handles). *expected*
- 🚧 **TL-50 gap-collapse**: a view rule "fold idle time longer than T on all visible tracks to N px". Each break is
  a torn column labelled with the hidden duration, a click expands one, a toggle restores true time, rulers and
  measurements keep reporting real time, and a list of bursts with their timestamps comes with it. While the
  view sits in a long empty span and true time is kept, a "Skip 4.2 s idle" pill jumps to the next activity.
  Never silent, never changes data (rerun's zigzag cuts, vis-timeline `hiddenDates`, Descript, chart axis
  breaks, R&S history). Related: TL-26, TL-31. *differentiator* Started: `eventfull_view::TimeAxis` folds idle
  stretches into 22 point bands (`IdleMode::Folded`, the default, S4, in `ViewState`) and the ruler marks folds
  and skip pills. A fold never draws the true time left more than `FOLD_STRETCH_MAX` (8) times as wide, and the
  axis takes idle stretches as `Spans` (sorted, apart), found by bisection. A fold closes over `FOLD_RAMP_PX` as its stretch comes into view
  and the limits leave the last fold partly open (`Fold::closed`, `FoldOptions`), so the scale beside a fold moves with the pan and never
  jumps; a partly open fold keeps its ticks, faded. Finding idle stretches, click to expand and the toggle wait for the window assembly (E7).
- 💡 **TL-52 event-link-arrows**: arrows between linked events (CORE-52) across tracks, drawn only for the hovered
  or selected event so the view doesn't fill with lines; follow a link forward or backward by key; "show chain"
  highlights a whole causal chain and dims the rest; a click locks the highlight so the view can be panned; the
  user can draw a link between two events as an annotation; a sequence-chart view (a line per endpoint, an arrow
  per event) and the critical path of a chain (Perfetto, Trace Compass, Tracy, Gantt dependencies, Wireshark flow
  graph, Chrome annotations, Grafana Tempo). TBL-1 "races" is the same data in the table. *differentiator*
- 💡 **TL-49 cycle-ruler**: for periodic systems (a control loop tick, CAN SYNC, a sample period) a lane under the
  ruler with one cell per cycle, whose label shrinks with width, separators projected over all tracks, and an
  overview bar per cycle: height is duration, colour is against the target (under half, under, over, far over),
  the maximum wins when cycles merge, a click goes to the worst one; the overrun part is painted on the timeline
  (Tracy frame sets and frame-time graph, Trace Compass periodic marker sets). Related: TL-32, CORE-36.
  *differentiator*
- 💡 **TL-48 anchored-period-grid**: besides the adaptive 1-2-5 grid, a grid with a user period and phase taken
  from a marker pair or an event: the bit time of a bus, a 10 ms frame, with cycle numbers on the ruler; with
  snapping (IX-6) it gives "step one bit at a time" (Ableton's tempo grid, Surfer clock highlighting, GTKWave
  ruler marks). *differentiator*
- 💡 **TL-56 timing-violations**: an expected period with tolerance, or a timeout, per kind, optionally learned
  from the data; late, early and missing events are marked (a missing one as a gap marker), counted in the error
  overview (AX-10) and reachable with "next violation" (Ellisys, SavvyCAN's sniffer). The rule behind TL-33.
  *differentiator*
- 💡 **TL-54 semantic-zoom**: zoomed out, a group shows rate, throughput or error ratio and not only a count, and
  an explicit mark says "more here than drawn" (Ellisys Instant Timing, Trace Compass, lnav). With TL-42.
  *differentiator*
- 💡 **TL-58 alternate-axes**: switch the whole view between device time, host receive time and plain event order
  with equal spacing (rerun, Foxglove, SavvyCAN, SystemView). Needs CORE-58. *differentiator*
- 💡 **TL-62 log-text-details**: several saved searches at once, each with its own colour; the matched text
  highlighted inside the line; a severity threshold filter; a thin marker lane of log messages on a track with
  two-way hover to the log table (Chipmunk, lnav, klogg, Tracy messages). Details for TL-39 and TL-28. *expected*
- 💡 **TL-57 hide-boring**: fields and events the decoder marks as boring (a valid CRC, reserved bits, polls and
  empty packets) are hidden by default and shown automatically when they are wrong (Ellisys). Needs CORE-59.
  *delight*
- 💡 **TL-61 export-view-image**: the timeline as an image, for a report or a bug (Trace Compass PNG, Wireshark
  graphs, PCAN Plotter; rerun #2305). *delight*

## Interaction (`IX`)

Three independent reports of the survey said the same thing first: the list covered what to draw and almost
nothing of how the user works with it. There was no cursor, no selection and no view navigation. This area is
that model; the new viewer starts here.

- ✅ **IX-21 host-playhead**: the host's player owns time and drives the playhead (an app's audio position), for
  replay with sound and video. `PlaySource::Host`: the host calls `ViewState::drive` each frame and plays, pauses or
  changes speed by `ViewState::transport` when `TimelineResponse::transport_changed` says a key changed it; it seeks on
  `cursor_moved` by `CursorBy::Pointer`. Follow works as on the own clock. Tested: `tests/ui/transport.rs`
  `the_host_drives_the_playhead_and_hears_of_clicks`, `tests/it/transport.rs`.
- 📋 **IX-1 cursor-and-skimmer**: two cursors. A parked cursor stays where the user clicked and is the reference
  instant for every side view (table, register viewer, gauges). A skimmer is a thin full-height line that follows
  the pointer with no click and shows its time and the live delta to the parked cursor: a measurement for free.
  Side views preview the skimmer and revert when the pointer leaves; it can be switched off (Final Cut Pro
  skimming; Vivado, Tracy, DSView for the cursor). *expected* for the cursor, *differentiator* for the pair
- 📋 **IX-2 selection-model**: three separate things: the hovered event, the selected events, and a time selection
  (a span, optionally limited to some tracks). Click selects an event, drag on the background selects time,
  Shift extends either, Esc clears; one key turns the selected event into a time selection with its bounds;
  "select all of the same kind" and "select what happened on every track at this instant". Everything else
  consumes it: zoom, measure, statistics, export, filter, annotate (Perfetto, Trace Compass, Ableton, Pro Tools,
  Sonic Visualiser, Blender). *expected*
- 📋 **IX-3 selection-readout**: a fixed info bar: cursor time, selection start, end, duration and 1/duration as a
  frequency, the visible span; the fields are editable ("select exactly 10 ms", go to a time). A details panel
  gives, per track and kind in the selection, count, rate, total and mean duration, and min / avg / max and delta
  for numeric tracks, plus the raw events as a list. Every analysis view can be scoped to the selection or to
  the window (Perfetto, Chrome, Ellisys, Audition, Audacity, Praat, Otii, Joulescope). Engine: CORE-23, CORE-41.
  *expected*
- 📋 **IX-4 measure-cursors**: cursor pairs with a readout of delta time, frequency and the event count per track
  between them; several pairs, pinned so they stay visible; between any two events on any tracks; a typed
  delta; on analog tracks also delta value and slope. A throwaway variant: drag from A to B and read it, pin to
  keep it as an annotation (PulseView, Saleae, DSView, Vivado, GTKWave, Ellisys, Sonic Visualiser, Tracy,
  Simulink). The "measurements" word of TL-24; a slow marker workflow is the top Saleae complaint. *expected*
- 📋 **IX-5 hover-measurement**: pointing at an event shows, with no click, its duration, the gap to the previous
  and next one of its kind and the local rate; click, move, click gives the distance between events on two
  tracks, with a live count of what lies between (DSView's hover, counter and edge-distance tools). *expected*
- 📋 **IX-6 snapping**: the cursor, selection edges, measure ends and marker drags snap, within about 6-8 px, to
  event starts and ends on the track under the pointer, then to markers, then to visible grid lines, from
  visible tracks only. A full-height guide and a badge name the target ("CAN1 #48211 end"), a mark on the cursor
  says whether it is locked to an edge or free, one modifier inverts snapping for the gesture, and the snapped
  position doesn't shift by a pixel between zoom levels (Vivado, Sonic Visualiser, Reaper, Ableton, Premiere;
  Perfetto #154 and Saleae users ask for it). *expected*
- 📋 **IX-7 edge-stepping**: Tab moves the cursor to the next event edge on the focused track, Shift+Tab extends
  the time selection to it: two keys select "this frame to the next" and the readout shows the exact delta.
  With several tracks focused it goes to the nearest edge on any of them; `.` and `,` step on any visible
  track; a small previous / next button sits at each end of a lane for the next event that is off screen; a
  repeat count (Pro Tools tab-to-transient, Vivado, Saleae, Perfetto, Trace Compass, GTKWave). Makes the jumps of
  TL-27 cursor movements. *differentiator*
- 📋 **IX-8 zoom-gestures**: zoom to a dragged range, to the selection, fit everything, fit one event or group on
  double-click, centre on the cursor, and one key that toggles between fit and the previous view. After a range
  zoom, fit to the activity inside it, so a small blip takes one try. What stays fixed is a rule: the pointer
  for wheel and pinch, the cursor for keys, the live edge while following; fast or inertial scrolling can't run
  away; vertical zoom of a track has its own modifier (GTKWave, DSView, Saleae, Ableton, Logic, Premiere, Unity,
  Ardour's zoom focus). Replaces the dead reset of TL-12. *expected*
- 📋 **IX-9 view-history**: back and forward through views like a browser (Alt+Left / Alt+Right): time window,
  vertical scroll, optionally track heights. Pushed on discrete jumps (fit, zoom to selection, go to, search
  hit, step into), not on every wheel tick; a breadcrumb for step-ins; hold a key to peek at a marker or hit and
  release to come back (Ableton, Logic, Cubase, Vampir, Chrome breadcrumbs, DSView, Wireshark's selection
  history). *differentiator*
- 📋 **IX-14 follow-mode**: live capture has three explicit states: follow (the "now" line pinned at about 85 % of
  the width), fit, and free. Zooming keeps following and changes the span; any pan leaves follow at once and
  visibly, with a "Live" pill that re-attaches on a click or End; it never resumes on its own. Smooth or page
  scrolling; markers and selections stay put while data streams; typing a comment freezes the view. Like a
  scope, a trigger (CORE-43) can drive the view: always show the latest match, or once and then stop (Ableton,
  Sonic Visualiser, Tracy, SystemView, Foxglove, PulseView, vis-timeline `rollingMode`). The view moving under
  the user is the most hated behaviour in every family surveyed. *expected*
- 📋 **IX-10 keyboard-map**: a full map that works without the mouse: W / S zoom and A / D pan (shared by
  Perfetto, Chrome, Tracy, Trace Compass, Speedscope), F fit selection, 0 fit all, + / - zoom, arrows for events
  and lanes, Ctrl+F find with Enter / Shift+Enter, `?` shows the keys, every button's tooltip names its key.
  *expected*
- 📋 **IX-11 input-mapping**: (context, button, modifiers, gesture) maps to a command through a table the host app
  can replace: what a plain drag does (pan or select), what the wheel does (zoom or scroll). Presets for people
  arriving from Saleae, Perfetto, Wireshark or a DAW; pinch and two-finger pan always work (Reaper's mouse
  modifiers, Chrome's classic and modern navigation). The tools disagree on every convention, so it has to be a
  setting. *differentiator*
- 🚧 **IX-12 command-registry**: everything the widget can do is a named command with an id and arguments ("zoom
  to selection", "next error", "go to 100 ns", "pin tracks matching ..."). The host lists them in a palette,
  binds keys, chains macros, runs a set at start-up, and drives the view from a script or another tool; the
  kittest suite (TL-11) drives commands, not pixels (Perfetto commands and macros, Reaper's action list, Surfer's
  command prompt and remote control; an automation API was Saleae's top request). *differentiator* View commands
  by stable id with typed arguments, listed in `COMMANDS` (`eventfull_view/src/command.rs`, tests
  `tests/it/commands.rs`); each has a description and a default key (`CommandSpec::description`, `key`; the host owns
  the key map, IX-11), `nav.next_error` and `nav.previous_error` step to items with an error (`CommandEnv::step_error`), and
  layout commands (pin, hide, fold, overlay) undo and redo through `CommandHistory` (`layout.undo`, `layout.redo`);
  the palette, key bindings and macros come with the widget (P2555#18nov-0936).
- 💡 **IX-13 ruler-as-control**: dragging on the ruler scrolls horizontally and zooms vertically in one gesture,
  anchored where it was pressed; double-click fits the selection, or everything; the cursor shape says so. One
  band of the ruler navigates, another holds markers and range selection (Ableton, Bitwig). *differentiator*
- 🚧 **IX-15 replay-transport**: the cursor plays through recorded time so tables, gauges and the register viewer
  animate: play, pause, J / K / L speed ladder forward and back, step by event or by time, loop the selection,
  stop when a condition is met, and an event-paced mode (constant events per second), since real-time replay
  of a ten-minute idle gap is useless; a hands-free auto-pan (every video editor, Foxglove, rerun, SavvyCAN,
  Tektronix Wave Inspector). Needs CORE-55. Different from TL-29, which hides data. *differentiator* Built:
  `eventfull_view::Transport` in `ViewState` (`transport.rs`, `state.rs` `advance`): the playhead is the cursor, moved
  by a `PlayClock` times the speed and stopped at the run's ends; Space, J, K and L (ladder 1, 2, 4, 8 times, each
  way) as commands `transport.*` and as keys of `Timeline`; follow turns pages (`Follow::Page`) or holds the playhead
  at a place across the window (`Follow::Place`, TL-140), keeps following through a zoom and lets go on a pan or drag until play starts again.
  Linked views see the playhead through the context. Tested: eventfull_view `tests/it/transport.rs`, eventfull_timeline
  `tests/ui/transport.rs`; gallery page Transport. Not yet: stepping, looping the selection, stop conditions,
  event-paced play, a "Live" pill for a detached follow.
- 💡 **IX-16 focus-on-kind**: click a CAN id or a log module to lock focus: its events go to full contrast on all
  tracks, in the overview and in the table, everything else fades, and the jump keys walk only those; Esc
  clears. Hovering any event outlines all of its kind at once (League of Legends Pro View, Tracy, Unreal
  Insights). Sticky form of TL-28. *differentiator*
- 📋 **IX-17 hidden-state-indicators**: whenever something is hidden or altered (a filter, solo, shy lanes, focus,
  collapsed gaps, a timeshift, a rollback) a badge sits on the control that undoes it, with a count ("12 of 40
  tracks"), and one popover lists everything that is hidden with a reset each (Final Cut, Unreal, Tracy's
  reminder icons). An analysis tool that hides data silently loses trust. *expected*
- 💡 **IX-18 range-arithmetic**: keys on the time selection: shift it by its own length (step a periodic signal
  window by window with the statistics following), double or halve it, select between two adjacent markers
  (Ableton's loop brace). *delight*
- 💡 **IX-19 multi-range-selection**: several time ranges at once, to compare their statistics, export only those
  or view them with the gaps removed; per-track rectangular areas independent of the time selection (Sonic
  Visualiser, ocenaudio, Reaper razor edits). *delight*
- 💡 **IX-20 gesture-overlay**: a drag with the middle button is a gesture, shown as an overlay of directions:
  left or right zooms to the span, up-left fits, up-right zooms out, down goes to the start or end (Surfer).
  *delight*

## Tracks and layout (`TRK`)

- 📋 **TRK-1 header-switches**: per track: solo (show only these, click adds with Ctrl), mute (dim to a thin strip,
  and leave out of search, jumps and statistics), shy with one global "hide shy" toggle, lock (offset and height
  can't be dragged), pin (stays at the top while the rest scrolls, in an area with its own scrollbar), rename
  with F2 (After Effects, Unreal Sequencer, Unity, Perfetto, Cubase). Extends TL-17. *expected*
- 📋 **TRK-2 value-at-cursor**: the header column shows each track's value at the cursor, the last event at or
  before it, muted when it is not an exact sample, updating while the cursor is dragged, with copy (GTKWave,
  Surfer, Foxglove, Simulink, asammdf). Reading thirty tracks at one instant without hovering each. Needs
  CORE-55. *expected*
- 📋 **TRK-3 track-finder-and-filter**: a fuzzy finder to jump to a track, a filter box (several words, each a
  substring), chips ("has errors", "has events in view"), tracks with nothing to show at this zoom hidden
  automatically (Perfetto, Blender, Unreal, Tracy, Trace Compass, Tracealyzer). With IX-17. *expected*
- 💡 **TRK-4 visibility-rules**: one-click rules for which tracks show: with events in the selection, with data
  at the cursor, with errors in view; assignable to keys (Cubase / Nuendo visibility agents). With sixty tracks
  and a 2 ms window this is how one sees what happened. *differentiator*
- 📋 **TRK-5 height-presets**: stepped heights where each step is a defined layout: micro (a density or tick
  strip, never nothing), small (one line), medium (decoded labels), large (labels and bytes, or a plot). A
  modifier applies a change to all or to the selected tracks, also when dragging a border; fit all tracks to
  the window; reset all (Pro Tools, Ableton; coarse heights and no reset are standing Ableton complaints).
  Answers TL-16 and TL-6. *expected*
- 💡 **TRK-6 zoom-toggle**: one key makes the selection fill the window in time and its tracks fill it in
  height with the detailed layout; the same key restores exactly what was there (Pro Tools). *delight*
- 💡 **TRK-7 split-by-key**: one click splits a track into lanes by a key (CAN id, I2C address, log level,
  module, direction) and merges them back, without touching the storage; one lane can be focused while the
  rest shrink to tick strips; colour follows the key (Final Cut roles and lanes, Ellisys "by master", Foxglove
  dynamic series, SavvyCAN). RockFace TL-7 is one case of it. *differentiator*
- 📋 **TRK-8 nested-lanes**: a track shows parent and child events (CORE-53) as lanes inside the lane, its height
  following the depth, with a depth limit control; folded, the parent keeps the error flags of its children.
  A compound item (a transaction, a repeating sequence of CORE-7, an "N similar" group of CORE-38, a virtual
  event of CORE-47) expands in place into child lanes, or is stepped into: the view fits it, shows only the
  tracks that take part, and a breadcrumb leads back (`capture > boot #3 > I2C init`). A layer selector shows
  all layers or one. Decoder chains show as child lanes that fold (Tracy, Chrome, Ellisys, Total Phase, PulseView
  and DSView decoder stacks, compound clips). *expected* for protocol work
- 💡 **TRK-9 field-sub-lanes**: a frame track opens into one sub-lane per decoded field, each a state or value
  strip; one key shows only the fields whose value changes in the window or selection (After Effects twirl-down
  and its "show what changed" key). The general form of TL-31's sub-track columns. *differentiator*
- 💡 **TRK-10 layers-in-a-lane**: a lane holds layers that share time and each have their own vertical scale: the
  raw signal, the frames decoded from it, error instants from a checker, a derived value, a user annotation
  layer; one is active, each can be hidden. A small closed set of generic layer kinds: instants, time values
  (points, stems, curve), regions, boxes (a time by value rectangle: "the voltage stays within this window
  during this interval"), text; each imports and exports CSV, so an external script can annotate a capture. A
  slider blends two renderings of the same data (Sonic Visualiser, iZotope RX, Audacity multi-view). Would unify
  TL-20, TL-24, TL-28, TL-33 and TL-39. *differentiator*
- 📋 **TRK-11 group-summary-lane**: a collapsed group shows a merged strip of its children: activity, density, the
  worst flag, so collapsing never hides an error; middle-click on a label zooms to the extent of its contents
  (Blender's summary lane, SystemView's unified lane, Tracealyzer, Tracy). For TL-19. *expected*
- 📋 **TRK-12 lane-housekeeping**: dividers with labels, blank and comment lanes, multi-select of lanes by drag,
  select by regex, sort, a colour per lane and a colour cycle, cut / copy / paste of lanes, a resizable label
  column, and undo / redo of layout changes, separate from view history (Surfer, GTKWave, Vivado; losing drag
  multi-select is a Saleae Logic 2 complaint). *expected*
- 💡 **TRK-13 track-manager**: the track table (TBL-2) with show / hide cells to click or sweep, a text filter,
  double-click scrolls the track into view, selection mirrored with the timeline, lanes dragged to reorder
  (Reaper track manager, Cubase visibility tab). *expected* at 30+ tracks
- 💡 **TRK-14 track-versions**: one lane holds alternatives, switched in place: run 1, 2, 3 of a test, or the
  same bytes under other decoder settings (baud rate, endianness, DBC version); switching one switches all lanes
  to the version with the same id (Cubase track versions, Final Cut auditions). *delight*
- 📋 **TRK-15 time-shift-gestures**: Ctrl+drag shifts one track in time, releasing the modifier first cancels;
  pick an event on each of two tracks and "align these" computes the offset; two pairs give a linear correction
  for drift; keys nudge; auto-align by correlating event patterns. The applied offset is a badge on the header
  with a reset, it is shown on each event, and tracks that move together carry a group badge (GTKWave,
  Wireshark time shift, DaVinci Resolve auto-align, asammdf, Audacity sync-lock). The UI of CORE-3, CORE-28 and
  TL-23. *expected*
- 📋 **TRK-16 value-formats-and-maps**: per track, without code: hex, decimal, signed, binary, ASCII, fixed point
  with N bits; a value to name map from a text file, with an optional colour; a translator in an external
  process or a wasm module (GTKWave, Surfer, Saleae's radix). Beside the decoders in code of TL-2. *expected*
- ✅ **TRK-17 lane-placement-rules**: lanes placed by the layout, then producer hints, then relations, then the path,
  then the id (`eventfull_view` `lanes.rs`, LP-3 of P2555 lane placement). A child (`parent`) nests in its parent's
  lane, a derived track (`source`) hangs under its source, children first; derived tracks group by the path they do
  not share with their source. Guards: a target hidden, absent or on another lane group places by path; a cycle
  breaks at its lowest id; pinned, `LaneDef::detach`, hint `ByPath` and a user group without the target place by the
  layout or path. `GroupKey::Under` folds a lane's subtree; `Layout::nest_max` cuts child levels into the deepest
  shown lane's `Fold`. `TrackInfo::from(&TrackFacts)`. An `Over` hint whose layer is refused places like `Beside`
  (TRK-18). Tests: `tests/it/placement.rs`.
- ✅ **TRK-18 overlay-lanes**: a lane draws layers of other tracks over its host track, or the host in another run
  (`eventfull_view` `lanes.rs`, LP-4 of P2555 lane placement). `Entry::Track::over` lists them bottom first; a layer's
  track gets no lane. `Layout::overlays` (`OverlayDef`, `LayerRef` with an optional pinned run) replaces whole what
  `Over` hints give a host. A layer is refused, and keeps its lane, when hidden, on another lane group, already in an
  overlay, past `LAYERS_MAX` or of a third value type (`SCALES_MAX` 2, by `TrackFacts::values`). `add_layer` and
  `remove_layer` write only what differs from the hints; `drop_gone` drops overlays of gone tracks. Painting the
  layers is TL-97. Tests: `tests/it/overlays.rs`.
- 📋 **TRK-19 pinned-run-layers**: a layer pinned to a run other than its track's current one (`LayerRef::run`), "run 3 over
  run 5" of one signal, is read in that run. Today such a layer shows a grey chip and is not drawn (TL-97): the worker
  reads tracks by the catalogue's facts, one run per track, and its lanes key by track.

## Markers and annotations (`MRK`)

TL-24 and TL-25 are the one-line origin of this area; these items say what they have to be.

- 🚧 **MRK-1 marker-objects**: a marker is a point or a range with a colour, a name, a note and a type (with its
  icon). `M` drops one at the cursor, also during a live capture: the name field opens inline and typing never
  pauses the capture; with a selection the same key makes a range; Alt-drag splits a point into a range; the
  duration is always shown and can be typed. The rule for where it lands is explicit: on the hovered or
  selected event if there is one, otherwise on the timeline (Premiere, DaVinci Resolve, After Effects, Audacity,
  Ableton; hidden duration and markers on the wrong target are their complaints). *expected*
  Built (API-5): `Marker` with `MarkerKind` Note, Bookmark, Issue and Flag; `M` at the selected range, else the
  hovered item, else the cursor (`edit::Target`); the name field opens in place, text selected; Alt-drag on a lane
  drags out a new span. Open: Alt-drag splitting a point, the duration shown and typed, kind icons, a live capture
  test.
- 📋 **MRK-2 quick-marker-slots**: Shift+1..9 sets a numbered marker at the cursor, 1..9 jumps to it; a small
  window shows the time differences between all markers and the cursor (Surfer, GTKWave's named markers, After
  Effects; single-key markers are what Saleae Logic 1 users miss most). *expected*
- 📋 **MRK-3 marker-lanes**: several named lanes under the ruler ("my notes", "test steps" written by the test
  script, "triggers", "decoder errors"), each hideable, one of them the target for new markers; a range marker
  is also a zoom target and an export range; a lane can be filled by a query (Pro Tools marker rulers, Cubase
  cycle markers, WaveLab typed markers, Grafana annotation queries, Trace Compass marker axis). *differentiator*
- 📋 **MRK-4 marker-manager**: a table of all markers: number, name, start, end, length, colour, tags; a click
  jumps (or only selects); filter by text, colour or tag; batch recolour and delete; export as CSV or Markdown
  with timestamps, the report of a debugging session, and import, so markers travel with a capture (Reaper,
  Pro Tools, Nuendo, Premiere, Resolve's edit index). Plain export stays even if sync is added later.
  *expected*
- 📋 **MRK-6 time-references**: set t = 0 at a marker, an event or the trigger, by right-click; several references
  at once; times left of zero are negative; a second, floating ruler shows time from the reference while the
  absolute ruler stays. In the table, time columns as delta to the previous event, to the previous visible one,
  to the previous of the same kind, and to the reference, with a precision setting; references aren't hidden by
  a filter and are saved with the capture (Wireshark time references, Vivado's floating ruler, Saleae, SystemView,
  CanKing; Wireshark loses them on close). Extends TL-22. *expected*
- 📋 **MRK-7 annotation-anchors**: an annotation is anchored to an event (and survives a timeshift, a clock-domain
  shift or a backfill), to a time, to a track, time and value, or to one field of an event; default to the
  event when dropped on one. Zoomed out it collapses to a pin; it can carry attachments (text, a file, a URL);
  the capture has notes of its own. Whether annotations live in the capture file or beside it is decided with
  CORE-19 (Tracy's sidecar gets lost when a trace is passed on; Chrome saves them in the file) (LeCroy markers,
  Keysight bookmarks; PicoScope users asked for years for notes that stay with the data). *expected*
- 📋 **MRK-12 trigger-markers**: each trigger hit is a fixed line that can't be moved, with a key to jump to it,
  an automatic jump when a capture ends, and the trigger as a choice for t = 0 (PulseView, Saleae). Widget side
  of CORE-43. *expected*
- 💡 **MRK-5 comment-threads**: a comment has an author, a time, replies and a resolved state; `#tags` in the
  text become filters; arrows and boxes belong to a comment and are drawn only while it is focused, which also
  settles the overlay collisions of TL-24; a range comment zooms to its range (Frame.io). For captures passed
  between people. *differentiator*
- 💡 **MRK-9 saved-views**: a numbered slot stores the view of a finding: time range, which tracks show and at
  what height, optionally the selection and the filter, with a checkbox per property so a layout can be recalled
  without moving in time. "Bus-off at T+12.4 s, only CAN1 and the power rail, zoomed to 2 ms" is one key, and it
  travels with the capture (Pro Tools memory locations, Reaper screensets, Ardour, Tracy annotations).
  *differentiator*
- 💡 **MRK-10 chapters**: the capture is cut into chapters from structure the apps already find (a device
  reset, connect and disconnect, a power state, a test step, a trigger hit) and from manual chapter markers;
  the overview is segmented, the current chapter is named in the header, keys go to the previous and next
  (YouTube and Twitch chapters). *differentiator*
- 💡 **MRK-8 tagging-panel**: user events (TL-25) from a panel of named buttons with hotkeys ("glitch seen",
  "button pressed", "motor stalled"), each with a lead and a lag time, because people react after the fact; the
  results land on a track per tag, and a matrix counts tags against tracks or kinds (Hudl Sportscode, Dartfish).
  Feeds CORE-44. *differentiator*
- 💡 **MRK-13 saved-searches**: a search saved under a name is a live collection that fills itself, listed
  with the markers and shown as its own track (CORE-47); a flag put on a kind shows on every instance of it, in
  every view (DaVinci Resolve smart bins and flags). *differentiator*
- 💡 **MRK-11 aligned-boundaries**: on annotation and state lanes, a small handle where the cursor crosses each
  lane inserts a boundary at exactly that time; boundaries at the same time on several lanes drag together
  (Praat, Audacity). *delight*

## Analysis (`AX`)

- 📋 **AX-11 search-ui**: a find bar with "n of m" and next / previous; search highlights and dims without hiding,
  filter hides, and one click flips between them keeping position and selection ("what was just before this");
  a split layout with everything above and the matches below. The filter field shows valid or invalid while
  typing and completes field names; a filter is built by right-clicking a value; filters can be saved as
  buttons, a search can be promoted to a filter and its hits to markers; `-term` excludes; hits are ticks on
  the ruler and overview. A trigger and a search share one definition (Wireshark, Total Phase LiveSearch and
  LiveFilter, klogg, Ellisys, Trace Compass, Tektronix Wave Inspector; Saleae's string-only search is a
  complaint). The UI of CORE-24, CORE-43 and CORE-46. *expected*
- 📋 **AX-10 error-overview**: all warnings and errors (CORE-57) grouped by severity and by kind with counts and
  a text filter; a click jumps to each; one indicator shows the worst severity in the capture; a kind known to
  be benign can be muted, since a summary is where to start looking and not a verdict (Wireshark expert info,
  Ellisys). *expected*
- 📋 **AX-12 analysis-scopes**: search, statistics, export and decoders all accept "between marker A and B" or
  the selection; each analysis window can hold its own time limit, drawn as a striped region in its colour
  while that window is open, with draggable edges and "limit to view" (Tracy time-range limits, DSView decoder
  regions; Tracy #729). *differentiator*
- 📋 **AX-1 instance-table**: one row per event of a kind, with its duration, the gap to the previous one and
  its fields; sort by any column and the one late frame in a million is at the top; double-click zooms to it
  (PicoScope DeepMeasure, Tracealyzer). TBL-1 sorts by time only; CORE-41 has aggregates only. *differentiator*
- 📋 **AX-2 distribution-histogram**: the distribution of duration or of inter-arrival time of a kind: mean,
  median, standard deviation, P75 to P99.9, log axes, bars as count or as total time. Dragging across part of it
  highlights those events on the timeline and filters the list; hovering an event on the timeline pulses its
  bin; groups overlay (Tracy's find-zone histogram, LeCroy ScanHisto). Jitter of a periodic CAN message, the
  slowest 0.1 % of responses. *differentiator*
- 💡 **AX-6 measurement-as-track**: one click plots a measure of a kind against time as a track on the same
  axis: its period, its rate, a field; in general a row is a filter plus a function (count, sum, min, max, avg,
  load) per interval, with a moving average; a click on the plot selects the event (Wireshark I/O graphs,
  Tracealyzer, scope trend plots). Extends CORE-41. *differentiator*
- 💡 **AX-7 series-transforms**: a small fixed set that covers most needs without a scripting language: delta,
  time delta, derivative, integral, moving average, scale and offset; and a regex with a capture group over
  log text becomes a live numeric track (Foxglove, PlotJuggler, asammdf, Chipmunk). The cheap part of CORE-37.
  *expected*
- 💡 **AX-8 threshold-to-state**: a state or event track derived from a numeric one by a threshold, or two
  levels for hysteresis, with the bands shaded on the source and the result usable by decoders (PulseView's
  analog to logic conversion). For CORE-45. *differentiator*
- 💡 **AX-5 intervals-from-event-pairs**: declare "from event A to event B, matched on a field" once and get
  labelled intervals: nestable, saved with the layout, with time-in-state statistics and a graph of
  transitions, usable as a selection, a scope (AX-12) and a histogram input (AX-2) (WPA regions of interest,
  Tracealyzer intervals and state machines). The simple form of CORE-45 to CORE-47. *differentiator*
- 💡 **AX-9 compare-captures**: a good run against a bad run: two captures stacked or as ghost tracks, aligned
  on a chosen event, cursors linked, with a diff list (missing or extra events, differing payloads, timing
  beyond a tolerance) whose entries reveal on click, and overlaid histograms (DaVinci Resolve, Tracy, Vampir,
  Foxglove, Sonic Visualiser, Otii). The most upvoted open request in Perfetto (#2780) and one of Saleae's most
  requested; no engineering tool does it well. *differentiator*
- 💡 **AX-3 unusual-search**: a search by measurement with statistical filters: the rarest events, beyond the
  mean by 1, 3 or 5 sigma; all hits drawn on top of each other, aligned; keeps scanning a live capture with an
  action on a find (LeCroy WaveScan). *differentiator*
- 💡 **AX-4 outlier-explanation**: select the odd events and every field's value distribution inside the
  selection is charted against the rest, ranked by how much they differ: "all of them have DLC = 3", "all come
  after id 0x2A0"; a click on a value adds a filter (Honeycomb BubbleUp). A concrete, cheap form of CORE-44.
  *delight*
- 💡 **AX-13 query-to-track**: a query result becomes a track in one step: time, duration and name make events,
  time and value a counter; "pivot on" a column makes one track per distinct value (Perfetto debug tracks).
  With CORE-25 and CORE-47. *differentiator*
- 💡 **AX-14 reference-diff**: compare an event bit by bit with a reference event of its kind, a fixed one or
  the previous: newly set and newly cleared bits coloured; "notch" stops highlighting the bits that changed in
  a learning window, so pressing a button on the device shows only the bits it affects (SavvyCAN flow view and
  sniffer). The primitive is here, the grid view in the app. *delight*
- 💡 **AX-15 selection-compare**: selections saved under names and compared side by side in a statistics table
  the user sets up (Otii, Joulescope). With IX-3. *differentiator*

## Widget API (`API`)

- 🚧 **API-1 view-context**: a small shared object (cursor time, hovered event, selection, visible window) that
  several timeline views, the table, plots and the app's own widgets read and write. Views sharing it are
  linked both ways; a view can be pinned to stay on its own range, which gives a zoomed-out context over a
  zoomed-in detail or two captures side by side; stacked views align their time axes to the pixel (CANoe,
  Ellisys "all views are linked", Trace Compass, Grafana shared crosshair, uPlot sync keys, Praat's Group
  button, Surfer viewports). *expected* The model is built:
  `eventfull_view::ViewContext` (`context.rs`) and `ViewState` (`state.rs`), pinned views sharing cursor, hover
  and selection; tested by `tests/it/context.rs`. The widget takes it up in widget-on-store (P2555#14nov-2105d).
  After the store drops items from memory the host calls `ViewContext::retain_items` (or `ViewState::retain_items`),
  which drops selected and hovered `ItemRef`s it refuses (`Selection::retain`) (P2555#18nov-0935b).
  `Timeline::show` takes up the cursor: each frame the view syncs with its context first, so a cursor another view or the
  host set shows, and a cursor the widget moves (a click, the playhead) reaches every linked view.
- 🚧 **API-3 navigation-and-events**: calls the host can make: set the window, fit, focus an event, move to a
  time (animated), limits for panning and for the visible span (which closes TL-7 by design), the visible
  items, what is under the pointer. Events the host receives: window changing and changed, selection, hover in
  and out, click, double-click, context menu, cursor moved, marker changed (vis-timeline, uPlot). *expected*
  Built: the calls `ViewState::set_cursor`, `set_window`, `fit`, `focus`, `go_to`, `drive`; the events in
  `TimelineResponse`: `click` (tick and track), `cursor_moved` (where to, by `CursorBy` pointer, playhead or linked)
  and `transport_changed`. Tested: eventfull_timeline `tests/ui/transport.rs`. Not yet: animated moves, the window
  and selection events, hover in and out, double-click and context menu events, marker changes.
- 🚧 **API-2 view-state**: one serialisable value holds the layout: lanes and their order, heights, groups,
  pinned and hidden lanes, formats, colour rules, time mode, markers, selections, zoom. The apps save it beside
  a capture (loaded when the capture opens) or inside it, keep several named layouts, and can pick one
  automatically from what a capture contains (PulseView `.pvs`, Surfer, GTKWave `.gtkw`, Wireshark profiles,
  rerun blueprints, Perfetto workspaces; Tracy #712 and Ableton users complain that layout is not kept).
  *expected* Built so far: `eventfull_view::Layout` and named `Layouts` as wire_weaver types (`layout.rs`): lanes by
  track id, heights, hidden and pinned lanes, a lane's channels (S5), group glyph and range rule, groups, depth
  limit, reference clock, zoom; round-trips in
  `tests/it/layout.rs`; `ViewState::to_layout` and `apply_layout` save and restore the exact window. The layout is saved data on
  wire `w1.0` (CORE-135): `VERSION` in the manifest, `BUNDLE` and `API_HASH` made by `build.rs` from the source, checked
  by `tests/it/evolution.rs` (`version_and_bundle_follow_the_source`) and its evolution by `just lint`. Formats,
  colour rules, markers and picking a layout by content are not yet in it.
  The reference clock is saved as `ClockRef` (key, origin, label): a restarted boot clock still matches by origin and label
  and its saved window, ticks of the old boot, is not shown; a user group across clocks has a header per lane group, keyed
  by `GroupKey::User { name, clock }`; `LayoutOwned::drop_gone` drops lanes and group members of tracks that will not return
  (P2555#18nov-0936b).
- 💡 **API-4 stable-references**: an event reference that survives a reload (track, start, duration, not an
  index) and a short string for a view (window, layout, selection) that the host turns into a link or pastes
  into a bug report (Perfetto deep links; #525 and #2551 ask for more). *differentiator*
- ✅ **API-5 editable-user-items**: user items (markers, user events, replay ranges) that can be moved and
  resized, with callbacks that can veto or adjust, snapping, and background ranges as a public primitive
  (vis-timeline). *differentiator* `EditIntent` (`eventfull_view/src/intent.rs`) turns an edit into an op; Move, Resize and Delete carry the
  `ItemVersion` (the op that last put the item) they were read at, and a stale or gone item is refused (P2555#18nov-0935c).
  The project side is CORE-125: `ProjectFile::item_version`, the undo stack and the `CallHook` that vetoes or adjusts.
  - Editor (`eventfull_view/src/edit/`): `Editor` runs each edit through `Store::call_made_as` under its actor, so
    the hook sees it and undo and redo are that actor's stack (`Store::undo_as`, `redo_as`). Edits: markers, notes,
    flags, labels, grades (`Grade`), renames and other replaces, moves, resizes, deletes, drawings (`Drawing`:
    strokes, rectangles, ellipses, arrows on a row or a picture track), `based_on` copies of derived items (Q5).
  - Gestures and keys: `Gesture` turns a drag into an intent; `Snap` snaps it to item edges within `SNAP_PX`;
    `EditKeys` binds keys to `EditCommand`s, a host's own as `EditCommand::Host` (a review's decisions).
  - Conflicts: an edit of an item another actor changed is `Conflict::Edited` with both versions to pick; of one
    taken away, `Conflict::Deleted` naming who, with a revert (`ProjectModel::item_gone_by`).
  - Widget (`eventfull_timeline` `widget/edit.rs`): `Timeline::set_editor` draws the user items over the lanes,
    takes drags, tools, the edit keys and the name field in place, and shows a card per conflict;
    `TimelineResponse::edit` says what happened, `Timeline::edit` runs a host's edit. `paint_on_picture` draws a
    picture track's drawings in a host's frame view.
  - Tested: `eventfull_view` `tests/it/edit.rs`; kittest `eventfull_timeline` `tests/ui/edit.rs` (each edit and its
    undo, a drawing, a snap, a conflict pick, a revert, an agent's op through the store shown in a running view).
  - Open: an agent's op from a CLI (none yet, P2555#14nov-2106), items on other clocks (TL-112), background
    ranges.

## Scenarios (`SCN`)

One app, `eventfull-scenarios`, is eventfull's demo, benchmark and end-to-end test runner. A scenario is a story in
steps; the same steps run in a window or headless with a report. Plan: tpm P2555 `design/scenarios.md`.

- ✅ **SCN-1 scenario-frame**: `eventfull_scenario`. A `Scenario` has steps, one call per step, and a stage;
  `ScenarioEntry` registers it with inventory. `Setup` gives a seed, a size (`test`, `bench`, `full`) and a scratch
  directory per run. `StepCtx` records metrics and checks. `run` takes the steps in order and times each, wall and CPU;
  a failed step stops the run, a failed check does not. `Worker` runs the steps on a thread: commands in, events out,
  both bounded. A run gives the tables `<name>.steps`, `<name>.metrics` and `<name>.checks` of
  `ww_tape_bench_report`.
- ✅ **SCN-2 scenarios-window**: `eventfull_scenarios_ui`, the Scenarios page in `eventfull_gallery`'s frame, whose
  element pages share the window: `eventfull-gallery` and `just gallery` are gone. The page has
  scenario, size and seed pickers, and Step, Run all and Reset, disabled with the reason. Each step shows its state,
  time and failed checks, its metrics on hover. The stage's notes and its store in the timeline widget sit beside.
- ✅ **SCN-3 scenarios-cli**: two binaries. `eventfull-scenarios-run` (`eventfull_scenarios_run`) runs headless and
  links no egui, so a CI build skips the GUI stack: `list` and `[SCENARIO...] [--size] [--seed] [--scratch]
  [--json FILE] [--color]`. It prints the machine, the build and each table as Markdown (ww_tape_bench's `Bench`) and
  exits non-zero on a failed step or check. `eventfull-scenarios` (`eventfull_scenarios_app`) is the window:
  `[SCENARIO] [--size] [--seed] [--scratch] [--color]` opens it running that scenario. Both take their arguments from
  `eventfull_scenarios_args`; completion offers scenario names with their titles; `--version` names the commit.
- ✅ **SCN-4 project-layers**: a project with a closed run; a rerun of part of the phase put over it as a result
  layer, undone, redone, undone and redone many times (timed), and found again by a second open of the file to read.
- ✅ **SCN-5 crash-recovery**: a project with a closed run and a run being written, flushed, its writer left open;
  the file's bytes cut at seeded random points (half in the open run's bytes) and each opened: the closed run
  whole in every cut past it, the open run's items a prefix of those written, more bytes never fewer items, open
  time p50 and max. Reports the items lost with the whole file: the open chunk, which no live log carries at
  1 kHz (848 of 50 000 at bench size).
- 📋 **SCN-6 live-follow**: a capture up to 10 Gbit/s written live, a reader in another process at frame rate;
  each side's rate, lag, drops (tpm P2555#15nov-1306b).
- 📋 **SCN-7 motor-zoom**: an hour of three phase currents at 48 kHz zoomed in octaves from the hour to samples,
  layout time per zoom, cold and warm (tpm P2555#30nov-1913).
- 📋 **SCN-8 picture-grid**: a picture track beside events, scrubbed and zoomed to thumbnails (tpm
  P2555#30nov-1913d, after TL-38).
- 📋 **SCN-9 bus-scale**: 100 CAN tracks of up to 100M frames panned and zoomed at full zoom-out, from the
  `widget` and `view-bins` benches (tpm P2555#30nov-1913b).
- 📋 **SCN-10 report-upload**: the headless report sent to a results server (tpm P2555#30nov-1913f).
- 📋 **SCN-11 headless-frames**: the scenario page drawn headless after each step, UI and worker time per frame
  as metrics, by the window binary so `eventfull-scenarios-run` stays without egui (tpm P2555#30nov-1913c).
- 📋 **SCN-12 store-read-benches**: `eventfull_benchmarks`' store and read benches moved into scenarios; codec and
  SIMD microbenchmarks stay there (tpm P2555#30nov-2040).
- 📋 **SCN-13 lane-render-benches**: `eventfull_benchmarks`' lane benches moved into scenarios, layout headless and
  painting through SCN-11 (tpm P2555#30nov-2040b).

## Build and CI (`BUILD`)

- ✅ **BUILD-1 test-and-ci-foundation**: `justfile` (`default` lists, `test` = `cargo nextest run` + doctests, `lint`
  = `cargo fmt --check` + `cargo clippy -D warnings`, checks only; `snapshots`, `install` = deploy-profile build,
  `deploy` = refuse on local changes, `pull --ff-only`, build, test; libraries are not installed anywhere),
  `split-debuginfo = "unpacked"` for dev and test, `[profile.deploy]`.
- 🚧 **BUILD-2 ci-workflow**: `.github/workflows/ci.yml` (one Linux job: `just lint`, `just test`, software wgpu
  renderer via mesa lavapipe, cached toolchain/target) is written but **`workflow_dispatch` only**: there is no paid
  GitHub plan to run Actions on this private repo (user, 13 Oct 2026). The checks run locally through
  `just lint` and `just test`, which cover everything the workflow does. Never run on GitHub, so untested there;
  to enable it add `push`/`pull_request` triggers.
- 📋 **BUILD-3 core-test-depth**: property tests for segmentation and range queries against a naive model,
  criterion benches on millions of events with a regression check (tpm
  P2555 `#13oct-1537e`).
- 📋 **BUILD-4 cd-and-downstream-check**: rustdoc built and checked, and a check that IOWeaver and RockFace still
  build against this repo's `main` (tpm P2555 `#13oct-1537f`). Tagged releases already come from `tpm land`.
- ✅ **BUILD-5 synthetic-workloads**: `eventfull_datagen`, seeded generators of event and span tracks: bursty
  traffic, jittered and exact periods with gaps, video frames, sparse events, back-to-back, gapped and nested spans,
  small tracks (`crates/eventfull_datagen/src/lib.rs`), and CAN traffic with ids, data, warnings and errors, frame 2's
  run among it (`can.rs`); `eventfull_samples` writes each run once into a cache every process shares, keyed by
  generator, parameters, `GENERATION`, version and the writer's print (a small run's bytes as the linked store writes
  them, so a ww_tape format change gets fresh runs), renamed into place whole and opened read-only (`cache.rs`);
  another version's folder is removed only after a day unused (`LAST-USED` mark, `GENERATION_STALE_S`).
  Taken from the P2555 time-storage bench.
- ✅ **BUILD-6 time-storage-benchmarks**: `eventfull_benchmarks`, the bench behind tpm P2555 `design/time-storage.md`:
  candidate start-tick codecs (raw, fixed-width, frame of reference, linear frame of reference, delta and
  delta-of-delta bit-packing and varints, Elias-Fano) with every operation timed, live append, SIMD bit layouts,
  per-pixel lane rendering; unit tests check every codec, layout and renderer (`crates/eventfull_benchmarks/`).
  Hand-written AVX-512 kernels (8-lane and 16-lane interleaved, horizontal with VBMI/VBMI2) unpack and decode
  to i64 ticks for widths 0 to 32, behind run-time feature detection with a scalar fallback
  (`crates/eventfull_benchmarks/src/simd_avx512.rs`). Hand-written AVX2 kernels do the same for the horizontal
  layout with pshufb byte gathers and vpsrlvd shifts (`crates/eventfull_benchmarks/src/simd_avx2.rs`).
  On aarch64, `simd` also times hand-written NEON kernels of both layouts (unpack and decode to i64 ticks, widths
  1..=32), each checked against the scalar decode (`src/simd_neon.rs`).

## Event table (`TBL`)

A second view of the same tracks: events as rows. The prototype's `eventfull_table` crate was an empty stub and
was dropped (see below); IOWeaver plans this view as VIEW-6 on egui_tabular. Whether it becomes a crate here or
stays in the apps is open; what it needs from `eventfull_core` is tracked here either way.

- 📋 **TBL-1 event-table-view**: events as a growing table with filters, sorting and search results (IOWeaver
  VIEW-6, N#64, for CAN and rePort, launch). From the tracker:
  - table decoders: per track, the number of columns and the type of each; getters into a variant with a standard
    cell UI for standard types, a user UI function for a custom type;
  - several track types in one table: common columns as usual and the rest in a one-cell representation
    (standard, or a custom single-cell UI); three modes: common plus single cell, single cell only, regular only;
  - colour follows the tracks, the flags, the source track, the kind, or is set by hand;
  - filters by standard column type, and a custom filter a track type provides; click-and-filter-out (N#73) and
    separate views of only the filtered events (N#92);
  - sort by time, up or down; stick to the end for live data (an open range);
  - buttons to go backwards and forwards (the list is in TL-27), and click a row to jump on the timeline;
  - "races": vertical lines in a tool column showing relations between rows (`races()` gives the races and their
    spans, `get_race_info()` per row the race id);
  - striping every n rows (N#63), a comment or colour on one event or on all of a kind (N#78), flag and count
    chosen events with given data or a range of it in a small custom table (journal 1 Jun 2024).
- 📋 **TBL-2 track-overview-table**: a table and tree of the tracks: sizes, counts, whether there are errors,
  whether a track is being saved to disk after some time or limit, a blink when new events arrive, and the
  relations: which data comes from where, through which decoders and hardware (IOWeaver VIEW-9, N#148, for CAN and
  rePort). `TrackStats` (CORE-2) has the counts.

From the [survey of other tools](#survey-of-other-timelines-13-oct-2026):

- 📋 **TBL-3 table-timeline-link**: the link works both ways: a row selects and reveals on the timeline, a
  selection on the timeline scrolls the table to its row; hovering either highlights the other; a "follow the
  view" toggle; the cursor is a line between two rows that moves down the list; a time selection highlights
  every row inside it, and selected rows highlight their span. Tabs for events, markers, tracks and search
  results in one panel. A virtualised table keeps a truthful scrollbar and Home / End (Saleae, DSView, Otii's
  log sync, Tektronix, Final Cut's timeline index, CANoe). Through API-1. *expected*
- 📋 **TBL-4 fixed-position-table**: a mode with one row per kind, updated in place, that expands into decoded
  fields; values that rose and fell are coloured and fade; "notch" hides the bits that keep changing (CANoe and
  CanKing fixed position, SavvyCAN sniffer). What CAN users open first. *expected*
- 📋 **TBL-5 terminal-view**: a byte stream as text, in time order across sources, with no row cap, where every
  character jumps to its event (Saleae's terminal has none of the three, and users ask for each). *expected*
- 💡 **TBL-6 field-drag**: drag a field out of a decoded event: onto the table it becomes a column, onto a
  plot a series, onto the track list a state or value track, onto the filter box a condition; a path syntax
  with slices and filters addresses the field (Ellisys, Foxglove message paths, CANoe, asammdf). Needs CORE-59.
  *differentiator*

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

- ❌ **TL-88 egui-lane-body-painters**: lane bodies drawn as egui shapes and tessellated by egui go with drawing them on the GPU directly (P2555#23nov-2029); their per-frame allocations (the hatch's bands, meshes grown without a reserve, the tessellator's output) are left as they are until then.
- ❌ **CORE-1 Track**: removed with `eventfull_legacy`; events tracks of the store (CORE-19). Host-time pushes: P2555#20nov-0714.
- ❌ **CORE-2 Track queries**: removed with `eventfull_legacy`; `EventReads` by range and ordinal, `ItemRef`.
- ❌ **CORE-3 Track mutation**: removed with `eventfull_legacy`. Growing spans: P2555#20nov-0714b; timeshift as a map segment (P2555#14nov-2105).
- ❌ **CORE-8 Event generator**: removed with `eventfull_legacy`; `eventfull_datagen` and `eventfull_samples`.
- ❌ **CORE-9 Ty and BinaryFormat**: removed with `eventfull_legacy`; item types are wire_weaver types (CORE-63).
- ❌ **CORE-10 Instant/Duration**: removed with `eventfull_legacy`; `eventfull_time` (CORE-62).
- ❌ **CORE-18 fill-track generator**: removed with `eventfull_legacy` and the tests that used it.
- ❌ **CORE-12 Count with saturating_add**: `TrackStats` is gone with `eventfull_legacy`.
- ❌ **CORE-13 Lazy stats**: `TrackStats` is gone with `eventfull_legacy`.
- ❌ **CORE-14 timeshift and active_ranges**: both gone with `eventfull_legacy`; capture state is P2555#20nov-0714c.
- ❌ **CORE-40 events-vanish-briefly**: the legacy `Track` it was seen on is removed; recheck once RockFace runs on the store (P2555#20nov-0744).
- ❌ **TL-1 TimelineView**: the legacy widget is removed with `eventfull_legacy`; the assembled widget over the store is widget-on-store (P2555#14nov-2105d).
- ❌ **TL-2 Pluggable per-protocol rendering**: removed with the legacy widget; decoders keyed by item type are TL-90.
- ❌ **TL-3 Hover and tooltips for event groups**: removed with the legacy widget; item and group tooltips are named on widget-on-store.
- ❌ **TL-4 User-type-id based decoders**: removed with the legacy widget; decoders by item type are TL-90.
- ❌ **TL-5 Skip painting tracks outside the visible rect**: legacy widget removed.
- ❌ **TL-6 Un-hardcode lane height**: legacy widget removed; lanes have their own size (eventfull_view lanes).
- ❌ **TL-7 Grid line spacing overflow**: the legacy grid is removed; the ruler (TL-47) replaces it.
- ❌ **TL-8 f16/f64 in the float renderer**: legacy plot removed; series lanes (TL-45).
- ❌ **TL-9 Delta events as a directional marker**: legacy widget removed; instant glyphs (TL-44).
- ❌ **TL-12 double-click-reset-dead**: legacy widget removed; double-click fits is named on widget-on-store.
- ❌ **TL-14 stacked-group-tooltips**: legacy widget removed; tooltips are named on widget-on-store.
- ❌ **TL-36 bottom-track-hidden**: legacy widget removed; a scroll area reaching the bottom lane is named on widget-on-store.

- ❌ **CORE-5 SharedTrack / Timeline**: superseded by the store (`eventfull_store`, CORE-19). The `Arc<RwLock<Track>>`
  wrapper and `Timeline`, a synced map of tracks shared between a producer task and the UI, are removed with tokio
  from `eventfull_legacy`; a `Track` is plain data its owner shares, and `TimelineView::ui` takes `&Track`s.
- ❌ **CORE-6 TrackSink / dispatcher**: superseded by the store (`eventfull_store`, CORE-19). The channel-based
  handle that submitted events to a `SharedTrack` from another thread through a tokio dispatcher task is removed.
- ❌ **CORE-16 `recv_many` for the dispatcher channel**: the dispatcher is gone (CORE-6).
- ❌ **CORE-17 start-from-ignored**: the async `event_generator` loop that ignored `Settings::start_from` is removed;
  `Generator` (CORE-8) starts at `start_from`.

- ❌ **CORE-21 runtime-user-types**: superseded by CORE-63. Item types are wire_weaver types from API bundles,
  named by a `TypeRef` (bundle hash, crate version, type path), so a file carries its own types.

- ❌ **eventfull_table**: a `cargo new --lib` stub (unimplemented, commented out of the old repo's own workspace)
  from the pre-IOWeaver prototype, reachable in git history (`crates/eventfull_table` at the `cde206f` graft
  point) but not carried forward as a current crate.
- 💡 **basic_timeline_view example**: the pre-IOWeaver prototype's `examples/basic_timeline_view`
  (`eframe` demo app) targets the removed `Timeline`/`TimelineView` API. Reachable in
  git history at the same graft point; porting it forward to a current example is an idea, not scheduled.
