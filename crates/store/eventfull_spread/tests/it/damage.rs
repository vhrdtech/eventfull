//! What does not read, and what a run in memory dropped: counted as such, the rest as ever.

use std::path::Path;

use eventfull_core::{CallOwned, KeepRule, KeepWindow, KeptSpan, KeptStretchOwned, NamedByOwned, RunId, TrackId};
use eventfull_samples::frames;
use eventfull_spread::{Counter, Detail, Lanes, Open, What};
use eventfull_store::{ChunkRef, CloseAs, MEMORY_BYTES_MIN, MemoryBound, ReadMode, RunReader, SeriesChain, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;
use ww_tape::{Element, ElementDesc};

use crate::counts::{fields, naive};
use crate::tracks::{CELLS, assert_counts, axes, begin, counted, numbers, series};

/// Flip a bit of the byte of `file` that `at` picks by its length.
fn flip(file: &Path, at: impl Fn(usize) -> usize) {
    let mut bytes = std::fs::read(file).expect("read");
    let at = at(bytes.len());
    bytes[at] ^= 0x20;
    std::fs::write(file, bytes).expect("written");
}

/// Flip a bit in the numbers of chunk `k` of a track; the items the chunk holds.
fn damage(path: &Path, at: (RunId, TrackId), k: usize) -> std::ops::Range<usize> {
    damage_at(path, at, k, |c| c.offset + u64::from(c.len) - 8)
}

/// [damage] of the byte of its file that `byte` picks.
fn damage_at(path: &Path, (run, track): (RunId, TrackId), k: usize, byte: impl Fn(&ChunkRef) -> u64) -> std::ops::Range<usize> {
    let store = Store::open(path, StoreOptions::deterministic()).expect("store");
    let held = store.read_run(run).expect("read");
    let chain = held.chain_of(track);
    let c = *chain.chunks(track).expect("chunks").get(k).expect("the chunk");
    let source = chain.pieces().get(c.piece).expect("its piece").source;
    let file = chain.sources().paths().get(source).expect("its file").clone();
    drop(held);
    store.close().expect("closed");
    flip(&file, |_| usize::try_from(byte(&c)).expect("in the file"));
    let first = usize::try_from(c.first_item).expect("fits");
    first..first + usize::try_from(c.count).expect("fits")
}

#[test]
fn a_damaged_chunk_of_samples_is_unread_and_the_rest_counts() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let mut w = begin(&store);
    let (mut s, track) = series(&mut w, Element::I16, 1);
    let values: Vec<i16> = (0..100_000).map(|i| i16::try_from((i * 7919) % 20_011).expect("in range")).collect();
    s.push_samples(&values).expect("pushed");
    drop(s);
    let at = (w.id(), track);
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
    let lost = damage(&path, at, 2);
    assert!(lost.start > 0 && lost.end < values.len(), "a chunk in the middle: {lost:?}");

    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let c = counted(&store, at, What::Numbers(Lanes::All));
    let kept: Vec<f64> = [&values[..lost.start], &values[lost.end..]].concat().into_iter().map(f64::from).collect();
    assert_counts(&c.spreads()[0], &kept);
    assert_eq!(c.spreads()[0].unread(), lost.len() as u64);
}

/// Write the sample frames to a closed run at `path`, a chunk for each 100.
fn frames_at(path: &Path) -> frames::FramesInput {
    let store = Store::open(path, StoreOptions::deterministic()).expect("store");
    let (mut w, mut e, input) = frames::begin(&store).expect("begun");
    for part in input.frames.chunks(100) {
        frames::push(&mut e, part).expect("pushed");
        e.seal().expect("sealed");
    }
    drop(e);
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
    input
}

#[test]
fn a_damaged_chunk_of_events_is_unread_and_the_rest_counts() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let input = frames_at(&path);
    let at = (input.id, input.track);
    let lost = damage(&path, at, 1);
    assert!(lost.start > 0 && lost.end < input.frames.len(), "a chunk in the middle: {lost:?}");

    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let c = counted(&store, at, fields());
    let (levels, _, undecoded) = naive(&[&input.frames[..lost.start], &input.frames[lost.end..]].concat());
    assert_counts(&c.spreads()[0], &levels);
    assert_eq!(c.spreads()[0].unread(), undecoded + lost.len() as u64);

    let Detail::Items(items) = c.detail() else {
        panic!("an events track")
    };
    assert_eq!(items.unread(), lost.len() as u64);
    // the items lost are no quiet time: the first one after them has none
    let quiet = (1..input.frames.len()).filter(|i| !lost.contains(i) && *i != lost.end).map(|i| {
        let before = input.frames[..i].iter().enumerate().filter(|(k, _)| !lost.contains(k));
        let last = before.map(|(_, f)| f.1).max().expect("some");
        (input.frames[i].0 - last).max(0) as f64
    });
    assert_counts(items.quiet(), &quiet.collect::<Vec<_>>());
}

