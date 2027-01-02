//! A run's lineage checked against its sources: stated equal by the source's index, proven equal by its bytes,
//! damaged, ambiguous, and the ranges the lineage can't speak for.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{EventsDef, RunId, RunRecordOwned};
use eventfull_store::checkpoints::{Absent, Unchecked};
use eventfull_store::input::FaultKind;
use eventfull_store::{
    ChunkChecks, CloseAs, InputOptions, InputReader, InputRefused, LineageCheck, LineageOptions, LiveClock, ProjectFile, ReadMode,
    ReaderCheck, ReadsAfter, Refused, RunWriter, SpanCheck, Store, StoreError, StoreOptions,
};
use eventfull_store::{RunLineage, run_lineage};
use eventfull_time::Tick;
use ww_tape::TrackDefOwned;

use crate::common::{self, HOST};
use crate::live::{cache, options, track_id};

/// Items the source holds: 16 pieces of 16 chunks of 16 items.
const ITEMS: u64 = 4096;

/// The source's track, owned by `owner`.
fn source_def(owner: [u8; 32]) -> TrackDefOwned {
    TrackDefOwned {
        owner,
        ..common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true })
    }
}

/// The source's options: chunks of 16 items, pieces of 16 chunks.
fn source_options() -> eventfull_store::RunOptions {
    let mut o = options(16, 0);
    o.cut.chunks = exact_units::Count::new(16);
    o
}

/// The source run (always the same id), its track owned by `owner`; not finished.
fn source(root: &Path, owner: [u8; 32]) -> common::W {
    with_track(common::W::create(root, &common::run_record(1), source_options()).expect("create"), owner)
}

fn with_track<R: common::Closes>(mut w: common::W<R>, owner: [u8; 32]) -> common::W<R> {
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&source_def(owner)).expect("track");
    w
}

fn push_source<R: common::Closes>(src: &mut common::W<R>, from: u64, to: u64, payload: &[u8]) {
    for i in from..to {
        let t = Tick(i64::try_from(i).expect("small"));
        src.push(1, t, t, 0, payload).expect("push");
    }
}

fn drain(r: &mut InputReader) {
    while !r.read(100).expect("read").is_empty() {}
}

/// A source and a run reading all of it as it is written, a checkpoint every 1024 items, its own pieces cut every
/// two chunks of its output; `finish` says whether the reading run finishes.
fn read_whole(root: &Path, finish: bool) -> (RunId, RunId) {
    let project = common::project_cut(root, source_options().cut);
    let src = with_track(common::W::begin_in(&project, &common::run_record(1), source_options()).expect("begin"), [0; 32]);
    read_from(src, &project, finish)
}

/// [read_whole] from the source `src` writes in `project`, which closes after both runs.
fn read_from<R: common::Closes>(mut src: common::W<R>, project: &ProjectFile, finish: bool) -> (RunId, RunId) {
    let mut o = options(16, 0);
    o.cut.chunks = exact_units::Count::new(2);
    o.lineage = Some(LineageOptions {
        checkpoint_chunks: 1,
        checkpoint_interval: None,
        clock: LiveClock::Manual(Arc::default()),
    });
    let mut w = RunWriter::begin_in(project, &common::run_record(2), o).expect("begin");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut out = w.add_events_track(&common::track(1, 1, "out", "b", EventsDef::INSTANTS)).expect("track");
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    for step in 0..ITEMS / 128 {
        push_source(&mut src, step * 128, (step + 1) * 128, b"in");
        drain(&mut input);
        for i in 0..16 {
            let t = Tick(i64::try_from(step * 16 + i).expect("small"));
            out.push(t, t, 0, b"out").expect("push");
        }
    }
    let source = src.id();
    src.close(CloseAs::Closed).expect("finish source");
    drain(&mut input);
    drop((input, out));
    let id = w.id();
    if finish {
        w.close(CloseAs::Closed).expect("close");
    }
    drop(w);
    project.close().expect("close the project");
    (source, id)
}

fn store(root: &Path, _session: u64) -> Store {
    Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("open")
}

