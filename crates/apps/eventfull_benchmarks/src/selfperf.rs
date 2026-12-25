//! The self-performance recorder's cost per frame: ten minutes of 60 Hz frames recorded into a run in memory at the
//! default settings and bound, as the gallery lends it, a hitch each second, each call of `SelfPerf::frame` timed; and
//! the same frames with the recorder off (no run lent). Bytes per frame are the bytes the run holds over the frames.
//!
//! Then the cost of showing it, as the gallery's Live page does, for runs of 1, 160 and 1440 minutes, in memory (past
//! its bound from 160 minutes: its oldest pieces dropped) and in a folder: opening the run's chain, following it in
//! place after each flush of a second more frames (the chain's `ChainReader::refresh`, then the lanes': each series
//! lane's `SeriesTrack::refresh`), and laying out each series lane over the newest 10 s, 1200 points long.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_selfperf::host::{ManualHost, SystemHost};
use eventfull_selfperf::{Frame, LaneCost, SelfPerf, Settings, tracks};
use eventfull_store::{ChainReader, CloseAs, MemoryBound, PieceSources, ProjectOptions, ReadMode, RunFile, RunOptions, RunWriter};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_view::series::{Channels, SeriesLaneInput, SeriesTrack, layout};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};
use exact_units::Nanos;

use crate::timing::{ms, time};
use ww_version::{FullVersionOwned, VersionOwned};

/// Frames recorded: ten minutes at 60 Hz.
const FRAMES: i64 = 36_000;
/// Frames before the timing starts.
const WARM: i64 = 600;
/// Ticks of the host's 1 ns clock in a millisecond.
const NS_PER_MS: i64 = 1_000_000;

fn frame(i: i64) -> Frame<'static> {
    let start = NS_PER_MS + i * 16 * NS_PER_MS;
    let cpu = if i % 60 == 0 { 20 } else { 4 };
    Frame {
        start: Tick(start),
        end: Tick(start + cpu * NS_PER_MS),
        continuous: true,
        layout: Nanos::new(2_000_000),
        caches_bytes: 64 << 20,
        group_sums_bytes: 1 << 20,
        ingested_items: 1600,
        slowest_lane: Some(LaneCost { name: "phase.current", time: Nanos::new(3_000_000) }),
    }
}

/// Times each warm frame of `perf`, sorted.
fn time_frames(perf: &mut SelfPerf) -> Result<Vec<Duration>, Box<dyn std::error::Error>> {
    let mut times = Vec::with_capacity(FRAMES as usize);
    for i in 0..FRAMES {
        let t = Instant::now();
        perf.frame(&frame(i))?;
        if i >= WARM {
            times.push(t.elapsed());
        }
    }
    times.sort_unstable();
    Ok(times)
}

fn line(what: &str, times: &[Duration]) {
    let ns: Vec<u64> = times.iter().map(|t| t.as_nanos() as u64).collect();
    let at = |q: f64| ns[((ns.len() - 1) as f64 * q) as usize];
    let mean = ns.iter().sum::<u64>() as f64 / ns.len() as f64;
    println!(
        "{what:>4}: mean {mean:>7.0} ns, median {:>6} ns, p99 {:>7} ns, max {:>9} ns a frame",
        at(0.5),
        at(0.99),
        ns[ns.len() - 1]
    );
}

/// The run the recorder is lent: no sync, no lineage, no live log.
fn options() -> RunOptions {
    RunOptions {
        lineage: None,
        live_log: None,
        sync: ww_tape::SyncPolicy::None,
        ..RunOptions::live()
    }
}

