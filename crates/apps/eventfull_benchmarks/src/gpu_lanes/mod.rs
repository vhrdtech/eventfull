//! Timeline lanes drawn by `eventfull_gpu`'s [GpuLanes], headless on ve_gpu's harness, one pixel a point, time
//! across: the lane bodies as instanced shapes and range columns in one paint callback, the texts over them with
//! egui's painter, as the timeline draws them.
//!
//! Per frame: egui's frame with the bodies filled into the batch and the texts painted; egui's tessellation; the
//! uploads and the callbacks' prepare; the render pass encoded and submitted; GPU time of the pass from timestamps
//! where the adapter has them; bytes written to the GPU, draw calls and shape instances (ve_gpu's frame stats). The
//! median of [FRAMES_DEFAULT] frames after [WARM_FRAMES].

mod scene;

use std::time::Duration;

use egui::{LayerId, Rect};
use eventfull_core::TrackId;
use eventfull_gpu::GpuLanes;
use eventfull_timeline::surface::{Body, Layer, Surface, SurfaceProvider};
use eventfull_timeline::theme::{self, Theme};
use eventfull_timeline::{events, series};
use eventfull_view::Orientation;
use eventfull_view::filter::Shading;
use ve_gpu::headless::{FrameTimes, Headless, HeadlessOptions};

pub(crate) use ve_gpu::headless::AdapterPick as Pick;

use crate::allocs::{self, Allocs};
use crate::painting::bind_fonts;
use scene::{Dense, Kind, Laid, Layouts, Scene};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Frames timed per case unless the command line asks for another count.
const FRAMES_DEFAULT: usize = 60;
/// Frames run before timing, once the theme's fonts are bound: the atlas filled, buffers grown.
const WARM_FRAMES: usize = 5;
/// Times the filter of each dense lane is read.
const SHADE_ROUNDS: usize = 200;
/// Frames egui needs to bind the theme's fonts, at most.
const FONT_FRAMES_MAX: usize = 4;
/// Lanes a case draws.
const LANES: [usize; 3] = [1, 10, 100];
/// Dense event cases: lanes, and shape instances a lane about ([scene::DENSE_SHAPES]).
const DENSE_CASES: [(usize, usize); 4] = [(10, 1000), (50, 1000), (50, 200), (200, 1000)];

/// What one frame cost.
#[derive(Clone, Copy, Default)]
struct Cost {
    times: FrameTimes,
    bytes: u64,
    draws: usize,
    shapes: usize,
    /// Allocations of the whole frame on every thread, the driver's included.
    allocs: Allocs,
}

/// A scene's frames: egui, the harness at the scene's size and the lanes on its device.
struct Case {
    headless: Headless,
    ctx: egui::Context,
    lanes: GpuLanes,
}

impl Case {
    fn new(pick: Pick, scene: &Scene) -> Res<Self> {
        let headless = Headless::new(HeadlessOptions {
            adapter: pick,
            size_px: [scene.w, scene.h],
            ..HeadlessOptions::default()
        })?;
        let ctx = egui::Context::default();
        let lanes = GpuLanes::new(&ctx, Some(headless.render_state()))?;
        let mut case = Self { headless, ctx, lanes };
        for _ in 0..FONT_FRAMES_MAX {
            case.headless.frame(&case.ctx, |ui| {
                theme::install_fonts(ui.ctx());
            })?;
        }
        Ok(case)
    }

    /// Draws `scene` and waits for the GPU.
    fn frame(&mut self, scene: &Scene, theme: &Theme) -> Res<Cost> {
        let Self { headless, ctx, lanes } = self;
        let times = headless.frame(ctx, |ui| {
            if !theme::install_fonts(ui.ctx()) {
                return;
            }
            let p = ui.ctx().layer_painter(LayerId::background());
            p.rect_filled(ui.ctx().content_rect(), 0.0, theme.colors.bg);
            lanes.begin();
            for (body, laid, filter) in &scene.lanes {
                lanes.surface(theme, &surface(*body, (laid, filter.as_ref()), &eventfull_timeline::kept::Kept::default()));
            }
            if let Some(shape) = lanes.finish() {
                p.add(shape);
            }
            for (body, laid, filter) in &scene.lanes {
                texts(&p, *body, theme, (laid, filter.as_ref()));
            }
        })?;
        let stats = ve_gpu::frame_stats(headless.render_state()).unwrap_or_default();
        Ok(Cost {
            times,
            bytes: stats.upload_bytes,
            draws: stats.draws,
            shapes: stats.shapes,
            allocs: Allocs::default(),
        })
    }
}