/// The one reader of run `id`, its lineage checked with `checks` by a store opened now.
fn checked(root: &Path, id: RunId, checks: ChunkChecks) -> ReaderCheck {
    match store(root, 9).verify_lineage(id, checks).expect("verify") {
        LineageCheck::Checked { mut readers, lost, faults } if readers.len() == 1 && lost.is_empty() && faults.is_empty() => {
            readers.remove(0)
        }
        other => panic!("one reader: {other:?}"),
    }
}

/// The ranges of `r` with their checks, after asserting they follow each other from 0.
fn spans(r: &ReaderCheck) -> Vec<(u64, u64, SpanCheck)> {
    let mut at = 0;
    for s in &r.spans {
        assert_eq!(s.first, at, "ranges follow each other: {:?}", r.spans);
        at = s.end;
    }
    r.spans.iter().map(|s| (s.first, s.end, s.check.clone())).collect()
}

/// Every range of `r` checked as `want`, up to every item of the source.
fn all(r: &ReaderCheck, want: &SpanCheck) {
    let got = spans(r);
    assert!(got.len() >= 4, "a checkpoint per 1024 items: {got:?}");
    assert!(got.iter().all(|(_, _, c)| c == want), "all {want:?}: {got:?}");
    assert_eq!(r.covered, ITEMS);
}

/// The project file holding the source's item `item`, and the offset in it and length of the chunk holding it.
fn chunk_of(root: &Path, source: RunId, item: u64) -> (std::path::PathBuf, u64, u32) {
    let r = common::RunAt::new(root, source).open(ReadMode::Prefix).expect("open");
    let c = *r
        .events
        .chunks(track_id())
        .expect("the chain reads")
        .iter()
        .find(|c| c.first_item <= item && item < c.first_item + c.count)
        .expect("a chunk");
    (common::project_path(root), c.offset, c.len)
}

/// The overview takes the source's index at its word; a strict check proves each unit hash, and finds a chunk whose
/// bytes changed under an unchanged index.
#[test]
fn a_lineage_is_stated_equal_by_the_index_and_proven_equal_by_the_bytes() {
    let root = tempfile::tempdir().expect("scratch");
    let (source, run) = read_whole(root.path(), true);
    let overview = checked(root.path(), run, ChunkChecks::Overview);
    all(&overview, &SpanCheck::StatedEqual);
    assert_eq!((overview.after, overview.tail, overview.stale.len()), (ReadsAfter::Nothing, None, 0));
    all(&checked(root.path(), run, ChunkChecks::Strict), &SpanCheck::ProvenEqual);
    // a byte of a chunk's payload in the source's sixth chunk of 256 items, its index left as it was
    let (piece, offset, len) = chunk_of(root.path(), source, 5 * 256 + 40);
    let mut bytes = std::fs::read(&piece).expect("piece");
    let at = usize::try_from(offset).expect("small") + usize::try_from(len).expect("small") - 8;
    bytes[at] ^= 0xff;
    std::fs::write(&piece, bytes).expect("damage");
    all(&checked(root.path(), run, ChunkChecks::Overview), &SpanCheck::StatedEqual);
    let strict = spans(&checked(root.path(), run, ChunkChecks::Strict));
    for (first, end, check) in &strict {
        let holds = *first < 6 * 256 && *end > 5 * 256;
        let want = if holds { SpanCheck::Damaged } else { SpanCheck::ProvenEqual };
        assert_eq!(*check, want, "{first}..{end}: {strict:?}");
    }
}

/// A source two runs claim is ambiguous and not checked.
#[test]
fn a_source_claimed_twice_is_ambiguous() {
    let root = tempfile::tempdir().expect("scratch");
    let (source, run) = read_whole(root.path(), true);
    // a copy registered with the store, under a new id with the source's as its alias
    let copy = {
        let s = store(root.path(), 3);
        let record = RunRecordOwned { aliases: vec![source], ..common::run_record(5) };
        let mut w = common::W::new(s.begin_run(&record, options(16, 0)).expect("begin"));
        w.add_clock(&common::clock(HOST, "host")).expect("clock");
        w.close(CloseAs::Closed).expect("close").id
    };
    let mut both = vec![source, copy];
    both.sort();
    all(
        &checked(root.path(), run, ChunkChecks::Strict),
        &SpanCheck::Absent(Absent::Ambiguous { claimants: both, count: 2 }),
    );
}

