//! The timeline widget over a store (TL-92), timed against E7's targets: a 10 M event track and a 10 h series pan at
//! full frame rate, and 100 visible tracks at full zoom-out within one frame after the first build.
//!
//! Each case writes a store in a folder of the scratch folder (`eventfull_samples::store::LargeStore`), deleted after,
//! and drives `eventfull_timeline::widget::Timeline` headless: an egui context run frame by frame, its shapes
//! tessellated, the lane bodies' GPU instances built on the CPU (`eventfull_gpu::Instances`) as `GpuLanes` builds them
//! before its upload. A frame lays its list out and draws it: the bench times the frame with its tessellation, and
//! the layout within it (`Timeline::list_time`). A 60 Hz frame is 16.7 ms; a case is within it when the frame's 95th
//! percentile is. The first build counts the frames and the time until a frame keeps its list, every lane's bins built
//! under the list budget (TL-94), and its slowest frame. Allocations: a frame that pans against one that does not.
//!
//! The busy track's frames are typed and decoded with time down as packet rows (E14): its layout is held against
//! [PACKET_COLUMN_MS], the budget of a 1000 point column.

use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

use egui::{Rect, Vec2, pos2, vec2};
use eventfull_samples::store::LargeStore;
use eventfull_store::Store;
use eventfull_time::TickSpan;
use eventfull_timeline::surface::{Surface, SurfaceProvider};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{Frame, Timeline};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, Orientation, ViewState, Viewport, Window};

use crate::allocs;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// A frame of the widget as the self-trace records it, and its tessellation within it.
static FRAME_SPAN: eventfull_trace::Kind = eventfull_trace::Kind::new("frame", &[]);
static TESSELLATE_SPAN: eventfull_trace::Kind = eventfull_trace::Kind::new("frame.tessellate", &[]);

/// Events in the busy track unless the command line asks for another count.
const EVENTS_DEFAULT: usize = 10_000_000;
/// Hours of the phase series unless the command line asks for another length.
const HOURS_DEFAULT: f64 = 10.0;
/// Tracks of the many-tracks case, and the events of each.
const MANY_TRACKS: usize = 100;
const MANY_EVENTS: usize = 100_000;
/// A 60 Hz frame, in milliseconds.
const FRAME_MS: f64 = 1000.0 / 60.0;
/// Frames of a pan case.
const PAN_FRAMES: usize = 120;
/// Points a pan frame moves the view.
const PAN_PX: f64 = 12.0;
/// The window's width, in points; its height fits the case's lanes.
const WIDTH_PX: f32 = 2000.0;
/// The packet case's window, in points: a time column of about 1000 points below the ruler.
const PACKET_SIZE_PX: Vec2 = vec2(800.0, 1100.0);
/// The layout's budget for a packet column of 1000 points, in milliseconds (E14).
const PACKET_COLUMN_MS: f64 = 2.0;
/// Frames the first build may take before the bench gives up.
const FIRST_FRAMES_MAX: usize = 10_000;

/// The lane bodies' GPU instances built on the CPU, as `GpuLanes` builds them before the upload.
#[derive(Default)]
struct CpuLanes {
    instances: eventfull_gpu::Instances,
    shapes: usize,
}

impl SurfaceProvider for CpuLanes {
    fn begin(&mut self) {
        self.shapes = 0;
    }
    fn surface(&mut self, theme: &Theme, surface: &Surface<'_>) {
        self.shapes += self.instances.fill(theme, surface, 1.0);
    }
    fn finish(&mut self) -> Option<egui::Shape> {
        None
    }
    fn moved(&mut self, _offset: egui::Vec2) -> Option<egui::Shape> {
        None
    }
}

/// A headless host of one timeline.
struct Host {
    ctx: egui::Context,
    timeline: Timeline,
    view: ViewState,
    layout: LayoutOwned,
    lanes: CpuLanes,
    theme: Theme,
    size: Vec2,
    run: TickSpan,
    /// Points along time: what a pan moves the view against.
    along_px: f64,
}

