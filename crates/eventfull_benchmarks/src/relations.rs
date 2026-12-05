//! Relation values and lookups by value (CORE-53), 10 M items (`N=` sets the count), chunk 4096: the cost of a push
//! with values against a plain push, then lookups on the finished run, checked against the values written first.
//!
//! The track carries `parent` (stored, never decreasing, the range index; ten children per parent) and `key` (stored,
//! any value, 1000 keys). Timed: `children` of a random parent (a search of the chunks by range, two lower bounds),
//! `value` of a random item, both on a reader kept warm, and a scan of every chunk for one key. Compare with
//! relations-format.md: the children of one source item 0.47 µs warm, a lower bound 272 ns. The same two lookups on
//! the live run's snapshot, before the run finishes, through a chunk cache of [SMALL_CACHE_BYTES] and of
//! [LARGE_CACHE_BYTES]: a snapshot keeps no chunk of its own, so its lookups are as fast as the cache holds the
//! chunks.

use eventfull_time::push_fmt;
use std::hint::black_box;
use std::time::Instant;

use eventfull_core::{EventsDef, ProducerOwned, RunRecordOwned};
use std::num::NonZeroUsize;

use eventfull_store::{ChunkCache, CloseAs, ItemName, OpenFiles, Placed, Relations, RunOptions};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{RelationDefOwned, RelationIndex, RelationValues, TrackDefOwned, TrackKindOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use crate::data::Rng;

const N: usize = 10_000_000;
const QUERIES: usize = 1 << 18;
const CHILDREN: u64 = 10;
const KEYS: u64 = 1000;
/// The chunk cache of the store's tests: far fewer bytes than the track's chunks.
const SMALL_CACHE_BYTES: usize = 1 << 20;
/// A chunk cache holding every chunk of 10 M items.
const LARGE_CACHE_BYTES: usize = 256 << 20;

pub(crate) fn def(number: u32, label: &str, relations: Vec<RelationDefOwned>) -> TrackDefOwned {
    TrackDefOwned {
        number: ww_tape::TrackNum::new(number),
        key: ww_tape::track_key(0xbe7d, &[ww_tape::Segment::Name(label)]),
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
        kind: TrackKindOwned::Events(EventsDef::INSTANTS),
        owner: [0; 32],
        relations,
        defined_twice: false,
    }
}

fn relation(name: &str, monotone: bool, index: RelationIndex) -> RelationDefOwned {
    RelationDefOwned {
        name: name.into(),
        target: None,
        values: RelationValues::Stored,
        monotone,
        index,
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

fn key_of(i: u64) -> u64 {
    i.wrapping_mul(0x9e37_79b9_7f4a_7c15) % KEYS
}

pub fn run(scratch: &str) -> Result<(), Box<dyn std::error::Error>> {
    let n = std::env::var("N").ok().and_then(|v| v.parse().ok()).unwrap_or(N);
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
    };
    let mut o = RunOptions::deterministic();
    o.chunk_items = 4096;
    o.window = 0;
    let mut w = crate::run_file::create(dir.path(), &run, o)?;
    let rate = Rate::new(Magnitude::pow10(9));
    w.add_clock(&Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Boot, rate, "host".into())?)?;
    let plain = def(1, "plain", vec![]);
    let related = def(
        2,
        "related",
        vec![
            relation("parent", true, RelationIndex::Range),
            relation("key", false, RelationIndex::None),
        ],
    );
    let id = eventfull_store::describe::track_def_id(&related);
    let mut hp = w.add_events_track(&plain)?;
    let mut hr = w.add_events_track(&related)?;
    let t0 = Instant::now();
    for i in 0..(n as u64).cast_signed() {
        hp.push(Tick(i * 1000), Tick(i * 1000), 0, &[])?;
    }
    let plain_ns = t0.elapsed().as_nanos() as f64 / n as f64;
    let t0 = Instant::now();
    for i in 0..n as u64 {
        let t = Tick(i.cast_signed() * 1000);
        hr.push_related(t, t, 0, &[], &[i / CHILDREN, key_of(i)])?;
    }
    let related_ns = t0.elapsed().as_nanos() as f64 / n as f64;
    drop((hp, hr));
    let snapshot = w.live().snapshot();
    let mut live = String::new();
    for bytes in [SMALL_CACHE_BYTES, LARGE_CACHE_BYTES] {
        let cache = ChunkCache::new(bytes, OpenFiles::new(NonZeroUsize::new(4).ok_or("4")?));
        let rel = Relations::of_snapshot(&snapshot, &related, &cache)?;
        let (children, value) = lookups(&rel, n)?;
        push_fmt!(live, " | live, cache {} MiB: children {children:.0} ns, value {value:.0} ns", bytes >> 20);
    }
    let done = w.close(CloseAs::Closed)?;
    let bytes = crate::run_file::bytes(dir.path())?;
    let r = crate::run_file::open(dir.path(), done.id)?;
    let rel = Relations::of_chain(&r.events, None, id)?;
    let key = rel.relation("key").ok_or("key")?;
    let (children_ns, value_ns) = lookups(&rel, n)?;
    let t0 = Instant::now();
    let scanned = rel.find(key, 7, 7)?;
    let scan_ms = t0.elapsed().as_secs_f64() * 1e3;
    assert_eq!(scanned.items.len() as u64, (0..n as u64).filter(|i| key_of(*i) == 7).count() as u64);
    println!(
        "relations {n} items: write {plain_ns:.1} ns/item plain, {related_ns:.1} with 2 values; {:.2} B/item on disk (both tracks) | \
         children {children_ns:.0} ns, value {value_ns:.0} ns (warm reader) | key scan {scan_ms:.1} ms ({} chunks){live}",
        bytes as f64 / n as f64,
        n.div_ceil(4096)
    );
    Ok(())
}

/// `children` of random parents and `value` of random items on `rel` of `n` items, checked first, then timed: ns of
/// each.
fn lookups(rel: &Relations<'_>, n: usize) -> Result<(f64, f64), Box<dyn std::error::Error>> {
    let (parent, key) = (rel.relation("parent").ok_or("parent")?, rel.relation("key").ok_or("key")?);
    let mut rng = Rng::new(9);
    let parents: Vec<u64> = (0..QUERIES).map(|_| rng.next_u64() % (n as u64 / CHILDREN)).collect();
    let items: Vec<u64> = (0..QUERIES).map(|_| rng.next_u64() % n as u64).collect();
    for p in parents.iter().take(QUERIES / 16) {
        let found = rel.children(*p)?;
        // on a live snapshot the open items are named provisionally
        let got: Vec<u64> = found
            .items
            .iter()
            .map(|n| match n {
                ItemName::Sealed(r) => r.ordinal,
                ItemName::Provisional(p) => p.seen_ordinal(),
            })
            .collect();
        assert_eq!(got, (p * CHILDREN..(p + 1) * CHILDREN).collect::<Vec<_>>(), "children of {p}");
    }
    let names: Vec<ItemName> = items.iter().map(|o| rel.name(Placed::Run(*o)).ok_or("held")).collect::<Result<_, _>>()?;
    for (o, n) in items.iter().zip(&names).take(QUERIES / 16) {
        assert_eq!(rel.value(n, parent)?, Some(o / CHILDREN), "parent of {o}");
        assert_eq!(rel.value(n, key)?, Some(key_of(*o)), "key of {o}");
    }
    let children_ns = ns_per(QUERIES, |i| rel.children(parents[i]).map_or(0, |f| f.items.len() as u64));
    let value_ns = ns_per(QUERIES, |i| rel.value(&names[i], parent).ok().flatten().unwrap_or(0));
    Ok((children_ns, value_ns))
}
