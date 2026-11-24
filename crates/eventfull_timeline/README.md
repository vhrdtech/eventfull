# eventfull_timeline

The egui painters of eventfull's timeline: the ruler, the event and series lanes' texts, the debug overlay and text cuts, and the widget over a store. Lane bodies are drawn by a `surface::SurfaceProvider`: `eventfull_gpu` draws them on the GPU.

- `theme`: colour tokens in a light and a dark value, sizes, and the bundled fonts of the new UI being built on the store. The fonts are JetBrains Mono NL and IBM Plex Sans, both under the SIL Open Font License 1.1, with licences in `fonts/`.

Tests are headless egui_kittest runs in `tests/ui/`; image snapshots in `tests/snapshots/`. Lane bodies are tested in `eventfull_gpu`.
