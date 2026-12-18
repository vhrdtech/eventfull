//! egui_kittest harnesses that render on a CPU rasteriser, so a picture is the same on every PC.

use std::sync::Arc;

use egui_kittest::{Harness, HarnessBuilder};
use egui_wgpu::wgpu;

/// A harness that renders on a CPU rasteriser, so a snapshot is the same picture on every PC.
///
/// egui_kittest prefers a CPU adapter but falls back to a GPU, whose blending and edge coverage round otherwise: on a
/// Radeon 890M (RADV) `frame4_series_h_light` came out 44 000 pixels one to three levels off lavapipe's, where the
/// envelope bands blend columns over each other. Mesa's llvmpipe (GL, listed with `LIBGL_ALWAYS_SOFTWARE=1`, which
/// nextest sets for the rendering crates' tests in `.config/nextest.toml`) is taken first, as every PC with Mesa has
/// it; else another CPU adapter such as lavapipe, which draws every snapshot alike. Without one the harness fails and
/// says so.
///
/// `LP_NUM_THREADS=1` (set beside `LIBGL_ALWAYS_SOFTWARE=1` in `.config/nextest.toml`) goes with it: llvmpipe tiles a
/// frame over its own thread pool, and antialiased marks close together, such as two attached runs' event glyphs a
/// tile apart, blend in a tile order that pool is not bit-reproducible in (TL-236) — one rasterising thread is what
/// makes the picture the same twice.
pub fn cpu_harness<State>() -> HarnessBuilder<State> {
    Harness::<State>::builder().wgpu_setup(cpu_setup())
}

/// A harness on a CPU rasteriser as [cpu_harness], with the wgpu render state it draws through, for a renderer that
/// sets itself up in it (`eventfull_gpu::GpuLanes`, which draws the lane bodies).
pub fn gpu_harness<State>() -> (HarnessBuilder<State>, egui_wgpu::RenderState) {
    let render_state = egui_kittest::wgpu::create_render_state(cpu_setup(), egui_wgpu::RendererOptions::PREDICTABLE);
    let builder = Harness::<State>::builder().renderer(egui_kittest::wgpu::WgpuTestRenderer::from_render_state(render_state.clone()));
    (builder, render_state)
}

fn cpu_setup() -> egui_wgpu::WgpuSetup {
    let mut setup = egui_kittest::wgpu::default_wgpu_setup();
    if let egui_wgpu::WgpuSetup::CreateNew(new) = &mut setup {
        new.native_adapter_selector = Some(Arc::new(|adapters, _surface| {
            let cpu = |a: &&wgpu::Adapter| a.get_info().device_type == wgpu::DeviceType::Cpu;
            let gl_first = |a: &&wgpu::Adapter| a.get_info().backend != wgpu::Backend::Gl;
            adapters.iter().filter(cpu).min_by_key(gl_first).cloned().ok_or_else(|| {
                let names: Vec<String> = adapters.iter().map(|a| a.get_info().name).collect();
                format!("no CPU rasteriser among {names:?}: set LIBGL_ALWAYS_SOFTWARE=1 for llvmpipe, or install lavapipe")
            })
        }));
    }
    setup
}
