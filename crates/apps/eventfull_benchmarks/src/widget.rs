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
//! [PACKET_COLUMN], the budget of a 1000 point column.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::{Rect, Vec2, pos2, vec2};
use eventfull_samples::singles::{SINGLES_PERIOD, Singles};
use eventfull_samples::store::{LIVE_FRAME, LargeStore, SampleStore};
use eventfull_store::{BankOptions, CloseAs, RunOptions, Store, StoreOptions};
use eventfull_time::{FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::{Body, Surface, SurfaceProvider};
use eventfull_timeline::theme::{Mode, Theme};
use eventfull_timeline::widget::{Frame, Timeline, TimelineOptions};
use eventfull_view::arrange::NarrowRuler;
use eventfull_view::{LayoutOwned, Orientation, ViewState, Viewport, Window};
use ww_tape::levels::Planes;

use crate::allocs;
use crate::bank::bank_def;
use crate::series_ingest::record;
use crate::timing::ms;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Events in the busy track unless the command line asks for another count.
const EVENTS_DEFAULT: usize = 10_000_000;
/// The phase series' length unless the command line asks for another: 10 hours.
const SERIES_SPAN_DEFAULT: FloatSecs = FloatSecs::of(10.0 * 3600.0);
/// Tracks of the many-tracks case, and the events of each.
const MANY_TRACKS: usize = 100;
const MANY_EVENTS: usize = 100_000;
/// A 60 Hz frame.
const FRAME: Duration = Duration::from_secs(1).checked_div(60).expect("60 is not 0");
/// Frames of a pan case.
const PAN_FRAMES: usize = 120;
/// Points a pan frame moves the view.
const PAN_PX: f64 = 12.0;
/// The window's width, in points; its height fits the case's lanes.
const WIDTH_PX: f32 = 2000.0;
/// The packet case's window, in points: a time column of about 1000 points below the ruler.
const PACKET_SIZE_PX: Vec2 = vec2(800.0, 1100.0);
/// The layout's budget for a packet column of 1000 points (E14).
const PACKET_COLUMN: Duration = Duration::from_millis(2);
/// Items the live case's track holds before its first frame timed: what a 60 frames a second import has in 20 minutes.
const LIVE_ITEMS: usize = 72_000;
/// Items written before each frame of the live case: an import at about 60 times the video's speed.
const LIVE_ITEMS_A_FRAME: usize = 60;
/// Frames of each part of the live case.
const LIVE_FRAMES: usize = 300;
/// Events tracks of the case of many being written, the items each holds before its first frame, and those it gets before
/// each frame while it grows.
const LIVE_TRACKS: usize = 60;
const LIVE_TRACK_ITEMS: usize = 5000;
const LIVE_TRACK_ITEMS_A_FRAME: usize = 4;
/// Where the live case's pointer rests along the lane, of its width.
const LIVE_POINTER: f32 = 0.4;
/// How far the live case's moving pointer goes a frame, in points.
const LIVE_POINTER_STEP_PX: f32 = 1.0;
/// After how many steps the moving pointer starts again: it stays over one group.
const LIVE_POINTER_STEPS: usize = 16;
/// The live case's host learns the run's end every so many frames, as a player that reads its file again does.
const LIVE_END_EVERY: usize = 20;
/// Series of the case of many plain ones, all under one parent.
const SINGLES: u32 = 5000;
/// Samples each of them holds before its first frame, and those it gets before each frame while it grows.
const SINGLES_SAMPLES: usize = 2000;
const SINGLES_A_FRAME: usize = 16;
/// The window's height that shows about 60 of their lanes, in points.
const SINGLES_HEIGHT_PX: f32 = 4500.0;
/// Timelines opened anew over them, for the first frame's spread.
const SINGLES_OPENED: usize = 9;
/// Signals of the signals case, their changes in all, and the nanoseconds between two changes of one.
const SIGNALS: usize = 256;
const SIGNAL_CHANGES: i64 = 10_000_000;
/// From a change to the next one of a signal.
const SIGNAL_STEP: Tick = Tick(100_000);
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
pub(crate) struct Host {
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
    /// Where the pointer rests; None keeps it out of the window.
    pointer: Option<egui::Pos2>,
    /// Frames drawn, each a 60 Hz frame of egui's time.
    drawn: u32,
}

/// A first build: its time, the frames that laid a list out, those with bins pending, and the slowest frame with
/// its layout and, of that, the lanes' bins built on the pool's threads.
#[derive(Default)]
struct FirstBuild {
    took: Duration,
    frames: usize,
    pending: usize,
    slowest: Duration,
    layout: Duration,
    bins: Duration,
}

impl std::fmt::Display for FirstBuild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let verdict = if self.slowest <= FRAME { "within" } else { "OVER" };
        write!(
            f,
            "{:.1} ms over {} frames, {} with bins pending, the slowest {:.2} ms (layout {:.2}, of it bins {:.2}), {verdict} {:.1} ms",
            ms(self.took),
            self.frames,
            self.pending,
            ms(self.slowest),
            ms(self.layout),
            ms(self.bins),
            ms(FRAME)
        )
    }
}

