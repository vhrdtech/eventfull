//! Benchmarks of event time representations: candidate codecs for the start ticks of a sealed chunk, measured on
//! generated and real workloads.
//!
//! - `run DATA_DIR [--quick] [WORKLOAD]`: bytes per event and operation times of every codec, per workload
//!   (`CHUNK=N` sets the chunk size, default 4096). Real captures in DATA_DIR are used when present, else skipped.
//! - `live [WINDOW]`: live append with a reorder window and a reader beside the writer.
//! - `simd`: bit layouts of a group of 128 residuals, with run-time and const widths, then hand-written AVX-512
//!   kernels (8 and 16 lanes, horizontal) and hand-written AVX2 horizontal kernels on groups stored back to back,
//!   where the CPU has the features.
//!   On aarch64, hand-written NEON kernels (horizontal, interleaved) instead.
//! - `blocking [SCRATCH]`: latency of every push, read and wake, p50 to max, with seals, syncs and cuts in them
//!   (`N=` sets the pushes, default 10 M).
//! - `widths DATA_DIR`: how many groups need more than 32 bits.
//! - `series-ingest [SCRATCH]`: MB/s of one high-rate series through its handle, by codec and summaries.
//! - `series-read [SCRATCH]`: summary nodes and samples of a finished series per frame, reader kept or new.
//! - `events-open [SCRATCH]`: the open, `event_reads` and the first get, count and segments of a fresh reader over
//!   about a million chunks, warm and cold (`CHUNKS=`).
//! - `series-open [SCRATCH]`: the open, the series timeline and a zoomed-out lane's summaries of a fresh reader over
//!   about a million index entries (`CHUNKS=`, `GAPS=`).
//! - `series-lane [SCRATCH [HOURS]]`: a series lane's frame (layout, painting, tessellation) over a 10 h, 48 kHz,
//!   three channel track at five zooms.
//! - `heatmap-lane [SCRATCH [SECONDS [power]]]`: a heat-map lane's frame (layout, painting) over a 45 s spectrogram of
//!   192 kHz audio at 1920 points: the first frame, pans and zooms; `power` the f32 form with space overviews.
//! - `spectrogram [SCRATCH [SECONDS]]`: the spectrogram producer's time per input sample at FFT 256, 1024 and 4096
//!   points, Scopewright's STFT at overlap 50 % and 75 %, both engines, 1 and 8 threads; the engine alone beside it.
//! - `series-sweep [SCRATCH [HOURS]]`: the store's series columns over every octave of window, warm and cold.
//! - `selfperf [SCRATCH]`: the self-performance recorder's time and bytes per 60 Hz frame, on and off.
//! - `memory-run [--writer] [BOUND_MIB [perf|high]]`: a self-perf recording kept in memory at a bound (32 MiB) and a
//!   rate (self-perf's): a follow's time at a drop, at a cut and else, and the resident set until it is flat, also
//!   with a reader that stops following (`--writer`: the writer alone).
//! - `keep-rules [holes|late|push]`: questions over up to 100 000 holes that keep rules left, ns each, entry bytes of late items, and MB/s of samples
//!   pushed into a project in memory.
//! - `keep-soak DIR [SECONDS | check] [--window-on-disk] [--slow-judge]`: a series under a keep rule recorded at a rate, a row
//!   a minute, then read back bit for bit (`keep_soak.rs` has the settings).
//! - `summary-kernel`: a single-pass summary kernel for complex i16 nodes against ww_tape's `SeriesSummaries::push`.
//! - `repeating`: the store's repeat finder on 10 M items at depth 4 and 64, against the time budgets its tests had.
//! - `bank [SCRATCH]`: a simulation of 10,000 signals as a bank of digital signals (CORE-284): time to write a change,
//!   size, open, and columns of the whole run.
//! - `signals [SCRATCH]`: 100 M changes read through eight signals joined, in memory, as series of bits and in a bank, ns and
//!   allocations each against a budget of 25 ns (`CHANGES=` sets the count).
//! - `gpu-lanes [FRAMES] [--software | --any] [--save DIR]`: series and event lanes drawn by `eventfull_gpu` in a paint
//!   callback, headless: CPU, tessellation, prepare and GPU time, bytes uploaded, draw calls, instances; on the GPU, a
//!   CPU adapter (`--software`; `LIBGL_ALWAYS_SOFTWARE=1` for llvmpipe), or the tests' pick.
//! - `event-rows [EVENTS]`: overlapping items in rows (TL-199): a lane without overlaps laid out with and without the
//!   row index a widget lends it, and the walk into rows and the layout in rows of a track of 1 M overlapping spans.
//! - `view-bins [EVENTS [LANES]]`: a frame of 100 event lanes over a 10 M event track at full zoom-out from the view
//!   cache of bins (TL-91): first build, warm, against the store's segments, a pan and a zoom.
//! - `widget [SCRATCH [EVENTS [HOURS]]]`: the timeline widget over a store (TL-92), headless: a 10 M event track and a
//!   10 h series panned, a bank of 256 signals with 10 M changes (TL-394), 100 visible tracks at full zoom-out, 5000 plain series in a live run, 60 event tracks
//!   being written; first build, the frame and its layout, allocations (`CASE=` names one case).
//! - `dataset-plot`: a plot of a table of a million rows and a map of a grid of 4096 by 4096 cells (DATA-3, DATA-4):
//!   the whole read, zooms, and the layout alone.
//! - `paths-open [SCRATCH]`: a project of up to a million paths, opened, listed, edited (CORE-236).
//! - `datasets [SCRATCH]`: bytes and time of 1000 tables of 20 rows, a run each (DATA-1), against as many bytes put
//!   as values of paths (`TABLES=`, `ROWS=`).
//! - `render`: per-pixel counts and flags for one widget lane, three methods.
//! - `event-reads [SCRATCH]`: reads on packed chunks and item tree levels of a written run, checked against the
//!   items and timed, 10 M events per workload (`N=` sets the count).
//! - `relations [SCRATCH]`: relation values per push and lookups by value on a finished run, checked and timed,
//!   10 M items (`N=` sets the count).
//! - `state-at [SCRATCH]`: a state track of 1 M puts on a closed run: the open, a fresh reader's first `state_at`, warm
//!   `state_at` and the whole item list (`N=` sets the count).
//! - `refresh-cost [SCRATCH]`: a run grown round by round under a held reader: its refresh and a frame's reads of an
//!   events, a state and a series track at growing lengths, and what its caches took per refresh (CORE-199).
//! - `history [SCRATCH] [TABLE]`: opens of a project against the runs removed from it, a track's layers and coverage against
//!   its puts, an open to read and a catalogue against the runs, questions asked of an unchanged store ([history]).
//! - `many-runs [SCRATCH]`: a run begun, written, closed and put by one open store at 100, 1,000 and 4,000 runs (`RUNS=`), and the
//!   timeline asked for after it: time and bytes read of each step (CORE-289).
//! - `inputs [SCRATCH]`: items read through a run's writer from a source in the same process, its lineage kept and
//!   not, over chunk sizes and up to 512 Ki items (`N=` sets the largest count).
//! - `lineage [SCRATCH]`: `context_at` and `read_by` per call against the runs in the root, and `verify_lineage` per
//!   source item, overview and strict, 1 Mi items (`N=` sets the count).
//! - allocations: `event-lane`, `series-lane`, `series-sweep`, `series-read` and `gpu-lanes` also print allocations and
//!   bytes allocated per frame, warm and cold (`allocs.rs`; `gpu-lanes` counts every thread, the driver's too).
//! - `media-read [FILE]`: every frame of a video read through `eventfull_ffmpeg` on the CPU and each GPU decoder
//!   that opens, frames per second and the factor over real time; without FILE a synthetic 1080p60 H.264 recording.
//! - `live-stream [FILE [MINUTES]]`: a live stream kept in memory and played 45 s behind its edge: the first picture, taking
//!   it in, what is held, 20 s of play in real time on each decoder. FILE is one segment, sent over and over.
//! - `frame-index [FILE]`: a video's frame index by a packet scan, frames per second and the factor over real time;
//!   without FILE a synthetic 4 h 720p variable-rate recording, a missing FILE written first and kept.
//! - `packet-index [SCRATCH]`: a video packet track's frame index read on demand from its keys against a scan of
//!   every packet, one hour of 60 fps: open, open to the first frame and to a seek, seeks (`PAYLOAD=` bytes a packet).
//! - `picture-lane [SCRATCH]`: a picture lane over a video packet track's frame index, four hours of 60 fps, windows of
//!   4 s, 600 s and the whole: the first layout, until every frame laid out is read, warm; no read on the caller.
//! - `packet-seek [SCRATCH]`: a seek of a closed run's packet tracks as a decoder's source, to its first packet, on
//!   one hour and on six hours of 60 fps: median, p99 and maximum (`PAYLOAD=` bytes a packet).
//! - `remote-look [SCRATCH]`: a project of 1 GiB read from another PC: bytes, requests and round trips of its opening, the whole
//!   length in the timeline, zooms, packets played and a copy (`MIB=`, `LATENCY_MS=`).
//!   `RUNS=` gives a project of many runs over `LANES=` lanes: its opening, the first lane and all lanes.
//! - `block-feed [SCRATCH] [PROGRAM]`: a block feed into a module over its pipes, calls beside it, a live item's delay,
//!   recording with a stuck reader; PROGRAM is `module_feed`, by default the one beside this binary.
//! - `reader-tracks [SCRATCH [CASE]]`: an hour of sound brought in by a reader, in the app and confined, by small and large reads,
//!   into a run and dropped, with the CPU time of both; the reader is `trial_takes` beside this binary.
//! - `export-blocks [SCRATCH] [MIB]`: a recording into a file through a confined export module, by columns and by blocks,
//!   with the peak memory of both programs; the module is `export_trial` beside this binary.
//! - `capture-timer OUT SECS`, `import-journal IN OUT`: make the real captures.
#![expect(clippy::indexing_slicing, reason = "bench loops index buffers whose bounds the code itself sets")]
#![expect(clippy::print_stdout, reason = "a bench binary: each bench prints its own report as it runs")]

