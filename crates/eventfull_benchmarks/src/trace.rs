//! The self-trace prototype's cost (`eventfull_trace`): a mark off and on through its own API and through `tracing`,
//! on one thread and four; the collector writing the marks into a memory run, its time and bytes per record; and the
//! timeline widget over the large store (`widget`'s cases) with tracing off and on, the store's reads and parses, the
//! bins and each lane marked.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use eventfull_core::ProducerOwned;
use eventfull_store::{CloseAs, EventsWriter, MemoryBound, ProjectOptions, RunFile, RunOptions};
use eventfull_time::Tick;
use eventfull_trace::{ARGS_MAX, Collector, Kind, Record, ThreadInfo};
use ww_tape::{DimensionOwned, ForeignOwned, ItemsOwned, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Marks a case times.
const MARKS: u64 = 4_000_000;
/// How often the collector drains while a case runs.
const DRAIN_EVERY: Duration = Duration::from_micros(200);
/// The trace run's bound: large enough that the measured records stay.
const SINK_BOUND_BYTES: u64 = 512 << 20;
/// How often the sink seals its open chunks.
const SEAL_EVERY: Duration = Duration::from_secs(1);

static BENCH_SPAN: Kind = Kind::new("bench.span", &["i"]);
static BENCH_LEAF: Kind = Kind::new("bench.leaf", &["i"]);

/// Nanoseconds a call of `mark` takes, over [MARKS] calls.
fn per_mark(mut mark: impl FnMut(u64)) -> f64 {
    let t = Instant::now();
    for i in 0..MARKS {
        mark(std::hint::black_box(i));
    }
    t.elapsed().as_nanos() as f64 / MARKS as f64
}

/// Nanoseconds a mark takes per thread with `threads` threads marking at once.
fn per_mark_threads(threads: usize, mark: fn(u64)) -> f64 {
    let times: Vec<f64> = std::thread::scope(|s| {
        let hs: Vec<_> = (0..threads).map(|_| s.spawn(move || per_mark(mark))).collect();
        hs.into_iter().map(|h| h.join().expect("a marking thread")).collect()
    });
    times.iter().sum::<f64>() / threads as f64
}

/// The collector on its own thread while it lives, handing each drain to its sink.
struct Draining {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<Result<Sunk, String>>>,
}

/// What a collector thread did.
#[derive(Debug, Default)]
struct Sunk {
    records: u64,
    /// Time in the sink, past the drain itself.
    sink: Duration,
    /// Time in drains, the sink included.
    drain: Duration,
    /// Bytes the trace run held at the end; none without a run.
    held_bytes: Option<u64>,
}

impl Draining {
    /// Drains every [DRAIN_EVERY]; into a memory run when `to_run`, else the records are let go.
    fn start(to_run: bool) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = std::thread::Builder::new()
            .name("trace-collector".into())
            .spawn(move || collect(&stopped, to_run).map_err(|e| e.to_string()))
            .expect("the collector thread starts");
        Self { stop, thread: Some(thread) }
    }

    fn finish(mut self) -> Res<Sunk> {
        self.stop.store(true, Ordering::Relaxed);
        let joined = self.thread.take().expect("joined once").join();
        Ok(joined.map_err(|p| format!("the collector panicked: {p:?}"))??)
    }
}

fn collect(stop: &AtomicBool, to_run: bool) -> Res<Sunk> {
    let mut c = Collector::default();
    let mut sink = if to_run { Some(Sink::new()?) } else { None };
    let mut sunk = Sunk::default();
    let mut sealed = Instant::now();
    let mut failed = None;
    loop {
        let last = stop.load(Ordering::Relaxed);
        let t = Instant::now();
        let mut in_sink = Duration::ZERO;
        sunk.records += c.drain(|th, recs| {
            if let Some(s) = sink.as_mut() {
                let ts = Instant::now();
                if let Err(e) = s.write(th, recs) {
                    failed.get_or_insert(e);
                }
                in_sink += ts.elapsed();
            }
        }) as u64;
        if let Some(s) = sink.as_mut()
            && sealed.elapsed() >= SEAL_EVERY
        {
            let ts = Instant::now();
            s.seal()?;
            in_sink += ts.elapsed();
            sealed = Instant::now();
        }
        sunk.sink += in_sink;
        sunk.drain += t.elapsed();
        if let Some(e) = failed {
            return Err(e);
        }
        if last {
            break;
        }
        std::thread::sleep(DRAIN_EVERY);
    }
    if let Some(s) = sink {
        sunk.held_bytes = Some(s.close()?);
    }
    Ok(sunk)
}

/// The trace run in memory: an events track per thread and depth, a record's payload its kind and numbers.
struct Sink {
    run: RunFile,
    clock: u32,
    tracks: BTreeMap<(u32, u8), EventsWriter>,
    next_number: u32,
    payload: Vec<u8>,
}

