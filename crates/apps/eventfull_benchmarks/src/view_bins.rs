//! The view cache of bins (TL-91), timed: a frame of [LANES_DEFAULT] event lanes of [LANE_PX] points, each with its own
//! `BinCache`, over a busy CAN bus of [EVENTS_DEFAULT] events at full zoom-out, against a 60 Hz frame of 16.7 ms.
//!
//! The lanes read one track: the store's parsed chunks are shared, as the readers of one run share them, while each
//! lane builds and keeps its own bins, as a widget showing that many tracks would. Cases, each a whole frame of every
//! lane laid out in turn on one thread, as the widget's frame does: the first frame (every bin built), warm frames
//! over kept bins, the same warm frames read from the store's segments with no cache, a pan by a tenth of the window
//! (its new tiles built, the rest reused), and a zoom out by two from a window four times narrower (its bins joined
//! from the finer level kept). Each prints the frame's time, the tiles built and reused, and the allocations of one
//! warm frame.

use std::time::{Duration, Instant};

use eventfull_datagen::can::busy;
use eventfull_samples::can::{FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, item, stream};
use eventfull_store::JoinedReads;
use eventfull_time::{AxisAnchor, Clock, FloatSecs};
use eventfull_view::events::{BinCache, BinStats, CountScale, EventLane, EventLaneInput, FlagMasks, FlagTable, GroupGlyph, layout_into};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use crate::allocs;
use crate::timing::{ms, time};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Events in the track unless the command line asks for another count.
const EVENTS_DEFAULT: usize = 10_000_000;
/// Lanes in a frame unless the command line asks for another count.
const LANES_DEFAULT: usize = 100;
/// A lane's length, in points.
const LANE_PX: f64 = 2000.0;
/// Frames timed for the CPU time's median.
const CPU_FRAMES: usize = 31;
/// A 60 Hz frame.
const FRAME: Duration = Duration::from_secs(1).checked_div(60).expect("60 is not 0");

fn width(text: &str) -> f64 {
    text.chars().count() as f64 * 6.5
}

/// A lane over `axis` with labels on, items named by `look`.
fn lane_input<'a>(
    axis: &'a TimeAxis,
    clock: &'a Clock,
    flags: &'a FlagTable,
    look: &'a dyn Fn(u64, u32, &mut eventfull_view::Texts),
) -> EventLaneInput<'a> {
    EventLaneInput {
        axis,
        clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 40.0,
        flags,
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: 14.0,
        look,
        shown_at: None,
        explain: false,
        rows: None,
    }
}

/// The lanes of a frame, each with its cache.
struct Frame {
    caches: Vec<BinCache>,
    lanes: Vec<EventLane>,
}

impl Frame {
    /// Lays every lane out over `axis`, from its cache when `cached`.
    fn lay_out(&mut self, reads: &JoinedReads<'_>, input: &EventLaneInput<'_>, cached: bool) {
        for (cache, lane) in self.caches.iter_mut().zip(&mut self.lanes) {
            let bins = cached.then_some(cache);
            std::hint::black_box(layout_into(reads, input, bins, lane).ok());
        }
    }

    /// The caches' stats summed.
    fn stats(&self) -> BinStats {
        self.caches.iter().map(BinCache::stats).fold(BinStats::default(), |a, s| BinStats {
            reused: a.reused + s.reused,
            compacted: a.compacted + s.compacted,
            walked: a.walked + s.walked,
            searched: a.searched + s.searched,
            dropped: a.dropped + s.dropped,
        })
    }
}