/// A first build: its time, the frames that laid a list out, those with bins pending, and the slowest frame with
/// its layout and, of that, the lanes' bins built on the pool's threads.
#[derive(Default)]
struct FirstBuild {
    ms: f64,
    frames: usize,
    pending: usize,
    slowest_ms: f64,
    layout_ms: f64,
    bins_ms: f64,
}

impl std::fmt::Display for FirstBuild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let verdict = if self.slowest_ms <= FRAME_MS { "within" } else { "OVER" };
        write!(
            f,
            "{:.1} ms over {} frames, {} with bins pending, the slowest {:.2} ms (layout {:.2}, of it bins {:.2}), {verdict} {FRAME_MS:.1} ms",
            self.ms, self.frames, self.pending, self.slowest_ms, self.layout_ms, self.bins_ms
        )
    }
}

impl Host {
    /// A timeline over `store` in a window of `size` points, its view on `span`.
    fn new(store: &Arc<Store>, span: TickSpan, size: Vec2) -> Res<Self> {
        let ctx = egui::Context::default();
        // fonts bound before the layout measures its first label
        crate::painting::bind_fonts(&ctx, |_| {}, |_| ())?;
        let clock = eventfull_samples::ns_clock()?;
        let view = ViewState::new(clock.clone(), Window::of_ticks(&clock, span)?)?;
        let timeline = Timeline::new(Arc::clone(store), &ctx, &view);
        Ok(Self {
            ctx,
            timeline,
            view,
            layout: LayoutOwned::new("bench"),
            lanes: CpuLanes::default(),
            theme: Theme::of(Mode::Light),
            size,
            run: span,
            along_px: f64::from(size.x),
        })
    }

    fn input(&self) -> egui::RawInput {
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), self.size)),
            ..egui::RawInput::default()
        }
    }

    /// One frame, its layout in it, and its tessellation; its time in milliseconds.
    fn frame(&mut self) -> Res<f64> {
        let input = self.input();
        let start = Instant::now();
        crate::trace::FRAMES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let _frame = eventfull_trace::span(&FRAME_SPAN);
        let Self { ctx, timeline, view, layout, lanes, theme, size, run, .. } = self;
        let mut failed = None;
        let out = ctx.run_ui(input, |ui| {
            let frame = Frame {
                title: "bench",
                clock_name: "host · 1 ns",
                markers: &[],
                run: Some(*run),
                narrow_ruler: NarrowRuler::AsSet,
            };
            let rect = Rect::from_min_size(pos2(0.0, 0.0), *size);
            if let Err(e) = timeline.show(ui, rect, theme, view, layout, &frame, Some(&mut *lanes)) {
                failed = Some(e);
            }
        });
        let tessellate = eventfull_trace::span(&TESSELLATE_SPAN);
        let shapes = ctx.tessellate(out.shapes, out.pixels_per_point);
        drop(tessellate);
        std::hint::black_box(shapes);
        if let Some(e) = failed {
            return Err(e.into());
        }
        Ok(start.elapsed().as_secs_f64() * 1e3)
    }

    /// The last frame's layout, in milliseconds: part of that frame's time.
    fn layout(&self) -> f64 {
        self.timeline.list_time().as_secs_f64() * 1e3
    }

    /// From the timeline's start until a frame keeps its list, every lane's bins built.
    fn first_build(&mut self) -> Res<FirstBuild> {
        let start = Instant::now();
        let mut built = FirstBuild::default();
        while built.frames < FIRST_FRAMES_MAX {
            let ms = self.frame()?;
            if self.timeline.settled() {
                built.ms = start.elapsed().as_secs_f64() * 1e3;
                return Ok(built);
            }
            built.frames += 1;
            if ms > built.slowest_ms {
                built.slowest_ms = ms;
                built.layout_ms = self.layout();
                built.bins_ms = self.timeline.bins_time().as_secs_f64() * 1e3;
            }
            built.pending += usize::from(self.timeline.bins_pending());
        }
        Err("the first build did not end".into())
    }

    /// The view's window as `span_s` seconds from `from_s` past the run's start.
    fn zoom(&mut self, from_s: f64, span_s: f64) -> Res<()> {
        let clock = self.view.clock().clone();
        let w = Window::of_ticks(&clock, self.run)?;
        let w = Window::new(w.anchor(), w.start_s() + from_s, span_s)?;
        self.view = ViewState::new(clock, w)?;
        Ok(())
    }

    /// [PAN_FRAMES] frames each panning by [PAN_PX]: each frame's time, and its layout's within it.
    fn pan(&mut self) -> Res<(Vec<f64>, Vec<f64>)> {
        let vp = Viewport::new(self.along_px).ok_or("an empty viewport")?;
        let (mut ui, mut layout) = (Vec::with_capacity(PAN_FRAMES), Vec::with_capacity(PAN_FRAMES));
        for k in 0..PAN_FRAMES {
            // back and forth over the same stretch: a warm pan, its bins kept
            let by = if (k / 30) % 2 == 0 { PAN_PX } else { -PAN_PX };
            self.view.pan_px(by, vp)?;
            ui.push(self.frame()?);
            layout.push(self.layout());
        }
        Ok((ui, layout))
    }
}

