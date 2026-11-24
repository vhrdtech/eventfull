# eventfull_gpu

The timeline's lane bodies drawn on the GPU: `GpuLanes`, the `eventfull_timeline::surface::SurfaceProvider` built on vhrd_egui's `ve_gpu::Batch`. An event lane's glyphs become instanced rects, segments, diamonds, hatches and gradients; a series lane's envelopes become range columns, its traces segments. Antialiasing is in the shader, within wgpu's downlevel WebGL2 limits. The texts over the bodies stay with `eventfull_timeline`'s egui painters.

It needs eframe's wgpu renderer: `GpuLanes::new(&cc.egui_ctx, cc.wgpu_render_state.as_ref())` refuses with `NoWgpu` under glow.

Tests: headless egui_kittest runs on a CPU rasteriser in `tests/it/`, image snapshots in `tests/snapshots/` (`just snapshots` after an intended change).