mod alloc_survey;
mod allocs;
mod bank;
mod bits;
mod block_feed;
mod blocking;
mod codec;
mod cold;
mod data;
mod dataset_plot;
mod datasets;
mod dhat_top;
mod event_lane;
mod event_reads;
mod event_rows;
mod events_open;
mod export_blocks;
mod frame_index;
mod gpu_lanes;
mod heatmap_lane;
mod history;
mod inputs;
mod keep_rules;
mod keep_soak;
mod late_items;
mod lineage;
mod live;
mod live_stream;
mod many_runs;
mod media_read;
mod memory_run;
mod packet_index;
mod packet_seek;
mod painting;
mod paths_open;
mod picture_lane;
mod project_open;
mod read_path;
mod reader_tracks;
mod refresh_cost;
mod relations;
mod remote_look;
mod render;
mod repeating;
mod ruler;
mod run_file;
mod selfperf;
mod series_ingest;
mod series_lane;
mod series_open;
mod series_read;
mod series_sweep;
mod signals;
mod simd;
mod simd_avx2;
mod simd_avx512;
#[cfg(target_arch = "aarch64")]
mod simd_neon;
mod spectrogram;
mod state_at;
mod store_live;
mod store_open;
mod store_overlap;
mod summary_kernel;
mod tape_defs;
mod timing;
mod track;
mod view_bins;
mod widget;
mod xy_film;
mod xy_view;

