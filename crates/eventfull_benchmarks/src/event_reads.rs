//! Reads on packed chunks of a finished run, checked against the items written and timed: 10 M events per
//! workload (bursty instants, periodic instants with jitter, spans with gaps), chunk 4096, read through
//! `ChainReader::event_reads` and `ChainReader::event_tree`.
//!
//! Every lower bound, last at or before, count and get of 1 M random queries is checked against the plain sorted
//! starts first, as are forward and backward iteration of every item and every node of every tree level; then the
//! same operations are timed, and a lane's warm frame: segments of 2000 points, the same reader and window. Compare with time-storage.md (*Results per workload*): get 2 to 25 ns, lower bound 15
//! to 220 ns, iteration 0.73 ns per event forward and 1.07 backward.
//!
//! `WARM=k` times warm count and segments alone, `k` rounds, nothing checked: what a profile or a comparison of two
//! builds on one pinned core runs. `WORKLOAD=` picks one workload, `N=` sets the items.

use std::hint::black_box;
use std::time::Instant;

use eventfull_core::TrackId;
use eventfull_core::{Ends, EventsDef, ProducerOwned, RunRecordOwned};
use eventfull_datagen::Workload;
use eventfull_store::EventSummary;
use eventfull_store::{ChainReader, CloseAs, EventReads, ProjectPieces, RunOptions, tree_node_items};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick, TickSpan};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{TrackDefOwned, TrackKindOwned};
use ww_tape_summary::EventNode;
use ww_version::{FullVersionOwned, VersionOwned};

use crate::data::Rng;

const N: usize = 10_000_000;
const QUERIES: usize = 1 << 20;

pub(crate) fn def(number: u32, label: &str, kind: EventsDef) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0xbe7c, &[ww_tape::Segment::Name(label)]),
        clock: ww_tape::ClockNum::new(1),
        dimensions: vec![],
        items: ww_tape::ItemsOwned::WireWeaver {
            api: FullVersionOwned::new("bench".into(), VersionOwned::new(1, 0, 0)),
            bundle: vec![],
            path: vec![UNib32(number)],
            keys: vec![],
            item: None,
            wire: Some(ww_tape::WireVersion::new(1, 0)),
        },
        label: label.into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: TrackKindOwned::Events(kind),
        owner: [0; 32],
        relations: Vec::new(),
        defined_twice: false,
    }
}

/// Best of three, ns per call.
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

fn flags_of(i: usize) -> u32 {
    if i.is_multiple_of(101) { 1 << (i % 5) } else { 0 }
}

pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let n = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(N);
    let loads: Vec<(&str, Workload, EventsDef)> = vec![
        ("bursty", eventfull_datagen::bursty(n, 1), EventsDef { ends: Ends::Instants, flags: true }),
        (
            "periodic-jitter",
            eventfull_datagen::periodic_jitter(n, 2, eventfull_time::Ticks(1_000_000), eventfull_time::Ticks(300)),
            EventsDef { ends: Ends::Instants, flags: true },
        ),
        ("spans-gaps", eventfull_datagen::spans_gaps(n, 3), EventsDef { ends: Ends::Spans, flags: true }),
    ];
    let only = std::env::var("WORKLOAD").ok();
    let warm_rounds = std::env::var("WARM").ok().and_then(|v| v.parse::<usize>().ok());
    for (label, load, kind) in loads {
        if only.as_deref().is_some_and(|o| o != label) {
            continue;
        }
        let dir = tempfile::tempdir_in(scratch)?;
        let run = RunRecordOwned {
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
        let mut o = RunOptions::deterministic();
        o.chunk_items = 4096;
        let mut w = crate::run_file::create(dir.path(), &run, o)?;
        let rate = Rate::new(Magnitude::pow10(9));
        w.add_clock(&Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into())?)?;
        let d = def(1, label, kind);
        let id = eventfull_store::describe::track_def_id(&d);
        let mut h = w.add_events_track(&d)?;
        let starts = &load.starts;
        let ends: Vec<i64> = load.ends.clone().unwrap_or_else(|| starts.clone());
        let t0 = Instant::now();
        for i in 0..n {
            h.push(Tick(starts[i]), Tick(ends[i]), flags_of(i), &[])?;
        }
        drop(h);
        let done = w.close(CloseAs::Closed)?;
        let write_ns = t0.elapsed().as_nanos() as f64 / n as f64;
        let r = crate::run_file::events(dir.path(), done.id)?;
        let reads = r.event_reads(id)?;
        let bytes = crate::run_file::bytes(dir.path())?;

        // checked first
        let mut rng = Rng::new(7);
        let (lo, hi) = (starts[0], starts[n - 1]);
        let ts: Vec<i64> = (0..QUERIES)
            .map(|k| {
                if k % 2 == 0 {
                    rng.range(lo, hi)
                } else {
                    starts[(rng.next_u64() % n as u64) as usize] + rng.range(-1000, 1000)
                }
            })
            .collect();
        let idx: Vec<u64> = (0..QUERIES).map(|_| rng.next_u64() % n as u64).collect();
        let case = Case { label, starts, ends: &ends, ts: &ts, idx: &idx };
        if let Some(rounds) = warm_rounds {
            time_warm(&case, &reads, rounds);
            continue;
        }
        check_queries(&case, &reads)?;
        check_walks(&case, &reads)?;
        check_tree(&case, &r, id)?;
        time(&case, &r, &reads, id, (bytes, write_ns))?;
    }
    Ok(())
}

