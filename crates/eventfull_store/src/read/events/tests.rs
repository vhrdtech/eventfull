use eventfull_core::{EventsDef, ProducerOwned, RunRecordOwned};
use eventfull_time::{Clock, ClockKey, ClockOrigin, Rate, Tick};
use exact_units::Magnitude;
use shrink_wrap::prelude::UNib32;
use ww_tape::{DimensionOwned, TrackDefOwned};
use ww_version::{FullVersionOwned, VersionOwned};

use super::*;
use crate::{ChainReader, PieceFiles, ReadMode, RunOptions, RunWriter};

fn def() -> TrackDefOwned {
    TrackDefOwned {
        number: UNib32(1),
        key: ww_tape::track_key(0xabc, &[ww_tape::Segment::Name("rx")]),
        clock: UNib32(1),
        dimensions: vec![DimensionOwned { name: "input".into(), value: "a".into() }],
        api: FullVersionOwned::new("test_api".into(), VersionOwned::new(1, 0, 0)),
        bundle: vec![],
        path: vec![UNib32(1)],
        keys: vec![],
        item: None,
        label: "rx".into(),
        repeat: ww_tape::TrackRepeat::Stream,
        kind: ww_tape::TrackKindOwned::Events(EventsDef { ends: eventfull_core::Ends::Instants, flags: true }),
    }
}

/// The flags of item `i` of [run_with]'s track.
fn flag_of(i: i64) -> u32 {
    if i % 97 == 0 { 1 << (i % 5) } else { 0 }
}

/// The summary of items `range` of [run_with]'s track, item by item.
fn naive_node(range: Range<u64>) -> EventSummary {
    let item = |i: u64| EventNode::item(i as i64 * 10, i as i64 * 10, flag_of(i as i64));
    let mut n = item(range.start);
    for i in range.start + 1..range.end {
        n.merge(&item(i));
    }
    n.into()
}

/// A finished run of one track: 2 chunks of 100 items, starts 0, 10, ...
fn run(root: &std::path::Path) -> ChainReader<PieceFiles> {
    run_with(root, 100, 200)
}

/// A finished run of one track: `items` items in chunks of `chunk_items`, starts 0, 10, ...
fn run_with(root: &std::path::Path, chunk_items: u32, items: i64) -> ChainReader<PieceFiles> {
    let rec = RunRecordOwned {
        producer: ProducerOwned {
            id: "t".into(),
            version: FullVersionOwned::new("x".into(), VersionOwned::new(0, 1, 0)),
            git_sha: "0".into(),
        },
        settings: None,
        inputs: vec![],
        covers: None,
        application: None,
    };
    let mut o = RunOptions::deterministic();
    o.chunk_items = chunk_items;
    o.window = 0;
    let mut w = RunWriter::create(root, &rec, o).expect("create");
    let c =
        Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
    w.add_clock(&c).expect("clock");
    let mut ev = w.add_events_track(&def()).expect("track");
    for i in 0..items {
        ev.push(Tick(i * 10), Tick(i * 10), flag_of(i), &[i as u8]).expect("push");
    }
    drop(ev);
    let done = w.finish().expect("finish");
    ChainReader::open_dir(&done.dir.events(), ReadMode::Prefix).expect("open")
}

/// The reads of `r`'s track with its directory changed by `change`.
fn changed<'r>(r: &'r ChainReader<PieceFiles>, change: impl FnOnce(&mut Vec<Entry>)) -> Result<EventReads<'r>, StoreError> {
    let EventReads { track, dir, fetch, open, open_first, open_suspect, salvage, .. } =
        r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
    let mut entries = dir.entries();
    change(&mut entries);
    let fetch: Fetch<'_> = Box::new(move |i| fetch(dir.given(i)));
    let dir = Arc::new(Directory::new(track, entries)?);
    EventReads::new(track, dir, fetch, OpenItems { chunk: open, first: open_first, suspect: open_suspect }, salvage)
}

