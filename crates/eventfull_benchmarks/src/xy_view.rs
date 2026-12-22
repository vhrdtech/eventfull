//! The XY view (TL-150), timed: what a frame pays to draw long paths, and what reading one from the store costs.
//!
//! - read: [RUNS] runs of [RUN_SPAN] of pose at 1 kHz written to a store in the scratch folder
//!   (`eventfull_samples::xy::PoseStore`, in a folder of `TMPDIR`, about 22 MB), each read back as a path (`eventfull_view::xy::read_path`).
//! - frames: `eventfull_timeline::xy::XyView` driven headless in an egui context of [SIZE_PX], the current run and two
//!   ghosts, with the cursor and a 2 s selection. Each case times the whole frame and its tessellation, and the
//!   view's own trace and shapes ([XyCost::took]) over [FRAMES] frames. A case is within a 60 Hz frame when the 95th
//!   percentile of its frames is.
//!
//! Cases: the paths fitted, panning a point a frame, zoomed in 20 and 1000 times about a lobe, and an hour of each
//! run built in memory, fitted.
//!
//! - live: a run being written in the same store, [LIVE_SIZES] poses long, then [FRAMES] frames each writing a 60 Hz
//!   frame's poses, reading them on (`Store::refresh_held`, `XyRead::read_on`) into the view's path and drawing it.
//!   Each line gives the read on and the frame against reading the whole path again (`read_path`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Rect, Vec2, pos2, vec2};
use eventfull_datagen::pose::{POSE_RATE_HZ, figure_eight};
use eventfull_samples::xy::{PoseRun, PoseStore};
use eventfull_store::Store;
use eventfull_time::{Tick, TickSpan, Ticks};
use eventfull_timeline::theme::{self, Mode, Theme};
use eventfull_timeline::xy::{XyCost, XyLayer, XyView};
use eventfull_view::xy::{XyChannel, XyPath, XyRead, XyRuns, XyTracks, read_path};
use eventfull_view::{Selection, ViewContext};

use crate::timing::ms;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Runs read from the store and drawn: the current one and two ghosts.
const RUNS: u32 = 3;
/// Each run in the store: 10 minutes.
const RUN_SPAN: Duration = Duration::from_mins(10);
/// Each run of the in-memory case.
const MEMORY_SPAN: Duration = Duration::from_hours(1);
/// The view's size, in points.
const SIZE_PX: Vec2 = vec2(800.0, 600.0);
/// Frames timed per case.
const FRAMES: usize = 200;
/// A 60 Hz frame.
const FRAME: Duration = Duration::from_secs(1).checked_div(60).expect("60 is not 0");
/// The lengths of the live run, in poses, its frames timed at each.
const LIVE_SIZES: [usize; 3] = [10_000, 40_000, 160_000];
/// The ns clock's ticks per pose.
const POSE_STEP: Ticks = Ticks(1_000_000_000 / POSE_RATE_HZ as i64);

/// One headless view, its context and its frame's input.
struct Host {
    egui: egui::Context,
    view: XyView,
    theme: Theme,
}

impl Host {
    fn new(ctx: &ViewContext, layers: &[XyLayer]) -> Res<Self> {
        let mut view = XyView::new(ctx);
        let (current, ghosts) = layers.split_last().ok_or("no paths")?;
        view.set_path(Some(current.clone()));
        view.set_ghosts(ghosts.to_vec());
        let mut host = Self {
            egui: egui::Context::default(),
            view,
            theme: Theme::of(Mode::Light),
        };
        for _ in 0..4 {
            host.frame();
        }
        Ok(host)
    }

