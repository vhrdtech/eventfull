# eventfull

[![CI](https://github.com/vhrdtech/eventfull/actions/workflows/ci.yml/badge.svg)](https://github.com/vhrdtech/eventfull/actions/workflows/ci.yml)

In-memory event database for timestamped data streams, plus an egui timeline renderer to go with it.

eventfull grew inside [IOWeaver](https://github.com/vhrdtech/io_weaver) (a protocol analyzer and grapher) and was
split out once a second app, RockFace, needed the same storage and timeline widget.

It targets protocol analyzers and debuggers that record millions of events and need fast queries plus a zoomable
timeline. It also targets any app that wants a live or recorded event timeline in egui.

## Crates

- `eventfull_core` — the contract: track identity and definitions, runs, run records, user items and ops, as
  wire_weaver types with a versioned schema snapshot. No I/O.
- `eventfull_time` — clocks with exact rates, ticks, spans, periods, clock maps and epochs.
- `eventfull_store` — runs on disk: writers, live snapshots, reads by range, segments for drawing, recovery.
- `eventfull_view` — the view model without egui: view state, axis, lane layouts.
- `eventfull_timeline` — egui painters of the timeline: ruler, event and series lanes, theme. The assembled
  widget over the store is in progress.

## How it works

[docs/how-it-works.md](docs/how-it-works.md) explains the time model, the files of a run, the store and how the
timeline renders them.

## Status

Early and still moving fast: the API changes as IOWeaver and RockFace need it to. See [FEATURES.md](FEATURES.md)
for current status and [CHANGELOG.md](CHANGELOG.md) for what changed recently.

## Using it

```toml
[dependencies]
eventfull_store = { git = "ssh://git@github.com/vhrdtech/eventfull.git" }
eventfull_timeline = { git = "ssh://git@github.com/vhrdtech/eventfull.git" }
```

Private repo for now; ask for access if you're outside the team. See [AGENTS.md](AGENTS.md) for how to work on
this repo.

```sh
cargo build --workspace
cargo test --workspace
```