use codec::{
    Codec, Delta128, DeltaVar, Dod128, DodVar, Durations, EliasFano, Fixed, For128, Lin64, Lin128, Lin256, LinC128, LinC256, Raw, end_sizes,
};
use data::{Rng, Workload};
use std::hint::black_box;
use std::path::Path;
use std::time::Instant;
use track::Track;

const Q: usize = 1 << 20;

/// Best of three runs, ns per call of `f`.
fn ns_per(iters: usize, mut f: impl FnMut(usize) -> u64) -> f64 {
    let mut best = f64::MAX;
    for _ in 0..3 {
        let t = Instant::now();
        let mut acc = 0u64;
        for i in 0..iters {
            acc = acc.wrapping_add(f(i));
        }
        black_box(acc);
        best = best.min(t.elapsed().as_nanos() as f64 / iters as f64);
    }
    best
}

struct Queries {
    idx: Vec<usize>,
    ts: Vec<i64>,
}

fn queries(v: &[i64]) -> Queries {
    let mut r = Rng::new(42);
    let n = v.len();
    let (lo, hi) = (v[0], v[n - 1]);
    let idx = (0..Q).map(|_| (r.next_u64() % n as u64) as usize).collect();
    // half uniform over the time range (a viewport), half near an item (a click on data)
    let ts = (0..Q)
        .map(|k| {
            if k % 2 == 0 {
                r.range(lo, hi)
            } else {
                v[(r.next_u64() % n as u64) as usize] + r.range(-1000, 1000)
            }
        })
        .collect();
    Queries { idx, ts }
}

/// 2001 column edges over `[t0, t1)`: the widget's per-frame boundary search. Returns the sum of counts.
fn frame<C: Codec>(t: &Track<C>, t0: i64, t1: i64) -> u64 {
    let mut prev = t.lower_bound(t0);
    let mut sum = 0u64;
    for k in 1..=2000i64 {
        let e = t.lower_bound(t0 + ((t1 - t0) as i128 * k as i128 / 2000) as i64);
        sum += (e - prev) as u64;
        prev = e;
    }
    sum
}

fn run_codec<C: Codec>(w: &Workload, chunk: usize, q: &Queries, quick: bool) {
    let v = &w.starts;
    let n = v.len();
    let t = Instant::now();
    let tr: Track<C> = Track::build(v, chunk);
    let enc_ns = t.elapsed().as_nanos() as f64;
    let seal_us = enc_ns / tr.chunks.len() as f64 / 1000.0;
    let bpe = tr.bytes() as f64 / n as f64;
    // correctness spot checks against the raw sequence
    for k in 0..2000 {
        let i = q.idx[k];
        assert_eq!(tr.get(i), v[i], "{} get {i}", C::NAME);
        let ts = q.ts[k];
        assert_eq!(tr.lower_bound(ts), v.partition_point(|&x| x < ts), "{} lower_bound {ts}", C::NAME);
    }
    let iters = if quick { Q / 8 } else { Q };
    let get = ns_per(iters, |k| tr.get(q.idx[k]) as u64);
    let lb = ns_per(iters, |k| tr.lower_bound(q.ts[k]) as u64);
    let la = ns_per(iters, |k| tr.last_at_or_before(q.ts[k]).unwrap_or(0) as u64);
    let span = 100_000.min(n);
    let starts: Vec<usize> = q.idx.iter().take(16).map(|&i| i.min(n - span)).collect();
    let fwd = ns_per(starts.len(), |k| {
        let mut s = 0u64;
        tr.for_each(starts[k], starts[k] + span, &mut |x| s = s.wrapping_add(x as u64));
        s
    }) / span as f64;
    let rev = ns_per(starts.len(), |k| {
        let mut s = 0u64;
        tr.for_each_rev(starts[k], starts[k] + span, &mut |x| s = s.wrapping_add(x as u64));
        s
    }) / span as f64;
    let mut sum = 0u64;
    tr.for_each(0, n, &mut |x| sum = sum.wrapping_add(x as u64));
    assert_eq!(sum, v.iter().fold(0u64, |a, &x| a.wrapping_add(x as u64)), "{} for_each", C::NAME);
    let f_all = ns_per(8, |_| frame(&tr, v[0], v[n - 1] + 1)) / 1000.0;
    let w1 = (n / 100).max(1);
    let f_1 = ns_per(8, |_| frame(&tr, v[n / 2 - w1 / 2], v[n / 2 + w1 / 2])) / 1000.0;
    let cnt = ns_per(iters / 2, |k| {
        let (a, b) = (q.ts[2 * k].min(q.ts[2 * k + 1]), q.ts[2 * k].max(q.ts[2 * k + 1]));
        (tr.lower_bound(b) - tr.lower_bound(a)) as u64
    });
    println!(
        "  {:<18} {:>6.3} B/ev | seal {:>7.1} us/chunk ({:>5.1} ns/ev) | get {:>5.1} | lb {:>5.1} | last<= {:>5.1} | count {:>5.1} ns | fwd {:>5.2} rev {:>5.2} ns/ev | frame all {:>6.1} 1% {:>6.1} us",
        C::NAME,
        bpe,
        seal_us,
        enc_ns / n as f64,
        get,
        lb,
        la,
        cnt,
        fwd,
        rev,
        f_all,
        f_1
    );
}

