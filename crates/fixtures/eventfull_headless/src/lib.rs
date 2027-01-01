//! egui_kittest harnesses that render on a CPU rasteriser, so a picture is the same on every PC.

use std::sync::Arc;
use std::time::Duration;

use egui::TexturesDelta;
use egui_kittest::wgpu::{WgpuTestRenderer, create_render_state};
use egui_kittest::{Harness, HarnessBuilder, TestRenderer};
use egui_wgpu::{RenderState, RendererOptions, wgpu};

/// Longest wait for the device when a harness goes, as egui_kittest waits for a picture.
const IDLE_WAIT_MAX: Duration = Duration::from_secs(10);

/// A harness that renders on a CPU rasteriser, so a snapshot is the same picture on every PC.
///
/// egui_kittest prefers a CPU adapter but falls back to a GPU, whose blending and edge coverage round otherwise: on a
/// Radeon 890M (RADV) `frame4_series_h_light` came out 44 000 pixels one to three levels off lavapipe's, where the
/// envelope bands blend columns over each other. Mesa's llvmpipe (GL, listed with `LIBGL_ALWAYS_SOFTWARE=1`, which
/// nextest sets for the rendering crates' tests in `.config/nextest.toml`) is taken first, as every PC with Mesa has
/// it; else another CPU adapter such as lavapipe, which draws every snapshot alike. Without one the harness fails and
/// says so.
///
/// The harness waits for its device when it drops, as [gpu_harness] does.
pub fn cpu_harness<State>() -> HarnessBuilder<State> {
    gpu_harness().0
}

/// A harness on a CPU rasteriser as [cpu_harness], with the wgpu render state it draws through, for a renderer that
/// sets itself up in it (`eventfull_gpu::GpuLanes`, which draws the lane bodies).
///
/// When the harness or its builder drops, it waits until the device did all that was submitted: a rasteriser compiles
/// shaders on threads of its own, and a process that exits meanwhile can crash. What is submitted through the render
/// state after that is the caller's to wait for.
pub fn gpu_harness<State>() -> (HarnessBuilder<State>, RenderState) {
    let render_state = create_render_state(cpu_setup(), RendererOptions::PREDICTABLE);
    let renderer = WaitsAtDrop {
        renderer: WgpuTestRenderer::from_render_state(render_state.clone()),
        device: render_state.device.clone(),
    };
    (Harness::<State>::builder().renderer(renderer), render_state)
}

/// egui_kittest's renderer, which leaves its device idle.
struct WaitsAtDrop {
    renderer: WgpuTestRenderer,
    device: wgpu::Device,
}

impl TestRenderer for WaitsAtDrop {
    fn handle_delta(&mut self, delta: &mut TexturesDelta) {
        self.renderer.handle_delta(delta);
    }

    fn render(&mut self, ctx: &egui::Context, output: &egui::FullOutput) -> Result<image::RgbaImage, String> {
        self.renderer.render(ctx, output)
    }
}

impl Drop for WaitsAtDrop {
    fn drop(&mut self) {
        let wait = wgpu::PollType::Wait { submission_index: None, timeout: Some(IDLE_WAIT_MAX) };
        let waited = self.device.poll(wait);
        // a second panic while a failed test unwinds would hide why it failed
        if !std::thread::panicking() {
            waited.expect("a software rasteriser ends what a test submitted within the wait");
        }
    }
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