impl Host {
    /// A timeline over `store` in a window of `size` points, its view on `span`.
    pub(crate) fn new(store: &Arc<Store>, span: TickSpan, size: Vec2) -> Res<Self> {
        Self::with_options((store, TimelineOptions::default()), span, size)
    }

    /// [Self::new], the timeline run with `options`.
    pub(crate) fn with_options((store, options): (&Arc<Store>, TimelineOptions), span: TickSpan, size: Vec2) -> Res<Self> {
        let ctx = egui::Context::default();
        // fonts bound before the layout measures its first label
        crate::painting::bind_fonts(&ctx, |_| {}, |_| ())?;
        let clock = eventfull_samples::ns_clock()?;
        let view = ViewState::new(clock.clone(), Window::of_ticks(&clock, span)?)?;
        let timeline = Timeline::with_options(Arc::clone(store), &ctx, &view, options);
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
            pointer: None,
            drawn: 0,
        })
    }

    fn input(&mut self) -> egui::RawInput {
        self.drawn += 1;
        egui::RawInput {
            screen_rect: Some(Rect::from_min_size(pos2(0.0, 0.0), self.size)),
            time: Some((FRAME * self.drawn).as_secs_f64()),
            events: vec![self.pointer.map_or(egui::Event::PointerGone, egui::Event::PointerMoved)],
            ..egui::RawInput::default()
        }
    }

    /// One frame, its layout in it, and its tessellation; its time.
    pub(crate) fn frame(&mut self) -> Res<Duration> {
        let input = self.input();
        let start = Instant::now();
        let Self { ctx, timeline, view, layout, lanes, theme, size, run, .. } = self;
        let mut failed = None;
        let mut out = ctx.run_ui(input, |ui| {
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
        // nothing is uploaded here: textures left unapplied would panic
        out.textures_delta.clear();
        let shapes = ctx.tessellate(out.shapes, out.pixels_per_point);
        std::hint::black_box(shapes);
        if let Some(e) = failed {
            return Err(e.into());
        }
        Ok(start.elapsed())
    }

    /// The timeline it hosts.
    pub(crate) fn timeline(&self) -> &Timeline {
        &self.timeline
    }

    /// The glyphs and traces the last frame's lane bodies drew.
    pub(crate) fn shapes(&self) -> usize {
        self.lanes.shapes
    }

    /// The last frame's layout: part of that frame's time.
    fn layout(&self) -> Duration {
        self.timeline.list_time()
    }

    /// From the timeline's start until a frame keeps its list, every lane's bins built.
    fn first_build(&mut self) -> Res<FirstBuild> {
        let start = Instant::now();
        let mut built = FirstBuild::default();
        while built.frames < FIRST_FRAMES_MAX {
            let took = self.frame()?;
            if self.timeline.settled() {
                built.took = start.elapsed();
                return Ok(built);
            }
            built.frames += 1;
            if took > built.slowest {
                built.slowest = took;
                built.layout = self.layout();
                built.bins = self.timeline.bins_time();
            }
            built.pending += usize::from(self.timeline.bins_pending());
        }
        Err("the first build did not end".into())
    }

    /// The view's window as `span` from `from` past the run's start.
    pub(crate) fn zoom(&mut self, from: FloatSecs, span: FloatSecs) -> Res<()> {
        let clock = self.view.clock().clone();
        let w = Window::of_ticks(&clock, self.run)?;
        let w = Window::new(w.anchor(), w.start() + from, span)?;
        self.view = ViewState::new(clock, w)?;
        Ok(())
    }

    /// [PAN_FRAMES] frames each panning by [PAN_PX]: each frame's time, and its layout's within it.
    fn pan(&mut self) -> Res<(Vec<Duration>, Vec<Duration>)> {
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
    match (host.timeline.body(track), host.timeline.lane_error(track)) {
        (Some(Body::Events(l)), _) => format!("{} marks, {} labels", l.marks.len(), l.labels.len()),
        (Some(Body::Series(l)), _) => format!("{} columns, {} points", l.columns.len(), l.points.len()),
        (Some(Body::Packets(l)), _) => format!("{} rows, {} groups", l.rows.len(), l.groups.len()),
        (Some(Body::Icons(l)), _) => format!("{} icons", l.icons.len()),
        (Some(Body::Pictures(l)), _) => format!("{} tiles", l.tiles.len()),
        (Some(Body::Logic(l)), _) => format!("{} pieces, {} marks", l.pieces().len(), l.marks().len()),
        (Some(Body::Heatmap(l)), _) => format!("{} columns, {} rows", l.columns, l.rows),
        (None, Some(e)) => format!("not laid out: {e}"),
        (None, None) => "not on screen".to_owned(),
    }
}

/// The 50th and 95th percentile and the slowest of `times`.
fn spread(mut times: Vec<Duration>) -> (Duration, Duration, Duration) {
    times.sort();
    let at = |q: f64| times.get(((times.len() as f64 - 1.0) * q).round() as usize).copied().unwrap_or_default();
    (at(0.5), at(0.95), times.last().copied().unwrap_or_default())
}

/// A pan case's line: the frame's percentiles and its layout's, and whether the frame is within a 60 Hz one.
fn pan_line(name: &str, times: (Vec<Duration>, Vec<Duration>)) -> bool {
    pan_line_within(name, times, FRAME)
}

/// A pan case's line: whether the frame's 95th percentile is within a 60 Hz frame and its layout's within
/// `layout_max`.
fn pan_line_within(name: &str, (frame, layout): (Vec<Duration>, Vec<Duration>), layout_max: Duration) -> bool {
    let (f50, f95, fmax) = spread(frame);
    let (l50, l95, lmax) = spread(layout);
    let within = f95 <= FRAME && l95 <= layout_max;
    let verdict = if within { "within" } else { "OVER" };
    let [f50, f95, fmax, l50, l95, lmax, frame_max, layout_max] = [f50, f95, fmax, l50, l95, lmax, FRAME, layout_max].map(ms);
    println!(
        "{name}: frame {f50:.2}/{f95:.2}/{fmax:.2} ms, of it layout {l50:.2}/{l95:.2}/{lmax:.2} ms (p50/p95/max), {verdict} {frame_max:.1}/{layout_max:.1} ms"
    );
    within
}

/// The busy track with time down, its frames decoded as packet rows in a column of about 1000 points: the first
/// build, a pan at full zoom-out, in a 10 s window and in a 5 ms one (rows apart), the layout held to [PACKET_COLUMN].
fn packets(s: &LargeStore, span: FloatSecs) -> Res<bool> {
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
    let mut within = pan_line_within("pan, time down, full zoom-out", host.pan()?, PACKET_COLUMN);
    let (p, q) = allocations(&mut host, 20)?;
    println!("  a frame: panning {p}, still {q}");
    for (name, window_s) in [("10 s", 10.0), ("5 ms", 0.005)] {
        host.zoom(span / 2.0, FloatSecs::of(window_s))?;
        host.first_build()?;
        println!("{name} window: {}", lane_text(&host, track));
        within &= pan_line_within(&format!("pan, time down, {name} window"), host.pan()?, PACKET_COLUMN);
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

/// Writes each case's store in `scratch` and times the widget over it; a line per measure. `events` and
/// `series_span` set the sizes of the first two cases; `CASE=events|series|signals|many|live|singles` runs one case only.
pub fn run(scratch: &Path, events: Option<usize>, series_span: Option<FloatSecs>) -> Res<()> {
    let (events, series_span) = (events.unwrap_or(EVENTS_DEFAULT), series_span.unwrap_or(SERIES_SPAN_DEFAULT));
    let mut all_within = true;
    let case = std::env::var("CASE").ok();
    let wanted = |name: &str| case.as_deref().is_none_or(|c| c == name);

    if wanted("events") {
        all_within &= events_case(scratch, events)?;
    }
    if wanted("series") {
        all_within &= series_case(scratch, series_span)?;
    }
    if wanted("signals") {
        all_within &= signals_case(scratch)?;
    }
    if wanted("many") {
        all_within &= many_case(scratch)?;
    }
    if wanted("live") {
        all_within &= live_case(scratch)?;
    }
    if wanted("live-many") {
        all_within &= live_many_case(scratch)?;
    }
    if wanted("singles") {
        all_within &= singles_case(scratch)?;
    }
    if !all_within {
        println!("a case is over its frame");
    }
    Ok(())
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
    host.zoom(FloatSecs::of(span_s / 2.0), FloatSecs::of(10.0))?;
    host.first_build()?;
    all_within &= pan_line("pan, 10 s window", host.pan()?);
    drop(host);
    all_within &= packets(&s, FloatSecs::of(span_s))?;
    Ok(all_within)
}

/// A phase series of `span`: its first list, pans at full zoom-out and over 1 min, allocations.
fn series_case(scratch: &Path, span: FloatSecs) -> Res<bool> {
    let mut all_within = true;
    let t = Instant::now();
    let s = LargeStore::phase(scratch, span, 2)?;
    let hours = span.get() / 3600.0;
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
    host.zoom(span / 2.0, FloatSecs::of(60.0))?;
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
    let verdict = if s95 <= FRAME { "within" } else { "OVER" };
    all_within &= s95 <= FRAME;
    let [s50, s95, smax, frame_max] = [s50, s95, smax, FRAME].map(ms);
    println!(
        "still frame, full zoom-out: UI {s50:.2}/{s95:.2}/{smax:.2} ms, {verdict} {frame_max:.1} ms; {} instances",
        host.lanes.shapes
    );
    all_within &= pan_line("pan, full zoom-out", host.pan()?);
    // what lanes laid out side by side could save: the layout less its slowest lane
    let lanes = host.timeline.lane_times();
    let sum_ms = lanes.iter().map(|(_, t)| t.as_secs_f64() * 1e3).sum::<f64>();
    let max_ms = lanes.iter().map(|(_, t)| t.as_secs_f64() * 1e3).fold(0.0, f64::max);
    println!(
        "  the last pan's layout {:.2} ms: {} lanes {sum_ms:.2} ms together, the slowest {max_ms:.3} ms",
        ms(host.layout()),
        lanes.len()
    );
    let (p, q) = allocations(&mut host, 10)?;
    println!("  a frame: panning {p}, still {q}");
    Ok(all_within)
}

/// A bank of [SIGNALS] signals that change [SIGNAL_CHANGES] times in all, every lane on screen: the first build, pans at
/// full zoom-out and over 10 ms, and allocations, a frame and a lane, to hold against those of the series case's one lane.
fn signals_case(scratch: &Path) -> Res<bool> {
    let t = Instant::now();
    let dir = tempfile::tempdir_in(scratch)?;
    let store = Arc::new(Store::open(&dir.path().join("signals.evp"), StoreOptions::deterministic())?);
    // a wire each, and a bus of 8 every 16th
    let widths: Vec<u32> = (0..SIGNALS).map(|i| if i % 16 == 15 { 8 } else { 1 }).collect();
    let mut run = store.begin_run(&record(5), RunOptions::deterministic())?;
    let clock = run.add_clock(&eventfull_samples::ns_clock()?)?;
    let mut bank = run.add_bank_track(&bank_def(clock, &widths), Tick(0), BankOptions::default())?;
    let each = SIGNAL_CHANGES / i64::try_from(SIGNALS)?;
    const BATCH: i64 = 1_000;
    for from in (0..each).step_by(BATCH as usize) {
        let to = (from + BATCH).min(each);
        for signal in 0..SIGNALS as u32 {
            // each a little apart from the others
            let ticks: Vec<i64> = (from..to).map(|k| k * SIGNAL_STEP.0 + i64::from(signal)).collect();
            let is_bus = signal % 16 == 15;
            let values: Vec<u64> = (from..to).map(|k| if is_bus { k as u64 & 0xff } else { k as u64 & 1 }).collect();
            bank.push(signal, &ticks, Planes { value: &values, other: None, strength: None })?;
        }
        bank.advance(Tick(to * SIGNAL_STEP.0))?;
    }
    drop(bank);
    let id = run.id();
    run.close(CloseAs::Closed)?;
    store.set_current(id)?;
    let end = each * SIGNAL_STEP.0;
    println!(
        "== widget over a bank of {SIGNALS} signals, {SIGNAL_CHANGES} changes, all visible ({:.1} s, written in {:.1} s)",
        end as f64 / 1e9,
        t.elapsed().as_secs_f64()
    );
    let span = TickSpan::new(Tick(0), Tick(end)).ok_or("an empty run")?;
    let mut host = Host::new(&store, span, vec2(WIDTH_PX, 300.0 + 32.0 * SIGNALS as f32))?;
    let mut all_within = true;
    for (name, window_s) in [("full zoom-out", end as f64 / 1e9), ("10 ms window", 0.01)] {
        host.zoom(FloatSecs::of((end as f64 / 1e9 - window_s) / 2.0), FloatSecs::of(window_s))?;
        let built = host.first_build()?;
        let lanes = host.timeline.lanes().groups.iter().map(|g| g.entries.len()).sum::<usize>();
        println!("first build, {name}: {built}; {lanes} entries, {} instances", host.lanes.shapes);
        all_within &= pan_line(&format!("pan, {name}"), host.pan()?);
        let (p, q) = allocations(&mut host, 20)?;
        println!(
            "  a frame: panning {p}, still {q}; panning adds {:.2} a lane",
            p.count.saturating_sub(q.count) as f64 / SIGNALS as f64
        );
    }
    Ok(all_within)
}

/// What changed from one frame to the next of the live case's lane, in frames.
#[derive(Default)]
struct Jumps {
    /// The marks before the last one differ from the frame before's.
    marks: usize,
    /// The group under the pointer differs.
    hovered: usize,
    /// Bins were pending.
    pending: usize,
}

/// What a frame of the live case drew in its lane.
struct Drawn {
    /// Each mark's items.
    marks: Vec<Range<u64>>,
    /// The items of the group under the pointer.
    hovered: Option<Range<u64>>,
}

/// What the last frame of `host` drew in the lane of `track`.
fn drawn(host: &Host, track: eventfull_core::TrackId) -> Res<Drawn> {
    let Some(Body::Events(l)) = host.timeline.body(track) else {
        return Err("the live lane is not laid out".into());
    };
    Ok(Drawn {
        marks: l.marks.iter().map(|m| m.ordinals.clone()).collect(),
        hovered: host.timeline.hovered().map(|(_, o, _)| o),
    })
}

/// One events track of [LIVE_ITEMS] spans being written, [LIVE_ITEMS_A_FRAME] a frame, whole in the window: frames
/// with and without new items, the pointer out of the window, at rest on a group or moving over it, and how often a group that the new items
/// are not in changed.
fn live_case(scratch: &Path) -> Res<bool> {
    let s = SampleStore::new_in(scratch, 1)?;
    let mut live = s.live("live.frames")?;
    live.push_frames(LIVE_ITEMS)?;
    let span_of =
        |items: usize| -> Res<TickSpan> { Ok(TickSpan::new(Tick(0), Tick(LIVE_FRAME.0 * i64::try_from(items)?)).ok_or("an empty run")?) };
    let mut items = LIVE_ITEMS;
    let span = span_of(LIVE_ITEMS + 3 * LIVE_FRAMES * LIVE_ITEMS_A_FRAME)?;
    println!("== widget over a track being written, {LIVE_ITEMS} items, {LIVE_ITEMS_A_FRAME} added a frame");
    let mut host = Host::new(&s.store, span, vec2(WIDTH_PX, 900.0))?;
    let built = host.first_build()?;
    println!("first build: {built}; {}", lane_text(&host, live.track));
    let lane = host.timeline.lane_rect(live.track).ok_or("the live lane is not on screen")?;
    let over = pos2(lane.left() + lane.width() * LIVE_POINTER, lane.center().y);
    let mut within = true;
    for (name, pointer, step_px, grows) in [
        ("still, pointer out", None, 0.0, false),
        ("still, hovering", Some(over), 0.0, false),
        ("still, pointer moving", Some(over), LIVE_POINTER_STEP_PX, false),
        ("growing, pointer out", None, 0.0, true),
        ("growing, hovering", Some(over), 0.0, true),
        ("growing, pointer moving", Some(over), LIVE_POINTER_STEP_PX, true),
    ] {
        let (mut frame, mut layout) = (Vec::with_capacity(LIVE_FRAMES), Vec::with_capacity(LIVE_FRAMES));
        let mut jumps = Jumps::default();
        let mut before: Option<Drawn> = None;
        for k in 0..LIVE_FRAMES {
            // back and forth over a few points, within one group
            host.pointer = pointer.map(|p| p + vec2(step_px * (k % LIVE_POINTER_STEPS) as f32, 0.0));
            if grows {
                live.push_frames(LIVE_ITEMS_A_FRAME)?;
                items += LIVE_ITEMS_A_FRAME;
            }
            if k % LIVE_END_EVERY == 0 {
                host.run = span_of(items)?;
            }
            frame.push(host.frame()?);
            layout.push(host.layout());
            jumps.pending += usize::from(host.timeline.bins_pending());
            let drawn = drawn(&host, live.track)?;
            if let Some(b) = &before {
                let kept = b.marks.len().saturating_sub(1);
                jumps.marks += usize::from(b.marks.get(..kept) != drawn.marks.get(..kept));
                jumps.hovered += usize::from(b.hovered != drawn.hovered);
            }
            before = Some(drawn);
        }
        within &= pan_line(name, (frame, layout));
        let Drawn { marks, hovered } = before.ok_or("no frame")?;
        println!(
            "  {} marks, hovered {hovered:?}; of {LIVE_FRAMES} frames {} changed a mark before the last, {} the hovered group, {} had bins pending",
            marks.len(),
            jumps.marks,
            jumps.hovered,
            jumps.pending
        );
    }
    Ok(within)
}

/// [LIVE_TRACKS] events tracks being written, a run each, all visible: still frames, a pan, and frames while every track grows.
fn live_many_case(scratch: &Path) -> Res<bool> {
    let s = SampleStore::new_in(scratch, 1)?;
    let mut live = Vec::with_capacity(LIVE_TRACKS);
    for k in 0..LIVE_TRACKS {
        let mut track = s.live(&format!("live.frames.{k}"))?;
        track.push_frames(LIVE_TRACK_ITEMS)?;
        live.push(track);
    }
    let items = i64::try_from(LIVE_TRACK_ITEMS + LIVE_FRAMES * LIVE_TRACK_ITEMS_A_FRAME)?;
    let span = TickSpan::new(Tick(0), Tick(LIVE_FRAME.0 * items)).ok_or("an empty run")?;
    println!("== widget over {LIVE_TRACKS} events tracks being written, {LIVE_TRACK_ITEMS} items each");
    let mut host = Host::new(&s.store, span, vec2(WIDTH_PX, 500.0 + 32.0 * LIVE_TRACKS as f32))?;
    let built = host.first_build()?;
    println!("first build: {built}; {} lanes on screen", host.timeline.lane_times().len());
    let mut within = pan_line("pan", host.pan()?);
    for (name, grows) in [("still", false), ("growing", true)] {
        let (mut frame, mut layout) = (Vec::with_capacity(LIVE_FRAMES), Vec::with_capacity(LIVE_FRAMES));
        for _ in 0..LIVE_FRAMES {
            for track in live.iter_mut().filter(|_| grows) {
                track.push_frames(LIVE_TRACK_ITEMS_A_FRAME)?;
            }
            frame.push(host.frame()?);
            layout.push(host.layout());
        }
        within &= pan_line(name, (frame, layout));
    }
    let (p, q) = allocations(&mut host, 20)?;
    println!("  a frame: panning {p}, still {q}");
    Ok(within)
}

/// [SINGLES] series of one channel under one parent in a run being written, about 60 of them on screen: the first frame of a
/// timeline, still frames, a pan, and frames while every series grows.
fn singles_case(scratch: &Path) -> Res<bool> {
    let mut s = Singles::new(scratch, SINGLES)?;
    s.push(SINGLES_SAMPLES)?;
    let span_of = |samples: usize| -> Res<TickSpan> {
        Ok(TickSpan::new(Tick(0), Tick(SINGLES_PERIOD.0 * i64::try_from(samples)?)).ok_or("an empty run")?)
    };
    let span = span_of(SINGLES_SAMPLES + LIVE_FRAMES * SINGLES_A_FRAME)?;
    let size = vec2(WIDTH_PX, SINGLES_HEIGHT_PX);
    println!("== widget over {SINGLES} series of one channel under one parent, in a run being written");
    let (mut first, mut layout) = (Vec::new(), Vec::new());
    for _ in 0..SINGLES_OPENED {
        let mut host = Host::new(&s.store, span, size)?;
        first.push(host.frame()?);
        layout.push(host.layout());
    }
    let mut within = pan_line("first frame", (first, layout));
    let mut host = Host::new(&s.store, span, size)?;
    let built = host.first_build()?;
    println!("first build: {built}; {} lanes on screen", host.timeline.lane_times().len());
    for (name, grows) in [("still", false), ("growing", true)] {
        let (mut frame, mut layout) = (Vec::with_capacity(LIVE_FRAMES), Vec::with_capacity(LIVE_FRAMES));
        for _ in 0..LIVE_FRAMES {
            if grows {
                s.push(SINGLES_A_FRAME)?;
            }
            frame.push(host.frame()?);
            layout.push(host.layout());
        }
        within &= pan_line(name, (frame, layout));
    }
    within &= pan_line("pan", host.pan()?);
    let (p, q) = allocations(&mut host, 20)?;
    println!("  a frame: panning {p}, still {q}");
    Ok(within)
}
