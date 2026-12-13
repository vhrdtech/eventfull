//! The store's series columns over every octave of window, warm and cold (CORE-50, store read budget 1 ms).
//!
//! The track is frame 4's phase currents without a restart (`eventfull_samples::series::long_phase_run`): three `i16`
//! channels at 48 kHz for [SPAN_DEFAULT] unless the command line asks for another length. Windows of `2^k`
//! samples from 1 sample to the whole run, each from a third of the run, cut into [COLUMNS] columns: the level read,
//! the columns returned, the nodes folded a frame (a merged group counts one) and the summary blocks under them, and
//! the median and best of the read with the reader kept between frames (warm) and with a reader that read nothing yet
//! (cold); then the visit of the same nodes one by one, unfolded. Windows no level holds a column of give the samples
//! read instead, as the lane reads them there.

use std::path::Path;
use std::time::Instant;

use eventfull_samples::series::long_phase_run;
use eventfull_time::FloatSecs;

use crate::allocs;
use crate::timing::{ms, time};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// The samples' length unless the command line asks for another: an hour.
const SPAN_DEFAULT: FloatSecs = FloatSecs::of(3600.0);
/// Columns asked for: a 2000 point lane.
const COLUMNS: usize = 2000;
/// Cold frames timed per window, each on a reader opened anew.
const COLD_FRAMES: usize = 9;

pub fn run(scratch: &Path, span: Option<FloatSecs>) -> Res<()> {
    let start = Instant::now();
    let span = span.unwrap_or(SPAN_DEFAULT);
    let run = long_phase_run(scratch, 4, span)?;
    let chain = run.chain();
    let track = run.track();
    let total = (span.get() * f64::from(eventfull_datagen::series::PHASE_RATE_HZ)) as u64;
    println!(
        "== series columns of {total} samples of {} channels written in {:.1} s, {COLUMNS} columns: level, columns, nodes folded and blocks a frame; warm median (best) / cold median (best) ms; the nodes visited one by one, warm / cold best",
        run.channels(),
        start.elapsed().as_secs_f64()
    );
    // SWEEP_K times that octave alone, SWEEP_REPEAT times over (a profile's run)
    let only: Option<u32> = std::env::var("SWEEP_K").ok().map(|k| k.parse()).transpose()?;
    let repeat: usize = std::env::var("SWEEP_REPEAT").ok().map(|k| k.parse()).transpose()?.unwrap_or(1);
    let mut k = only.unwrap_or(0);
    for _ in 1..repeat {
        let len = (1u64 << k).min(total);
        let range = (total - len) / 3..(total - len) / 3 + len;
        let fresh = run.reopen()?;
        let reads = fresh.streams.get(&track).ok_or("the track")?.series_reads(track)?;
        for _ in 0..4 {
            std::hint::black_box(reads.columns(range.clone(), COLUMNS)?.stats.len());
        }
    }
    loop {
        let len = (1u64 << k).min(total);
        let from = (total - len) / 3;
        let range = from..from + len;
        let warm = chain.series_reads(track)?;
        let cols = warm.columns(range.clone(), COLUMNS)?;
        if cols.level.is_none() {
            // no level holds a column: the lane reads the samples
            let read = |reads: &eventfull_store::SeriesReads<'_, eventfull_store::ProjectPieces>| -> Res<usize> {
                Ok(reads.samples::<i16>(Some(range.clone()))?.runs.iter().map(|r| r.values.len()).sum())
            };
            read(&warm)?;
            let warm_ms = ms(time(|| {
                std::hint::black_box(read(&warm).unwrap_or_default());
            })
            .0);
            let warm_allocs = allocs::count(|| {
                std::hint::black_box(read(&warm).unwrap_or_default());
            });
            let mut cold = f64::INFINITY;
            let mut cold_allocs = Vec::with_capacity(COLD_FRAMES);
            for _ in 0..COLD_FRAMES {
                let fresh = run.reopen()?;
                let reads = fresh.streams.get(&track).ok_or("the track")?.series_reads(track)?;
                let t = Instant::now();
                cold_allocs.push(allocs::count(|| {
                    std::hint::black_box(read(&reads).unwrap_or_default());
                }));
                cold = cold.min(t.elapsed().as_secs_f64() * 1e3);
            }
            println!(
                " 2^{k:<2} {len:>10} samples: no level, samples read   {warm_ms:7.3} warm / {cold:7.3} cold (best)   allocs warm {warm_allocs}, cold {}",
                allocs::median(cold_allocs)
            );
            if only.is_some() {
                return Ok(());
            }
            k += 1;
            continue;
        }
        let nodes = cols.nodes;
        let warm_ms = ms(time(|| {
            std::hint::black_box(warm.columns(range.clone(), COLUMNS).map(|c| c.stats.len()).unwrap_or_default());
        })
        .0);
        let warm_best = best(20, || {
            std::hint::black_box(warm.columns(range.clone(), COLUMNS).map(|c| c.stats.len()).unwrap_or_default());
        });
        // the visit alone, no fold: what reading the nodes costs, warm and cold
        let visit = |reads: &eventfull_store::SeriesReads<'_, eventfull_store::ProjectPieces>| {
            if let Some(level) = cols.level {
                std::hint::black_box(reads.visit(level, cols.range.clone(), |n| {
                    std::hint::black_box(n.items);
                }))
                .ok();
            }
        };
        let visit_warm = best(20, || visit(&warm));
        let mut visit_cold = f64::INFINITY;
        for _ in 0..3 {
            let fresh = run.reopen()?;
            let reads = fresh.streams.get(&track).ok_or("the track")?.series_reads(track)?;
            let t = Instant::now();
            visit(&reads);
            visit_cold = visit_cold.min(t.elapsed().as_secs_f64() * 1e3);
        }
        let mut cold = Vec::with_capacity(COLD_FRAMES);
        let mut cold_allocs = Vec::with_capacity(COLD_FRAMES);
        for _ in 0..COLD_FRAMES {
            let fresh = run.reopen()?;
            let reads = fresh.streams.get(&track).ok_or("the track")?.series_reads(track)?;
            let t = Instant::now();
            cold_allocs.push(allocs::count(|| {
                std::hint::black_box(reads.columns(range.clone(), COLUMNS).map(|c| c.stats.len()).unwrap_or_default());
            }));
            cold.push(t.elapsed().as_secs_f64() * 1e3);
        }
        let warm_allocs = allocs::count(|| {
            std::hint::black_box(warm.columns(range.clone(), COLUMNS).map(|c| c.stats.len()).unwrap_or_default());
        });
        cold.sort_by(f64::total_cmp);
        println!(
            " 2^{k:<2} {len:>10} samples: level {:>4} {:>5} columns {nodes:>6} nodes {:>4} blocks   {warm_ms:7.3} ({warm_best:7.3}) / {:7.3} ({:7.3})   one by one {visit_warm:7.3} / {visit_cold:7.3}",
            cols.level.map_or("-".into(), |l| l.to_string()),
            cols.columns,
            cols.blocks,
            cold[cold.len() / 2],
            cold[0]
        );
        println!("{:>8}allocs a frame: warm {warm_allocs}, cold {}", "", allocs::median(cold_allocs));
        if len == total || only.is_some() {
            return Ok(());
        }
        k += 1;
    }
}

/// The best of `n` runs of `f`, in milliseconds.
fn best(n: usize, mut f: impl FnMut()) -> f64 {
    (0..n)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_secs_f64() * 1e3
        })
        .fold(f64::INFINITY, f64::min)
}
