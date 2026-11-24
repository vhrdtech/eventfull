//! Reads of one finished series track: what a zoomed-out lane and a zoomed-in one ask of it per frame.
//!
//! One i16 series of [SAMPLES] samples in a chain of its own, summaries on, raw codec, written once into a scratch
//! folder. A frame is either the summary nodes of a level over the whole track (about 1600 of them, a lane's pixels
//! zoomed out) or 2000 samples from the middle (zoomed in). Each case is timed with the reader kept between frames,
//! as a view keeps it, and with a new reader each frame (the first look at a run); the medians of [REPS] frames.

use std::time::Instant;

use eventfull_store::{CloseAs, ReadMode, RunOptions, RunReader, RunWriter, SeriesChain};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use ww_tape::{Codec, Element, SampleShape};

use crate::allocs;
use crate::series_ingest::{def, noise_i16, record};

/// Samples the track holds.
const SAMPLES: usize = 32 << 20;
/// Frames each case times.
const REPS: usize = 31;
/// Nodes a zoomed-out frame asks for, about.
const NODES: u64 = 1600;
/// Samples a zoomed-in frame asks for.
const WINDOW: u64 = 2000;

/// The median of `REPS` runs of `f`, in milliseconds.
fn median_ms(mut f: impl FnMut()) -> f64 {
    let mut ms: Vec<f64> = (0..REPS)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    ms.sort_by(f64::total_cmp);
    ms[REPS / 2]
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(scratch)?;
    let shape = SampleShape::scalar(ww_tape::ElementDesc::of(Element::I16));
    let track = def(shape, true);
    let id = eventfull_store::describe::track_def_id(&track);
    let mut w = RunWriter::create(dir.path(), &record(2), RunOptions::deterministic())?;
    w.add_clock(&Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)?;
    let mut s = w.add_series_track(&track, Tick(0), Some(Codec::RAW), SeriesChain::Own)?;
    let batch = noise_i16(1 << 16);
    for _ in 0..SAMPLES / batch.len() {
        s.push_samples(&batch)?;
    }
    drop(s);
    let done = w.close(CloseAs::Closed)?;
    let open = || RunReader::open(done.dir.as_ref().expect("a folder"), ReadMode::Prefix).expect("the run opens");
    let open_allocs = |f: &dyn Fn(&RunReader)| {
        allocs::count(|| {
            let r = open();
            f(&r);
        })
    };
    let r = open();
    let level = r.chain_of(id).series_level(id, SAMPLES as u64 / NODES)?.unwrap_or(0);
    let all = 0..SAMPLES as u64;
    let mid = SAMPLES as u64 / 2;
    let window = mid..mid + WINDOW;
    let nodes = r.chain_of(id).series_summaries(id, level, all.clone())?.nodes.len();
    println!("== series reads of {SAMPLES} i16 samples in their own chain, summaries level {level} ({nodes} nodes over the track)");
    let kept = median_ms(|| {
        r.chain_of(id).series_summaries(id, level, all.clone()).expect("summaries");
    });
    let first = median_ms(|| {
        let r = open();
        r.chain_of(id).series_summaries(id, level, all.clone()).expect("summaries");
    });
    let kept_allocs = allocs::count(|| {
        r.chain_of(id).series_summaries(id, level, all.clone()).expect("summaries");
    });
    let first_allocs = open_allocs(&|r| {
        r.chain_of(id).series_summaries(id, level, all.clone()).expect("summaries");
    });
    println!("summaries {nodes:>5} nodes: reader kept {kept:8.3} ms per frame, new reader {first:8.3} ms (the open in it)");
    println!("          allocs a frame: reader kept {kept_allocs}, new reader {first_allocs}");
    let kept = median_ms(|| {
        r.chain_of(id).samples::<i16>(id, Some(window.clone())).expect("samples");
    });
    let first = median_ms(|| {
        let r = open();
        r.chain_of(id).samples::<i16>(id, Some(window.clone())).expect("samples");
    });
    let kept_allocs = allocs::count(|| {
        r.chain_of(id).samples::<i16>(id, Some(window.clone())).expect("samples");
    });
    let first_allocs = open_allocs(&|r| {
        r.chain_of(id).samples::<i16>(id, Some(window.clone())).expect("samples");
    });
    println!("samples   {WINDOW:>5} of the middle: reader kept {kept:8.3} ms per frame, new reader {first:8.3} ms (the open in it)");
    println!("          allocs a frame: reader kept {kept_allocs}, new reader {first_allocs}");
    let opened = median_ms(|| {
        open();
    });
    let whole = median_ms(|| {
        r.chain_of(id).samples::<i16>(id, Some(0..1 << 20)).expect("samples");
    });
    println!(
        "open alone {opened:8.3} ms; the first 1 Mi samples {whole:8.3} ms, {:5.2} ns per sample",
        whole * 1e6 / f64::from(1 << 20)
    );
    Ok(())
}
