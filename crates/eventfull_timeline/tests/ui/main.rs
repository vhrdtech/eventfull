//! Headless UI tests of the timeline painters, driven through egui_kittest (wgpu render on a CPU rasteriser).
//!
//! The painters draw with egui's painter, so their shapes are not in the AccessKit tree. What the tests observe:
//! the layouts the view model hands the painters, pixels read back from the rendered frame, and image snapshots.
//! After an intended visual change: `just snapshots` and commit the PNG files under `tests/snapshots/`.
#![expect(clippy::indexing_slicing, reason = "tests index what they built; a wrong index is a failed test")]

mod dropped;
mod events;
mod overlay;
mod ruler;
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
