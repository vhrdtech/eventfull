//! Timeline lanes drawn through egui's shapes against drawn by wgpu directly in an egui paint callback, headless.
//!
//! Both paths draw the same lanes ([scene]) into the same offscreen target through egui's wgpu renderer, one pixel a
//! point, time across. The egui path calls `eventfull_timeline`'s painters, which add shapes egui tessellates into
//! meshes. The direct path turns each lane into instances ([build]): a series envelope's columns as (along, min, max,
//! mean), mapped and drawn in the shader, its band folded into whole pixels first, and the event glyphs as rects, segments, diamonds and hatches with their
//! antialiasing in the shader ([callback], `lanes.wgsl`); texts, pills and cuts stay with egui's painter and draw
//! after the callback, as they do after the glyphs in the painters.
//!
//! Per frame: CPU time to build shapes (egui's frame with the painters) and, for the direct path, the instances
//! alone; egui's tessellation; CPU time to upload and encode; GPU time of the render pass from timestamps where the
//! adapter has them; bytes written to the GPU; draw calls. The median of [FRAMES_DEFAULT] frames after
//! [WARM_FRAMES].

mod build;
mod callback;
mod device;
mod scene;

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Instant;

use crate::allocs::{self, Allocs};

use egui::{CornerRadius, LayerId, Rect, pos2, vec2};
use eventfull_timeline::theme::Theme;
use eventfull_timeline::{events, series};
use eventfull_view::Orientation;

use crate::painting::{bind_fonts, input};
use callback::{Direct, LaneCallback};
pub(crate) use device::Pick;
use device::{Gpu, Target};
use scene::{Kind, Laid, Layouts, Scene};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Frames timed per case unless the command line asks for another count.
const FRAMES_DEFAULT: usize = 60;
/// Frames run before timing: fonts bound, the atlas filled, buffers grown.
const WARM_FRAMES: usize = 5;
/// Lanes a case draws.
const LANES: [usize; 3] = [1, 10, 100];
/// Dense event cases: lanes, and egui shapes a lane about ([scene::DENSE_SHAPES]).
const DENSE_CASES: [(usize, usize); 4] = [(10, 1000), (50, 1000), (50, 200), (200, 1000)];

/// The path a frame draws its lanes through.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Path {
    Egui,
    /// egui with an event lane's rect-like marks as one mesh, its other glyphs and texts as the painter's shapes.
    /// Series lanes have none: their painter draws the band as one mesh already (TL-71).
    EguiMesh,
    Direct,
}

/// What one frame cost.
#[derive(Clone, Copy, Default)]
struct Cost {
    /// egui's frame with the painters, instances built inside it, ms.
    build_ms: f64,
    /// Of it, the direct path's instances alone, ms.
    instances_ms: f64,
    tessellate_ms: f64,
    /// Texture and buffer uploads, the render pass encoded and submitted, ms.
    encode_ms: f64,
    gpu_ms: Option<f64>,
    /// From the frame's start until the GPU finished it, ms.
    wall_ms: f64,
    bytes: u64,
    draws: usize,
    /// Allocations of the whole frame on every thread, the driver's included.
    allocs: Allocs,
}

/// egui, its renderer and the direct path's resources on one device.
struct Bench {
    gpu: Gpu,
    ctx: egui::Context,
    renderer: egui_wgpu::Renderer,
    theme: Theme,
    layouts: Layouts,
}

impl Bench {
    fn new(pick: Pick) -> Res<Self> {
        let gpu = Gpu::new(pick)?;
        let ctx = egui::Context::default();
        let mut renderer = egui_wgpu::Renderer::new(&gpu.device, device::FORMAT, egui_wgpu::RendererOptions::PREDICTABLE);
        renderer.callback_resources.insert(Direct::new(&gpu.device));
        let theme = Theme::LIGHT;
        let textures = |delta: &egui::TexturesDelta| {
            for (id, images) in &delta.set {
                for image in images {
                    renderer.update_texture(&gpu.device, &gpu.queue, *id, image);
                }
            }
        };
        let layouts = bind_fonts(&ctx, textures, |p| Layouts::new(p, &theme))??;
        Ok(Self { gpu, ctx, renderer, theme, layouts })
    }