/// A source written into another project is no run of this one: unresolved, never checked.
#[test]
fn a_source_of_another_project_is_unresolved() {
    let root = tempfile::tempdir().expect("scratch");
    let other = tempfile::tempdir().expect("scratch");
    let elsewhere = common::project_cut(other.path(), source_options().cut);
    let src = with_track(common::W::begin_in(&elsewhere, &common::run_record(1), source_options()).expect("begin"), [0; 32]);
    let (_, run) = read_from(src, &common::project_cut(root.path(), source_options().cut), true);
    elsewhere.close().expect("closed");
    all(&checked(root.path(), run, ChunkChecks::Strict), &SpanCheck::Absent(Absent::Unresolved));
}

/// A deleted source keeps its bytes until they are removed: its ranges are still checked.
#[test]
fn a_deleted_source_is_still_checked() {
    let root = tempfile::tempdir().expect("scratch");
    let (source, run) = read_whole(root.path(), true);
    let s = store(root.path(), 2);
    common::withdraw_run(&s, source);
    s.delete_run(source).expect("delete");
    s.close().expect("closed");
    all(&checked(root.path(), run, ChunkChecks::Strict), &SpanCheck::ProvenEqual);
}

/// A run stopped without its finish says what it read up to its last checkpoint, and that its reads after it are not
/// known.
#[test]
fn a_run_without_its_finish_leaves_its_reads_after_unknown() {
    let root = tempfile::tempdir().expect("scratch");
    let (_, run) = read_whole(root.path(), false);
    let r = checked(root.path(), run, ChunkChecks::Overview);
    assert_eq!(r.after, ReadsAfter::Unknown);
    assert!(r.spans.iter().all(|s| s.check == SpanCheck::StatedEqual), "{:?}", r.spans);
}

/// A track that carries an owner other than its run, a ww_tape file of another kind, is refused as an input.
#[test]
fn a_track_with_another_owner_is_refused_as_an_input() {
    let owned = tempfile::tempdir().expect("scratch");
    let src = source(owned.path(), [5; 32]);
    let mut w = RunWriter::begin_in(&src.w.project, &common::run_record(2), options(16, 0)).expect("begin");
    let refused = w
        .open_input(&src.input_source(), track_id(), InputOptions::default(), &cache())
        .expect_err("an owner");
    assert!(
        matches!(refused, StoreError::Refused(Refused::Input(InputRefused::ForeignOwner { owner, .. })) if owner == [5; 32]),
        "{refused:?}"
    );
    drop((w, src));
}

/// A byte of `file` flipped near the end of the block at `offset` of `len` bytes.
fn flip(file: &Path, offset: u64, len: u32) {
    let mut bytes = std::fs::read(file).expect("file");
    let at = usize::try_from(offset).expect("small") + usize::try_from(len).expect("small") - 8;
    bytes[at] ^= 0xff;
    std::fs::write(file, bytes).expect("damage");
}

