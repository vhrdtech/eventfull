# eventfull

In-memory event database for timestamped data streams, plus an egui timeline renderer to go with it.

eventfull grew inside [IOWeaver](https://github.com/vhrdtech/io_weaver) (a protocol analyzer and grapher) and was
split out once a second app, RockFace, needed the same storage and timeline widget. It targets protocol
analyzers and debuggers that record millions of events and need fast queries plus a zoomable timeline, and any
app that wants a live or recorded event timeline in egui.

## Crates

- `eventfull_core` — the event database: tracks, timeline, segmentation, repeating-sequence detection, a
  channel-based sink for submitting data without blocking. No UI dependency.
- `eventfull_timeline` — an egui widget (`TimelineView`) that renders `eventfull_core` tracks on a zoomable
  timeline, with pluggable per-protocol decoders, colorizers and tooltips.

## Status

Early and still moving fast: the API changes as IOWeaver and RockFace need it to. See [FEATURES.md](FEATURES.md)
for current status and [CHANGELOG.md](CHANGELOG.md) for what changed recently.

## Using it

```toml
[dependencies]
eventfull_core = { git = "ssh://git@github.com/vhrdtech/eventfull.git" }
eventfull_timeline = { git = "ssh://git@github.com/vhrdtech/eventfull.git" }
```

Private repo for now; ask for access if you're outside the team. See [AGENTS.md](AGENTS.md) for how to work on
this repo.

```sh
cargo build --workspace
cargo test --workspace
```
