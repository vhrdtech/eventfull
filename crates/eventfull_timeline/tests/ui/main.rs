//! Headless UI tests of the timeline painters, driven through egui_kittest (wgpu render on a CPU rasteriser).
//!
//! The painters draw with egui's painter, so their shapes are not in the AccessKit tree. What the tests observe:
//! the layouts the view model hands the painters, pixels read back from the rendered frame, and image snapshots.
//! After an intended visual change: `just snapshots` and commit the PNG files under `tests/snapshots/`.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod alloc;
mod dropped;
mod events;
mod overlay;
mod ruler;
mod series;
mod theme;
mod widget;
mod window;

pub use eventfull_headless::cpu_harness;

#[global_allocator]
static ALLOCATOR: alloc::Counting = alloc::Counting;
