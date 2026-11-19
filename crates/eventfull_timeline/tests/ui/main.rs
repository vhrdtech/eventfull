//! Headless UI tests for `TimelineView`, driven through egui_kittest (synthetic input + AccessKit + wgpu render).
//!
//! The timeline paints events, rows and the grid with the painter, so they are not in the AccessKit tree. What the
//! tests can observe instead: widget state (`TimelineOptions`, `TimelineView::range`), the calls the pluggable
//! tooltip/event/colorizer hooks receive (recorded in `app::LOG`), tooltip labels (real egui labels), pixels read
//! back from the rendered frame, and a few image snapshots. Tests that describe the intended behavior of a known
//! bug are `#[ignore = "<ID>: ..."]`; run them with `cargo nextest run -p eventfull_timeline --run-ignored only`.
//! After an intended visual change: `just snapshots` and commit the PNGs under `tests/snapshots/`.

mod app;
mod bugs;
mod events;
mod hooks;
mod overlay;
mod pan_zoom;
mod rendering;
mod rows;
mod ruler;
mod segmented;
mod series;
mod theme;