/// A lineage chunk that doesn't read is a fault named by its items, never a shorter answer: the gap it leaves is
/// lineage damaged, and the checkpoints after it are checked still.
#[test]
fn a_damaged_lineage_chunk_is_a_fault_and_the_checkpoints_after_it_stand() {
    let root = tempfile::tempdir().expect("scratch");
    let (_, run) = read_whole(root.path(), true);
    let r = common::RunAt::new(root.path(), run).open(ReadMode::Prefix).expect("open");
    let id = eventfull_store::input::lineage_track(r.events.described()).expect("lineage");
    // the lineage item of the checkpoint naming 1024..2048
    let RunLineage::Kept { readers, .. } = run_lineage(&r.events).expect("lineage") else {
        panic!("kept");
    };
    let at = readers[0]
        .checkpoints
        .iter()
        .position(|c| (c.first, c.end) == (1024, 2048))
        .expect("a checkpoint of 1024..2048");
    let ordinal = readers[0].ordinals[at];
    let c = *r
        .events
        .chunks(id)
        .unwrap()
        .iter()
        .find(|c| c.first_item <= ordinal && ordinal < c.first_item + c.count)
        .expect("a chunk");
    drop(r);
    // checked on a copy at a fresh path: the verdicts this process keeps of the file it wrote would take the chunk
    // as written
    let fresh = tempfile::tempdir().expect("scratch");
    std::fs::copy(common::project_path(root.path()), common::project_path(fresh.path())).expect("copy");
    let root = fresh;
    flip(&common::project_path(root.path()), c.offset, c.len);
    let lost = c.first_item..c.first_item + c.count;
    let LineageCheck::Checked { readers, faults, .. } = store(root.path(), 9).verify_lineage(run, ChunkChecks::Overview).expect("verify")
    else {
        panic!("checked");
    };
    assert!(
        matches!(&faults[..], [f] if f.items == lost && matches!(f.why, FaultKind::Damaged(_))),
        "{faults:?}"
    );
    let r = &readers[0];
    let got = spans(r);
    let damaged = SpanCheck::Unchecked(Unchecked::LineageDamaged { items: lost });
    assert_eq!(got.iter().filter(|(_, _, c)| *c == damaged).count(), 1, "{got:?}");
    assert!(got.iter().all(|(_, _, c)| *c == damaged || *c == SpanCheck::StatedEqual), "{got:?}");
    assert_eq!((r.covered, r.after), (ITEMS, ReadsAfter::Nothing), "the checkpoints after the fault read");
}

/// A source chunk damaged before the run reads it stops the read at the chunk: no checkpoint names it as read, the
/// items read past the last whole chunk are its tail. The overview takes the source's index at its word; a strict check
/// finds the damage in the piece the last range shares with the chunk.
#[test]
fn a_source_chunk_damaged_before_its_read_stops_the_read_and_the_lineage() {
    let root = tempfile::tempdir().expect("scratch");
    let mut src = source(root.path(), [0; 32]);
    push_source(&mut src, 0, ITEMS, b"in");
    let (piece, offset, len) = chunk_of(root.path(), src.id(), 5 * 256 + 40);
    flip(&piece, offset, len);
    let mut o = options(16, 0);
    o.lineage = Some(LineageOptions {
        checkpoint_chunks: 1,
        checkpoint_interval: None,
        clock: LiveClock::Manual(Arc::default()),
    });
    let mut w = RunWriter::begin_in(&src.w.project, &common::run_record(2), o).expect("begin");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut input = w.open_input(&src.input_source(), track_id(), InputOptions::default(), &cache()).expect("open");
    let mut read = 0;
    let err = loop {
        match input.read(100) {
            Ok(v) => {
                assert!(!v.is_empty(), "the read stops at the damage, never at the end");
                read += v.len();
            }
            Err(e) => break e,
        }
    };
    assert_eq!(read, 1300, "items before the damaged chunk's 100");
    let StoreError::Damaged(d) = err else { panic!("damaged: {err:?}") };
    assert_eq!(d.ordinals.map(|o| (o.first, o.past)), Some((1312, 1328)), "{d:?}");
    drop(input);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    // the writer holds the project open: the source's close closes it once this one is gone
    drop(w);
    src.close(CloseAs::Closed).expect("finish source");
    let r = common::RunAt::new(root.path(), run).open(ReadMode::Prefix).expect("open");
    let RunLineage::Kept { readers, .. } = run_lineage(&r.events).expect("lineage") else {
        panic!("kept")
    };
    let last = readers.iter().flat_map(|r| &r.checkpoints).max_by_key(|c| c.end).expect("a checkpoint");
    assert_eq!((last.end, last.tail.map(|t| t.count)), (1296, Some(4)), "{last:?}");
    // a checkpoint once 1024 items are read, at the read of 100 that passes them: whole chunks to 1088
    let overview = spans(&checked(root.path(), run, ChunkChecks::Overview));
    assert_eq!(overview, [(0, 1088, SpanCheck::StatedEqual), (1088, 1296, SpanCheck::StatedEqual)]);
    // the piece of 1280..1536 holds the damaged chunk and the range's last chunks
    let strict = spans(&checked(root.path(), run, ChunkChecks::Strict));
    assert_eq!(strict, [(0, 1088, SpanCheck::ProvenEqual), (1088, 1296, SpanCheck::Damaged)]);
}