impl Sink {
    fn new() -> Res<Self> {
        let record = eventfull_core::RunRecordOwned {
            producer: ProducerOwned {
                id: "trace-bench".into(),
                version: FullVersionOwned::new("eventfull_benchmarks".into(), VersionOwned::new(0, 1, 0)),
                git_sha: String::new(),
            },
            settings: None,
            inputs: vec![],
            covers: None,
            application: None,
            aliases: Vec::new(),
        };
        let options = RunOptions {
            lineage: None,
            sync: ww_tape::SyncPolicy::None,
            ..RunOptions::live()
        };
        let bound = MemoryBound { bytes_max: SINK_BOUND_BYTES };
        let mut run = RunFile::memory(ProjectOptions::deterministic(), bound, &record, options)?;
        let clock = run.add_clock(&eventfull_selfperf::host::clock()?)?;
        let next_number = run.next_track_number()?;
        Ok(Self {
            run,
            clock,
            tracks: BTreeMap::new(),
            next_number,
            payload: Vec::with_capacity(64),
        })
    }

    fn track(&mut self, th: ThreadInfo<'_>, depth: u8) -> Res<&mut EventsWriter> {
        if !self.tracks.contains_key(&(th.number, depth)) {
            let label = format!("trace.{}.{depth}", th.name);
            let def = TrackDefOwned {
                number: ww_tape::TrackNum::new(self.next_number),
                key: ww_tape::track_key(0x7ace, &[ww_tape::Segment::Name(&label)]),
                clock: ww_tape::ClockNum::new(self.clock),
                dimensions: vec![DimensionOwned { name: "trace".into(), value: label.clone() }],
                items: ItemsOwned::Foreign(ForeignOwned {
                    name: "eventfull_trace.span".into(),
                    media_type: String::new(),
                    version: "0".into(),
                    schema: Vec::new(),
                }),
                label,
                repeat: ww_tape::TrackRepeat::Stream,
                kind: TrackKindOwned::Events(eventfull_core::EventsDef { ends: eventfull_core::Ends::Spans, flags: false }),
                owner: [0; 32],
                relations: Vec::new(),
                defined_twice: false,
            };
            self.next_number += 1;
            let w = self.run.add_events_track(&def)?;
            self.tracks.insert((th.number, depth), w);
        }
        Ok(self.tracks.get_mut(&(th.number, depth)).expect("added above"))
    }

    fn write(&mut self, th: ThreadInfo<'_>, recs: &[Record]) -> Res<()> {
        for r in recs {
            let mut payload = std::mem::take(&mut self.payload);
            encode(r, &mut payload);
            let w = self.track(th, r.depth)?;
            let pushed = w.push(Tick(r.start_ns), Tick(r.end_ns), 0, &payload);
            self.payload = payload;
            pushed?;
        }
        Ok(())
    }

    fn seal(&mut self) -> Res<()> {
        for w in self.tracks.values_mut() {
            w.seal()?;
        }
        Ok(())
    }

    /// Seals, gives the bytes the run holds, and closes it.
    fn close(mut self) -> Res<u64> {
        self.seal()?;
        let held = self.run.memory_held().ok_or("a memory run")??.bytes;
        self.tracks.clear();
        self.run.close(CloseAs::Closed)?;
        Ok(held)
    }
}

/// The kind as two bytes, then the numbers up to the last nonzero one as LEB128.
fn encode(r: &Record, out: &mut Vec<u8>) {
    out.clear();
    out.extend_from_slice(&r.kind.to_le_bytes());
    let used = r.args.iter().rposition(|a| *a != 0).map_or(0, |i| i + 1);
    for mut v in r.args.iter().take(used.min(ARGS_MAX)).copied() {
        loop {
            let byte = (v & 0x7f) as u8;
            v >>= 7;
            if v == 0 {
                out.push(byte);
                break;
            }
            out.push(byte | 0x80);
        }
    }
}

fn own_span(i: u64) {
    let mut s = eventfull_trace::span(&BENCH_SPAN);
    s.arg(0, i);
}

fn own_leaf(i: u64) {
    eventfull_trace::start().end(&BENCH_LEAF, [i, 0, 0, 0]);
}

fn tracing_span(i: u64) {
    let _s = tracing::info_span!("bench.tracing", i).entered();
}

fn line(name: &str, ns: f64) {
    println!("  {name:<44} {ns:>7.1} ns");
}

