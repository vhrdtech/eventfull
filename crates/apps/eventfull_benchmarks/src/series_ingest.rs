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
use eventfull_store::{CloseAs, RunOptions, SeriesChain};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::{Magnitude, Ratio64};
use shrink_wrap::prelude::UNib32;
use ww_tape::{Codec, DimensionOwned, Element, GridDefOwned, SampleShape, SyncPolicy, TrackDefOwned, TrackKindOwned};
use ww_tape_summary::{SeriesStats, SeriesSummarySpec};
use ww_version::{FullVersionOwned, VersionOwned};

/// Bytes of samples each case writes.
const BYTES: usize = 2 << 30;
/// Bytes of a piece, the run writer's default.
const PIECE_BYTES: u64 = 256 << 20;
/// Frames a driver hands over at a time.
const BATCH_FRAMES: usize = 16 * 1024;

pub(crate) fn record(seed: u64) -> RunRecordOwned {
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
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    }
}

pub(crate) fn def(shape: SampleShape, summaries: bool) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(1),
        key: ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name("iq")]),
        clock: ww_tape::ClockNum::new(1),
        dimensions: vec![DimensionOwned { name: "input".into(), value: "rx".into() }],
        items: ww_tape::ItemsOwned::Numbers { element: shape.element, unit: None },
        label: "iq".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Series(GridDefOwned {
            channels: UNib32(shape.channels),
            // 8 ns per sample on a 1 GHz clock: 125 MS/s, 500 MB/s of complex i16
            period: Ratio64::new(8, 1).expect("positive"),
            scale: Magnitude::ONE,
            summaries: summaries.then(|| SeriesSummarySpec {
                base_shift: 10,
                stats: SeriesStats::all(shape.element),
                clip: None,
            }),
            media: None,
            axes: Vec::new(),
        }),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// A seeded noise of `n` values, as an ADC gives: small steps around zero.
pub(crate) fn noise_i16(n: usize) -> Vec<i16> {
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

/// `n` seeded random bytes: what no compression shrinks.
fn random_bytes(n: usize) -> Vec<u8> {
    let mut x = 0x9e37_79b9_7f4a_7c15u64;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 56) as u8
        })
        .collect()
}

/// MB/s of sample bytes for `total` values of `batch` pushed batch by batch into one series of `shape`, the run's files
/// written with `options`, with the seconds of the pushes and of the finish (the last seal, syncs and renames).
fn one<T: ww_tape::Sample + Send + Sync + 'static>(
    scratch: &str,
    options: RunOptions,
    shape: SampleShape,
    codec: Codec,
    summaries: bool,
    batch: &[T],
    total: usize,
) -> Result<(f64, f64, f64), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in(scratch)?;
    let mut w = crate::run_file::create(dir.path(), &record(1), options)?;
    w.add_clock(&Clock::with_tick_resolution(
        ClockKey(1),
        ClockOrigin::Boot,
        Rate::new(Magnitude::pow10(9)),
        "host".into(),
    )?)?;
    let mut s = w.add_series_track(&def(shape, summaries), Tick(0), Some(codec), SeriesChain::Own)?;
    let start = Instant::now();
    let mut done = 0;
    while done < total {
        s.push_samples(batch)?;
        done += batch.len();
    }
    drop(s);
    let pushed = start.elapsed().as_secs_f64();
    w.close(CloseAs::Closed)?;
    let secs = start.elapsed().as_secs_f64();
    Ok(((done * size_of::<T>()) as f64 / secs / 1e6, pushed, secs - pushed))
}

/// MB/s of plain writes of [BYTES] of noise into `scratch`, without the ingest path: 1 MiB synced only at the end, as `dd
/// conv=fdatasync` does, synced every second on the writing thread, as the run writer's default policy, and 1 MiB plus
/// 300 bytes, a chunk block's length, so writes start off page boundaries.
fn disk(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    for (extra, every_s) in [(0, None), (0, Some(1.0)), (300, Some(1.0))] {
        // incompressible, as a file system that compresses (btrfs compress=zstd) would write constant bytes for free
        let block = random_bytes((1 << 20) + extra);
        let dir = tempfile::tempdir_in(scratch)?;
        let mut f = std::fs::File::create(dir.path().join("w"))?;
        let start = Instant::now();
        let mut synced = Instant::now();
        let mut sync_s = 0.0;
        for _ in 0..BYTES / block.len() {
            f.write_all(&block)?;
            if every_s.is_some_and(|s| synced.elapsed().as_secs_f64() >= s) {
                let t = Instant::now();
                f.sync_data()?;
                sync_s += t.elapsed().as_secs_f64();
                synced = Instant::now();
            }
        }
        let t = Instant::now();
        f.sync_data()?;
        sync_s += t.elapsed().as_secs_f64();
        let secs = start.elapsed().as_secs_f64();
        let how = if every_s.is_some() {
            "synced every 1 s"
        } else {
            "synced at the end"
        };
        println!(
            "disk  plain writes of 1 MiB + {extra:>3} B, {how:<17} {:6.0} MB/s, {sync_s:4.1} s of {secs:4.1} s in sync",
            BYTES as f64 / secs / 1e6
        );
    }
    Ok(())
}