/// What the first track's lane holds: its marks or columns and points, or why it is not laid out.
fn lane_text(host: &Host, track: eventfull_core::TrackId) -> String {
    use eventfull_timeline::surface::Body;
    match (host.timeline.body(track), host.timeline.lane_error(track)) {
        (Some(Body::Events(l)), _) => format!("{} marks, {} labels", l.marks.len(), l.labels.len()),
        (Some(Body::Series(l)), _) => format!("{} columns, {} points", l.columns.len(), l.points.len()),
        (Some(Body::Packets(l)), _) => format!("{} rows, {} groups", l.rows.len(), l.groups.len()),
        (Some(Body::Icons(l)), _) => format!("{} icons", l.icons.len()),
        (Some(Body::Pictures(l)), _) => format!("{} tiles", l.tiles.len()),
        (None, Some(e)) => format!("not laid out: {e}"),
        (None, None) => "not on screen".to_owned(),
    }
}

/// The 50th and 95th percentile and the slowest of `ms`.
fn spread(mut ms: Vec<f64>) -> (f64, f64, f64) {
    ms.sort_by(f64::total_cmp);
    let at = |q: f64| ms.get(((ms.len() as f64 - 1.0) * q).round() as usize).copied().unwrap_or_default();
    (at(0.5), at(0.95), ms.last().copied().unwrap_or_default())
}

/// A pan case's line: the frame's percentiles and its layout's, and whether the frame is within a 60 Hz one.
fn pan_line(name: &str, times: (Vec<f64>, Vec<f64>)) -> bool {
    pan_line_within(name, times, FRAME_MS)
}

/// A pan case's line: whether the frame's 95th percentile is within a 60 Hz frame and its layout's within `layout_ms`.
fn pan_line_within(name: &str, (frame, layout): (Vec<f64>, Vec<f64>), layout_ms: f64) -> bool {
    let (f50, f95, fmax) = spread(frame);
    let (l50, l95, lmax) = spread(layout);
    let within = f95 <= FRAME_MS && l95 <= layout_ms;
    let verdict = if within { "within" } else { "OVER" };
    println!(
        "{name}: frame {f50:.2}/{f95:.2}/{fmax:.2} ms, of it layout {l50:.2}/{l95:.2}/{lmax:.2} ms (p50/p95/max), {verdict} {FRAME_MS:.1}/{layout_ms:.1} ms"
    );
    within
}