#[test]
fn events_no_chunk_holds_are_unread_and_the_rest_counts_once() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let input = frames_at(&path);
    // a bad head: a salvage finds the chunks around this one only
    let lost = damage_at(&path, (input.id, input.track), 1, |c| c.offset + 60);
    let run = RunReader::open(&path, input.id, ReadMode::Salvage).expect("open");
    let chain = run.chain_of(input.track);
    let held = chain.event_reads(input.track).expect("reads").len();
    assert_eq!(held, (input.frames.len() - lost.len()) as u64, "the chunk is gone");

    let mut c = Counter::new(chain, input.track, fields(), &ww_self::signature::no_resolve).expect("counted as asked");
    while !c.read_piece(chain, Open::Count).expect("a piece").is_whole() {}
    let (levels, _, undecoded) = naive(&[&input.frames[..lost.start], &input.frames[lost.end..]].concat());
    assert_counts(&c.spreads()[0], &levels);
    assert_eq!(c.spreads()[0].unread(), undecoded + lost.len() as u64);
    assert_eq!(c.progress().passed, input.frames.len() as u64);
}

#[test]
fn a_damaged_chunk_of_a_grid_is_unread_and_the_rest_counts() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("p.wwt");
    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let mut w = begin(&store);
    let def = numbers(ElementDesc::of(Element::F32), 1, axes());
    let mut g = w.add_grid_track::<f32>(&def, Tick(0), None).expect("grid");
    let of_step = (CELLS[0] * CELLS[1]) as usize;
    let values: Vec<f32> = noise().take(1_000 * of_step).map(|x| x as f32).collect();
    g.push(&values).expect("pushed");
    drop(g);
    let at = (w.id(), eventfull_store::describe::track_def_id(&def));
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
    // the grid's chunks and their summaries fill the file's second half; this byte is a chunk's
    flip(&path, |len| len / 8 * 5);

    let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
    let c = counted(&store, at, What::Numbers(Lanes::All));
    let s = &c.spreads()[0];
    assert_eq!(s.count() + s.unread(), values.len() as u64);
    // 192 time steps a chunk, and tiles of 4 or 1 rows by 4 or 2 columns
    assert!([16, 8, 4, 2].map(|tile| tile * 192).contains(&s.unread()), "one chunk of one tile: {}", s.unread());
}

/// Numbers that do not compress: xorshift.
fn noise() -> impl Iterator<Item = u64> {
    std::iter::successors(Some(1u64), |x| {
        let x = x ^ (x << 13);
        let x = x ^ (x >> 7);
        Some(x ^ (x << 17))
    })
}

#[test]
fn what_a_run_in_memory_dropped_is_said() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("a memory store");
    let mut w = begin(&store);
    let (mut s, track) = series(&mut w, Element::F64, 1);
    let values: Vec<f64> = noise().take(600_000).map(|x| x as f64).collect();
    s.push_samples(&values).expect("pushed");
    let run = w.id();
    let c = counted(&store, (run, track), What::Numbers(Lanes::All));
    let dropped = usize::try_from(c.dropped()).expect("fits");
    assert!(dropped > 0, "the bound dropped the oldest");
    assert_counts(&c.spreads()[0], &values[dropped..]);
    assert_eq!(c.spreads()[0].unread(), 0);
    drop(s);
    w.close(CloseAs::Closed).expect("closed");
}

/// Samples and items that a keep rule let go of around a kept stretch count as dropped, none of them as unread.
#[test]
fn what_a_keep_rule_let_go_of_is_said() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store");
    let mut w = begin(&store);
    let def = numbers(ElementDesc::of(Element::F64), 1, Vec::new());
    let track = eventfull_store::describe::track_def_id(&def);
    let mut s = w.add_series_track(&def, Tick(0), None, SeriesChain::Pieces).expect("series");
    let run = w.id();
    let window = KeepWindow { age: None, bytes: Some(Bytes::new(1 << 20)) };
    let rule = KeepRule::new(window, Bytes::new(1), Bytes::new(1 << 30));
    store.set_keep_rule(None, (run, track), rule).expect("a rule");
    // a sample each 1000 ticks
    let span = TickSpan::new(Tick(200_000_000), Tick(201_000_000)).expect("a span");
    let kept = KeptStretchOwned {
        run,
        spans: vec![KeptSpan { track, span }],
        by: NamedByOwned::Hand,
        item: None,
        why: None,
        instead_of: None,
    };
    store.call(CallOwned::KeptStretch(kept)).expect("kept");
    let values: Vec<f64> = noise().take(1_000_000).map(|x| x as f64).collect();
    for some in values.chunks(10_000) {
        s.push_samples(some).expect("pushed");
    }
    let holes = store.dropped_by_rules(run, track);
    assert_eq!(holes.len(), 2, "around the kept stretch: {holes:?}");
    let is_gone = |n: u64| holes.iter().any(|h| h.items.0 <= n && n < h.items.1);
    let held: Vec<f64> = (0..).zip(&values).filter(|(n, _)| !is_gone(*n)).map(|(_, v)| *v).collect();
    let c = counted(&store, (run, track), What::Numbers(Lanes::All));
    assert_eq!(c.dropped(), (values.len() - held.len()) as u64);
    assert_eq!(c.spreads()[0].unread(), 0);
    assert_counts(&c.spreads()[0], &held);
}