fn surface<'a>(body: Rect, (laid, filter): (&'a Laid, Option<&'a Shading>), kept: &'a eventfull_timeline::kept::Kept) -> Surface<'a> {
    let lane = match laid {
        Laid::Series(lane) => Body::Series(lane),
        Laid::Events(lane) => Body::Events(lane),
    };
    Surface {
        track: eventfull_store::LaneTrack::of(TrackId(0)),
        rect: body,
        clip: body,
        orientation: Orientation::Horizontal,
        body: lane,
        layer: Layer::default(),
        focus: None,
        highlight: None,
        filter,
        kept,
    }
}

fn texts(p: &egui::Painter, body: Rect, theme: &Theme, (laid, filter): (&Laid, Option<&Shading>)) {
    match laid {
        Laid::Series(lane) => series::paint_over(p, body, Orientation::Horizontal, theme, lane),
        // the bench draws no cuts
        Laid::Events(lane) => {
            events::paint_texts_filtered(p, (body, Orientation::Horizontal), theme, lane, (None, filter));
        }
    }
}

/// The median cost of `frames` frames of `scene`, after [WARM_FRAMES].
fn case(pick: Pick, scene: &Scene, theme: &Theme, frames: usize) -> Res<Cost> {
    let mut c = Case::new(pick, scene)?;
    for _ in 0..WARM_FRAMES {
        c.frame(scene, theme)?;
    }
    let mut costs = Vec::with_capacity(frames);
    for _ in 0..frames {
        let mut made = None;
        let allocs = allocs::count(|| made = Some(c.frame(scene, theme)));
        let mut cost = made.ok_or("a frame")??;
        cost.allocs = allocs;
        costs.push(cost);
    }
    Ok(median(&costs))
}

fn median(costs: &[Cost]) -> Cost {
    let mid = |f: &dyn Fn(&Cost) -> f64| {
        let mut v: Vec<f64> = costs.iter().map(f).collect();
        v.sort_by(f64::total_cmp);
        v.get(v.len() / 2).copied().unwrap_or_default()
    };
    let secs = |f: &dyn Fn(&FrameTimes) -> Duration| Duration::from_secs_f64(mid(&|c| f(&c.times).as_secs_f64()));
    let gpu = costs.iter().all(|c| c.times.gpu.is_some()).then(|| secs(&|t| t.gpu.unwrap_or_default()));
    Cost {
        times: FrameTimes {
            ui: secs(&|t| t.ui),
            tessellate: secs(&|t| t.tessellate),
            prepare: secs(&|t| t.prepare),
            encode: secs(&|t| t.encode),
            wall: secs(&|t| t.wall),
            gpu,
        },
        bytes: mid(&|c| c.bytes as f64) as u64,
        draws: mid(&|c| c.draws as f64) as usize,
        shapes: mid(&|c| c.shapes as f64) as usize,
        allocs: Allocs {
            count: mid(&|c| c.allocs.count as f64) as u64,
            bytes: mid(&|c| c.allocs.bytes as f64) as u64,
        },
    }
}

/// The median time to read the filter for each of the lanes `d`, as a frame with a new layout does.
fn shade_time(layouts: &Layouts, d: &Dense) -> Duration {
    let mut out = Shading::default();
    let mut took: Vec<Duration> = (0..SHADE_ROUNDS)
        .flat_map(|_| &d.lanes)
        .map(|lane| {
            let from = std::time::Instant::now();
            layouts.filter.shade_into(lane, &mut out);
            std::hint::black_box(&out);
            from.elapsed()
        })
        .collect();
    took.sort_unstable();
    took.get(took.len() / 2).copied().unwrap_or_default()
}

fn ms(d: Duration) -> String {
    format!("{:>7.3}", d.as_secs_f64() * 1e3)
}

/// The picture of `scene`: RGBA rows top down.
fn picture(pick: Pick, scene: &Scene, theme: &Theme) -> Res<egui::ColorImage> {
    let mut c = Case::new(pick, scene)?;
    c.frame(scene, theme)?;
    Ok(c.headless.read()?)
}