fn run_all(w: &Workload, chunk: usize, quick: bool) {
    let v = &w.starts;
    let n = v.len();
    let ooo = v.windows(2).filter(|p| p[1] < p[0]).count();
    println!("\n== {} ({}), n = {n}, chunk = {chunk}, out of order pairs = {ooo}", w.name, w.source);
    let q = queries(v);
    // warm-up: page faults and frequency ramp land here, not on the first codec
    black_box(Track::<Raw>::build(v, chunk).bytes());
    run_codec::<Raw>(w, chunk, &q, quick);
    run_codec::<Fixed>(w, chunk, &q, quick);
    run_codec::<For128>(w, chunk, &q, quick);
    run_codec::<Lin64>(w, chunk, &q, quick);
    run_codec::<Lin128>(w, chunk, &q, quick);
    run_codec::<Lin256>(w, chunk, &q, quick);
    run_codec::<LinC128>(w, chunk, &q, quick);
    run_codec::<LinC256>(w, chunk, &q, quick);
    run_codec::<Delta128>(w, chunk, &q, quick);
    run_codec::<Dod128>(w, chunk, &q, quick);
    run_codec::<DeltaVar>(w, chunk, &q, quick);
    run_codec::<DodVar>(w, chunk, &q, quick);
    run_codec::<EliasFano>(w, chunk, &q, quick);
    // the plan's column without a skip index
    let nos: usize = v.chunks(chunk).map(DodVar::encode).map(|c| c.bytes() - c.skip_bytes()).sum();
    println!("  dod-varint, no skip index: {:.3} B/ev", nos as f64 / n as f64);
    if let Some(e) = &w.ends {
        ends_report(v, e, chunk);
    }
}

fn ends_report(s: &[i64], e: &[i64], chunk: usize) {
    let n = s.len() as f64;
    let (mut raw, mut dur, mut same, mut same_ok, mut abs_ok) = (0, 0, 0, 0usize, 0usize);
    let chunks = s.chunks(chunk).zip(e.chunks(chunk));
    let nc = s.len().div_ceil(chunk);
    for (cs, ce) in chunks {
        let z = end_sizes(cs, ce);
        raw += z.raw;
        dur += z.durations;
        if let Some(x) = z.same_as_next {
            same += x;
            same_ok += 1;
        }
        if z.absent.is_some() {
            abs_ok += 1;
        }
    }
    let d: Vec<i64> = s.iter().zip(e).map(|(a, b)| b - a).collect();
    let max_d = *d.iter().max().expect("non-empty");
    let dc = Durations::encode(&d);
    let mut r = Rng::new(9);
    let idx: Vec<usize> = (0..Q).map(|_| (r.next_u64() % s.len() as u64) as usize).collect();
    let get = ns_per(Q, |k| dc.get(idx[k]) as u64);
    println!(
        "  ends: raw {:.3} B/ev | durations FOR-bp128 {:.3} B/ev (get {:.1} ns, max duration {} ticks) | same-as-next-start in {same_ok}/{nc} chunks{} | instants in {abs_ok}/{nc} chunks",
        raw as f64 / n,
        dur as f64 / n,
        get,
        max_d,
        if same_ok == nc {
            format!(" ({:.4} B/ev)", same as f64 / n)
        } else {
            String::new()
        }
    );
}

fn many_tracks(chunk_framing: usize) {
    println!("\n== many-tracks (1000 tracks x 100 events, gaps 1 us-1 s log-uniform, one chunk per track)");
    let tracks: Vec<Vec<i64>> = (0..1000).map(data::small_track).collect();
    fn one<C: Codec>(tracks: &[Vec<i64>], framing: usize) {
        let total: usize = tracks.iter().map(|t| C::encode(t).bytes()).sum();
        let n = tracks.len() * 100;
        println!(
            "  {:<18} {:>6.3} B/ev codec, {:>6.3} B/ev with {framing} B block framing per chunk",
            C::NAME,
            total as f64 / n as f64,
            (total + framing * tracks.len()) as f64 / n as f64
        );
    }
    one::<Raw>(&tracks, chunk_framing);
    one::<Fixed>(&tracks, chunk_framing);
    one::<For128>(&tracks, chunk_framing);
    one::<Lin128>(&tracks, chunk_framing);
    one::<LinC128>(&tracks, chunk_framing);
    one::<Delta128>(&tracks, chunk_framing);
    one::<DeltaVar>(&tracks, chunk_framing);
    one::<DodVar>(&tracks, chunk_framing);
    one::<EliasFano>(&tracks, chunk_framing);
}