/// The busy track with time down, its frames decoded as packet rows in a column of about 1000 points: the first
/// build, a pan at full zoom-out, in a 10 s window and in a 5 ms one (rows apart), the layout held to [PACKET_COLUMN_MS].
fn packets(s: &LargeStore, span_s: f64) -> Res<bool> {
    let track = *s.tracks.first().ok_or("no track")?;
    let mut host = Host::new(&s.store, s.span, PACKET_SIZE_PX)?;
    host.layout.arrangement.orientation = Orientation::Vertical;
    host.timeline.set_decoders(Arc::new(eventfull_sample_decoders::decoders()));
    let built = host.first_build()?;
    let column = host.timeline.lane_rect(track).ok_or("the packet column is not on screen")?;
    host.along_px = f64::from(column.height());
    println!(
        "first build, time down, full zoom-out: {built}; a {:.0} x {:.0} pt column, {}",
        column.width(),
        column.height(),
        lane_text(&host, track)
    );
    let mut within = pan_line_within("pan, time down, full zoom-out", host.pan()?, PACKET_COLUMN_MS);
    let (p, q) = allocations(&mut host, 20)?;
    println!("  a frame: panning {p}, still {q}");
    for (name, window_s) in [("10 s", 10.0), ("5 ms", 0.005)] {
        host.zoom(span_s / 2.0, window_s)?;
        host.first_build()?;
        println!("{name} window: {}", lane_text(&host, track));
        within &= pan_line_within(&format!("pan, time down, {name} window"), host.pan()?, PACKET_COLUMN_MS);
    }
    Ok(within)
}

/// Allocations a frame: `frames` pan frames against as many that do not pan.
fn allocations(host: &mut Host, frames: usize) -> Res<(allocs::Allocs, allocs::Allocs)> {
    let vp = Viewport::new(host.along_px).ok_or("an empty viewport")?;
    // one pan each way first: what a pan needs is sized
    for by in [PAN_PX, -PAN_PX] {
        host.view.pan_px(by, vp)?;
        host.frame()?;
    }
    let mut failed: Option<Box<dyn std::error::Error>> = None;
    let mut panning = Vec::with_capacity(frames);
    let mut still = Vec::with_capacity(frames);
    for k in 0..frames {
        let by = if k % 2 == 0 { PAN_PX } else { -PAN_PX };
        panning.push(allocs::count(|| {
            let r = host.view.pan_px(by, vp).map_err(Into::into).and_then(|()| host.frame());
            if let Err(e) = r {
                failed = Some(e);
            }
        }));
        still.push(allocs::count(|| {
            if let Err(e) = host.frame() {
                failed = Some(e);
            }
        }));
    }
    if let Some(e) = failed {
        return Err(e);
    }
    Ok((allocs::median(panning), allocs::median(still)))
}

/// Writes each case's store in `scratch` and times the widget over it; a line per measure. `events` and `hours` set
/// the sizes of the first two cases; `CASE=events|series|many` runs one case only.
pub fn run(scratch: &Path, events: Option<usize>, hours: Option<f64>) -> Res<()> {
    let (events, hours) = (events.unwrap_or(EVENTS_DEFAULT), hours.unwrap_or(HOURS_DEFAULT));
    let mut all_within = true;
    let case = std::env::var("CASE").ok();
    let wanted = |name: &str| case.as_deref().is_none_or(|c| c == name);

    for name in ["events", "series", "many"] {
        if wanted(name) {
            all_within &= case_sized(scratch, name, events, hours)?;
        }
    }
    if !all_within {
        println!("a case is over its frame");
    }
    Ok(())
}

/// The case `name` (`events`, `series` or `many`) at its default sizes; whether it is within its frame.
pub(crate) fn case(scratch: &Path, name: &str) -> Res<bool> {
    case_sized(scratch, name, EVENTS_DEFAULT, HOURS_DEFAULT)
}

fn case_sized(scratch: &Path, name: &str, events: usize, hours: f64) -> Res<bool> {
    match name {
        "events" => events_case(scratch, events),
        "series" => series_case(scratch, hours),
        "many" => many_case(scratch),
        _ => Err(format!("case {name}: events, series or many").into()),
    }
}