/// Microseconds per 1 MiB chunk of complex i16 in each stage of a seal: the sample codec, ww_tape's chunk block
/// (copy and CRCs), and a file write of the block.
fn stages(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    use std::io::Write;
    const REPS: usize = 256;
    let shape = SampleShape::scalar(ww_tape::ElementDesc::of(Element::ComplexI16));
    let xs = noise_i16(512 << 10);
    let frames = xs.len() / 2;
    let time = |f: &mut dyn FnMut()| {
        let t = Instant::now();
        for _ in 0..REPS {
            f();
        }
        t.elapsed().as_secs_f64() * 1e6 / REPS as f64
    };
    for (name, codec) in [("raw", Codec::RAW), ("delta", Codec::DELTA)] {
        let mut column = vec![0u8; ww_tape::samples::max_encoded_len(codec, shape, frames).map_err(|e| format!("{e:?}"))?];
        let mut len = 0;
        let enc = time(&mut || len = ww_tape::samples::encode(codec, shape, &xs, &mut column).expect("encodes"));
        println!("stage encode {name:<5} {enc:7.1} us per MiB");
        let spec = ww_tape::ColumnSpec { kind: ww_tape::ColumnKind::Samples, codec, param: 0, len };
        let head = ww_tape::ChunkHead {
            kind: ww_tape::BlockKind::Series,
            track_id: ww_tape::TrackId::new(1),
            track_number: ww_tape::TrackNum::MIN,
            first_item: ww_tape::ItemNum::ZERO,
            count: frames as u32,
            first_tick: 0,
            last_tick: (frames as u64).cast_signed() - 1,
            latest_end: (frames as u64).cast_signed() - 1,
            time_mode: 0,
            end_mode: ww_tape::EndMode::Absent,
            grid: Some(ww_tape::SeriesGrid::start(0, 0, ww_tape::Magnitude::ONE)),
            tile: ww_tape::TileCoords::NONE,
            level: 0,
        };
        let col = column.get(..len).ok_or("column")?;
        let mut block = vec![0u8; ww_tape::chunk::chunk_len(&head, &[spec], 0)];
        let id = ww_tape::BlockId { session: ww_tape::SessionTag::NONE, seq: 1 };
        let blk = time(&mut || {
            ww_tape::chunk::write_chunk(&mut block, id, &head, &[(spec, col)], 0).expect("a chunk");
        });
        println!("stage block  {name:<5} {blk:7.1} us per MiB (copy, segment and block CRCs)");
        let dir = tempfile::tempdir_in(scratch)?;
        let mut f = std::fs::File::create(dir.path().join("w"))?;
        let wr = time(&mut || f.write_all(&block).expect("written"));
        println!("stage write  {name:<5} {wr:7.1} us per MiB ({scratch})");
    }
    Ok(())
}

pub(crate) fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    stages(scratch)?;
    disk(scratch)?;
    println!(
        "== series ingest, one handle in its own chain, {BATCH_FRAMES} frames a push, {} MiB per case",
        BYTES >> 20
    );
    let iq = SampleShape::scalar(ww_tape::ElementDesc::of(Element::ComplexI16));
    let iq_batch = noise_i16(2 * BATCH_FRAMES);
    let scalar = SampleShape::scalar(ww_tape::ElementDesc::of(Element::I32));
    let i32_batch: Vec<i32> = noise_i16(BATCH_FRAMES).into_iter().map(i32::from).collect();
    for (name, codec) in [("raw", Codec::RAW), ("delta", Codec::DELTA)] {
        for summaries in [false, true] {
            let (mb, push_s, finish_s) = one(scratch, RunOptions::deterministic(), iq, codec, summaries, &iq_batch, BYTES / 2)?;
            println!("complex i16 {name:<5} summaries {summaries:<5} {mb:8.0} MB/s, pushes {push_s:4.1} s, finish {finish_s:4.1} s");
            let (mb, push_s, finish_s) = one(scratch, RunOptions::deterministic(), scalar, codec, summaries, &i32_batch, BYTES / 4)?;
            println!("i32         {name:<5} summaries {summaries:<5} {mb:8.0} MB/s, pushes {push_s:4.1} s, finish {finish_s:4.1} s");
        }
    }
    // the default syncs every second on the writing thread: on a disk, the writer waits for each sync
    // each piece cut syncs the piece it ends and the new file's folder
    for (cut, how) in [(PIECE_BYTES, "pieces of 256 MiB"), (0, "one piece")] {
        let o = RunOptions {
            sync: SyncPolicy::None,
            cut: ww_tape::CutPolicy {
                bytes: exact_units::Bytes::new(cut),
                chunks: exact_units::Count::new(0),
                interval: None,
                carry_multiple: 0,
            },
            ..RunOptions::deterministic()
        };
        let (mb, push_s, finish_s) = one(scratch, o, iq, Codec::RAW, true, &iq_batch, BYTES / 2)?;
        println!(
            "complex i16 raw   summaries true  {mb:8.0} MB/s, pushes {push_s:4.1} s, finish {finish_s:4.1} s, sync at the finish, {how}"
        );
    }
    Ok(())
}