/// The median and the least CPU time of this thread over [CPU_FRAMES] runs of `f`, in milliseconds: on a loaded
/// machine the wall time also counts the time other processes hold the core, and the least is the closest to an idle
/// machine's.
fn cpu_time(mut f: impl FnMut()) -> (f64, f64) {
    let now = || {
        let t = rustix::time::clock_gettime(rustix::time::ClockId::ThreadCPUTime);
        t.tv_sec as f64 * 1e3 + t.tv_nsec as f64 / 1e6
    };
    let mut ms: Vec<f64> = (0..CPU_FRAMES)
        .map(|_| {
            let t = now();
            f();
            now() - t
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    (ms.get(ms.len() / 2).copied().unwrap_or_default(), ms.first().copied().unwrap_or_default())
}

/// Tiles built and reused between `a` and `b`.
fn tiles(a: BinStats, b: BinStats) -> String {
    format!(
        "tiles built {} (joined {}, walked {}, searched {}), reused {}",
        (b.compacted + b.walked + b.searched) - (a.compacted + a.walked + a.searched),
        b.compacted - a.compacted,
        b.walked - a.walked,
        b.searched - a.searched,
        b.reused - a.reused
    )
}

/// Writes a track of `events` items and times a frame of `lanes` lanes over it, a line per case.
pub fn run(events: Option<usize>, lanes: Option<usize>) -> Res<()> {
    let (events, lanes) = (events.unwrap_or(EVENTS_DEFAULT), lanes.unwrap_or(LANES_DEFAULT));
    let start = Instant::now();
    let run = stream(busy(10, FloatSecs::of(0.002), 12.0, 0.000_05).take(events).map(|f| item(&f)))?;
    let reads = run.reads()?;
    let clock = run.clock();
    let (first, last) = reads.extent().ok_or("an empty track")?;
    let (t0_s, end_s) = (first as f64 / 1e9, last as f64 / 1e9);
    let frame_ms = ms(FRAME);
    println!(
        "== view bins, {lanes} lanes of {LANE_PX} points over one track of {} events ({:.0} s, written in {:.1} s); a frame of every lane against {frame_ms:.1} ms",
        run.len(),
        end_s - t0_s,
        start.elapsed().as_secs_f64()
    );
    let flags = FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })?;
    let look = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
    let vp = Viewport::new(LANE_PX).ok_or("an empty viewport")?;
    let axis_of = |from_s: f64, span_s: f64| -> Res<TimeAxis> {
        let w = Window::new(AxisAnchor::new(clock.key(), eventfull_time::Tick(0)), FloatSecs::of(from_s), FloatSecs::of(span_s))?;
        Ok(TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime)?)
    };
    let input = |axis| lane_input(axis, clock, &flags, &look);
    let mut frame = Frame {
        caches: (0..lanes).map(|_| BinCache::default()).collect(),
        lanes: (0..lanes).map(|_| EventLane::default()).collect(),
    };
    let span_s = end_s - t0_s;
    let full = axis_of(t0_s, span_s)?;
    let inp = input(&full);

    let s0 = frame.stats();
    let t = Instant::now();
    frame.lay_out(&reads, &inp, true);
    let first_ms = t.elapsed().as_secs_f64() * 1e3;
    let s1 = frame.stats();
    println!("first frame, full zoom-out: {first_ms:.1} ms; {}", tiles(s0, s1));

    let (median, slowest) = time(|| frame.lay_out(&reads, &inp, true));
    let (median, slowest) = (ms(median), ms(slowest));
    let (cpu, fastest) = cpu_time(|| frame.lay_out(&reads, &inp, true));
    let a = allocs::count(|| frame.lay_out(&reads, &inp, true));
    let verdict = if median <= frame_ms { "within" } else { "OVER" };
    println!(
        "warm frame, full zoom-out, from bins: {median:.2} ms median, {slowest:.2} slowest, {verdict} {frame_ms:.1} ms; {:.1} µs a lane; {a} a frame",
        median * 1e3 / lanes as f64
    );
    let verdict = if cpu <= frame_ms { "within" } else { "OVER" };
    println!("  the thread's CPU time a frame: median {cpu:.2} ms, {verdict} {frame_ms:.1} ms; fastest {fastest:.2} ms");
    {
        // the cache's read alone, every lane
        let shift = eventfull_view::events::level_shift(span_s * 1e9 / LANE_PX);
        let mut out = Vec::new();
        let (m, _) = time(|| {
            for c in &mut frame.caches {
                c.bins(&reads, clock.key(), shift, first..last + 1, &mut out).ok();
            }
        });
        let m = ms(m);
        println!("  the bins alone: {m:.2} ms, {} a lane", out.len());
    }
    let bins_read: usize = frame.lanes.iter().map(|l| l.segments_read).sum();
    println!("  segments laid out a lane: {}", bins_read / lanes.max(1));
    if let Some(l) = frame.lanes.first() {
        println!(
            "  a lane's marks {}, of them errors {}, labels {}",
            l.marks.len(),
            l.marks.len() - l.errors_from,
            l.labels.len()
        );
    }

    let (median, slowest) = time(|| frame.lay_out(&reads, &inp, false));
    let (median, slowest) = (ms(median), ms(slowest));
    let (cpu, fastest) = cpu_time(|| frame.lay_out(&reads, &inp, false));
    println!(
        "warm frame, full zoom-out, from the store's segments: {median:.2} ms median, {slowest:.2} slowest; CPU median {cpu:.2} ms, fastest {fastest:.2} ms"
    );

    let panned = axis_of(t0_s + span_s / 40.0, span_s * 0.95)?;
    let inp = input(&panned);
    let s2 = frame.stats();
    let t = Instant::now();
    frame.lay_out(&reads, &inp, true);
    let pan_ms = t.elapsed().as_secs_f64() * 1e3;
    println!("pan, a frame zoomed in by 5 % and moved by 2.5 %: {pan_ms:.2} ms; {}", tiles(s2, frame.stats()));
    let pan = axis_of(t0_s + span_s / 40.0 + span_s * 0.095, span_s * 0.95)?;
    let inp = input(&pan);
    let s3 = frame.stats();
    let t = Instant::now();
    frame.lay_out(&reads, &inp, true);
    let pan_ms = t.elapsed().as_secs_f64() * 1e3;
    println!("pan by a tenth of the window: {pan_ms:.2} ms; {}", tiles(s3, frame.stats()));

    let narrow = axis_of(t0_s + span_s * 0.4, span_s / 4.0)?;
    let inp = input(&narrow);
    let s4 = frame.stats();
    let t = Instant::now();
    frame.lay_out(&reads, &inp, true);
    let zoom_ms = t.elapsed().as_secs_f64() * 1e3;
    println!("zoom in by 4: {zoom_ms:.2} ms; {}", tiles(s4, frame.stats()));
    let wider = axis_of(t0_s + span_s * 0.4 - span_s / 8.0, span_s / 2.0)?;
    let inp = input(&wider);
    let s5 = frame.stats();
    let t = Instant::now();
    frame.lay_out(&reads, &inp, true);
    let zoom_ms = t.elapsed().as_secs_f64() * 1e3;
    println!("zoom out by 2 from it: {zoom_ms:.2} ms; {}", tiles(s5, frame.stats()));
    let kept: usize = frame.caches.iter().map(BinCache::tiles).sum();
    println!("tiles kept: {} a lane", kept / lanes.max(1));
    Ok(())
}