fn record() -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "selfperf-bench".into(),
            version: FullVersionOwned::new("eventfull_benchmarks".into(), VersionOwned::new(0, 1, 0)),
            git_sha: String::new(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

fn memory_run() -> Result<RunFile, Box<dyn std::error::Error>> {
    Ok(RunFile::memory(ProjectOptions::deterministic(), MemoryBound::default(), &record(), options())?)
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let mut run = memory_run()?;
    let before = run.memory_held().ok_or("in memory")??.bytes;
    let mut perf = SelfPerf::attach(&mut run, &Settings::default(), Arc::new(SystemHost::new()))?;
    let on = time_frames(&mut perf)?;
    let flushes = perf.counts().flushes;
    perf.close()?;
    let held = run.memory_held().ok_or("in memory")??;
    let bytes = held.bytes + held.dropped_bytes - before;
    run.close(CloseAs::Closed)?;
    let mut off = SelfPerf::off();
    let off = time_frames(&mut off)?;
    println!("== selfperf: {FRAMES} frames at 60 Hz, defaults, a hitch a second, {flushes} flushes");
    line("on", &on);
    line("off", &off);
    println!("run: {bytes} bytes, {} bytes a frame", bytes / FRAMES as u64);
    for minutes in [1, 160, 1440] {
        let span = Duration::from_mins(minutes);
        let mut run = memory_run()?;
        show("memory", &mut run, span, |r| r.memory_chain()?.ok_or_else(|| "in memory".into()))?;
        run.close(CloseAs::Closed)?;
        let dir = tempfile::tempdir_in(scratch)?;
        let mut run = crate::run_file::create(dir.path(), &record(), options())?;
        let path = crate::run_file::project_path(dir.path());
        show("file", &mut run, span, |_| {
            Ok(eventfull_store::PieceFiles::new(
                vec![path.clone()],
                eventfull_store::OpenFiles::new(eventfull_store::OPEN_FILES_MAX),
            ))
        })?;
        run.close(CloseAs::Closed)?;
    }
    Ok(())
}

/// Records `span` of 60 Hz frames into `run` on a manual host, then times opening the chain `sources` gives and
/// following and laying out its series lanes.
fn show<P: PieceSources + Clone>(
    kind: &str,
    run: &mut RunWriter,
    span: Duration,
    sources: impl Fn(&RunWriter) -> Result<P, Box<dyn std::error::Error>>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut perf = SelfPerf::attach(run, &Settings::default(), Arc::new(ManualHost::new(Tick(0))))?;
    let minutes = span.as_secs() / 60;
    let frames = i64::try_from(span.as_secs()).map_err(|_e| "a span in i64 seconds")? * 60;
    for i in 0..frames {
        perf.frame(&frame(i))?;
    }
    perf.flush()?;
    let (open, open_max) = time(|| {
        std::hint::black_box(sources(run).ok().and_then(|s| ChainReader::open_as(s, ReadMode::Prefix, run.owner()).ok()));
    });
    let mut chain = ChainReader::open_as(sources(run)?, ReadMode::Prefix, run.owner())?;
    let tracks = perf.tracks().ok_or("attached")?;
    let mut series: Vec<SeriesTrack> = tracks.series().iter().map(|t| SeriesTrack::open(&chain, *t)).collect::<Result<_, _>>()?;
    let (mut follow, mut refresh, mut lanes, mut reopened) = (Vec::new(), Vec::new(), Vec::new(), false);
    for second in 0..FOLLOWS {
        for i in 0..60 {
            perf.frame(&frame(frames + second * 60 + i))?;
        }
        perf.flush()?;
        let t = Instant::now();
        let r = chain.refresh()?;
        refresh.push(t.elapsed().as_secs_f64() * 1e3);
        reopened |= r.reopened;
        let l = Instant::now();
        for track in &mut series {
            if r.tracks.contains(&track.track()) {
                track.refresh(&chain)?;
            }
        }
        lanes.push(l.elapsed().as_secs_f64() * 1e3);
        follow.push(t.elapsed().as_secs_f64() * 1e3);
    }
    follow.sort_by(f64::total_cmp);
    refresh.sort_by(f64::total_cmp);
    lanes.sort_by(f64::total_cmp);
    let frames = frames + FOLLOWS * 60;
    let clock = eventfull_selfperf::host::clock()?;
    let end = frame(frames - 1).end;
    let w = Window::new(AxisAnchor::new(clock.key(), end), FloatSecs::of(-10.0), FloatSecs::of(10.0))?;
    let axis = TimeAxis::new(&clock, w, Viewport::new(LANE_PX).ok_or("an empty viewport")?, NO_SPANS, IdleMode::TrueTime)?;
    let (follow_ms, follow_max) = (follow[follow.len() / 2], follow[follow.len() - 1]);
    let (open_ms, open_max) = (ms(open), ms(open_max));
    let mut line = format!(
        "show {kind} {minutes:>3} min: open {open_ms:.2}/{open_max:.2} ms, follow a flush {follow_ms:.2}/{follow_max:.2} ms (chain {:.2}/{:.2} ms{}, lanes {:.2}/{:.2} ms)",
        refresh[refresh.len() / 2],
        refresh[refresh.len() - 1],
        if reopened { ", once read whole" } else { "" },
        lanes[lanes.len() / 2],
        lanes[lanes.len() - 1],
    );
    for (label, id) in tracks::SERIES.into_iter().zip(tracks.series()) {
        let track_ms = ms(time(|| {
            std::hint::black_box(SeriesTrack::open(&chain, id).ok());
        })
        .0);
        let track = SeriesTrack::open(&chain, id)?;
        let input = SeriesLaneInput {
            budget: Default::default(),
            digits: eventfull_view::series::Digits::DEFAULT,
            digits_from: eventfull_view::series::DigitsFrom::Span,
            width: eventfull_view::series::NumberWidth::Natural,
            readout: eventfull_view::series::CursorReadout::Held,
            end: None,
            axis: &axis,
            clock: &clock,
            map: None,
            orientation: Orientation::Horizontal,
            across_px: 52.0,
            channels: Channels::Overlay,
            unit: "s".into(),
            names: &[],
            value: &Default::default(),
            cursor: None,
            hover: None,
            wrap: None,
        };
        let (layout_ms, layout_max) = time(|| {
            std::hint::black_box(layout(&chain, &track, &input).ok());
        });
        let (layout_ms, layout_max) = (ms(layout_ms), ms(layout_max));
        write!(line, ", {label} track {track_ms:.2} + layout {layout_ms:.2}/{layout_max:.2} ms")?;
    }
    perf.close()?;
    println!("{line}");
    Ok(())
}

/// Flushes followed in place.
const FOLLOWS: i64 = 20;
/// A lane's length, points: the gallery's window less its list.
const LANE_PX: f64 = 1200.0;