/// Every query that reaches chunk 0 gives its damage; none hangs, ends early or says None.
fn assert_chunk_0_damaged(reads: &EventReads<'_>) {
    let at = reads.dir.first().expect("chunk 0").at;
    let damaged = |e: StoreError| matches!(e, StoreError::Damaged(d) if d == at);
    assert!(damaged(reads.get(20).expect_err("get")));
    assert!(damaged(reads.times(20).expect_err("times")));
    assert!(damaged(reads.start(20).expect_err("start")));
    assert!(damaged(reads.node(10..40).expect_err("node")));
    assert!(damaged(reads.node(0..reads.end_ordinal()).expect_err("node of all")));
    let walk: Vec<_> = reads.iter_times(0..reads.end_ordinal()).collect();
    assert!(matches!(walk.as_slice(), [Err(StoreError::Damaged(d))] if *d == at), "{walk:?}");
}

#[test]
fn an_entry_counting_more_items_than_its_chunk_is_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let reads = changed(&r, |dir| {
        dir[0].count = 150;
        dir[1].first_item = 150;
    })
    .expect("reads");
    assert_chunk_0_damaged(&reads);
    // the next chunk's entry, renumbered, no longer matches its head either
    let at = reads.dir.entry(1).expect("chunk 1").at;
    assert!(matches!(reads.times(150), Err(StoreError::Damaged(d)) if d == at));
}

#[test]
fn an_entry_counting_fewer_items_than_its_chunk_is_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let reads = changed(&r, |dir| {
        dir[0].count = 50;
        dir[0].last_tick = 490;
        dir[1].first_item = 50;
    })
    .expect("reads");
    assert_chunk_0_damaged(&reads);
    assert!(matches!(reads.lower_bound(300), Err(StoreError::Damaged(_))));
}

#[test]
fn an_entry_with_other_ticks_or_another_first_item_is_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    assert_chunk_0_damaged(&changed(&r, |dir| dir[0].last_tick = 980).expect("reads"));
    assert_chunk_0_damaged(&changed(&r, |dir| dir[0].first_tick = -10).expect("reads"));
    assert_chunk_0_damaged(&changed(&r, |dir| dir[0].latest_end = 2000).expect("reads"));
}

#[test]
fn an_entry_past_u64_or_with_ticks_backwards_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let at = r.chunks(crate::describe::track_def_id(&def()))[1];
    let e = changed(&r, |dir| dir[1].first_item = u64::MAX - 5).expect_err("past u64");
    assert!(matches!(e, StoreError::Damaged(d) if d.offset == at.offset), "{e:?}");
    let e = changed(&r, |dir| dir[1].last_tick = dir[1].first_tick - 1).expect_err("backwards");
    assert!(matches!(e, StoreError::Damaged(d) if d.offset == at.offset), "{e:?}");
}

/// A copy parsed by a thread that lost the race to keep it leaves the budget as it was.
#[test]
fn a_lost_parse_race_counts_one_copy() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let reads = r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
    drop(reads.chunk(0).expect("chunk 0"));
    let kept = reads.parsed_bytes.load(Ordering::Relaxed);
    assert!(kept > 0, "chunk 0 kept");
    // the loser's copy: parsed apart, then offered for the slot the winner filled
    let reads2 = r.event_reads(crate::describe::track_def_id(&def())).expect("reads").with_budget(0);
    let Held::Own(copy) = reads2.chunk(0).expect("chunk 0") else {
        panic!("past a budget of 0")
    };
    let slot = reads.parsed.slot(0);
    assert!(matches!(reads.hold(slot, copy, kept), Held::Kept(_)));
    assert_eq!(reads.parsed_bytes.load(Ordering::Relaxed), kept);
}

