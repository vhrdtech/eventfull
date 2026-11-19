//! Inputs read through a run's writer and the lineage checkpoints it keeps of them.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_store::InputReader;

use eventfull_core::{EventsDef, InputCheckpoint, RunId, TrackId};
use eventfull_store::input::{CHECKPOINT_CHUNKS_MAX, LINEAGE_CLOCK, LINEAGE_TRACK};
use eventfull_store::{
    EventItem, InputOptions, InputRefused, LineageOptions, LiveClock, ReadMode, Refused, RunReader, RunWriter, StoreError,
};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;
use ww_tape::piece::TrackHash;
use ww_tape::{RelationDefOwned, RelationIndex, RelationTarget, RelationValues, TapeReader};

use crate::common::{self, HOST};
use crate::live::{cache, options, track_id};

/// A source run of one track (number 1) written with chunks of `chunk` items and window `window`.
fn source(root: &Path, chunk: u32, window: u32) -> common::W {
    crate::live::writer(root, 1, options(chunk, window))
}

/// A run reading inputs, its lineage as `lineage` says; one track of its own, number 1.
fn consumer(root: &Path, lineage: Option<LineageOptions>) -> RunWriter {
    let mut o = options(16, 0);
    o.lineage = lineage;
    let mut w = RunWriter::create(root, &common::run_record(2), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w
}

/// Checkpoints after every `chunks` source chunks, on `clock`, no interval.
fn by_chunks(chunks: u32, clock: &Arc<AtomicU64>) -> LineageOptions {
    LineageOptions {
        checkpoint_chunks: chunks,
        checkpoint_interval: None,
        clock: LiveClock::Manual(Arc::clone(clock)),
    }
}

/// The checkpoints of the finished run in `dir`, with their ticks.
fn checkpoints(dir: &eventfull_store::RunDir) -> Vec<(i64, InputCheckpoint)> {
    let r = RunReader::open(dir, ReadMode::Prefix).expect("open");
    let Some(def) = r.events.described().tracks.get(&LINEAGE_TRACK) else {
        return Vec::new();
    };
    let id = eventfull_store::describe::track_def_id(def);
    let items = r.events.items(id, None).expect("items").items;
    items
        .iter()
        .map(|i| (i.start, InputCheckpoint::from_ww_bytes_owned(&i.payload).expect("a checkpoint")))
        .collect()
}

/// The range hash of items `first..end` of the source's track as its finished files state it, folded alone.
fn source_hash(dir: &eventfull_store::RunDir, track: TrackId, first: u64, end: u64) -> [u8; 32] {
    let mut hash = TrackHash::START;
    for p in eventfull_store::layout::piece_files(&dir.events()).expect("pieces") {
        let file = ww_tape_fs::FileSource::open(&p).expect("piece");
        let t = TapeReader::open(&file).expect("tape");
        hash = t.range_hash(track.0, ww_tape::OwnerId([0; 32]), first..end, hash).expect("hash").hash;
    }
    hash.0
}

/// Read everything there is now, `max` at a time.
fn drain(r: &mut InputReader, max: usize) -> Vec<EventItem> {
    let mut all = Vec::new();
    loop {
        let got = r.read(max).expect("read");
        if got.is_empty() {
            return all;
        }
        all.extend(got);
    }
}

/// A reader hands out the source's final items only, in order of ordinal; the run's checkpoints name whole chunks,
/// one range after the other from 0, each hash equal to the source's own over that range.
#[test]
fn checkpoints_cover_the_chunks_read_whole_and_hash_as_the_source_states() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut src = source(root.path(), 8, 4);
    let mut w = consumer(root.path(), Some(by_chunks(2, &clock)));
    let c = cache();
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &c).expect("open");
    let mut read = Vec::new();
    for i in 0..100i64 {
        src.push(1, Tick(i * 10), Tick(i * 10), 0, &i.to_le_bytes()).expect("push");
        if i % 7 == 0 {
            let snap = src.live().snapshot().tracks.remove(&track_id()).expect("the track");
            let got = drain(&mut input, 5);
            read.extend(got);
            assert!(read.len() as u64 <= snap.stable_items(), "only final items are handed out");
            clock.fetch_add(1, Ordering::Release);
        }
    }
    let src_dir = src.dir().clone();
    let finished = src.finish().expect("finish source");
    read.extend(drain(&mut input, 64));
    assert_eq!(read.len(), 100, "every item, once the source finished");
    assert!(
        read.iter().enumerate().all(|(i, item)| item.ordinal == i as u64 && item.start == i as i64 * 10),
        "in order"
    );
    drop(input);
    let done = w.finish().expect("finish");
    let cps = checkpoints(&done.dir);
    assert!(cps.len() > 3, "checkpoints along the way: {}", cps.len());
    let mut next = 0;
    for (tick, cp) in &cps {
        assert_eq!((cp.run, cp.track), (finished.dir.id(), track_id()));
        assert_eq!(cp.first, next, "ranges follow each other");
        assert!(cp.end > cp.first && cp.end % 8 == 0 || cp.end == 100, "whole chunks: {cp:?}");
        assert_eq!(
            cp.range_hash,
            source_hash(&src_dir, track_id(), cp.first, cp.end),
            "the source's own hash of {cp:?}"
        );
        assert_eq!((cp.open, cp.late), (None, 0));
        assert!(*tick >= 0);
        next = cp.end;
    }
    assert_eq!(next, 100, "the finish checkpoints the rest");
}