    /// Draws `scene` through `path` into `target` and waits for the GPU.
    fn frame(&mut self, scene: &Scene, path: Path, target: &Target) -> Res<Cost> {
        let mut cost = Cost::default();
        let start = Instant::now();
        let (theme, mut built) = (&self.theme, Ok(()));
        let mut direct_draws = 0;
        let mut instances_s = 0.0;
        let screen = Rect::from_min_size(pos2(0.0, 0.0), vec2(scene.w as f32, scene.h as f32));
        let mut out = self.ctx.run_ui(input(screen), |ui| {
            let p = ui.ctx().layer_painter(LayerId::new(egui::Order::Foreground, egui::Id::new("lanes")));
            p.rect_filled(screen, CornerRadius::ZERO, theme.colors.bg);
            for (body, laid) in &scene.lanes {
                match path {
                    Path::Egui => paint(&p, *body, theme, laid),
                    Path::EguiMesh => {
                        let from = ui.ctx().graphics_mut(|g| g.entry(p.layer_id()).next_idx().0);
                        paint(&p, *body, theme, laid);
                        if matches!(laid, Laid::Events(_)) {
                            let t = Instant::now();
                            ui.ctx().graphics_mut(|g| build::rects_into_mesh(g.entry(p.layer_id()), from));
                            instances_s += t.elapsed().as_secs_f64();
                        }
                    }
                    Path::Direct => {
                        let t = Instant::now();
                        let made = match laid {
                            Laid::Series(lane) => build::series(*body, theme, lane).map(|(i, rest)| (i, Laid::Series(Box::new(rest)))),
                            Laid::Events(lane) => Ok(build::events(*body, theme, lane)).map(|(i, rest)| (i, Laid::Events(rest))),
                        };
                        instances_s += t.elapsed().as_secs_f64();
                        match made {
                            Ok((inst, rest)) => {
                                direct_draws += inst.draws();
                                p.add(egui::Shape::Callback(egui_wgpu::Callback::new_paint_callback(*body, LaneCallback(Arc::new(inst)))));
                                paint(&p, *body, theme, &rest);
                            }
                            Err(e) => built = Err(e),
                        }
                    }
                }
            }
        });
        built?;
        cost.build_ms = start.elapsed().as_secs_f64() * 1e3;
        cost.instances_ms = instances_s * 1e3;
        let t = Instant::now();
        let jobs = self.ctx.tessellate(out.shapes, 1.0);
        cost.tessellate_ms = t.elapsed().as_secs_f64() * 1e3;
        let t = Instant::now();
        cost.bytes = self.render(&jobs, &out.textures_delta, target);
        out.textures_delta.clear();
        cost.encode_ms = t.elapsed().as_secs_f64() * 1e3;
        self.gpu.wait()?;
        cost.wall_ms = start.elapsed().as_secs_f64() * 1e3;
        cost.gpu_ms = self.gpu.pass_ms()?;
        let meshes = jobs.iter().filter(|j| matches!(j.primitive, egui::epaint::Primitive::Mesh(_))).count();
        cost.draws = meshes + direct_draws;
        Ok(cost)
    }

    /// Uploads textures and buffers, encodes egui's render pass with timestamps and submits it; bytes written.
    fn render(&mut self, jobs: &[egui::ClippedPrimitive], textures: &egui::TexturesDelta, target: &Target) -> u64 {
        let (device, queue) = (&self.gpu.device, &self.gpu.queue);
        let mut bytes = 0u64;
        for (id, images) in &textures.set {
            for image in images {
                bytes += (image.image.width() * image.image.height() * image.image.bytes_per_pixel()) as u64;
                self.renderer.update_texture(device, queue, *id, image);
            }
        }
        for j in jobs {
            if let egui::epaint::Primitive::Mesh(m) = &j.primitive {
                bytes += (m.vertices.len() * std::mem::size_of::<egui::epaint::Vertex>() + m.indices.len() * 4) as u64;
            }
        }
        let uploaded = self.renderer.callback_resources.get::<Direct>().map(|d| d.uploaded.clone());
        if let Some(u) = &uploaded {
            u.store(0, Ordering::Relaxed);
        }
        let screen = egui_wgpu::ScreenDescriptor { size_in_pixels: [target.w, target.h], pixels_per_point: 1.0 };
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        let user = self.renderer.update_buffers(device, queue, &mut encoder, jobs, &screen);
        {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("lanes"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target.view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                        depth_slice: None,
                    })],
                    timestamp_writes: self.gpu.pass_timestamps(),
                    ..Default::default()
                })
                .forget_lifetime();
            self.renderer.render(&mut pass, jobs, &screen);
        }
        self.gpu.resolve_timestamps(&mut encoder);
        queue.submit(user.into_iter().chain([encoder.finish()]));
        for id in &textures.free {
            self.renderer.free_texture(id);
        }
        bytes + uploaded.map_or(0, |u| u.load(Ordering::Relaxed))
    }

    /// The median cost of `frames` frames of `scene` through `path`, after [WARM_FRAMES].
    fn case(&mut self, scene: &Scene, path: Path, frames: usize) -> Res<Cost> {
        let target = Target::new(&self.gpu, scene.w, scene.h);
        for _ in 0..WARM_FRAMES {
            self.frame(scene, path, &target)?;
        }
        let mut costs = Vec::with_capacity(frames);
        for _ in 0..frames {
            let mut made = None;
            let allocs = allocs::count(|| made = Some(self.frame(scene, path, &target)));
            let mut cost = made.ok_or("a frame")??;
            cost.allocs = allocs;
            costs.push(cost);
        }
        Ok(median(&costs))
    }

    /// The picture of `scene` through `path`: RGBA rows top down.
    fn picture(&mut self, scene: &Scene, path: Path) -> Res<Vec<u8>> {
        let target = Target::new(&self.gpu, scene.w, scene.h);
        for _ in 0..2 {
            self.frame(scene, path, &target)?;
        }
        target.read(&self.gpu)
    }
}

