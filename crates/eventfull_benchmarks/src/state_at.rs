//! `state-at [SCRATCH]`: a state track's puts on a closed run, 1 M puts (`N=` sets the count), one in seven with a
//! second item at its tick: the open, a fresh reader's first `state_at`, `state_at` on a warm reader, and the whole item
//! list; a lane's first look (a fresh reader's `event_reads` and [SHOWN] items in a row), and the items of a range of
//! [SHOWN] puts. Each answer is checked against the puts written.

use std::hint::black_box;
use std::time::Instant;

use eventfull_core::{ProducerOwned, RunRecordOwned, TrackId};
use eventfull_store::{CloseAs, RunOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use ww_version::{FullVersionOwned, VersionOwned};

use crate::data::Rng;

/// Puts by default.
const N: usize = 1_000_000;
/// Ticks between puts.
const STEP: i64 = 1000;
/// Fresh readers timed, the median printed.
const REPS: usize = 5;
/// Items a lane shows, and puts in the range read.
const SHOWN: i64 = 200;
/// Asks on a warm reader.
const QUERIES: usize = 1 << 16;

/// The `k`-th put's item, or the second item at its tick (`second`), put when `k` is a multiple of seven.
fn payload(k: i64, second: bool) -> [u8; 8] {
    (k * 2 + i64::from(second)).to_le_bytes()
}

/// The item in force at `t` of `n` puts.
fn expected(t: i64, n: i64) -> Option<[u8; 8]> {
    let k = t.div_euclid(STEP).min(n - 1);
    (t >= 0).then(|| payload(k, k % 7 == 0))
}

/// The median of `v`.
fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let n = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(N);
    let dir = tempfile::tempdir_in(scratch)?;
    let record = RunRecordOwned {
        producer: ProducerOwned {
            id: "bench".into(),
            version: FullVersionOwned::new("eventfull_benchmarks".into(), VersionOwned::new(0, 1, 0)),
            git_sha: "0".into(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
        aliases: Vec::new(),
        covers_parts: Vec::new(),
    };
    let mut w = crate::run_file::create(dir.path(), &record, RunOptions::deterministic())?;
    let rate = Rate::new(Magnitude::pow10(9));
    w.add_clock(&Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into())?)?;
    let def = ww_tape::TrackDefOwned {
        repeat: ww_tape::TrackRepeat::STATE,
        items: ww_tape::ItemsOwned::RawBytes,
        ..crate::relations::def(1, "mode", vec![])
    };
    let id: TrackId = eventfull_store::describe::track_def_id(&def);
    let mut h = w.add_events_track(&def)?;
    let t0 = Instant::now();
    let puts = i64::try_from(n)?;
    for k in 0..puts {
        let t = Tick(k * STEP);
        h.push(t, t, 0, &payload(k, false))?;
        if k % 7 == 0 {
            h.push(t, t, 0, &payload(k, true))?;
        }
    }
    let write_ns = t0.elapsed().as_nanos() as f64 / n as f64;
    drop(h);
    let done = w.close(CloseAs::Closed)?;
    let bytes = crate::run_file::bytes(dir.path())?;
    let mut rng = Rng::new(7);
    let mut ask = || rng.range(-STEP, puts * STEP + STEP);
    let (mut open, mut first) = (Vec::new(), Vec::new());
    let mut pieces = 0;
    for _ in 0..REPS {
        let t0 = Instant::now();
        let r = crate::run_file::open(dir.path(), done.id)?;
        open.push(t0.elapsed().as_secs_f64() * 1e3);
        pieces = r.events.pieces().len();
        let t = ask();
        let t0 = Instant::now();
        let got = r.events.state_at(id, Tick(t))?.ok_or("a state track")?;
        first.push(t0.elapsed().as_secs_f64() * 1e6);
        assert_eq!(got.item.map(|i| i.payload), expected(t, puts).map(|p| p.to_vec()), "at {t}");
    }
    let r = crate::run_file::open(dir.path(), done.id)?;
    let asks: Vec<i64> = (0..QUERIES).map(|_| ask()).collect();
    for t in &asks {
        let got = r.events.state_at(id, Tick(*t))?.ok_or("a state track")?;
        assert_eq!(got.item.map(|i| i.payload), expected(*t, puts).map(|p| p.to_vec()), "at {t}");
    }
    let t0 = Instant::now();
    for t in &asks {
        black_box(r.events.state_at(id, Tick(*t)))?;
    }
    let warm_ns = t0.elapsed().as_nanos() as f64 / QUERIES as f64;
    let t0 = Instant::now();
    let items = r.events.items(id, None)?.items;
    let items_ms = t0.elapsed().as_secs_f64() * 1e3;
    assert_eq!(items.len(), n + n.div_ceil(7), "every put");
    drop(items);
    let from = puts / 2;
    let fresh = crate::run_file::open(dir.path(), done.id)?;
    let t0 = Instant::now();
    let lane = fresh.events.event_reads(id)?;
    let at = lane.lower_bound(from * STEP)?;
    for o in at..at + SHOWN as u64 {
        black_box(lane.get(o)?.ok_or("an item")?);
    }
    let lane_ms = t0.elapsed().as_secs_f64() * 1e3;
    drop(lane);
    let span = eventfull_time::TickSpan::new(Tick(from * STEP), Tick((from + SHOWN) * STEP)).ok_or("a span")?;
    let fresh = crate::run_file::open(dir.path(), done.id)?;
    let t0 = Instant::now();
    let shown = fresh.events.items(id, Some(span))?.items;
    let range_ms = t0.elapsed().as_secs_f64() * 1e3;
    let seconds = (from..from + SHOWN).filter(|k| k % 7 == 0).count();
    assert_eq!(shown.len(), usize::try_from(SHOWN)? + seconds, "every put of the range");
    println!(
        "state-at {n} puts: write {write_ns:.0} ns/put, {:.1} B/put, {pieces} pieces | open {:.1} ms | fresh reader's first \
         state_at {:.0} µs | warm state_at {warm_ns:.0} ns | items {items_ms:.1} ms | lane first look {lane_ms:.1} ms | \
         items of {SHOWN} puts {range_ms:.1} ms",
        bytes as f64 / n as f64,
        median(open),
        median(first),
    );
    Ok(())
}