/// Flags OR per column for the zoomed-out view: raw u32 flags, with an OR per 128 items to skip whole blocks.
fn flags_frame(w: &Workload, chunk: usize) {
    let v = &w.starts;
    let n = v.len();
    let mut r = Rng::new(11);
    let flags: Vec<u32> = (0..n)
        .map(|_| {
            if r.next_u64().is_multiple_of(100) {
                1 << (r.next_u64() % 8)
            } else {
                0
            }
        })
        .collect();
    let block_or: Vec<u32> = flags.chunks(128).map(|c| c.iter().fold(0, |a, &f| a | f)).collect();
    let tr: Track<Lin128> = Track::build(v, chunk);
    let or_range = |a: usize, b: usize| -> u32 {
        let mut acc = 0;
        let mut i = a;
        while i < b {
            if i.is_multiple_of(128) && i + 128 <= b {
                acc |= block_or[i / 128];
                i += 128;
            } else {
                acc |= flags[i];
                i += 1;
            }
        }
        acc
    };
    for (label, a, b) in [
        ("all", 0, n - 1),
        ("1%", n / 2, n / 2 + n / 100),
        ("0.01%", n / 2, n / 2 + n / 10_000),
    ] {
        let (t0, t1) = (v[a], v[b] + 1);
        let us = ns_per(8, |_| {
            let mut prev = tr.lower_bound(t0);
            let mut acc = 0u64;
            for k in 1..=2000i64 {
                let e = tr.lower_bound(t0 + ((t1 - t0) as i128 * k as i128 / 2000) as i64);
                acc += (e - prev) as u64 + or_range(prev, e) as u64;
                prev = e;
            }
            acc
        }) / 1000.0;
        println!(
            "  flags frame {label:>6} ({} events visible): {us:.1} us for 2000 columns (count + flags OR)",
            b - a
        );
    }
}

/// Rescale a tick by an exact fraction with floor or ceil, i128 intermediate: the once-per-query clock conversion.
#[inline(never)]
fn rescale(t: i64, num: u64, den: u64, ceil: bool) -> Option<i64> {
    let p = t as i128 * num as i128;
    let q = p.div_euclid(den as i128);
    let q = if ceil && q * den as i128 != p { q + 1 } else { q };
    i64::try_from(q).ok()
}

fn conversion() {
    let mut r = Rng::new(12);
    let ts: Vec<i64> = (0..Q).map(|_| r.range(-(1 << 60), 1 << 60)).collect();
    // a map of 1000 segments: find the segment, then b0 + (a - a0) * num / den
    let segs: Vec<(i64, i64, u64, u64)> = (0..1000).map(|k| ((k as i64 - 500) << 50, k as i64 * 7, 1_000_000_007, 1_000_000_000)).collect();
    let one = ns_per(Q, |k| rescale(ts[k], 60_000, 1_000_000_000, k & 1 == 1).unwrap_or(0) as u64);
    let mapped = ns_per(Q, |k| {
        let i = segs.partition_point(|s| s.0 <= ts[k]).saturating_sub(1);
        let (a0, b0, num, den) = segs[i];
        rescale(ts[k] - a0, num, den, false).map(|x| x + b0).unwrap_or(0) as u64
    });
    println!("\n== clock conversion: rescale by a fraction {one:.1} ns; through a 1000-segment map {mapped:.1} ns (per query edge)");
}