/// A mark's cost in every form; the subscriber is set as the global default on the way.
fn marks() -> Res<()> {
    println!("== a mark, {MARKS} per case, ns each (a span: start and end; a leaf: kind given at its end)");
    eventfull_trace::set_on(false);
    line(
        "a clock reading alone (Instant::now)",
        per_mark(|_| {
            std::hint::black_box(Instant::now());
        }),
    );
    line("own span, off", per_mark(own_span));
    line("own leaf, off", per_mark(own_leaf));
    line("tracing span, no subscriber", per_mark(tracing_span));
    tracing::subscriber::set_global_default(eventfull_trace::subscriber::TraceSubscriber::default())?;
    line("tracing span, subscriber set, off", per_mark(tracing_span));
    eventfull_trace::set_on(true);
    let d = Draining::start(false);
    line("own span, on", per_mark(own_span));
    line("own leaf, on", per_mark(own_leaf));
    line("tracing span, on", per_mark(tracing_span));
    line("own span, on, 4 threads at once (per thread)", per_mark_threads(4, own_span));
    line("tracing span, on, 4 threads at once (per thread)", per_mark_threads(4, tracing_span));
    eventfull_trace::set_on(false);
    let sunk = d.finish()?;
    println!(
        "  collector: {} records, {:.1} ns a record drained, {} dropped on full buffers",
        sunk.records,
        sunk.drain.as_nanos() as f64 / sunk.records.max(1) as f64,
        eventfull_trace::counts().dropped
    );
    Ok(())
}

/// The collector writing into a memory run on the marking thread, batch by batch: its time and the run's bytes per
/// record, apart from the marks.
fn sink() -> Res<()> {
    println!("== the collector into a memory run: spans of 3 depths on one thread, {MARKS} records");
    let mut sink = Sink::new()?;
    let mut c = Collector::default();
    let (mut marking, mut sinking, mut records) = (Duration::ZERO, Duration::ZERO, 0u64);
    let mut failed = None;
    eventfull_trace::set_on(true);
    // a batch's records stay under a thread's buffer
    let batch = (eventfull_trace::THREAD_RECORDS_MAX / 4) as u64;
    for b in 0..MARKS / 4 / batch {
        let t = Instant::now();
        for i in b * batch..(b + 1) * batch {
            let mut a = eventfull_trace::span(&BENCH_SPAN);
            a.arg(0, i);
            let _b = eventfull_trace::span(&BENCH_SPAN);
            own_leaf(i & 0xff);
            own_leaf(i & 0xffff);
        }
        marking += t.elapsed();
        let t = Instant::now();
        records += c.drain(|th, recs| {
            if let Err(e) = sink.write(th, recs) {
                failed.get_or_insert(e);
            }
        }) as u64;
        sinking += t.elapsed();
        if let Some(e) = failed.take() {
            return Err(e);
        }
    }
    eventfull_trace::set_on(false);
    let t = Instant::now();
    let held = sink.close()?;
    sinking += t.elapsed();
    let n = records.max(1) as f64;
    println!(
        "  marking {:.1} ns a record; the sink {:.1} ns a record, its close included; {:.1} bytes a record held; {} dropped",
        marking.as_nanos() as f64 / n,
        sinking.as_nanos() as f64 / n,
        held as f64 / n,
        eventfull_trace::counts().dropped
    );
    Ok(())
}

/// Frames the widget cases ran, counted by `widget`'s host.
pub(crate) static FRAMES: AtomicU64 = AtomicU64::new(0);

/// The widget's `case` with tracing off, then on with the collector writing into a memory run.
fn widget(scratch: &Path, case: &str) -> Res<()> {
    for on in [false, true] {
        println!("== widget case {case}, tracing {}", if on { "on" } else { "off" });
        eventfull_trace::set_on(on);
        let d = on.then(|| Draining::start(true));
        FRAMES.store(0, Ordering::Relaxed);
        crate::widget::case(scratch, case)?;
        eventfull_trace::set_on(false);
        if let Some(d) = d {
            let sunk = d.finish()?;
            let frames = FRAMES.load(Ordering::Relaxed).max(1);
            println!(
                "  traced: {} records over {frames} frames, {:.0} a frame; collector {:.1} ns a record; {:.1} bytes a record held; {} dropped",
                sunk.records,
                sunk.records as f64 / frames as f64,
                sunk.drain.as_nanos() as f64 / sunk.records.max(1) as f64,
                sunk.held_bytes.unwrap_or(0) as f64 / sunk.records.max(1) as f64,
                eventfull_trace::counts().dropped
            );
        }
    }
    Ok(())
}

/// Every measure; `CASE=` names the widget's cases to run (default `many`, then `events`).
pub fn run(scratch: &str) -> Res<()> {
    marks()?;
    sink()?;
    let cases = std::env::var("CASE").unwrap_or_else(|_| "many,events".to_owned());
    for case in cases.split(',') {
        widget(Path::new(scratch), case)?;
    }
    Ok(())
}