    /// One frame and its tessellation, its time, and what the paths cost.
    fn frame(&mut self) -> (Duration, XyCost) {
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), SIZE_PX)),
            ..egui::RawInput::default()
        };
        let start = Instant::now();
        let Self { egui, view, theme } = self;
        let out = egui.run_ui(input, |ui| {
            if theme::install_fonts(ui.ctx()) {
                view.show(ui, Rect::from_min_size(pos2(0.0, 0.0), SIZE_PX), theme, None);
            }
        });
        let shapes = egui.tessellate(out.shapes, out.pixels_per_point);
        std::hint::black_box(shapes);
        (start.elapsed(), self.view.cost())
    }

    /// [FRAMES] frames, `step` changing the view before each; one line of the report.
    fn case(&mut self, name: &str, mut step: impl FnMut(&mut XyView)) -> String {
        let mut frame_times = Vec::with_capacity(FRAMES);
        let mut path_times = Vec::with_capacity(FRAMES);
        let mut points = 0;
        for _ in 0..FRAMES {
            step(&mut self.view);
            let (took, cost) = self.frame();
            frame_times.push(took);
            path_times.push(cost.took);
            points = points.max(cost.points);
        }
        let (frame, p95, slowest) = spread(&mut frame_times);
        let (paths, _, _) = spread(&mut path_times);
        let within = if p95 <= FRAME { "within" } else { "OVER" };
        let [paths, frame, p95, slowest] = [paths, frame, p95, slowest].map(ms);
        format!("{name:<28} {points:>7} {paths:>9.2} {frame:>9.2} {p95:>9.2} {slowest:>9.2}  {within}")
    }
}

/// The median, the 95th percentile and the largest of `times`.
fn spread(times: &mut [Duration]) -> (Duration, Duration, Duration) {
    times.sort();
    let at = |q: usize| times.get(times.len() * q / 100).or(times.last()).copied().unwrap_or_default();
    (at(50), at(95), times.last().copied().unwrap_or_default())
}

/// `n` poses of figure-eight `variant` from tick 0, a millisecond apart.
fn eight(variant: u32, n: usize) -> Res<XyPath> {
    let mut b = XyPath::new(true);
    for k in 0..n {
        let p = figure_eight(variant, k as u64);
        b.push(Tick(i64::try_from(k)? * POSE_STEP.0), p.x_m, p.y_m, Some(p.heading_rad))?;
    }
    Ok(b)
}

/// The cases over `layers`, a line each.
fn cases(layers: &[XyLayer], lines: &mut Vec<String>) -> Res<()> {
    let clock = eventfull_samples::ns_clock()?;
    let ctx = ViewContext::new(clock.key());
    let span = TickSpan::new(Tick(4_000_000_000), Tick(6_000_000_000)).ok_or("an empty span")?;
    ctx.update(|s| {
        s.cursor = Some(Tick(1_500_000_000));
        s.selection = Selection::range_only(span);
    })?;
    let samples = layers.first().map_or(0, |l| l.path.len());
    let mut host = Host::new(&ctx, layers)?;
    let fitted = host.view.transform().ok_or("not shown")?;
    lines.push(host.case(&format!("{samples} x {} fitted", layers.len()), |_| {}));
    let mut dx = 0.0;
    lines.push(host.case("  panning 1 pt a frame", |v| {
        dx += 1.0;
        v.set_transform(fitted.panned_px([dx, 0.0]));
    }));
    let lobe = fitted.to_screen([1.1, 0.25]);
    for zoom in [20.0, 1000.0] {
        let t = fitted.zoomed_about(lobe, zoom);
        lines.push(host.case(&format!("  zoomed {zoom} x on a lobe"), |v| v.set_transform(t)));
    }
    Ok(())
}