/// A length given in hours on the command line.
fn hours_arg(arg: Option<&String>) -> Result<Option<eventfull_time::FloatSecs>, std::num::ParseFloatError> {
    arg.map(|s| s.parse::<f64>().map(|h| eventfull_time::FloatSecs::of(h * 3600.0))).transpose()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        // export-blocks starts its module through this program, which confines itself and becomes it
        Some("relay") => {
            let code = eventfull_program_testkit::relay();
            return Err(format!("the relay did not become the module: {code:?}").into());
        }
        Some("capture-timer") => {
            let v = data::capture_timer(std::time::Duration::from_secs(args[3].parse()?));
            data::save_i64(&args[2], &v)?;
        }
        Some("import-journal") => {
            let v = data::parse_journal(&args[2])?;
            data::save_i64(&args[3], &v)?;
        }
        Some("alloc-survey") => alloc_survey::run(args.get(2).map_or(".", String::as_str))?,
        Some("dhat-top") => dhat_top::run(args.get(2).ok_or("dhat-top FILE [N]")?, args.get(3).map(|s| s.parse()).transpose()?)?,
        Some("simd") => simd::run(),
        Some("widths") => {
            let dir = &args[2];
            let ws = vec![
                data::Workload {
                    name: "journal-real",
                    source: String::new(),
                    starts: {
                        let mut v = data::load_i64(&format!("{dir}/journal_us.bin"))?;
                        v.sort_unstable();
                        v
                    },
                    ends: None,
                },
                data::load_i64(&format!("{dir}/timer_ns.bin")).map(|v| data::Workload {
                    name: "timer-real",
                    source: String::new(),
                    starts: v,
                    ends: None,
                })?,
                data::bursty(10_000_000, false),
                data::jitter(10_000_000),
                data::sparse(),
                data::spans_back_to_back(10_000_000),
                data::spans_gaps(10_000_000),
                data::spans_nested(10_000_000),
            ];
            for w in ws {
                let mut h = [0usize; 65];
                for c in w.starts.chunks(4096) {
                    for x in Lin128::encode(c).widths() {
                        h[x as usize] += 1;
                    }
                }
                let total: usize = h.iter().sum();
                let over: usize = h[33..].iter().sum();
                let max = h.iter().rposition(|&c| c > 0).unwrap_or(0);
                println!(
                    "widths {:<20} groups {total:>7}, over 32 bits {over:>6} ({:.1} %), widest {max}",
                    w.name,
                    100.0 * over as f64 / total.max(1) as f64
                );
            }
        }
        Some("render") => render::run(),
        Some("repeating") => repeating::run()?,
        Some("bank") => bank::run(args.get(2).map_or(".", String::as_str))?,
        Some("signals") => signals::run(args.get(2).map_or(".", String::as_str))?,
        Some("gpu-lanes") => {
            let pick = match (args.iter().any(|a| a == "--software"), args.iter().any(|a| a == "--any")) {
                (true, _) => gpu_lanes::Pick::Software,
                (false, true) => gpu_lanes::Pick::Any,
                (false, false) => gpu_lanes::Pick::Gpu,
            };
            let save = args.iter().position(|a| a == "--save").and_then(|k| args.get(k + 1)).map(Path::new);
            let frames = args.iter().skip(2).find_map(|a| a.parse().ok());
            gpu_lanes::run(pick, frames, save)?;
        }
        Some("dataset-plot") => dataset_plot::run()?,
        Some("datasets") => datasets::run(args.get(2).map_or(".", String::as_str))?,
        Some("paths-open") => paths_open::run(args.get(2..).unwrap_or_default())?,
        Some("ruler") => ruler::run()?,
        Some("xy-film") => xy_film::run()?,
        Some("xy-view") => xy_view::run()?,
        Some("event-lane") => event_lane::run(args.get(2).map(|s| s.parse()).transpose()?)?,
        Some("event-rows") => event_rows::run(args.get(2).map(|s| s.parse()).transpose()?)?,
        Some("view-bins") => view_bins::run(args.get(2).map(|s| s.parse()).transpose()?, args.get(3).map(|s| s.parse()).transpose()?)?,
        Some("widget") => widget::run(
            Path::new(args.get(2).map_or(".", String::as_str)),
            args.get(3).map(|s| s.parse()).transpose()?,
            hours_arg(args.get(4))?,
        )?,
        Some("block-feed") => block_feed::run(args.get(2).map_or(".", String::as_str), args.get(3).map(String::as_str))
            .map_err(|e| e as Box<dyn std::error::Error>)?,
        Some("reader-tracks") => {
            reader_tracks::run(args.get(2).map_or(".", String::as_str), args.get(3).map_or("", String::as_str))
                .map_err(|e| e as Box<dyn std::error::Error>)?;
        }
        Some("export-blocks") => {
            export_blocks::run(args.get(2).map_or(".", String::as_str), args.get(3).map(|mib| mib.parse()).transpose()?)
                .map_err(|e| e as Box<dyn std::error::Error>)?;
        }
        Some("event-reads") => event_reads::run(args.get(2).map_or(".", String::as_str))?,
        Some("events-open") => events_open::run(args.get(2).map_or(".", String::as_str))?,
        Some("series-ingest") => series_ingest::run(args.get(2).map_or(".", String::as_str))?,
        Some("series-read") => series_read::run(args.get(2).map_or(".", String::as_str))?,
        Some("series-open") => series_open::run(args.get(2).map_or(".", String::as_str))?,
        Some("series-lane") => {
            series_lane::run(Path::new(args.get(2).map_or(".", String::as_str)), hours_arg(args.get(3))?)?;
        }
        Some("heatmap-lane") => {
            let seconds = args.get(3).map(|s| s.parse::<f64>()).transpose()?.map(eventfull_time::FloatSecs::of);
            let form = if args.get(4).is_some_and(|f| f == "power") {
                heatmap_lane::Form::Power
            } else {
                heatmap_lane::Form::Compact
            };
            heatmap_lane::run(Path::new(args.get(2).map_or(".", String::as_str)), seconds, form)?;
        }
        Some("spectrogram") => {
            let seconds = args.get(3).map(|s| s.parse::<f64>()).transpose()?.map(eventfull_time::FloatSecs::of);
            spectrogram::run(Path::new(args.get(2).map_or(".", String::as_str)), seconds)?;
        }
        Some("series-sweep") => {
            series_sweep::run(Path::new(args.get(2).map_or(".", String::as_str)), hours_arg(args.get(3))?)?;
        }
        Some("selfperf") => selfperf::run(args.get(2).map_or(".", String::as_str))?,
        Some("keep-soak") => keep_soak::run(args.get(2..).unwrap_or_default())?,
        Some("keep-rules") => keep_rules::run(args.get(2).map(String::as_str))?,
        Some("memory-run") => {
            let writer = args.get(2).map(String::as_str) == Some("--writer");
            let rest = args.get(2 + usize::from(writer)..).unwrap_or_default();
            let mib = rest
                .first()
                .map(|b| b.parse::<u64>())
                .transpose()?
                .map_or(eventfull_store::MEMORY_BYTES_DEFAULT, |m| m << 20);
            let rate = rest.get(1).map(|r| r.parse::<memory_run::Rate>()).transpose()?.unwrap_or(memory_run::Rate::Perf);
            memory_run::run(!writer, mib, rate)?;
        }
        Some("media-read") => media_read::run(args.get(2).map(Path::new))?,
        Some("live-stream") => live_stream::run(
            args.get(2).map(Path::new),
            args.get(3).map(|m| m.parse().map(std::time::Duration::from_mins)).transpose()?,
        )?,
        Some("frame-index") => frame_index::run(args.get(2).map(Path::new))?,
        Some("packet-index") => packet_index::run(args.get(2).map_or(".", String::as_str))?,
        Some("picture-lane") => picture_lane::run(args.get(2).map_or(".", String::as_str))?,
        Some("remote-look") => remote_look::run(args.get(2).map_or(".", String::as_str))?,
        Some("packet-seek") => packet_seek::run(args.get(2).map_or(".", String::as_str))?,
        Some("summary-kernel") => summary_kernel::run(),
        Some("blocking") => blocking::run(args.get(2).map_or(".", String::as_str))?,
        Some("store-live") => store_live::run(args.get(2).map_or(".", String::as_str))?,
        Some("refresh-cost") => refresh_cost::run(args.get(2).map_or(".", String::as_str))?,
        Some("project-open") => project_open::run(args.get(2).map_or(".", String::as_str))?,
        Some("many-runs") => many_runs::run(args.get(2).map_or(".", String::as_str))?,
        Some("history") => history::run(args.get(2).map_or(".", String::as_str), args.get(3).map(String::as_str))?,
        Some("store-open") => store_open::run(args.get(2).map_or(".", String::as_str))?,
        Some("store-open-runs") => store_open::many(args.get(2).map_or(".", String::as_str), args.get(3).map_or("500", String::as_str))?,
        Some("store-open-file") => store_open::file(args.get(2).map_or("", String::as_str))?,
        Some("store-open-write") => store_open::write(args.get(2).map_or("", String::as_str))?,
        Some("store-open-writer") => store_open::writer(args.get(2).map_or("", String::as_str), args.get(3).map_or("1", String::as_str))?,
        Some("read-path") => read_path::run(args.get(2).map_or(".", String::as_str))?,
        Some("inputs") => inputs::run(args.get(2).map_or(".", String::as_str))?,
        Some("lineage") => lineage::run(args.get(2).map_or(".", String::as_str))?,
        Some("relations") => relations::run(args.get(2).map_or(".", String::as_str))?,
        Some("state-at") => state_at::run(args.get(2).map_or(".", String::as_str))?,
        Some("late-items") => late_items::run(args.get(2).map_or(".", String::as_str))?,
        Some("store-overlap") => store_overlap::run(args.get(2).map_or(".", String::as_str))?,
        Some("live") => live::run(args.get(2).map(|s| s.parse()).transpose()?.unwrap_or(64)),
        Some("run") => {
            let dir = &args[2];
            let quick = args.iter().any(|a| a == "--quick");
            let only: Option<&String> = args.iter().skip(3).find(|a| !a.starts_with("--"));
            let chunk = std::env::var("CHUNK").ok().and_then(|s| s.parse().ok()).unwrap_or(4096);
            let n = if quick { 1_000_000 } else { 10_000_000 };
            let mut ws: Vec<Box<dyn Fn() -> Option<Workload>>> = vec![
                Box::new(move || Some(data::bursty(n, false))),
                Box::new(move || Some(data::bursty(n, true))),
                Box::new(move || Some(data::jitter(n))),
                Box::new(move || Some(data::exact_gaps(n))),
                Box::new(move || Some(data::frames(n / 10, false))),
                Box::new(move || Some(data::frames(n / 10, true))),
                Box::new(|| Some(data::sparse())),
                Box::new(move || Some(data::spans_back_to_back(n))),
                Box::new(move || Some(data::spans_gaps(n))),
                Box::new(move || Some(data::spans_nested(n))),
            ];
            let dir2 = dir.clone();
            ws.insert(
                0,
                Box::new(move || {
                    let Ok(mut v) = data::load_i64(&format!("{dir2}/journal_us.bin")) else {
                        println!("\n== journal-real skipped: {dir2}/journal_us.bin missing");
                        return None;
                    };
                    let ooo = v.windows(2).filter(|p| p[1] < p[0]).count();
                    let mut disp = 0usize;
                    let mut maxpos = 0usize;
                    let mut s = v.clone();
                    s.sort_unstable();
                    // displacement: how far back an out-of-order item must move
                    for i in 1..v.len() {
                        if v[i] < v[i - 1] {
                            let p = v[..i].partition_point(|&x| x <= v[i]);
                            maxpos = maxpos.max(i - p);
                            disp += 1;
                        }
                        if disp > 100_000 {
                            break;
                        }
                    }
                    v = s;
                    Some(Workload {
                        name: "journal-real",
                        source: format!(
                            "systemd journal of build-1, 20 days, 1 us ticks; {ooo} out-of-order arrivals, max displacement {maxpos} items (sorted for sealing)"
                        ),
                        starts: v,
                        ends: None,
                    })
                }),
            );
            let dir3 = dir.clone();
            ws.insert(
                1,
                Box::new(move || {
                    let Ok(v) = data::load_i64(&format!("{dir3}/timer_ns.bin")) else {
                        println!("\n== timer-real skipped: {dir3}/timer_ns.bin missing");
                        return None;
                    };
                    let d: Vec<i64> = v.windows(2).map(|w| w[1] - w[0] - 1_000_000).collect();
                    let mut ds = d.clone();
                    ds.sort_unstable();
                    let pct = |p: f64| ds[((ds.len() - 1) as f64 * p) as usize];
                    Some(Workload {
                        name: "timer-real",
                        source: format!(
                            "1 ms spin-timer capture on build-1, 1 ns ticks; period error p1 {} p50 {} p99 {} p99.9 {} max {} ns",
                            pct(0.01),
                            pct(0.5),
                            pct(0.99),
                            pct(0.999),
                            ds[ds.len() - 1]
                        ),
                        starts: v,
                        ends: None,
                    })
                }),
            );
            for mk in &ws {
                let Some(w) = mk() else { continue };
                if only.is_some_and(|o| !w.name.contains(o.as_str())) {
                    continue;
                }
                run_all(&w, chunk, quick);
                if w.name == "bursty" && w.ends.is_none() {
                    flags_frame(&w, chunk);
                }
            }
            if only.is_none() {
                many_tracks(36);
                conversion();
            }
        }
        #[expect(clippy::print_stderr, reason = "the binary's usage line")]
        _ => eprintln!(
            "usage: eventfull_benchmarks run DATA_DIR [--quick] [WORKLOAD] | live [WINDOW] | capture-timer OUT SECS | import-journal IN OUT"
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every codec against the raw sequence: get, lower bound, last at or before, iteration both ways.
    fn check<C: Codec>(v: &[i64], chunk: usize) {
        let tr: Track<C> = Track::build(v, chunk);
        let mut r = Rng::new(3);
        for _ in 0..2000 {
            let i = (r.next_u64() % v.len() as u64) as usize;
            assert_eq!(tr.get(i), v[i], "{} get {i}", C::NAME);
            let t = v[i] + r.range(-2000, 2000);
            assert_eq!(tr.lower_bound(t), v.partition_point(|&x| x < t), "{} lower_bound {t}", C::NAME);
            assert_eq!(tr.last_at_or_before(t), v.partition_point(|&x| x <= t).checked_sub(1), "{}", C::NAME);
        }
        let (a, b) = (v.len() / 3, v.len() / 3 + 777);
        let mut fwd = vec![];
        tr.for_each(a, b, &mut |x| fwd.push(x));
        assert_eq!(fwd, v[a..b], "{} for_each", C::NAME);
        let mut rev = vec![];
        tr.for_each_rev(a, b, &mut |x| rev.push(x));
        rev.reverse();
        assert_eq!(rev, v[a..b], "{} for_each_rev", C::NAME);
    }

    fn all(v: &[i64]) {
        for chunk in [300, 4096] {
            check::<Raw>(v, chunk);
            check::<Fixed>(v, chunk);
            check::<For128>(v, chunk);
            check::<Lin64>(v, chunk);
            check::<Lin128>(v, chunk);
            check::<Lin256>(v, chunk);
            check::<LinC128>(v, chunk);
            check::<LinC256>(v, chunk);
            check::<Delta128>(v, chunk);
            check::<Dod128>(v, chunk);
            check::<DeltaVar>(v, chunk);
            check::<DodVar>(v, chunk);
            check::<EliasFano>(v, chunk);
        }
    }

    #[test]
    fn codecs_match_raw_on_every_workload() {
        for w in [
            data::bursty(20_000, false),
            data::jitter(20_000),
            data::exact_gaps(20_000),
            data::frames(20_000, false),
            data::frames(20_000, true),
            data::sparse(),
            data::spans_back_to_back(20_000),
            data::spans_nested(20_000),
        ] {
            all(&w.starts);
        }
    }

    #[test]
    fn end_modes_are_detected() {
        let b2b = data::spans_back_to_back(5000);
        let z = end_sizes(&b2b.starts, b2b.ends.as_ref().expect("spans"));
        assert!(z.same_as_next.is_some());
        let gaps = data::spans_gaps(5000);
        let z = end_sizes(&gaps.starts, gaps.ends.as_ref().expect("spans"));
        assert!(z.same_as_next.is_none() && z.absent.is_none());
        assert!(z.durations < z.raw);
    }

    #[test]
    fn rescale_rounds_outward() {
        assert_eq!(rescale(7, 1, 2, false), Some(3));
        assert_eq!(rescale(7, 1, 2, true), Some(4));
        assert_eq!(rescale(-7, 1, 2, false), Some(-4));
        assert_eq!(rescale(i64::MAX, 2, 1, false), None);
    }
}