fn paint(p: &egui::Painter, body: Rect, theme: &Theme, laid: &Laid) {
    match laid {
        Laid::Series(lane) => series::paint(p, body, Orientation::Horizontal, theme, lane),
        // the bench draws no cuts
        Laid::Events(lane) => {
            events::paint(p, body, Orientation::Horizontal, theme, lane);
        }
    }
}

fn median(costs: &[Cost]) -> Cost {
    let mid = |f: &dyn Fn(&Cost) -> f64| {
        let mut v: Vec<f64> = costs.iter().map(f).collect();
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or_default()
    };
    let gpu = costs.iter().all(|c| c.gpu_ms.is_some()).then(|| mid(&|c| c.gpu_ms.unwrap_or_default()));
    Cost {
        build_ms: mid(&|c| c.build_ms),
        instances_ms: mid(&|c| c.instances_ms),
        tessellate_ms: mid(&|c| c.tessellate_ms),
        encode_ms: mid(&|c| c.encode_ms),
        gpu_ms: gpu,
        wall_ms: mid(&|c| c.wall_ms),
        bytes: mid(&|c| c.bytes as f64) as u64,
        draws: mid(&|c| c.draws as f64) as usize,
        allocs: Allocs {
            count: mid(&|c| c.allocs.count as f64) as u64,
            bytes: mid(&|c| c.allocs.bytes as f64) as u64,
        },
    }
}

/// How far two pictures of the same size differ.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Diff {
    /// The largest difference of any channel of any pixel, of 255.
    pub(crate) max: u8,
    /// The mean difference over every channel of every pixel, of 255.
    pub(crate) mean: f64,
    /// The share of pixels with a channel more than [DIFF_LOUD] apart.
    pub(crate) loud_share: f64,
}

/// A channel difference past which a pixel counts as visibly different, of 255.
pub(crate) const DIFF_LOUD: u8 = 24;

pub(crate) fn diff(a: &[u8], b: &[u8]) -> Diff {
    let (mut max, mut sum, mut loud) = (0u8, 0u64, 0usize);
    for (p, q) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        let d = p.iter().zip(q).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
        sum += p.iter().zip(q).map(|(x, y)| u64::from(x.abs_diff(*y))).sum::<u64>();
        max = max.max(d);
        loud += usize::from(d > DIFF_LOUD);
    }
    let pixels = (a.len() / 4).max(1);
    Diff {
        max,
        mean: sum as f64 / (pixels * 4) as f64,
        loud_share: loud as f64 / pixels as f64,
    }
}

fn ms(v: f64) -> String {
    format!("{v:>7.3}")
}