/// One workload's items and the queries asked of them: what the checks and the timings share.
struct Case<'a> {
    label: &'a str,
    starts: &'a [i64],
    ends: &'a [i64],
    /// Instants to look up
    ts: &'a [i64],
    /// Ordinals to get
    idx: &'a [u64],
}

/// The point reads of `reads` (lower bound, last at or before, count, get) against the items they were written from.
fn check_queries(c: &Case<'_>, reads: &EventReads<'_>) -> Result<(), Box<dyn std::error::Error>> {
    let (label, starts, ends) = (c.label, c.starts, c.ends);
    for t in c.ts {
        let want = starts.partition_point(|s| s < t) as u64;
        assert_eq!(reads.lower_bound(*t)?, want, "{label}: lower bound {t}");
        let want = (starts.partition_point(|s| s <= t) as u64).checked_sub(1);
        assert_eq!(reads.last_at_or_before(*t)?, want, "{label}: last at or before {t}");
    }
    for w in c.ts.windows(2).take(QUERIES / 8) {
        let (a, b) = (w[0].min(w[1]), w[0].max(w[1]));
        let Some(span) = TickSpan::new(Tick(a), Tick(b)).filter(|s| !s.is_instant()) else {
            continue;
        };
        let want = (starts.partition_point(|s| *s < b) - starts.partition_point(|s| *s < a)) as u64;
        assert_eq!(reads.count(span)?.items, want, "{label}: count {a}..{b}");
    }
    for o in c.idx {
        let t = reads.times(*o)?.ok_or("an item")?;
        let i = *o as usize;
        assert_eq!((t.start, t.end, t.flags), (starts[i], ends[i], flags_of(i)), "{label}: get {o}");
        assert_eq!(reads.start(*o)?, Some(starts[i]), "{label}: start {o}");
    }
    Ok(())
}

/// Walks over every item of `reads`, both ways, one at a time and by blocks.
fn check_walks(c: &Case<'_>, reads: &EventReads<'_>) -> Result<(), Box<dyn std::error::Error>> {
    let (label, starts, ends, n) = (c.label, c.starts, c.ends, c.starts.len());
    let mut k = 0usize;
    for t in reads.iter_times(0..n as u64) {
        let t = t?;
        assert_eq!((t.ordinal, t.start, t.end), (k as u64, starts[k], ends[k]), "{label}: forward");
        k += 1;
    }
    assert_eq!(k, n);
    for t in reads.iter_times(0..n as u64).rev() {
        k -= 1;
        assert_eq!(t?.start, starts[k], "{label}: backward");
    }
    let mut k = 0usize;
    reads.scan(0..n as u64, false, |b| {
        for (j, s) in b.starts.iter().enumerate() {
            assert_eq!((b.first as usize + j, *s, b.ends[j]), (k, starts[k], ends[k]), "{label}: scan");
            k += 1;
        }
        core::ops::ControlFlow::Continue(())
    })?;
    assert_eq!(k, n);
    reads.scan(0..n as u64, true, |b| {
        for (j, s) in b.starts.iter().enumerate().rev() {
            k -= 1;
            assert_eq!((b.first as usize + j, *s), (k, starts[k]), "{label}: scan back");
        }
        core::ops::ControlFlow::Continue(())
    })?;
    assert_eq!(k, 0);
    Ok(())
}