/// A copy of a chunk in the directory (damage left two) is passed over; the chunks after it fetch their own bytes.
#[test]
fn a_copy_of_a_chunk_is_passed_over_and_the_next_chunk_reads() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let EventReads { track, dir, fetch, .. } = r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
    let mut dir = dir.entries();
    let copy = *dir.first().expect("chunk 0");
    dir.insert(1, copy);
    let dir = Arc::new(Directory::new(track, dir).expect("a directory"));
    let fetch: Fetch<'_> = Box::new(move |i| fetch(i.saturating_sub(1)));
    let open = OpenItems {
        chunk: Arc::new(OpenChunk::default()),
        first: 0,
        suspect: Vec::new(),
    };
    let reads = EventReads::new(track, dir, fetch, open, false).expect("reads");
    assert_eq!(reads.len(), 200);
    assert_eq!(reads.start(150).expect("start"), Some(1500));
    let starts: Vec<i64> = reads.iter_times(0..200).map(|t| t.expect("times").start).collect();
    assert_eq!(starts, (0..200).map(|i| i * 10).collect::<Vec<i64>>());
}

/// An empty open part numbered anywhere, as the live log can give, beside a lost chunk: the reads hold the
/// chunks' items alone.
#[test]
fn an_empty_open_part_starts_where_the_chunks_end() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    for first in [0, 50, 300] {
        let EventReads { track, dir, fetch, .. } = r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
        // chunk 0 lost: ordinals 0 to 99 are a gap
        let mut dir = dir.entries();
        dir.remove(0);
        let dir = Arc::new(Directory::new(track, dir).expect("a directory"));
        let fetch: Fetch<'_> = Box::new(move |i| fetch(i + 1));
        let open = OpenItems {
            chunk: Arc::new(OpenChunk::default()),
            first,
            suspect: Vec::new(),
        };
        let reads = EventReads::new(track, dir, fetch, open, false).expect("reads");
        assert_eq!(reads.end_ordinal(), 200, "open part at {first}");
        assert_eq!(reads.first_ordinal(), Some(100), "open part at {first}");
        assert_eq!(reads.last_at_or_before(5).expect("at or before"), None, "open part at {first}");
        assert_eq!(reads.last_at_or_before(i64::MAX).expect("at or before"), Some(199), "open part at {first}");
        assert_eq!(reads.iter_times(0..1000).count(), 100, "open part at {first}");
        assert_eq!(reads.iter_times(0..1000).rev().count(), 100, "open part at {first}");
        let mut n = 0;
        reads
            .scan(0..1000, false, |b| {
                n += b.starts.len();
                core::ops::ControlFlow::Continue(())
            })
            .expect("scan");
        assert_eq!(n, 100, "open part at {first}");
        assert_eq!(reads.node(0..200).expect("node"), Some(naive_node(100..200)), "open part at {first}");
    }
}

/// Taking a few items decodes a few: batches start at ITEMS_BATCH_FIRST and double up to ITEMS_BATCH (CORE-79).
#[test]
fn a_short_walk_decodes_a_short_batch() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 4096, 4096);
    let reads = r.event_reads(crate::describe::track_def_id(&def())).expect("reads");
    let mut it = reads.items_iter(0..4096);
    let first: Vec<u64> = it.by_ref().take(5).map(|i| i.expect("an item").ordinal).collect();
    assert_eq!(first, vec![0, 1, 2, 3, 4]);
    assert_eq!(it.front, ITEMS_BATCH_FIRST, "one batch of {ITEMS_BATCH_FIRST} decoded");
    let back = it.next_back().expect("an item").expect("an item");
    assert_eq!((back.ordinal, it.back), (4095, 4096 - ITEMS_BATCH_FIRST));
    let rest = it.by_ref().count() as u64;
    assert_eq!(rest, 4096 - 5 - 1);
}