/// Times both paths on 1, 10 and 100 lanes of each kind and prints a line per case; with `save`, writes both paths'
/// pictures of 10 lanes there as PPM files.
pub(crate) fn run(pick: Pick, frames: Option<usize>, save: Option<&std::path::Path>) -> Res<()> {
    let frames = frames.unwrap_or(FRAMES_DEFAULT);
    let mut b = Bench::new(pick)?;
    println!(
        "== timeline lanes, egui shapes against wgpu direct; {} columns a lane, one pixel a point",
        scene::LANE_PX
    );
    println!("adapter: {}", b.gpu.name);
    let columns: Vec<usize> = b
        .layouts
        .series
        .iter()
        .map(|r| r.envelopes.iter().map(|e| e.columns.len()).sum::<usize>())
        .collect();
    let marks: Vec<usize> = b.layouts.events.iter().map(|r| r.marks.len()).collect();
    println!("series lanes cycle through {columns:?} envelope columns, event lanes through {marks:?} marks");
    for d in &b.layouts.dense {
        println!("dense event lanes of about {} shapes: {}", d.shapes, d.mix);
    }
    let calls = b.layouts.series.iter().flat_map(|r| &r.envelopes).map(|e| 3 * e.columns.len()).sum::<usize>();
    let t = Instant::now();
    for (r, e) in b.layouts.series.iter().flat_map(|r| r.envelopes.iter().map(move |e| (r, e))) {
        for c in r.columns_of(e) {
            std::hint::black_box((e.map.across(c.min), e.map.across(c.max), e.map.across(c.mean)));
        }
    }
    let ns = t.elapsed().as_secs_f64() * 1e9 / calls as f64;
    println!("ValueMap::across, three a column as the series painter calls it: {ns:.0} ns a call (TL-67)");
    println!("median of {frames} frames after {WARM_FRAMES}, ms; bytes written to the GPU and draw calls a frame");
    println!("kind    lanes path    build  (inst.)  tessel.   encode      gpu     wall       bytes  draws  allocs  alloc KiB");
    let cases = [Kind::Series, Kind::Events]
        .into_iter()
        .flat_map(|k| LANES.map(|n| (k, n)))
        .chain(DENSE_CASES.map(|(n, m)| (Kind::Dense(m), n)));
    for (kind, n) in cases {
        let scene = b.layouts.scene(kind, n);
        let paths: &[Path] = match kind {
            Kind::Series => &[Path::Egui, Path::Direct],
            _ => &[Path::Egui, Path::EguiMesh, Path::Direct],
        };
        for &path in paths {
            let c = b.case(&scene, path, frames)?;
            let gpu = c.gpu_ms.map_or_else(|| "      -".to_owned(), ms);
            let inst = if path == Path::Egui {
                "       ".to_owned()
            } else {
                ms(c.instances_ms)
            };
            let name = match kind {
                Kind::Dense(m) => format!("Ev{m}"),
                k => format!("{k:?}"),
            };
            println!(
                "{name:<7} {n:>4} {:<6} {} {} {} {} {} {} {:>11} {:>6} {:>7} {:>10.1}",
                format!("{path:?}"),
                ms(c.build_ms),
                inst,
                ms(c.tessellate_ms),
                ms(c.encode_ms),
                gpu,
                ms(c.wall_ms),
                c.bytes,
                c.draws,
                c.allocs.count,
                c.allocs.bytes as f64 / 1024.0
            );
        }
    }
    println!("pictures of 10 lanes against egui's: max channel difference, mean, pixels more than {DIFF_LOUD} apart");
    for kind in [Kind::Series, Kind::Events, Kind::Dense(1000), Kind::Dense(200)] {
        let scene = b.layouts.scene(kind, 10);
        let a = b.picture(&scene, Path::Egui)?;
        let d = b.picture(&scene, Path::Direct)?;
        // a series lane's painter is a mesh already (TL-71)
        let mesh = if kind == Kind::Series {
            None
        } else {
            Some(b.picture(&scene, Path::EguiMesh)?)
        };
        for (path, px) in [(Path::Direct, Some(&d)), (Path::EguiMesh, mesh.as_ref())] {
            let Some(px) = px else { continue };
            let diff = diff(&a, px);
            println!("  {kind:?} {path:?}: {} {:.3} {:.4} %", diff.max, diff.mean, diff.loud_share * 100.0);
        }
        if let Some(dir) = save {
            for (name, px) in [("egui", &a), ("direct", &d)] {
                let path = dir.join(format!("gpu-lanes-{kind:?}-{name}.ppm").to_lowercase());
                std::fs::write(&path, ppm(px, scene.w, scene.h))?;
                println!("  wrote {}", path.display());
            }
        }
    }
    Ok(())
}

