# eventfull_timeline

The egui timeline widget of eventfull.

- `TimelineView`: the legacy widget over `eventfull_legacy` tracks: panning, zooming, per-track rows, pluggable tooltip, event and colorizer functions keyed by protocol.
- `theme`: colour tokens in a light and a dark value, sizes, and the bundled fonts (JetBrains Mono NL, IBM Plex Sans, both under the SIL Open Font License 1.1, licences in `fonts/`) of the new UI being built on the store.

Tests are headless egui_kittest runs in `tests/ui/`; image snapshots in `tests/snapshots/`.