/// Every tree level of track `id` in `r` against the items it was written from.
fn check_tree(c: &Case<'_>, r: &ChainReader<ProjectPieces>, id: TrackId) -> Result<(), Box<dyn std::error::Error>> {
    let (label, starts, ends, n) = (c.label, c.starts, c.ends, c.starts.len());
    let levels = r.event_tree_levels(id)?;
    for (level, per) in &levels {
        let tree = r.event_tree(id, *level, 0..n as u64)?;
        assert!(tree.uncovered.is_empty(), "{label}: level {level} covers every item");
        for node in &tree.nodes {
            let (a, b) = (node.first_item as usize, (node.first_item + node.items) as usize);
            let mut want = EventNode::item(starts[a], ends[a], flags_of(a));
            for i in a + 1..b {
                want.merge(&EventNode::item(starts[i], ends[i], flags_of(i)));
            }
            assert_eq!(node.node, EventSummary::from(want), "{label}: level {level} node at {a}");
            assert_eq!(node.items, (*per).min(n as u64 - node.first_item));
        }
        assert_eq!(Some(*per), tree_node_items(*level));
    }

    Ok(())
}

/// Times the reads of `c` and prints them beside the run's bytes on disk and write time, `(bytes, write_ns)`.
fn time(
    c: &Case<'_>,
    r: &ChainReader<ProjectPieces>,
    reads: &EventReads<'_>,
    id: TrackId,
    (bytes, write_ns): (u64, f64),
) -> Result<(), Box<dyn std::error::Error>> {
    let (label, starts, n) = (c.label, c.starts, c.starts.len());
    let levels = r.event_tree_levels(id)?;
    // then timed
    let lower = ns_per(QUERIES, |i| reads.lower_bound(c.ts[i]).unwrap_or(0));
    let last = ns_per(QUERIES, |i| reads.last_at_or_before(c.ts[i]).ok().flatten().unwrap_or(0));
    let get = ns_per(QUERIES, |i| reads.start(c.idx[i]).ok().flatten().map_or(0, |t| t as u64));
    let get_times = ns_per(QUERIES, |i| reads.times(c.idx[i]).ok().flatten().map_or(0, |t| t.start as u64));
    let count = warm_count(c, reads);
    // the same queries on the plain sorted starts, in the same conditions: what the ratios are against
    let raw_lower = ns_per(QUERIES, |i| starts.partition_point(|s| *s < c.ts[i]) as u64);
    let raw_get = ns_per(QUERIES, |i| starts[c.idx[i] as usize] as u64);
    // the codec alone: every chunk's bytes in memory, parsed once, found by division
    let blocks: Vec<Vec<u8>> = r
        .chunks(id)?
        .iter()
        .map(|c| -> Result<Vec<u8>, Box<dyn std::error::Error>> {
            use eventfull_store::PieceSources;
            let at = r.pieces()[c.piece];
            let src = r.sources().open(at.source)?;
            let mut buf = vec![0u8; c.len as usize];
            ww_tape::ByteSource::read_at(&*src, c.offset, &mut buf).map_err(|e| format!("{e:?}"))?;
            Ok(buf)
        })
        .collect::<Result<_, _>>()?;
    let parsed: Vec<ww_tape::times::EventTimes<'_>> = blocks
        .iter()
        .map(|b| -> Result<_, Box<dyn std::error::Error>> {
            let block = ww_tape::Block::read(b).map_err(|e| format!("{e:?}"))?;
            let chunk = block.chunk().ok_or("a chunk")?;
            Ok(ww_tape::times::EventTimes::read(&chunk).map_err(|e| format!("{e:?}"))?)
        })
        .collect::<Result<_, _>>()?;
    let per = r.chunks(id)?[0].count as usize;
    let direct_get = ns_per(QUERIES, |i| {
        let o = c.idx[i] as usize;
        parsed[o / per].start(o % per) as u64
    });
    let from = (n / 2) as u64;
    let span = 100_000u64.min(n as u64 / 2);
    let fwd = ns_per(1, |_| {
        reads
            .iter_times(from..from + span)
            .map(|t| t.map_or(0, |t| t.start as u64))
            .fold(0, u64::wrapping_add)
    }) / span as f64;
    let back = ns_per(1, |_| {
        reads
            .iter_times(from..from + span)
            .rev()
            .map(|t| t.map_or(0, |t| t.start as u64))
            .fold(0, u64::wrapping_add)
    }) / span as f64;
    let scan = |back: bool| {
        ns_per(1, |_| {
            let mut acc = 0u64;
            reads
                .scan(from..from + span, back, |b| {
                    acc = b.starts.iter().fold(acc, |a, s| a.wrapping_add(*s as u64));
                    core::ops::ControlFlow::Continue(())
                })
                .expect("the bench's run reads back");
            acc
        }) / span as f64
    };
    let (scan_fwd, scan_back) = (scan(false), scan(true));
    let tree_ns = ns_per(10, |_| {
        levels
            .iter()
            .map(|(l, _)| r.event_tree(id, *l, 0..n as u64).map_or(0, |t| t.nodes.len() as u64))
            .sum()
    });
    let segs = warm_segments(starts, reads);
    println!(
        "{label:16} {n} items, {:.2} B/item on disk, write {write_ns:.1} ns/item | get {get:.1} ns (start, end, flags {get_times:.1} ns), lower bound {lower:.1} ns, \
         last at or before {last:.1} ns, count {count:.1} ns, forward {fwd:.2} ns/item, backward {back:.2} ns/item, \
         scan {scan_fwd:.2} ns/item, back {scan_back:.2} ns/item, \
         every tree level {:.0} µs ({} levels) | codec get {direct_get:.1} ns, raw get {raw_get:.1} ns, raw lower bound {raw_lower:.1} ns | segments warm, 2000 points at 1, 100, 500 items a point: {:.1}, {:.1}, {:.1} µs",
        bytes as f64 / n as f64,
        tree_ns / 1000.0,
        levels.len(),
        segs[0],
        segs[1],
        segs[2]
    );
    Ok(())
}

