# eventfull

In-memory event database for timestamped data streams, plus an egui timeline renderer to go with it.

eventfull grew inside [IOWeaver](https://github.com/vhrdtech/io_weaver) (a protocol analyzer and grapher) and was
split out once a second app, RockFace, needed the same storage and timeline widget. It targets protocol
analyzers and debuggers that record millions of events and need fast queries plus a zoomable timeline, and any
app that wants a live or recorded event timeline in egui.

## Crates

- `eventfull_core` — the contract: track identity and definitions, results, run records, user items and ops, as
  wire_weaver types with a versioned schema snapshot. No I/O.
- `eventfull_time` — clocks with exact rates, ticks, spans, periods, clock maps and epochs.
- `eventfull_legacy` — the in-memory event engine the widget runs on until the store replaces it: tracks,
  timeline, segmentation, repeating-sequence detection, a channel-based sink. Nothing new depends on it.
- `eventfull_timeline` — an egui widget (`TimelineView`) that renders `eventfull_legacy` tracks on a zoomable
  timeline, with pluggable per-protocol decoders, colorizers and tooltips.

## Status

Early and still moving fast: the API changes as IOWeaver and RockFace need it to. See [FEATURES.md](FEATURES.md)
for current status and [CHANGELOG.md](CHANGELOG.md) for what changed recently.

## Using it

```toml
[dependencies]
eventfull_legacy = { git = "ssh://git@github.com/vhrdtech/eventfull.git" }
eventfull_timeline = { git = "ssh://git@github.com/vhrdtech/eventfull.git" }
```

Private repo for now; ask for access if you're outside the team. See [AGENTS.md](AGENTS.md) for how to work on
this repo.

```sh
cargo build --workspace
cargo test --workspace
```