/// One events track of `events` events: its first build, pans at full zoom-out and over 10 s, allocations.
fn events_case(scratch: &Path, events: usize) -> Res<bool> {
    let mut all_within = true;
    let t = Instant::now();
    let s = LargeStore::events(scratch, 1, events, 1)?;
    let span_s = (s.span.end().0 - s.span.start().0) as f64 / 1e9;
    println!(
        "== widget over one events track of {events} events ({span_s:.0} s, written in {:.1} s)",
        t.elapsed().as_secs_f64()
    );
    let mut host = Host::new(&s.store, s.span, vec2(WIDTH_PX, 600.0))?;
    let built = host.first_build()?;
    println!("first build, full zoom-out: {built}; {}", lane_text(&host, s.tracks[0]));
    all_within &= pan_line("pan, full zoom-out", host.pan()?);
    let (p, q) = allocations(&mut host, 20)?;
    println!("  a frame: panning {p}, still {q}");
    host.zoom(span_s / 2.0, 10.0)?;
    host.first_build()?;
    all_within &= pan_line("pan, 10 s window", host.pan()?);
    drop(host);
    all_within &= packets(&s, span_s)?;
    Ok(all_within)
}

/// A phase series of `hours`: its first list, pans at full zoom-out and over 1 min, allocations.
fn series_case(scratch: &Path, hours: f64) -> Res<bool> {
    let mut all_within = true;
    let t = Instant::now();
    let s = LargeStore::phase(scratch, hours, 2)?;
    println!(
        "== widget over a {hours} h phase series, 3 i16 channels at 48 kHz (written in {:.1} s)",
        t.elapsed().as_secs_f64()
    );
    let mut host = Host::new(&s.store, s.span, vec2(WIDTH_PX, 600.0))?;
    let built = host.first_build()?;
    println!("first build, full zoom-out: {built}; {}", lane_text(&host, s.tracks[0]));
    all_within &= pan_line("pan, full zoom-out", host.pan()?);
    let (p, q) = allocations(&mut host, 20)?;
    println!("  a frame: panning {p}, still {q}");
    host.zoom(hours * 1800.0, 60.0)?;
    host.first_build()?;
    all_within &= pan_line("pan, 1 min window", host.pan()?);
    Ok(all_within)
}

/// [MANY_TRACKS] events tracks, all visible: the first build, still frames, a pan, allocations.
fn many_case(scratch: &Path) -> Res<bool> {
    let mut all_within = true;
    let t = Instant::now();
    let s = LargeStore::events(scratch, MANY_TRACKS, MANY_EVENTS, 3)?;
    println!(
        "== widget over {MANY_TRACKS} events tracks of {MANY_EVENTS} events, all visible (written in {:.1} s)",
        t.elapsed().as_secs_f64()
    );
    // every lane on screen: the chrome and 100 lanes of 32 points
    let mut host = Host::new(&s.store, s.span, vec2(WIDTH_PX, 300.0 + 32.0 * MANY_TRACKS as f32))?;
    let built = host.first_build()?;
    let shown = host.timeline.lanes().groups.iter().map(|g| g.entries.len()).sum::<usize>();
    println!("first build, full zoom-out: {built}; {shown} lanes");
    let mut still = Vec::new();
    for _ in 0..30 {
        still.push(host.frame()?);
    }
    let (s50, s95, smax) = spread(still);
    let verdict = if s95 <= FRAME_MS { "within" } else { "OVER" };
    all_within &= s95 <= FRAME_MS;
    println!(
        "still frame, full zoom-out: UI {s50:.2}/{s95:.2}/{smax:.2} ms, {verdict} {FRAME_MS:.1} ms; {} instances",
        host.lanes.shapes
    );
    all_within &= pan_line("pan, full zoom-out", host.pan()?);
    // what lanes laid out side by side could save: the layout less its slowest lane
    let lanes = host.timeline.lane_times();
    let sum_ms = lanes.iter().map(|(_, t)| t.as_secs_f64() * 1e3).sum::<f64>();
    let max_ms = lanes.iter().map(|(_, t)| t.as_secs_f64() * 1e3).fold(0.0, f64::max);
    println!(
        "  the last pan's layout {:.2} ms: {} lanes {sum_ms:.2} ms together, the slowest {max_ms:.3} ms",
        host.layout(),
        lanes.len()
    );
    let (p, q) = allocations(&mut host, 10)?;
    println!("  a frame: panning {p}, still {q}");
    Ok(all_within)
}
