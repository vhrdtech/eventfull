# Working on eventfull

Guidance for AI agents and contributors. Read this before changing code.

eventfull is an in-memory event database for timestamped data streams (`eventfull_core`) plus an egui timeline
widget to render them (`eventfull_timeline`). It was split out of [IOWeaver](https://github.com/vhrdtech/io_weaver)
on 7 Oct 2026 (history kept) because a second app, RockFace, needed the same storage and timeline. Both apps
depend on this repo by git; see *Consumers*.

Design of the store, file format and time rework (P2555): tpm `prj/P2555-eventfull/design/` (`architecture.md`,
`architecture-review.md`, `time-storage.md`); the tasks there link to it.

## FEATURES.md is the source of truth

[FEATURES.md](FEATURES.md) lists every feature with its status, every known bug, and what is planned, with
stable IDs per area (`CORE-1`, `TL-1`, ...).

- **Read the relevant area before starting.** A "new" bug or idea is often already recorded.
- **Name IDs with a short slug when talking to the user** (answers, plans, summaries, tables):
  `CORE-3 channel-sink`, never a bare `CORE-3`. The slug is 2-4 kebab-case words from the item's title. Commit
  messages, CHANGELOG and code `TODO`s keep the bare ID.
- **Update it in the same commit** as the code: mark items ✅/🚧/🐛 with a pointer to the code, add bugs you find
  but don't fix (next free ID of the area), move obsolete items to *Dropped and superseded*. Never renumber or
  reuse IDs.
- Don't track status anywhere else (README checklists, TODO files, Notion). Code `TODO`s that matter reference
  an ID: `// TODO(CORE-3): ...`.

## CHANGELOG.md records every change

[CHANGELOG.md](CHANGELOG.md) is the history, FEATURES.md the current state; keep both.

- Every change a consumer would notice gets an entry under `## [Unreleased]` in the same commit: `### Added`,
  `### Changed`, `### Fixed`, `### Removed`. Short, with the feature ID in parentheses.
- Also record: breaking API changes (what callers in IOWeaver/RockFace need to update), changes to types that
  cross the egui boundary (`eventfull_timeline`), and dependency bumps that matter (egui).
- Pure refactors and typo fixes don't need an entry.
- A commit that bumps the version (see *Versions*) moves the `[Unreleased]` entries under a new
  `## [x.y.z] - YYYY-MM-DD` heading and leaves `[Unreleased]` empty, so every version has its own section.
- Questions like "what's new" or "what changed since X" are answered from CHANGELOG.md, newest sections first,
  with FEATURES.md for current status.

## Layout

Cargo workspace (`crates/*`), edition 2024, one shared version.

- `crates/eventfull_core/` — the contract, wire_weaver types only (CORE-63): `ids.rs` (track identity, run
  and item ids), `run.rs` (run record, abort reason), `journal.rs` (the store journal), `user.rs` (the user
  log: ops, items, anchors, markers), `media.rs`; time types are `eventfull_time`'s own, type refs, typed items,
  dimensions and track kinds ww_tape's, both re-exported. No I/O. Versioned as a wire_weaver API: wire `w0.0` (the design line) in
  `[package.metadata.wire_weaver]`, checked by `tests/evolution.rs` (`just api-check`); from `w1.0` on,
  `just api-save` keeps `api_snapshots/`. `build.rs` embeds the crate's bundle, with every definition in-line, and its
  ApiHash (`BUNDLE`, `API_HASH`).
- `crates/eventfull_legacy/` — the in-memory engine the widget runs on until widget-on-store (P2555#14nov-2105d)
  deletes it; nothing new depends on it: `track.rs` (event storage and queries; plain data, no locks: sharing
  between threads is the store's job), `segmentation.rs` (splitting a track into drawable pieces),
  `repeating_sequences.rs`, `event_generator.rs` (synthetic streams), `ty.rs` (value types), `time.rs`
  (`Instant`/`Duration`).
- `crates/eventfull_time/` — the time types (CORE-62): `clock.rs`, `tick.rs`, `period.rs`, `map/` (clock maps,
  composition, inverse), `epoch.rs` (epoch chains, wide ticks), `axis.rs` (view anchor, f64 affines). no_std with
  alloc on exact_units; keep it building for `wasm32-unknown-unknown`. Exact or refused: every rounding is named.
  Feature `shrink_wrap` derives the wire forms on the types themselves (validate hooks keep the constructors'
  rules), with `ClockDef` and `ClockMapDef` for `Clock` and `ClockMap` (`wire.rs`); one time model, no copies.
  Wire `w0.0`, checked by `tests/evolution.rs`.
- `crates/eventfull_store/` — runs on disk (CORE-19): `layout.rs` (run folder, chain folders, piece files),
  `describe.rs` (the run's clocks, maps, tracks and typed items, taken by each chain as definitions and puts),
  `write.rs` (`RunWriter`: the shared chain, its lock, handles parked, finish), `series.rs` (a series track's open
  chunk and summaries over its element's type), `series_writer.rs` (`SeriesWriter`: shared or own chain), `read.rs` (`ChainReader`, `RunReader`: pieces, chain check, chunk
  directory, items, samples, salvage; `read/series_summaries.rs`: zoomed-out series reads, decoded summary blocks kept; `read/series_columns.rs`: series columns for drawing; `read/events.rs`: event reads on packed chunks; `read/event_tree.rs`: item tree levels; `read/segments.rs`: segments for drawing; `read/chunk.rs`: a chunk parsed once, items decoded into columns; `read/directory.rs`: the chunk directory, leaf nodes, verdict cells; `read/check.rs`: the one chunk check; `read/residency.rs`: per column, what is in RAM, on disk, unread or damaged), `sources.rs` (piece files opened while read, a bounded set of open files),
  `chain.rs` (one chain of pieces and its definitions), `events.rs` (`EventsWriter`: an events track's chunks), `live.rs` (open chunks, snapshots, chunk
  cache), `follow.rs` (runs another process writes, the watcher), `store.rs` (roots, registration, subscriptions),
  `journal.rs` (the merged store journal), `pointers.rs` (current pointers), `holds.rs` (holds, the store lock), `gc.rs` (delete, gc),
  `notify.rs` (the change hub), `livelog.rs` (slow tracks' open items as records), `timeline.rs` (the
  timeline: layers merged on read, track states), `merge.rs` (owners of ticks, the merge cursor), `parts.rs` (part
  streams, opened runs), `straighten.rs` (a run and its backfill runs as one ordered run), `origin.rs` (origin tracks), `lineage.rs` (stale inputs, overlap join), `repeating.rs` (repeating sequences in a track's items), `verdicts.rs` (chunk verdicts, one table per run root). Uses ww_tape's API, never its byte layouts.
- `crates/eventfull_async/` — futures and a stream over the store's `poll_*` methods, on any executor; no runtime (tokio only in tests).
- `crates/eventfull_view/` — the view model, no egui: `state.rs`, `window.rs`, `context.rs` (API-1), `layout.rs` (API-2, wire `w0.0`), `rows.rs`, `command.rs` (IX-12), `intent.rs` (edits into ops), `axis.rs` (the time axis: pieces, folds), `exact.rs` (exact time: grids, instants, the calendar), `spans.rs` (sorted stretches), `ruler/` (the ruler's layout: ladder, texts, the second clock's comb), `events/` (an event row's layout: cells, store reads, merge rule, labels), `series/` (a series row's layout: envelopes, lines, cuts, value ranges).
- `crates/eventfull_datagen/` — seeded synthetic workloads (bursty, periodic, sparse, spans, CAN), libm only; `crates/eventfull_samples/` writes them to a finished store run for the gallery, tests and benches, once each into a cache every process shares (`cache.rs`).
- `crates/eventfull_testfork/` — tests only (unix): `HeldChild`, a child forked and held at a chosen point holding the parent's descriptors, to force the races a fork opens; the one crate with `unsafe` for it (fork, pipe, `_exit`).
- `crates/eventfull_benchmarks/` — benchmarks of time codecs and row rendering (`cargo run --release -p eventfull_benchmarks -- run DATA_DIR`); a binary, not part of any consumer's build.
- `crates/eventfull_gallery/` — binary `eventfull-gallery` (`just gallery`), the only crate with eframe: `gallery.rs` (switches, page list), `registry.rs` (`Page`, `PageEntry` via inventory), `pages/` (a module per page: theme, view model, ruler, event row, series row; `panel.rs` what the element pages share).
- `crates/eventfull_timeline/` — `lib.rs` (`TimelineView`, the egui widget: panning, zooming, per-track rows, pluggable tooltip/event/colorizer functions keyed by protocol), `colorizer.rs`, `ruler.rs` (the time ruler's painter, both orientations), `events.rs` (the event row's painter), `series.rs` (the series row's painter), `theme/` (the new UI's colour tokens, sizes and fonts; the fonts and their OFL licences in `fonts/`).

Keep both crates free of app-specific code (IOWeaver protocol types, RockFace-specific UI): a protocol decoder
belongs in the app that knows the protocol, registered with `eventfull_timeline` through the `TooltipDecoder` /
`EventDecoder` / `Colorizer` function pointers, not inside this repo.

## Consumers

- [IOWeaver](https://github.com/vhrdtech/io_weaver) — protocol analyzer, the original home of this code.
- RockFace — shares the same core and timeline widget.

Both take this repo as a `git` dependency (see each repo's `Cargo.toml`). A change here that breaks a consumer's
build is a breaking change: say so in the CHANGELOG and, if practical, open the matching fix in that repo too.

## Commands

```sh
just test        # cargo nextest run (unit tests + the kittest suite), then cargo test --doc
just lint        # cargo fmt --check and cargo clippy -D warnings; checks only, never edits
cargo fmt --all  # fixes formatting, max_width 140 (rustfmt.toml)
just gallery     # the gallery of the new UI elements in a native window
just snapshots   # refresh the kittest image snapshots after an intended visual change, then commit the PNGs
just install     # nothing put on PATH: a build check with the deploy profile
just deploy      # refuses on local changes, git pull --ff-only, build, test
```

Before declaring a change done: `just lint` and `just test` are green.

Build defaults (tpm area/ops/build-speed.md): `split-debuginfo = "unpacked"` in `[profile.dev]` (test inherits it),
and `[profile.deploy]` (release plus incremental) for `install`/`deploy`.

CI: `.github/workflows/ci.yml` runs the same `just lint` and `just test`, but is **manual-only**
(`workflow_dispatch`): there is no paid GitHub plan for Actions on this private repo, so the checks run locally.
Keep the justfile recipes a superset of what the workflow does.

## Code conventions

- No `unwrap`/`expect` on data that can come from a caller (bytes from a track, user-supplied timestamps);
  internal invariants (e.g. indices this crate itself produced) may assume they hold.
- `eventfull_core` has no UI dependency and no I/O; don't add either. `eventfull_timeline` depends on `egui` only, kept in
  `[workspace.dependencies]` so IOWeaver/RockFace can pin the matching version.
- Big data stays fast: `segmentation.rs` exists so the timeline draws a bounded number of shapes regardless of
  track length; don't reintroduce an O(track length) pass per frame.

## Tests

Pure logic (`track.rs`, `segmentation.rs`, `repeating_sequences.rs`): unit tests, as already present in
`track.rs`. UI behavior in `eventfull_timeline`: headless egui_kittest tests in `crates/eventfull_timeline/tests/ui/` (one
test binary, as egui_tabular does), driving `app.rs`, a small app of synthetic tracks made with
`eventfull_legacy::event_generator::fill_track`. The timeline paints with the painter, so shapes are not in the
AccessKit tree: assert on `TimelineOptions`/`TimelineView::range()`, on the calls the hooks receive (`app::LOG`),
on tooltip labels, and on pixels read back from `render()`; image snapshots (`tests/snapshots/`) render on a CPU
rasteriser on every PC (`cpu_harness` in `tests/ui/main.rs`: llvmpipe, which `.config/nextest.toml` lists for these tests, else lavapipe; never the GPU, whose
rounding differs), so one PC's PNGs pass on another; build harnesses with it. Snapshots show one track (row order is random,
TL-13). Known bugs are `#[ignore = "ID: ..."]` tests; run them with `--run-ignored only`. A bug fix starts with a failing test
when the bug can be reproduced in one.

## Commits

Conventional Commits with a scope: `feat(core): ...`, `fix(timeline): ...`, `build: ...`, scopes `core`,
`time`, `timeline`, `view`, `build`. Short imperative summary, blank line, body with what and why; reference feature IDs
(`feat(core): channel-based TrackSink for non-blocking submission (CORE-3)`).

## Versions

- Session commits add CHANGELOG entries under `[Unreleased]` without bumping. Landing turns them into the next
  version's section with the manifest bump in one `release: x.y.z` commit: minor for Added/Changed/Removed,
  else patch; major only when the owner says so.
- Docs-only and no-behaviour-change refactors land without a bump.
