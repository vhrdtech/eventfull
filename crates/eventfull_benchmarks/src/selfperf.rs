//! The self-performance recorder's cost per frame: ten minutes of 60 Hz frames recorded into a scratch run at the
//! default settings, a hitch each second, each call of `SelfPerf::frame` timed; and the same frames with the
//! recorder off. Bytes per frame are the run's files over the frames.
//!
//! Then the cost of showing it, as the gallery's Live page does, for runs of 1 and 160 minutes: opening the run's
//! chain, following it in place after each flush of a second more frames (`ChainReader::refresh` and each series
//! lane's `SeriesTrack::refresh`), and laying out each series lane over the newest 10 s, 1200 points long.

use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Instant;

use eventfull_core::ProducerOwned;
use eventfull_selfperf::host::{ManualHost, SystemHost};
use eventfull_selfperf::{Frame, LaneCost, SelfPerf, Settings, tracks};
use eventfull_store::{ChainReader, ReadMode};
use eventfull_time::{AxisAnchor, Tick};
use eventfull_view::series::{Channels, SeriesRowInput, SeriesTrack, layout};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use crate::timing::time;
use ww_version::{FullVersionOwned, VersionOwned};

/// Frames recorded: ten minutes at 60 Hz.
const FRAMES: i64 = 36_000;
/// Frames before the timing starts.
const WARM: i64 = 600;
const MS: i64 = 1_000_000;

fn frame(i: i64) -> Frame<'static> {
    let start = MS + i * 16 * MS;
    let cpu = if i % 60 == 0 { 20 } else { 4 };
    Frame {
        start: Tick(start),
        end: Tick(start + cpu * MS),
        continuous: true,
        layout_ns: 2_000_000,
        caches_bytes: 64 << 20,
        group_sums_bytes: 1 << 20,
        ingested_items: 1600,
        slowest_lane: Some(LaneCost { name: "phase.current", ns: 3_000_000 }),
    }
}

/// Times each warm frame of `perf`; the sorted nanoseconds.
fn time_frames(perf: &mut SelfPerf) -> Result<Vec<u64>, Box<dyn std::error::Error>> {
    let mut ns = Vec::with_capacity(FRAMES as usize);
    for i in 0..FRAMES {
        let t = Instant::now();
        perf.frame(&frame(i))?;
        if i >= WARM {
            ns.push(t.elapsed().as_nanos() as u64);
        }
    }
    ns.sort_unstable();
    Ok(ns)
}

fn line(what: &str, ns: &[u64]) {
    let at = |q: f64| ns[((ns.len() - 1) as f64 * q) as usize];
    let mean = ns.iter().sum::<u64>() as f64 / ns.len() as f64;
    println!(
        "{what:>4}: mean {mean:>7.0} ns, median {:>6} ns, p99 {:>7} ns, max {:>9} ns a frame",
        at(0.5),
        at(0.99),
        ns[ns.len() - 1]
    );
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(scratch)?;
    let producer = ProducerOwned {
        id: "selfperf-bench".into(),
        version: FullVersionOwned::new("eventfull_benchmarks".into(), VersionOwned::new(0, 1, 0)),
        git_sha: String::new(),
    };
    let settings = Settings { enabled: true, ..Settings::default() };
    let mut perf = SelfPerf::create(dir.path(), producer.clone(), &settings, Arc::new(SystemHost::new()))?;
    let on = time_frames(&mut perf)?;
    let flushes = perf.counts().flushes;
    let chain = perf.run_dir().ok_or("the recorder is on")?.events();
    perf.close()?;
    let bytes: u64 = std::fs::read_dir(&chain)?.map(|e| e.and_then(|e| e.metadata()).map_or(0, |m| m.len())).sum();
    let mut off = SelfPerf::off();
    let off = time_frames(&mut off)?;
    println!("== selfperf: {FRAMES} frames at 60 Hz, defaults, a hitch a second, {flushes} flushes");
    line("on", &on);
    line("off", &off);
    println!("disk: {bytes} bytes, {} bytes a frame", bytes / FRAMES as u64);
    for minutes in [1, 160] {
        show(scratch, &producer, minutes)?;
    }
    Ok(())
}

