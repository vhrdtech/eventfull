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

use std::sync::Arc;

use egui_kittest::{Harness, HarnessBuilder};
use egui_wgpu::wgpu;

/// A harness that renders on a CPU rasteriser, so a snapshot is the same picture on every PC.
///
/// egui_kittest prefers a CPU adapter but falls back to a GPU, whose blending and edge coverage round otherwise: on a
/// Radeon 890M (RADV) `frame4_series_h_light` came out 44 000 pixels one to three levels off lavapipe's, where the
/// envelope bands blend columns over each other. Mesa's llvmpipe (GL, listed with `LIBGL_ALWAYS_SOFTWARE=1`, which
/// nextest sets for this crate's tests in `.config/nextest.toml`) is taken first, as every PC with Mesa has it; else another CPU adapter such as
/// lavapipe, which draws every snapshot alike. Without one the harness fails and says so.
pub fn cpu_harness<State>() -> HarnessBuilder<State> {
    Harness::<State>::builder().wgpu_setup(cpu_setup())
}

fn cpu_setup() -> egui_wgpu::WgpuSetup {
    let mut setup = egui_kittest::wgpu::default_wgpu_setup();
    if let egui_wgpu::WgpuSetup::CreateNew(new) = &mut setup {
        new.native_adapter_selector = Some(Arc::new(|adapters, _surface| {
            let cpu = |a: &&wgpu::Adapter| a.get_info().device_type == wgpu::DeviceType::Cpu;
            let gl_first = |a: &&wgpu::Adapter| a.get_info().backend != wgpu::Backend::Gl;
            adapters.iter().filter(cpu).min_by_key(gl_first).cloned().ok_or_else(|| {
                let names: Vec<String> = adapters.iter().map(|a| a.get_info().name).collect();
                format!("no CPU rasteriser among {names:?}: run through cargo nextest, which sets LIBGL_ALWAYS_SOFTWARE=1 for llvmpipe, or install lavapipe")
            })
        }));
    }
    setup
}
