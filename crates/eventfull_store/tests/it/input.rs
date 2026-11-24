//! Inputs read through a run's writer and the lineage checkpoints it keeps of them.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_core::{EventsDef, InputCheckpoint, OpenRead, RangeHashed, RunId, TrackId};
use eventfull_store::input::{CHECKPOINT_CHUNKS_MAX, CHECKPOINT_ITEMS_MIN, LINEAGE_CLOCK, LINEAGE_TRACK};
use eventfull_store::{
    CloseAs, EventItem, InputOptions, InputReader, InputRefused, LineageOptions, LiveClock, ReadMode, ReadsAfter, Refused, RunLineage,
    RunOptions, RunReader, RunRefused, RunWriter, StoreError, run_lineage,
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

/// A run reading inputs, its lineage as `lineage` says.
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

/// The checkpoints of the run in `dir`, with their ticks.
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

/// The lineage of the run in `dir`.
fn lineage(dir: &eventfull_store::RunDir) -> RunLineage {
    run_lineage(&RunReader::open(dir, ReadMode::Prefix).expect("open").events).expect("lineage")
}

/// The range hash of items `first..end` of the source's track as its finished files state it, folded alone.
fn source_hash(dir: &eventfull_store::RunDir, track: TrackId, first: u64, end: u64) -> [u8; 32] {
    let mut hash = TrackHash::START;
    for p in eventfull_store::layout::piece_files(&dir.events()).expect("pieces") {
        let file = ww_tape_fs::FileSource::open(&p).expect("piece");
        let t = TapeReader::open(&file).expect("tape");
        hash = t
            .range_hash(
                ww_tape::TrackId::new(track.0),
                ww_tape::OwnerId([0; 32]),
                ww_tape::ItemNum::new(first)..ww_tape::ItemNum::new(end),
                hash,
            )
            .expect("hash")
            .hash;
    }
    hash.0
}

/// A checkpoint's hash; it must have one.
fn hash_of(cp: &InputCheckpoint) -> [u8; 32] {
    match cp.hash {
        RangeHashed::Folded { hash, .. } => hash,
        RangeHashed::Unknown(_) => panic!("a hash of a later kind in {cp:?}"),
    }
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

/// Checkpoints `cps` of the reads of `run` name whole chunks, one range after the other from 0 to `n`, each hash
/// the source's own (`src_dir`) over that range; the last one, at the finish, names every read.
fn checkpoints_follow(cps: &[(i64, InputCheckpoint)], run: eventfull_core::RunId, src_dir: &eventfull_store::RunDir, n: u64) {
    let mut next = 0;
    for (tick, cp) in cps {
        assert_eq!((cp.run, cp.track, cp.reader), (run, track_id(), 0));
        assert_eq!(cp.first, next, "ranges follow each other");
        assert!(cp.end % 64 == 0 || cp.end == n, "whole chunks: {cp:?}");
        assert!(cp.end == cp.first || cp.end - cp.first >= CHECKPOINT_ITEMS_MIN || cp.at_finish, "the floor: {cp:?}");
        assert_eq!(hash_of(cp), source_hash(src_dir, track_id(), cp.first, cp.end), "the source's own hash of {cp:?}");
        if let RangeHashed::Folded { stated, read, .. } = cp.hash {
            assert_eq!((stated + read) * 64, cp.end - cp.first, "each chunk counted once: {cp:?}");
        }
        assert_eq!((cp.late, cp.source_late, cp.past_final), (0, 0, false));
        assert!(*tick >= 0);
        next = cp.end;
    }
    let last = cps.last().expect("one").1;
    assert!(last.at_finish && last.tail.is_none(), "the finish names every read: {last:?}");
    assert_eq!(next, n, "the finish checkpoints the rest");
}

/// A reader hands out the source's final items only, in order of ordinal; the run's checkpoints name whole chunks,
/// one range after the other from 0, each hash equal to the source's own over that range, stated by its index.
#[test]
fn checkpoints_cover_the_chunks_read_whole_and_hash_as_the_source_states() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut src = source(root.path(), 64, 4);
    let mut w = consumer(root.path(), Some(by_chunks(2, &clock)));
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    let n = 6400i64;
    let mut read = Vec::new();
    for i in 0..n {
        src.push(1, Tick(i * 10), Tick(i * 10), 0, &i.to_le_bytes()).expect("push");
        if i % 97 == 0 {
            let snap = src.live().snapshot().tracks.remove(&track_id()).expect("the track");
            read.extend(drain(&mut input, 50));
            assert!(read.len() as u64 <= snap.stable_items(), "only final items are handed out");
            clock.fetch_add(1, Ordering::Release);
        }
    }
    let src_dir = src.dir().expect("a folder").clone();
    let finished = src.close(CloseAs::Closed).expect("finish source");
    read.extend(drain(&mut input, 64));
    assert_eq!((read.len() as u64).cast_signed(), n, "every item, once the source finished");
    assert!(
        read.iter()
            .enumerate()
            .all(|(i, item)| item.ordinal == i as u64 && item.start == (i as u64).cast_signed() * 10),
        "in order"
    );
    drop(input);
    let done = w.close(CloseAs::Closed).expect("close");
    let cps = checkpoints(done.dir.as_ref().expect("a folder"));
    assert!(cps.len() > 3, "checkpoints along the way: {}", cps.len());
    checkpoints_follow(&cps, finished.id, &src_dir, n as u64);
}

/// A run without lineage writes no lineage track and says so in its files; one that read nothing has nothing to say.
#[test]
fn a_run_without_lineage_says_its_reads_are_unknown() {
    let root = tempfile::tempdir().expect("scratch");
    let mut src = source(root.path(), 4, 0);
    let mut w = consumer(root.path(), None);
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    for i in 0..20i64 {
        src.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    assert_eq!(drain(&mut input, 3).len(), 20, "window 0: every item is final at once");
    drop(input);
    let done = w.close(CloseAs::Closed).expect("close");
    assert_eq!(checkpoints(done.dir.as_ref().expect("a folder")), [] as [(i64, eventfull_core::InputCheckpoint); 0]);
    assert!(
        matches!(lineage(done.dir.as_ref().expect("a folder")), RunLineage::NotKept(off) if off.run == src.id() && off.track == track_id())
    );
    let root2 = tempfile::tempdir().expect("scratch");
    let mut quiet = consumer(root2.path(), Some(LineageOptions::deterministic()));
    assert_eq!(
        lineage(quiet.close(CloseAs::Closed).expect("close").dir.as_ref().expect("a folder")),
        RunLineage::NoInputs
    );
    src.close(CloseAs::Closed).expect("finish source");
}

/// Checkpoints come by the clock too: one after the interval with something new, none without; the finish writes
/// the last.
#[test]
fn a_checkpoint_comes_after_the_interval_of_the_writers_clock() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut src = source(root.path(), 4, 0);
    let lineage_options = LineageOptions {
        checkpoint_chunks: CHECKPOINT_CHUNKS_MAX,
        checkpoint_interval: Some(Duration::from_secs(10)),
        clock: LiveClock::Manual(Arc::clone(&clock)),
    };
    let mut w = consumer(root.path(), Some(lineage_options));
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    for i in 0..8i64 {
        src.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    drain(&mut input, 100);
    let ns = |s: u64| s * 1_000_000_000;
    clock.store(ns(9), Ordering::Release);
    drain(&mut input, 100);
    clock.store(ns(10), Ordering::Release);
    // nothing new read, but two chunks read whole since the start: due
    drain(&mut input, 100);
    clock.store(ns(30), Ordering::Release);
    // nothing new since the checkpoint at 10 s: none
    drain(&mut input, 100);
    drop(input);
    clock.store(ns(40), Ordering::Release);
    let done = w.close(CloseAs::Closed).expect("close");
    let cps = checkpoints(done.dir.as_ref().expect("a folder"));
    let got: Vec<_> = cps.iter().map(|(t, c)| (*t, c.first, c.end, c.at_finish)).collect();
    assert_eq!(
        got,
        [((ns(10)).cast_signed(), 0, 8, false), ((ns(40)).cast_signed(), 8, 8, true)],
        "one by the clock, then the finish's"
    );
    src.close(CloseAs::Closed).expect("finish source");
}

/// A run reading past a source's final items keeps no relation values pointing into it, stored or for an index only,
/// whichever comes first.
#[test]
fn a_read_past_the_final_items_and_references_into_its_source_exclude_each_other() {
    let root = tempfile::tempdir().expect("scratch");
    let src = source(root.path(), 4, 2);
    let into = |run: RunId, number: u32, values: RelationValues| {
        let mut def = common::track(number, 1, &format!("out{number}"), "a", EventsDef::INSTANTS);
        def.relations = vec![RelationDefOwned {
            name: "source".into(),
            target: Some(RelationTarget { run: run.record, track: ww_tape::TrackId::new(track_id().0) }),
            values,
            // values for an index only need one; the range index needs values that never decrease
            monotone: values == RelationValues::IndexOnly,
            index: if values == RelationValues::IndexOnly {
                RelationIndex::Range
            } else {
                RelationIndex::None
            },
        }];
        def
    };
    let past = InputOptions { past_stable: true };
    for (seed, values) in [(4, RelationValues::Stored), (5, RelationValues::IndexOnly)] {
        let mut w = RunWriter::create(root.path(), &common::run_record(seed), options(16, 0)).expect("create");
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        let input = w.open_input(&src.input_source(), track_id(), past, &cache()).expect("open past");
        let refused = w.add_events_track(&into(src.id(), 2, values)).expect_err("a reference into a source read past");
        assert!(
            matches!(refused, StoreError::Refused(Refused::Input(InputRefused::PastStable { number: 2, .. }))),
            "{values:?}: {refused:?}"
        );
        drop(input);
        if values == RelationValues::IndexOnly {
            // ww_tape builds no index for values alone yet (R4): such a track is refused when it is added
            continue;
        }
        let mut w2 = RunWriter::create(root.path(), &common::run_record(seed + 10), options(16, 0)).expect("create");
        w2.add_clock(&common::clock(HOST, "host")).expect("clock");
        drop(w2.add_events_track(&into(src.id(), 3, values)).expect("a track with references"));
        let refused = w2.open_input(&src.input_source(), track_id(), past, &cache()).expect_err("refused");
        assert!(
            matches!(refused, StoreError::Refused(Refused::Input(InputRefused::PastStable { number: 3, .. }))),
            "{values:?}: {refused:?}"
        );
        let fine = w2.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache());
        assert!(fine.is_ok(), "final items only: {fine:?}");
    }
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
    let done = w.close(CloseAs::Closed).expect("close");
    let cps = checkpoints(done.dir.as_ref().expect("a folder"));
    let first = &cps.first().expect("the checkpoint asked for").1;
    assert_eq!((first.end, first.tail, first.past_final), (0, Some(OpenRead { count: 3, last_start: 30 }), true));
    assert_eq!(
        cps.iter().map(|(_, c)| c.late).sum::<u64>(),
        1,
        "the one item that went in among those read: {cps:?}"
    );
    src.close(CloseAs::Closed).expect("finish source");
}

/// A reader that read final items not sealed yet says so: the finish's checkpoint names them in its tail, the same as
/// a read nothing never looks.
#[test]
fn reads_of_items_not_sealed_yet_are_named_at_the_finish() {
    let root = tempfile::tempdir().expect("scratch");
    let mut src = source(root.path(), 100, 0);
    let mut w = consumer(root.path(), Some(LineageOptions::deterministic()));
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    for i in 0..50i64 {
        src.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    assert_eq!(drain(&mut input, 100).len(), 50);
    drop(input);
    let done = w.close(CloseAs::Closed).expect("close");
    let RunLineage::Kept { readers, .. } = lineage(done.dir.as_ref().expect("a folder")) else {
        panic!("kept")
    };
    let r = readers.first().expect("one reader");
    assert_eq!((r.covered, r.tail.map(|t| t.count), r.after), (0, Some(50), ReadsAfter::Nothing));
    src.close(CloseAs::Closed).expect("finish source");
}

/// Items of the source that went to its backfill run, which a reader of the track never sees, are counted in every
/// reader's checkpoints.
#[test]
fn the_sources_late_items_are_counted_for_every_reader() {
    let root = tempfile::tempdir().expect("scratch");
    let mut src = source(root.path(), 4, 0);
    let mut w = consumer(root.path(), Some(LineageOptions::deterministic()));
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    for s in [10, 20, 30, 5, 40] {
        src.push(1, Tick(s), Tick(s), 0, b"x").expect("push");
    }
    assert_eq!(drain(&mut input, 100).iter().map(|i| i.start).collect::<Vec<_>>(), [10, 20, 30, 40], "5 came late");
    drop(input);
    let done = w.close(CloseAs::Closed).expect("close");
    assert_eq!(checkpoints(done.dir.as_ref().expect("a folder")).last().map(|(_, c)| c.source_late), Some(1));
    src.close(CloseAs::Closed).expect("finish source");
}

/// One input opened twice: two readers, each with its own series of checkpoints.
#[test]
fn one_input_read_twice_gives_two_readers() {
    let root = tempfile::tempdir().expect("scratch");
    let mut src = source(root.path(), 4, 0);
    let mut w = consumer(root.path(), Some(LineageOptions::deterministic()));
    let mut a = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    let mut b = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    assert_eq!((a.reader(), b.reader()), (0, 1));
    for i in 0..40i64 {
        src.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    drain(&mut a, 100);
    b.read(10).expect("read");
    drop((a, b));
    let done = w.close(CloseAs::Closed).expect("close");
    let RunLineage::Kept { readers, .. } = lineage(done.dir.as_ref().expect("a folder")) else {
        panic!("kept")
    };
    let ends: Vec<_> = readers.iter().map(|r| (r.reader, r.covered, r.after)).collect();
    assert_eq!(ends, [(0, 40, ReadsAfter::Nothing), (1, 8, ReadsAfter::Nothing)], "each reader its own series");
    src.close(CloseAs::Closed).expect("finish source");
}

/// The source's chunks damaged after they were read: their stretch is still folded over the unit hashes the source's
/// writer stated at seal, in memory, no file opened, so the hash is the one stated before the damage. Finding the damage
/// is a verify's (`checkpoints::a_lineage_is_stated_equal_by_the_index_and_proven_equal_by_the_bytes`).
#[test]
fn a_source_damaged_after_its_read_keeps_the_hash_its_writer_stated() {
    let root = tempfile::tempdir().expect("scratch");
    let mut src = source(root.path(), 4, 0);
    let mut w = consumer(root.path(), Some(LineageOptions::deterministic()));
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    for i in 0..40i64 {
        src.push(1, Tick(i), Tick(i), 0, &[7; 64]).expect("push");
    }
    src.seal_all().expect("seal");
    let src_dir = src.dir().expect("a folder").clone();
    drop(src);
    assert_eq!(drain(&mut input, 100).len(), 40);
    drop(input);
    let stated = source_hash(&src_dir, track_id(), 0, 40);
    // the source's piece ended as it is, its index then its middle damaged: a walk would meet bytes no block explains
    let piece = eventfull_store::layout::piece_files(&src_dir.events())
        .expect("pieces")
        .into_iter()
        .next()
        .expect("a piece");
    let mut bytes = std::fs::read(&piece).expect("piece");
    let len = bytes.len();
    for b in bytes.iter_mut().skip(len / 2).take(len / 2) {
        *b ^= 0x5a;
    }
    std::fs::write(&piece, &bytes).expect("damage");
    let done = w.close(CloseAs::Closed).expect("close");
    let cps = checkpoints(done.dir.as_ref().expect("a folder"));
    let folded: Vec<_> = cps.iter().filter(|(_, c)| c.end > c.first).map(|(_, c)| *c).collect();
    assert!(
        folded
            .iter()
            .all(|c| matches!(c.hash, RangeHashed::Folded { stated, read: 0, .. } if stated * 4 == c.end - c.first)),
        "every chunk folded as stated, none read: {cps:?}"
    );
    assert_eq!(folded.first().map(|c| (c.first, c.end)), Some((0, 40)), "one stretch over all: {cps:?}");
    assert_eq!(folded.first().map(hash_of), Some(stated), "the hash stated before the damage");
}

/// Lineage chunks in each piece file of `dir`'s events chain, finished or not, in order of the pieces.
fn lineage_chunks_per_piece(dir: &eventfull_store::RunDir) -> Vec<usize> {
    let mut pieces = eventfull_store::layout::piece_files(&dir.events()).expect("pieces");
    pieces.sort();
    pieces
        .iter()
        .map(|p| {
            let bytes = std::fs::read(p).expect("piece");
            let mut at = 0;
            let mut n = 0;
            while let Some(rest) = bytes.get(at..) {
                let Ok(len) = ww_tape::block_len(rest) else { break };
                let Some(block) = rest.get(..len) else { break };
                if let Ok(b) = ww_tape::Block::read(block)
                    && b.chunk().is_some_and(|c| c.head().track_number.get() == LINEAGE_TRACK)
                {
                    n += 1;
                }
                at += len;
            }
            n
        })
        .collect()
}

/// A producer that reads a little, then writes, step by step: `steps` of `per_step` source items read and 16 items of
/// its own pushed; its run, the source's.
fn read_and_write(root: &Path, o: RunOptions, steps: i64, per_step: i64) -> (RunWriter, common::W) {
    let mut src = source(root, 4, 0);
    let mut w = RunWriter::create(root, &common::run_record(2), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut out = w.add_events_track(&common::track(1, 1, "out", "b", EventsDef::INSTANTS)).expect("track");
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    for step in 0..steps {
        for i in 0..per_step {
            src.push(1, Tick(step * per_step + i), Tick(step * per_step + i), 0, b"in").expect("push");
        }
        drain(&mut input, 100);
        for i in 0..16 {
            out.push(Tick(step * 16 + i), Tick(step * 16 + i), 0, b"out").expect("push");
        }
    }
    drop((input, out));
    (w, src)
}

/// Each piece of the run carries the lineage of what was read before it was cut: checkpoints come at every cut with
/// something new, none by chunks or time here. Each step reads before it writes, so every cut follows a read.
#[test]
fn every_piece_carries_the_lineage_read_before_its_cut() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = options(16, 0);
    o.cut.chunks = exact_units::Count::new(2);
    o.lineage = Some(by_chunks(CHECKPOINT_CHUNKS_MAX, &Arc::default()));
    let (mut w, src) = read_and_write(root.path(), o, 10, 8);
    let done = w.close(CloseAs::Closed).expect("close");
    let per_piece = lineage_chunks_per_piece(done.dir.as_ref().expect("a folder"));
    assert!(per_piece.len() > 3, "several pieces: {per_piece:?}");
    // the last piece holds what was written after the last read: nothing new to checkpoint there but the finish's
    assert!(per_piece.iter().all(|n| *n >= 1), "a checkpoint in every piece: {per_piece:?}");
    let cps = checkpoints(done.dir.as_ref().expect("a folder"));
    assert_eq!(
        cps.last().map(|(_, c)| (c.end, c.at_finish)),
        Some((80, true)),
        "every chunk of the source read: {cps:?}"
    );
    drop(src);
}

/// A run that stops at any block boundary recovers with its checkpoints a gap-free prefix of what it wrote, each hash
/// the source's own; its lineage then says how far each reader is covered and that the rest is unknown. Only a cut
/// inside the first describe set leaves a run that doesn't read.
#[test]
fn checkpoints_survive_a_crash_at_every_block_boundary() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut o = options(16, 0);
    o.cut.chunks = exact_units::Count::new(0);
    o.lineage = Some(by_chunks(1, &clock));
    let (w, mut src) = read_and_write(root.path(), o.clone(), 12, 400);
    let dir = w.dir().expect("a folder").clone();
    drop(w);
    let src_dir = src.dir().expect("a folder").clone();
    src.seal_all().expect("seal");
    let piece = eventfull_store::layout::piece_files(&dir.events())
        .expect("pieces")
        .into_iter()
        .find(|p| p.extension().is_some_and(|e| e == "partial"))
        .expect("an unfinished piece");
    let bytes = std::fs::read(&piece).expect("piece");
    let mut ends = vec![0];
    let mut first_chunk = None;
    while let Some(rest) = bytes.get(*ends.last().expect("one")..) {
        let Ok(len) = ww_tape::block_len(rest) else { break };
        let at = *ends.last().expect("one");
        if first_chunk.is_none() && rest.get(..len).and_then(|b| ww_tape::Block::read(b).ok()).is_some_and(|b| b.chunk().is_some()) {
            first_chunk = Some(at);
        }
        if at + len > bytes.len() {
            break;
        }
        ends.push(at + len);
    }
    let first_chunk = first_chunk.expect("a chunk");
    let mut seen = 0;
    for &cut in &ends {
        let scratch = tempfile::tempdir().expect("scratch");
        let copy = eventfull_store::RunDir::new(scratch.path(), dir.id());
        crate::recover::copy_dir(dir.path(), copy.path());
        std::fs::write(copy.events().join(piece.file_name().expect("a name")), &bytes[..cut]).expect("cut");
        match RunWriter::recover(scratch.path(), dir.id(), &o) {
            Ok(_) => {}
            Err(StoreError::Runs(RunRefused::Unreadable { .. })) => {
                assert!(cut <= first_chunk, "only a cut inside the first describe set leaves no run: {cut}");
                continue;
            }
            Err(e) => panic!("recover at {cut}: {e:?}"),
        }
        let cps = checkpoints(&copy);
        let mut next = 0;
        for (_, cp) in &cps {
            assert_eq!(cp.first, next, "gap-free at {cut}");
            assert_eq!(hash_of(cp), source_hash(&src_dir, track_id(), cp.first, cp.end), "the source's hash at {cut}");
            assert!(!cp.at_finish, "no finish before the crash");
            next = cp.end;
        }
        if let RunLineage::Kept { readers, .. } = lineage(&copy) {
            let r = readers.first().expect("one reader");
            assert_eq!((r.covered, r.after), (next, ReadsAfter::Unknown), "covered so far, the rest unknown at {cut}");
        }
        seen = seen.max(cps.len());
    }
    assert!(seen > 2, "checkpoints in the sweep: {seen}");
    src.close(CloseAs::Closed).expect("finish source");
}

/// Same calls, same bytes, with an input and its lineage: deterministic mode ticks every checkpoint at 0.
#[test]
fn a_run_with_inputs_writes_the_same_bytes_again() {
    let mut runs = Vec::new();
    for _ in 0..2 {
        let root = tempfile::tempdir().expect("scratch");
        let mut o = options(16, 0);
        o.cut.chunks = exact_units::Count::new(3);
        let (mut w, mut src) = read_and_write(root.path(), o, 6, 8);
        let done = w.close(CloseAs::Closed).expect("close");
        assert_ne!(checkpoints(done.dir.as_ref().expect("a folder")), [] as [(i64, eventfull_core::InputCheckpoint); 0]);
        runs.push(crate::determinism::files(done.dir.as_ref().expect("a folder").path()));
        src.seal_all().expect("seal");
        drop(root);
    }
    assert!(runs[0] == runs[1], "the same bytes");
}