/// Past a parse budget of 0, a walk takes each chunk once, not once per item or per group (CORE-79).
#[test]
fn a_walk_past_the_budget_parses_each_chunk_once() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run_with(root.path(), 1000, 3000);
    let id = crate::describe::track_def_id(&def());
    let reads = || r.event_reads(id).expect("reads").with_budget(0);
    let want: Vec<(i64, u8)> = (0..3000).map(|i| (i * 10, i as u8)).collect();
    let walk = reads();
    let got: Vec<(i64, u8)> = walk.iter_items(0..3000).map(|i| i.expect("an item")).map(|i| (i.start, i.payload[0])).collect();
    assert_eq!(got, want);
    assert_eq!(walk.parses(), 3, "items forward");
    let walk = reads();
    let mut got: Vec<(i64, u8)> = walk
        .iter_items(0..3000)
        .rev()
        .map(|i| i.expect("an item"))
        .map(|i| (i.start, i.payload[0]))
        .collect();
    got.reverse();
    assert_eq!(got, want);
    assert_eq!(walk.parses(), 3, "items back");
    let walk = reads();
    assert_eq!(walk.iter_times(0..3000).count(), 3000);
    assert_eq!(walk.parses(), 3, "times forward");
    let walk = reads();
    assert_eq!(walk.iter_times(0..3000).rev().count(), 3000);
    assert_eq!(walk.parses(), 3, "times back");
    let walk = reads();
    let mut n = 0;
    walk.scan(0..3000, false, |b| {
        n += b.starts.len();
        core::ops::ControlFlow::Continue(())
    })
    .expect("scan");
    assert_eq!((n, walk.parses()), (3000, 3), "scan");
    // both ends at once meet in the middle, each item once
    let walk = reads();
    let mut it = walk.iter_items(500..2600);
    let (mut front, mut back) = (Vec::new(), Vec::new());
    loop {
        match (it.next(), it.next_back()) {
            (None, None) => break,
            (f, b) => {
                front.extend(f.map(|i| i.expect("an item").ordinal));
                back.extend(b.map(|i| i.expect("an item").ordinal));
            }
        }
    }
    back.reverse();
    front.extend(back);
    assert_eq!(front, (500..2600).collect::<Vec<u64>>());
}

/// Reads over the same chunks share one directory: a snapshot's reads until a chunk is sealed, a reader's reads
/// always; slots for parsed chunks are allocated for the pages queries reach (CORE-79).
#[test]
fn reads_over_the_same_chunks_share_one_directory() {
    let root = tempfile::tempdir().expect("scratch");
    let r = run(root.path());
    let id = crate::describe::track_def_id(&def());
    let (a, b) = (r.event_reads(id).expect("reads"), r.event_reads(id).expect("reads"));
    assert!(Arc::ptr_eq(a.directory(), b.directory()), "a reader's reads");
    assert!(a.parsed.pages.iter().all(|p| p.get().is_none()), "no slot before a query");

    let live_root = tempfile::tempdir().expect("scratch");
    let mut o = RunOptions::deterministic();
    o.chunk_items = 100;
    o.window = 0;
    let rec = r.described().run.clone().expect("a run record");
    let mut w = RunWriter::create(live_root.path(), &rec, o).expect("create");
    let c =
        Clock::with_tick_resolution(ClockKey(0x4057), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "h".into()).expect("clock");
    w.add_clock(&c).expect("clock");
    let mut ev = w.add_events_track(&def()).expect("track");
    let live = w.live();
    let cache = crate::ChunkCache::new(1 << 20, crate::OpenFiles::new(core::num::NonZeroUsize::MIN));
    for i in 0..250i64 {
        ev.push(Tick(i * 10), Tick(i * 10), 0, &[]).expect("push");
    }
    let snap = |live: &crate::LiveRun| live.snapshot().tracks.get(&id).expect("the track").clone();
    let (s1, s2) = (snap(&live), snap(&live));
    let (a, b) = (s1.reads(Arc::clone(&cache)).expect("reads"), s2.reads(Arc::clone(&cache)).expect("reads"));
    assert!(Arc::ptr_eq(a.directory(), b.directory()), "snapshots with the same sealed chunks");
    assert_eq!(a.start(150).expect("start"), Some(1500));
    for i in 250..300i64 {
        ev.push(Tick(i * 10), Tick(i * 10), 0, &[]).expect("push");
    }
    let c = snap(&live).reads(Arc::clone(&cache)).expect("reads");
    assert!(!Arc::ptr_eq(a.directory(), c.directory()), "a chunk sealed since");
    assert_eq!(c.directory().len(), 3);
    drop(ev);
    w.finish().expect("finish");
}