/// Count of `QUERIES / 2` random spans, ns per call.
fn warm_count(c: &Case<'_>, reads: &EventReads<'_>) -> f64 {
    ns_per(QUERIES / 2, |i| {
        let (a, b) = (c.ts[2 * i].min(c.ts[2 * i + 1]), c.ts[2 * i].max(c.ts[2 * i + 1]) + 1);
        TickSpan::new(Tick(a), Tick(b)).and_then(|s| reads.count(s).ok().map(|c| c.items)).unwrap_or(0)
    })
}

/// A lane's warm frame: segments of 2000 points at 1, 100 and 500 items a point, the same window each frame, µs each.
fn warm_segments(starts: &[i64], reads: &EventReads<'_>) -> [f64; 3] {
    let n = starts.len();
    [1, 100, 500].map(|per_px: usize| {
        let a = n / 3;
        let b = (a + per_px * 2000).min(n - 1);
        let Some(range) = TickSpan::new(Tick(starts[a]), Tick(starts[b])) else {
            return 0.0;
        };
        let window = ((starts[b] - starts[a]).cast_unsigned() / 2000).max(1);
        ns_per(20, |_| reads.segments(range, window).map_or(0, |s| s.filter_map(Result::ok).count() as u64)) / 1000.0
    })
}

/// Warm count and segments alone, `rounds` times, nothing checked: what a profile or a comparison of two builds runs.
fn time_warm(c: &Case<'_>, reads: &EventReads<'_>, rounds: usize) {
    for round in 0..rounds {
        let count = warm_count(c, reads);
        let [s1, s100, s500] = warm_segments(c.starts, reads);
        println!(
            "{:16} round {round}: count {count:.1} ns | segments warm, 2000 points at 1, 100, 500 items a point: {s1:.1}, {s100:.1}, {s500:.1} µs",
            c.label
        );
    }
}