/// Records `minutes` of 60 Hz frames on a manual host, then times opening the run and laying out its series lanes.
fn show(scratch: &str, producer: &ProducerOwned, minutes: i64) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(scratch)?;
    let settings = Settings { enabled: true, ..Settings::default() };
    let mut perf = SelfPerf::create(dir.path(), producer.clone(), &settings, Arc::new(ManualHost::new(Tick(0))))?;
    let frames = minutes * 60 * 60;
    for i in 0..frames {
        perf.frame(&frame(i))?;
    }
    perf.flush()?;
    let chain_dir = perf.run_dir().ok_or("the recorder is on")?.events();
    let (open_ms, open_max) = time(|| {
        std::hint::black_box(ChainReader::open_dir(&chain_dir, ReadMode::Prefix).ok());
    });
    let mut chain = ChainReader::open_dir(&chain_dir, ReadMode::Prefix)?;
    let mut series: Vec<SeriesTrack> = chain
        .tracks()
        .filter(|(_, d)| d.is_some_and(|d| matches!(d.kind, ww_tape::TrackKindOwned::Series(_))))
        .map(|(t, _)| SeriesTrack::open(&chain, t))
        .collect::<Result<_, _>>()?;
    let (mut follow, mut refresh, mut reopened) = (Vec::new(), Vec::new(), false);
    for second in 0..FOLLOWS {
        for i in 0..60 {
            perf.frame(&frame(frames + second * 60 + i))?;
        }
        perf.flush()?;
        let t = Instant::now();
        let r = chain.refresh()?;
        refresh.push(t.elapsed().as_secs_f64() * 1e3);
        reopened |= r.reopened;
        for track in &mut series {
            if r.tracks.contains(&track.track()) {
                track.refresh(&chain)?;
            }
        }
        follow.push(t.elapsed().as_secs_f64() * 1e3);
    }
    follow.sort_by(f64::total_cmp);
    refresh.sort_by(f64::total_cmp);
    let frames = frames + FOLLOWS * 60;
    let clock = eventfull_selfperf::host::clock()?;
    let end = frame(frames - 1).end;
    let w = Window::new(AxisAnchor::new(clock.key(), end), -10.0, 10.0)?;
    let axis = TimeAxis::new(&clock, w, Viewport::new(LANE_PX).ok_or("an empty viewport")?, NO_SPANS, IdleMode::TrueTime)?;
    let (follow_ms, follow_max) = (follow[follow.len() / 2], follow[follow.len() - 1]);
    let mut line = format!(
        "show {minutes:>3} min: open {open_ms:.2}/{open_max:.2} ms, follow a flush {follow_ms:.2}/{follow_max:.2} ms (refresh alone {:.2}/{:.2} ms{})",
        refresh[refresh.len() / 2],
        refresh[refresh.len() - 1],
        if reopened { ", once read whole" } else { "" }
    );
    for label in [tracks::FRAME, tracks::STORE, tracks::MEMORY, tracks::INGEST] {
        let id = chain.tracks().find(|(_, d)| d.is_some_and(|d| d.label == label)).map(|(t, _)| t).ok_or("a track")?;
        let (track_ms, _) = time(|| {
            std::hint::black_box(SeriesTrack::open(&chain, id).ok());
        });
        let track = SeriesTrack::open(&chain, id)?;
        let input = SeriesRowInput {
            axis: &axis,
            clock: &clock,
            orientation: Orientation::Horizontal,
            across_px: 52.0,
            channels: Channels::Overlay,
            unit: "s",
            cursor: None,
        };
        let (layout_ms, layout_max) = time(|| {
            std::hint::black_box(layout(&chain, &track, &input).ok());
        });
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
