//! `series-open [SCRATCH]`: what the first look at a long series costs when its chain holds about a million index
//! entries, as 1 TB of 1 MiB chunks would (TL-98).
//!
//! One i16 series in a chain of its own, summaries on, chunks of 4 KiB (`CHUNKS=` of them, default 1 Mi, about 4 GiB)
//! with `GAPS=` gaps spread evenly (default 0), each a new grid. The chain's cost at open grows with its entries, not
//! its bytes, so small chunks stand in for large ones. Then, the page cache warm from the write, the medians of
//! [REPS] fresh readers: the open (every piece's index read), the series timeline on it (a chunk head per grid and per
//! piece), and the summaries of a zoomed-out lane (about 1600 nodes over the track); and what such a first look
//! allocates.

use std::time::{Duration, Instant};

use eventfull_store::{CloseAs, RunOptions, SeriesChain};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, Ticks};
use exact_units::Magnitude;
use ww_tape::{Codec, Element, SampleShape};

use crate::series_ingest::{def, noise_i16, record};
use crate::timing::ms;

/// Bytes of samples a chunk holds.
const CHUNK_BYTES: usize = 4096;
/// Fresh readers each case times.
const REPS: usize = 5;
/// Nodes a zoomed-out lane asks for, about.
const NODES: u64 = 1600;
/// Ticks of a sample: [def]'s period.
const PERIOD: Ticks = Ticks(8);

/// An unsigned count from the environment variable `name`, else `default`.
fn env_count(name: &str, default: u64) -> Result<u64, Box<dyn std::error::Error>> {
    match std::env::var(name) {
        Ok(v) => Ok(v.parse()?),
        Err(_) => Ok(default),
    }
}

/// The median of [REPS] times of `f`.
fn median(mut f: impl FnMut() -> Duration) -> Duration {
    let mut times: Vec<Duration> = (0..REPS).map(|_| f()).collect();
    times.sort();
    times[REPS / 2]
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let gaps = env_count("GAPS", 0)?;
    if let Ok(v) = std::env::var("CHUNKS") {
        return first_look(scratch, v.parse()?, gaps);
    }
    first_look(scratch, 1 << 16, gaps)?;
    first_look(scratch, 1 << 20, gaps)
}

fn first_look(scratch: &str, chunks: u64, gaps: u64) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(scratch)?;
    let shape = SampleShape::scalar(ww_tape::ElementDesc::of(Element::I16));
    let track = def(shape, true);
    let id = eventfull_store::describe::track_def_id(&track);
    let mut o = RunOptions::deterministic();
    o.chunk_bytes = CHUNK_BYTES;
    let mut w = crate::run_file::create(dir.path(), &record(3), o)?;
    w.add_clock(&Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)?;
    let mut s = w.add_series_track(&track, Tick(0), Some(Codec::RAW), SeriesChain::Own)?;
    let per_chunk = (CHUNK_BYTES / 2) as u64;
    let samples = chunks * per_chunk;
    let batch = noise_i16(32 * per_chunk as usize);
    // a gap after every `stretch` samples, rounded to whole batches
    let stretch = (samples / (gaps + 1)).max(batch.len() as u64);
    let written = Instant::now();
    let (mut pushed, mut tick, mut since_gap) = (0u64, 0i64, 0u64);
    while pushed < samples {
        if gaps > 0 && since_gap >= stretch {
            tick += 1000 * PERIOD.0;
            s.gap(Tick(tick))?;
            since_gap = 0;
        }
        s.push_samples(&batch)?;
        let n = batch.len() as u64;
        pushed += n;
        since_gap += n;
        tick += i64::try_from(n)? * PERIOD.0;
    }
    drop(s);
    let done = w.close(CloseAs::Closed)?;
    let write_s = written.elapsed().as_secs_f64();
    let open = || crate::run_file::open(dir.path(), done.id).expect("the run opens");
    let r = open();
    let chain = r.chain_of(id);
    let found = chain.chunks(id)?.len();
    let pieces = chain.pieces().len();
    let (timeline, damage) = chain.series_timeline(id)?;
    assert!(damage.is_empty(), "a clean write: {damage:?}");
    let level = chain.series_level(id, pushed / NODES)?.unwrap_or(0);
    let all = 0..pushed;
    let nodes = chain.series_summaries(id, level, all.clone())?.nodes.len();
    println!(
        "== series-open: {found} chunks of {CHUNK_BYTES} B in {pieces} pieces, {} grids, {:.2} GiB on disk (written in {write_s:.1} s)",
        timeline.stretches().len(),
        crate::store_open::bytes_on_disk(&crate::run_file::project_path(dir.path()))? as f64 / f64::from(1 << 30),
    );
    let opened = ms(median(|| {
        let t = Instant::now();
        drop(open());
        t.elapsed()
    }));
    let timed = ms(median(|| {
        let r = open();
        let t = Instant::now();
        r.chain_of(id).series_timeline(id).expect("timeline");
        t.elapsed()
    }));
    let zoomed = ms(median(|| {
        let r = open();
        r.chain_of(id).series_timeline(id).expect("timeline");
        let t = Instant::now();
        r.chain_of(id).series_summaries(id, level, all.clone()).expect("summaries");
        t.elapsed()
    }));
    println!("warm: open {opened:9.1} ms   series timeline {timed:9.1} ms   summaries level {level} ({nodes} nodes) {zoomed:9.1} ms");
    // cold: the project's pages dropped before each fresh reader; the timeline and summaries follow the open, as a first look does
    let cold = |step: usize| -> f64 {
        ms(median(|| {
            crate::cold::drop_cache(dir.path()).expect("page cache dropped");
            let t = Instant::now();
            let r = open();
            let mut took = t.elapsed();
            if step >= 1 {
                let t = Instant::now();
                r.chain_of(id).series_timeline(id).expect("timeline");
                took = t.elapsed();
            }
            if step >= 2 {
                let t = Instant::now();
                r.chain_of(id).series_summaries(id, level, all.clone()).expect("summaries");
                took = t.elapsed();
            }
            took
        }))
    };
    let (c_open, c_timed, c_zoomed) = (cold(0), cold(1), cold(2));
    println!(
        "cold: open {c_open:9.1} ms   series timeline {c_timed:9.1} ms   summaries {c_zoomed:9.1} ms   first look {:.1} ms",
        c_open + c_timed + c_zoomed
    );
    // what each step of a cold first look reads: read calls, and bytes from the disk
    crate::cold::drop_cache(dir.path())?;
    let mut steps = Vec::new();
    let mut before = crate::cold::reads();
    let mut step = |label: &'static str| {
        let now = crate::cold::reads();
        steps.push(format!("{label} {} reads, {} KiB", now.0 - before.0, (now.1 - before.1) >> 10));
        before = now;
    };
    let r = open();
    step("open");
    r.chain_of(id).series_timeline(id)?;
    step("timeline");
    r.chain_of(id).series_summaries(id, level, all.clone())?;
    step("summaries");
    println!("cold reads: {}", steps.join("   "));
    // what a first look asks the allocator for, freed or kept: an upper bound of what the reader holds after it
    let looked = crate::allocs::count(|| {
        let r = open();
        r.chain_of(id).series_timeline(id).expect("timeline");
        r.chain_of(id).series_summaries(id, level, all.clone()).expect("summaries");
        std::hint::black_box(&r);
    });
    println!(
        "first list: {:.1} ms; open per entry {:.0} ns; first look allocates {looked}",
        opened + timed + zoomed,
        opened * 1e6 / found as f64
    );
    Ok(())
}