/// Times 1, 10 and 100 lanes of each kind and the dense cases, and prints a line per case; with `save`, writes the
/// picture of 10 lanes of each kind there as PPM files.
pub(crate) fn run(pick: Pick, frames: Option<usize>, save: Option<&std::path::Path>) -> Res<()> {
    let frames = frames.unwrap_or(FRAMES_DEFAULT);
    let theme = Theme::LIGHT;
    let layouts = bind_fonts(&egui::Context::default(), |_| {}, |p| Layouts::new(p, &theme))??;
    println!("== timeline lanes drawn by eventfull_gpu; {} columns a lane, one pixel a point", scene::LANE_PX);
    let probe = Case::new(pick, &layouts.scene(Kind::Events, 1))?;
    println!("adapter: {}", probe.headless.adapter_name());
    drop(probe);
    let columns: Vec<usize> = layouts.series.iter().map(|r| r.envelopes.iter().map(|e| e.columns.len()).sum::<usize>()).collect();
    let marks: Vec<usize> = layouts.events.iter().map(|r| r.marks.len()).collect();
    println!("series lanes cycle through {columns:?} envelope columns, event lanes through {marks:?} marks");
    for d in &layouts.dense {
        println!("dense event lanes of about {} instances: {}", d.shapes, d.mix);
    }
    for d in &layouts.dense {
        println!(
            "their filter read for a new layout: {:.1} us a lane of {}",
            shade_time(&layouts, d).as_secs_f64() * 1e6,
            d.shapes
        );
    }
    println!(
        "Ev1000/f: behind a filter every other item passes; median of {frames} frames after {WARM_FRAMES}, ms; bytes written to the GPU, draw calls and instances a frame"
    );
    println!("kind    lanes      ui  tessel.  prepare   encode      gpu     wall       bytes  draws  shapes  allocs  alloc KiB");
    let cases = [Kind::Series, Kind::Events]
        .into_iter()
        .flat_map(|k| LANES.map(|n| (k, n)))
        .chain(DENSE_CASES.into_iter().flat_map(|(n, m)| [(Kind::Dense(m), n), (Kind::Filtered(m), n)]));
    for (kind, n) in cases {
        let scene = layouts.scene(kind, n);
        let c = case(pick, &scene, &theme, frames)?;
        let t = c.times;
        let gpu = t.gpu.map_or_else(|| "      -".to_owned(), ms);
        let name = match kind {
            Kind::Dense(m) => format!("Ev{m}"),
            Kind::Filtered(m) => format!("Ev{m}/f"),
            k => format!("{k:?}"),
        };
        println!(
            "{name:<7} {n:>5} {} {} {} {} {} {} {:>11} {:>6} {:>7} {:>7} {:>10.1}",
            ms(t.ui),
            ms(t.tessellate),
            ms(t.prepare),
            ms(t.encode),
            gpu,
            ms(t.wall),
            c.bytes,
            c.draws,
            c.shapes,
            c.allocs.count,
            c.allocs.bytes as f64 / 1024.0
        );
    }
    if let Some(dir) = save {
        for kind in [Kind::Series, Kind::Events, Kind::Dense(1000), Kind::Dense(200)] {
            let scene = layouts.scene(kind, 10);
            let img = picture(pick, &scene, &theme)?;
            let path = dir.join(format!("gpu-lanes-{kind:?}.ppm").to_lowercase());
            std::fs::write(&path, ppm(&img))?;
            println!("  wrote {}", path.display());
        }
    }
    Ok(())
}

/// A picture as a binary PPM, alpha dropped.
fn ppm(img: &egui::ColorImage) -> Vec<u8> {
    let [w, h] = img.resolution();
    let mut out = format!("P6\n{w} {h}\n255\n").into_bytes();
    for p in img.pixels() {
        out.extend_from_slice(&[p.r(), p.g(), p.b()]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame of each kind draws its lanes in one batch: instances and columns up, the picture not the bare
    /// background.
    #[test]
    fn a_frame_draws_every_kind_of_lane() {
        let theme = Theme::LIGHT;
        let layouts = bind_fonts(&egui::Context::default(), |_| {}, |p| Layouts::new(p, &theme))
            .expect("fonts")
            .expect("layouts");
        for kind in [Kind::Series, Kind::Events, Kind::Dense(200), Kind::Filtered(200)] {
            let scene = layouts.scene(kind, 3);
            let mut c = Case::new(Pick::Any, &scene).expect("a device");
            c.frame(&scene, &theme).expect("a frame");
            let stats = ve_gpu::frame_stats(c.headless.render_state()).expect("ve_gpu installed");
            assert_eq!(stats.batches, 1, "{kind:?}: one batch for every lane");
            assert!(stats.shapes + stats.columns > 0, "{kind:?}: {stats:?}");
            let img = c.headless.read().expect("the pixels");
            assert!(img.pixels().iter().any(|p| *p != theme.colors.bg), "{kind:?}: something drawn");
        }
    }
}