/// RGBA pixels as a binary PPM, alpha dropped.
fn ppm(px: &[u8], w: u32, h: u32) -> Vec<u8> {
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for [r, g, b, _] in px.as_chunks::<4>().0 {
        out.extend_from_slice(&[*r, *g, *b]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How far the direct path's picture of `n` lanes of `kind` is from egui's.
    fn compare(pick: Pick, kind: Kind, n: usize, path: Path) -> Res<Diff> {
        let mut b = Bench::new(pick)?;
        let scene = b.layouts.scene(kind, n);
        let a = b.picture(&scene, Path::Egui)?;
        let d = b.picture(&scene, path)?;
        Ok(diff(&a, &d))
    }

    /// The tolerance of a picture: the mean channel difference, of 255, and the share of pixels more than
    /// [DIFF_LOUD] apart. What remains is antialiasing: the mean line's joins (egui mitres a polyline, the shader
    /// draws each piece with butt ends; the translucent edges are egui's own mesh of them, so they match), rounded
    /// corners (egui's are polygons, the shader's exact) and a diamond's tips; for the event mesh, rect-like marks drawn
    /// under a diamond or label painted before them. Measured on a Radeon 890M and on llvmpipe: series up to 0.8 % of
    /// pixels, 0.002 % with the band in whole pixels (TL-83) and its edges (TL-84) on llvmpipe; events up to 0.3 %. Lanes of
    /// about 200 span bars are mostly rounded corners, a dozen loud pixels each on the direct path: 3.2 % on both
    /// adapters. The event mesh keeps egui's corners: 0.0024 %, so it keeps the event tolerance.
    const SERIES_MEAN_MAX: f64 = 1.0;
    const SERIES_LOUD_MAX: f64 = 0.01;
    const EVENTS_MEAN_MAX: f64 = 0.1;
    const EVENTS_LOUD_MAX: f64 = 0.005;
    const SPANS_MEAN_MAX: f64 = 1.0;
    const SPANS_LOUD_MAX: f64 = 0.04;

    /// The tolerance of an event scene drawn through `path`.
    fn events_max(kind: Kind, path: Path) -> (f64, f64) {
        match (kind, path) {
            (Kind::Dense(200), Path::Direct) => (SPANS_MEAN_MAX, SPANS_LOUD_MAX),
            _ => (EVENTS_MEAN_MAX, EVENTS_LOUD_MAX),
        }
    }

    #[test]
    fn both_paths_draw_the_same_series_lanes() {
        let d = compare(Pick::Any, Kind::Series, 10, Path::Direct).expect("both pictures");
        assert!(d.mean <= SERIES_MEAN_MAX, "{d:?}");
        assert!(d.loud_share <= SERIES_LOUD_MAX, "{d:?}");
    }

    #[test]
    fn both_paths_draw_the_same_event_lanes() {
        for (kind, n) in [(Kind::Events, 12), (Kind::Dense(1000), 10), (Kind::Dense(200), 10)] {
            for path in [Path::Direct, Path::EguiMesh] {
                let d = compare(Pick::Any, kind, n, path).expect("both pictures");
                let (mean_max, loud_max) = events_max(kind, path);
                assert!(d.mean <= mean_max, "{kind:?} {path:?}: {d:?}");
                assert!(d.loud_share <= loud_max, "{kind:?} {path:?}: {d:?}");
            }
        }
    }

    /// The tolerance tells lanes apart: the same lanes one place down fail it.
    #[test]
    fn lanes_one_place_down_fail_the_tolerance() {
        let mut b = Bench::new(Pick::Any).expect("a device");
        for (kind, (mean_max, loud_max)) in [
            (Kind::Series, (SERIES_MEAN_MAX, SERIES_LOUD_MAX)),
            (Kind::Events, events_max(Kind::Events, Path::Direct)),
            (Kind::Dense(200), events_max(Kind::Dense(200), Path::Direct)),
        ] {
            let scene = b.layouts.scene(kind, 10);
            let mut moved = b.layouts.scene(kind, 11);
            moved.lanes.remove(0);
            for (k, (body, _)) in moved.lanes.iter_mut().enumerate() {
                *body = scene.lanes[k].0;
            }
            let a = b.picture(&scene, Path::Egui).expect("egui's picture");
            let d = b.picture(&moved, Path::Direct).expect("the direct picture");
            let d = diff(&a, &d);
            assert!(d.mean > mean_max || d.loud_share > loud_max, "{kind:?}: {d:?}");
        }
    }
}