/// A run of the pose written into `store` while a view shows it, read on each frame; a line per length of
/// [LIVE_SIZES].
fn live(store: &Store, lines: &mut Vec<String>) -> Res<()> {
    let clock = eventfull_samples::ns_clock()?;
    let mut run = PoseRun::begin(store, RUNS)?;
    let [x, y, heading] = run.tracks.map(XyChannel::of);
    let tracks = XyTracks { x, y, heading: Some(heading) };
    let mut held = store.read_run(run.id())?;
    let mut read = XyRead::new(tracks, clock.key());
    let ctx = ViewContext::new(clock.key());
    let mut host = Host::new(&ctx, &[XyLayer { name: "live".to_owned(), path: Arc::new(XyPath::new(true)) }])?;
    let per_frame = (POSE_RATE_HZ / 60) as usize;
    lines.push(format!(
        "{:<12} {:>9} {:>9} {:>9} {:>9} {:>9} {:>13}",
        "live poses", "read ms", "samples", "frame ms", "traced", "points", "read_path ms"
    ));
    let mut written = 0;
    for size in LIVE_SIZES {
        written = written.max(size);
        run.push(written)?;
        run.seal()?;
        if let Some(e) = store.refresh_held(&mut held).failed {
            return Err(e.into());
        }
        read.read_on(XyRuns::of(&held), host.view.path_mut().ok_or("no path")?)?;
        host.view.fit();
        host.frame();
        let (mut reads, mut frames, mut samples, mut traced, mut points) = (Vec::new(), Vec::new(), 0, 0, 0);
        for _ in 0..FRAMES {
            written += per_frame;
            run.push(written)?;
            let start = Instant::now();
            if let Some(e) = store.refresh_held(&mut held).failed {
                return Err(e.into());
            }
            samples += read.read_on(XyRuns::of(&held), host.view.path_mut().ok_or("no path")?)?.samples;
            reads.push(start.elapsed());
            let (took, cost) = host.frame();
            frames.push(took);
            traced += cost.traced_on;
            points = points.max(cost.points);
        }
        let start = Instant::now();
        let whole = read_path(store, run.id(), &tracks, clock.key())?;
        let whole_ms = ms(start.elapsed());
        let ((read_ms, _, _), (frame_ms, _, _)) = (spread(&mut reads), spread(&mut frames));
        let [read_ms, frame_ms] = [read_ms, frame_ms].map(ms);
        lines.push(format!(
            "{:<12} {read_ms:>9.3} {:>9} {frame_ms:>9.2} {:>9} {points:>9} {whole_ms:>13.2}",
            whole.len(),
            samples / FRAMES,
            traced / FRAMES
        ));
    }
    run.close()?;
    Ok(())
}

/// Runs the read and the frame cases, the store written in a folder of the temporary folder (`TMPDIR`).
pub(crate) fn run() -> Res<()> {
    let samples = RUN_SPAN.as_secs() as usize * POSE_RATE_HZ as usize;
    let start = Instant::now();
    let pose = PoseStore::new(RUNS, samples)?;
    let write_s = start.elapsed().as_secs_f64();
    let clock = eventfull_samples::ns_clock()?;
    let [x, y, heading] = pose.tracks.map(XyChannel::of);
    let tracks = XyTracks { x, y, heading: Some(heading) };
    let mut layers = Vec::new();
    let mut read_ms = Vec::new();
    for run in &pose.runs {
        let start = Instant::now();
        let path = read_path(&pose.store, *run, &tracks, clock.key())?;
        read_ms.push(start.elapsed().as_secs_f64() * 1e3);
        layers.push(XyLayer { name: format!("{run:?}"), path: Arc::new(path) });
    }
    println!(
        "== xy view: {RUNS} runs of {} min at {POSE_RATE_HZ} Hz written in {write_s:.2} s",
        RUN_SPAN.as_secs() / 60
    );
    println!("read_path per run: {} ms", read_ms.iter().map(|m| format!("{m:.1}")).collect::<Vec<_>>().join(", "));
    let mut lines = vec![format!(
        "{:<28} {:>7} {:>9} {:>9} {:>9} {:>9}",
        "case", "points", "paths ms", "frame ms", "p95 ms", "slowest"
    )];
    cases(&layers, &mut lines)?;
    let hour = MEMORY_SPAN.as_secs() as usize * POSE_RATE_HZ as usize;
    let long: Vec<XyLayer> = (0..RUNS)
        .map(|v| Ok(XyLayer { name: format!("variant {v}"), path: Arc::new(eight(v, hour)?) }))
        .collect::<Res<_>>()?;
    cases(&long, &mut lines)?;
    live(&pose.store, &mut lines)?;
    for l in lines {
        println!("{l}");
    }
    Ok(())
}
