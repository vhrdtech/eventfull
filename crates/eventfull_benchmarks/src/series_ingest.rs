//! Ingest of one high-rate series through its handle: bytes of samples per second on one core.
//!
//! One `SeriesWriter` in a chain of its own takes complex i16 samples (one channel, 4 bytes a frame, the target of
//! time-storage.md: 500 MB/s on one core) in batches of a driver's buffer, in a scratch folder. The cases vary the
//! sample codec (raw, delta) and the summaries (none, every statistic), and an `i32` scalar series beside it shows
//! the cost per byte at a wider element. Time counts from the first push to the finish, so the seal of the last
//! chunk and the file writes are in it; the page cache takes the writes, so the folder's disk is not what is measured
//! unless the run is longer than the cache.

use std::time::Instant;

use eventfull_core::{ProducerOwned, RunRecordOwned};
use eventfull_store::{RunOptions, RunWriter, SeriesChain};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::summary::{SeriesStats, SeriesSummarySpec};
use ww_tape::{Codec, DimensionOwned, Element, SampleShape, SeriesDefOwned, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

/// Bytes of samples each case writes.
const BYTES: usize = 2 << 30;
/// Frames a driver hands over at a time.
const BATCH_FRAMES: usize = 16 * 1024;

fn record(seed: u64) -> RunRecordOwned {
    RunRecordOwned {
        producer: ProducerOwned {
            id: "bench".into(),
            version: FullVersionOwned::new("eventfull_benchmarks".into(), VersionOwned::new(0, 1, 0)),
            git_sha: format!("{seed:x}"),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
    }
}

fn def(shape: SampleShape, summaries: bool) -> TrackDefOwned {
    TrackDefOwned {
        number: UNib32(1),
        key: ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name("iq")]),
        clock: UNib32(1),
        dimensions: vec![DimensionOwned { name: "input".into(), value: "rx".into() }],
        api: FullVersionOwned::new("bench".into(), VersionOwned::new(1, 0, 0)),
        bundle: vec![],
        path: vec![UNib32(1)],
        keys: vec![],
        item: None,
        label: "iq".into(),
        sticky: true,
        kind: TrackKindOwned::Series(SeriesDefOwned {
            sample: None,
            shape,
            // 8 ns per sample on a 1 GHz clock: 125 MS/s, 500 MB/s of complex i16
            period: Ratio64::new(8, 1).expect("positive"),
            scale: Magnitude::ONE,
            summaries: summaries.then(|| SeriesSummarySpec {
                base_shift: 10,
                stats: SeriesStats::all(shape.element),
                clip: None,
            }),
            media: None,
        }),
    }
}

/// A seeded noise of `n` values, as an ADC gives: small steps around zero.
fn noise_i16(n: usize) -> Vec<i16> {
    let mut x = 0x2545_f491_4f6c_dd1du64;
    let mut acc = 0i16;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            acc = acc.wrapping_add((x & 0xff) as i16 - 128) / 2;
            acc
        })
        .collect()
}

/// MB/s of sample bytes for `total` values of `batch` pushed batch by batch into one series of `shape`.
fn one<T: ww_tape::Sample + Send + 'static>(
    scratch: &str,
    shape: SampleShape,
    codec: Codec,
    summaries: bool,
    batch: &[T],
    total: usize,
) -> Result<f64, Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(scratch)?;
    let mut w = RunWriter::create(dir.path(), &record(1), RunOptions::deterministic())?;
    w.add_clock(&Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)?;
    let mut s = w.add_series_track(&def(shape, summaries), Tick(0), codec, SeriesChain::Own)?;
    let start = Instant::now();
    let mut done = 0;
    while done < total {
        s.push_samples(batch)?;
        done += batch.len();
    }
    drop(s);
    w.finish()?;
    let secs = start.elapsed().as_secs_f64();
    Ok((done * size_of::<T>()) as f64 / secs / 1e6)
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "== series ingest, one handle in its own chain, {BATCH_FRAMES} frames a push, {} MiB per case",
        BYTES >> 20
    );
    let iq = SampleShape::scalar(Element::ComplexI16);
    let iq_batch = noise_i16(2 * BATCH_FRAMES);
    let scalar = SampleShape::scalar(Element::I32);
    let i32_batch: Vec<i32> = noise_i16(BATCH_FRAMES).into_iter().map(i32::from).collect();
    for (name, codec) in [("raw", Codec::RAW), ("delta", Codec::DELTA)] {
        for summaries in [false, true] {
            let mb = one(scratch, iq, codec, summaries, &iq_batch, BYTES / 2)?;
            println!("complex i16 {name:<5} summaries {summaries:<5} {mb:8.0} MB/s");
            let mb = one(scratch, scalar, codec, summaries, &i32_batch, BYTES / 4)?;
            println!("i32         {name:<5} summaries {summaries:<5} {mb:8.0} MB/s");
        }
    }
    Ok(())
}