/// A run without lineage writes no lineage track, and reads its inputs all the same.
#[test]
fn a_run_without_lineage_writes_no_lineage_track() {
    let root = tempfile::tempdir().expect("scratch");
    let mut src = source(root.path(), 4, 0);
    let mut w = consumer(root.path(), None);
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    for i in 0..20i64 {
        src.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    assert_eq!(drain(&mut input, 3).len(), 20, "window 0: every item is final at once");
    drop(input);
    let done = w.finish().expect("finish");
    assert!(checkpoints(&done.dir).is_empty());
    src.finish().expect("finish source");
}

/// Checkpoints come by the clock too: one after the interval with something new, none without.
#[test]
fn a_checkpoint_comes_after_the_interval_of_the_writers_clock() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut src = source(root.path(), 4, 0);
    let lineage = LineageOptions {
        checkpoint_chunks: CHECKPOINT_CHUNKS_MAX,
        checkpoint_interval: Some(Duration::from_secs(10)),
        clock: LiveClock::Manual(Arc::clone(&clock)),
    };
    let mut w = consumer(root.path(), Some(lineage));
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    for i in 0..8i64 {
        src.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    drain(&mut input, 100);
    let ns = |s: u64| s * 1_000_000_000;
    clock.store(ns(9), Ordering::Release);
    drain(&mut input, 100);
    clock.store(ns(10), Ordering::Release);
    // nothing new read, but two chunks hashed since the start: due
    drain(&mut input, 100);
    clock.store(ns(30), Ordering::Release);
    // nothing new since the checkpoint at 10 s: none
    drain(&mut input, 100);
    drop(input);
    clock.store(ns(40), Ordering::Release);
    let done = w.finish().expect("finish");
    let cps = checkpoints(&done.dir);
    assert_eq!(cps.len(), 1, "one by the clock, nothing left at the finish: {cps:?}");
    assert_eq!((cps[0].0, cps[0].1.first, cps[0].1.end), (ns(10) as i64, 0, 8));
    src.finish().expect("finish source");
}

/// A run reading past a source's final items keeps no relation values pointing into it, whichever comes first.
#[test]
fn a_read_past_the_final_items_and_references_into_its_source_exclude_each_other() {
    let root = tempfile::tempdir().expect("scratch");
    let src = source(root.path(), 4, 2);
    let into = |run: RunId| {
        let mut def = common::track(2, 1, "out", "a", EventsDef::INSTANTS);
        def.relations = vec![RelationDefOwned {
            name: "source".into(),
            target: Some(RelationTarget { run: run.record, track: track_id().0 }),
            values: RelationValues::Stored,
            monotone: true,
            index: RelationIndex::None,
        }];
        def
    };
    let past = InputOptions { past_stable: true };
    let mut w = consumer(root.path(), None);
    let input = w.open_input(&src.input_source(), track_id(), past, &cache()).expect("open past");
    let refused = w
        .add_events_track(&into(src.dir().id()))
        .expect_err("a reference into a source read past its final items");
    assert!(
        matches!(refused, StoreError::Refused(Refused::Input(InputRefused::PastStable { number: 2, .. }))),
        "{refused:?}"
    );
    drop(input);
    let mut w2 = RunWriter::create(root.path(), &common::run_record(4), options(16, 0)).expect("create");
    w2.add_clock(&common::clock(HOST, "host")).expect("clock");
    drop(w2.add_events_track(&into(src.dir().id())).expect("a track with references"));
    let refused = w2.open_input(&src.input_source(), track_id(), past, &cache()).expect_err("refused");
    assert!(
        matches!(refused, StoreError::Refused(Refused::Input(InputRefused::PastStable { number: 2, .. }))),
        "{refused:?}"
    );
    assert!(
        w2.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).is_ok(),
        "final items only: fine"
    );
}

/// The lineage track's number and clock key are the store's.
#[test]
fn the_lineage_tracks_number_and_clock_are_refused_to_producers() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = consumer(root.path(), None);
    let def = common::track(LINEAGE_TRACK, 1, "mine", "a", EventsDef::INSTANTS);
    assert!(matches!(w.add_events_track(&def), Err(StoreError::Refused(Refused::TrackNumberTaken { .. }))));
    assert!(matches!(
        w.add_clock(&common::clock(LINEAGE_CLOCK, "mine")),
        Err(StoreError::Refused(Refused::ClockTaken { .. }))
    ));
}

/// A reader past the final items records what it read past the hashed chunks, and the late items that went in among
/// them once they are hashed.
#[test]
fn a_reader_past_the_final_items_counts_late_items_among_those_it_read() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut src = source(root.path(), 4, 4);
    let mut w = consumer(root.path(), Some(by_chunks(1, &clock)));
    let past = InputOptions { past_stable: true };
    let mut input = w.open_input(&src.input_source(), track_id(), past, &cache()).expect("open");
    for s in [10, 20, 30] {
        src.push(1, Tick(s), Tick(s), 0, b"x").expect("push");
    }
    let first = drain(&mut input, 100);
    assert_eq!(first.iter().map(|i| i.start).collect::<Vec<_>>(), [10, 20, 30], "open items, read before final");
    // inside the window: it goes in before 20 and 30, which the reader had as ordinals 1 and 2
    src.push(1, Tick(15), Tick(15), 0, b"x").expect("push");
    w.checkpoint().expect("checkpoint");
    for s in 40..60 {
        src.push(1, Tick(s), Tick(s), 0, b"x").expect("push");
    }
    drain(&mut input, 100);
    drop(input);
    let done = w.finish().expect("finish");
    let cps = checkpoints(&done.dir);
    let opened = cps.iter().find(|(_, c)| c.open.is_some()).expect("a checkpoint with an open read");
    assert_eq!(opened.1.open.map(|o| (o.count, o.last_start)), Some((3, 30)));
    assert_eq!(
        cps.iter().map(|(_, c)| c.late).sum::<u64>(),
        1,
        "the one item that went in among those read: {cps:?}"
    );
    src.finish().expect("finish source");
}
