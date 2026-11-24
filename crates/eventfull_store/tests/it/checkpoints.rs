//! A run's lineage checked against its sources: stated equal by the source's index, proven equal by its bytes,
//! changed, gone, unresolved, ambiguous, and the ranges the lineage can't speak for.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{EventsDef, RunId, RunRecordOwned};
use eventfull_store::checkpoints::{Absent, Gone, Unchecked};
use eventfull_store::input::{FaultKind, LINEAGE_TRACK};
use eventfull_store::{
    ChunkChecks, CloseAs, InputOptions, InputReader, InputRefused, LineageCheck, LineageOptions, LiveClock, ReadMode, ReaderCheck,
    ReadsAfter, Refused, RunReader, RunWriter, SpanCheck, Store, StoreError, StoreOptions, StoreRoots,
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

/// A source written whole and finished, its items holding `payload`, its track owned by `owner`.
fn finished_source(root: &Path, payload: &[u8], owner: [u8; 32]) -> RunId {
    let mut src = source(root, owner);
    push_source(&mut src, 0, ITEMS, payload);
    src.close(CloseAs::Closed).expect("close").id
}

fn drain(r: &mut InputReader) {
    while !r.read(100).expect("read").is_empty() {}
}

/// A source and a run reading all of it as it is written, a checkpoint every 1024 items, its own pieces cut every
/// two chunks of its output; `finish` says whether the reading run finishes.
fn read_whole(root: &Path, finish: bool) -> (RunId, RunId) {
    read_from(source(root, [0; 32]), root, finish)
}

/// [read_whole] from the source `src` writes.
fn read_from<R: common::Closes>(mut src: common::W<R>, root: &Path, finish: bool) -> (RunId, RunId) {
    let mut o = options(16, 0);
    o.cut.chunks = exact_units::Count::new(2);
    o.lineage = Some(LineageOptions {
        checkpoint_chunks: 1,
        checkpoint_interval: None,
        clock: LiveClock::Manual(Arc::default()),
    });
    let mut w = RunWriter::create(root, &common::run_record(2), o).expect("create");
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
    (source, id)
}

fn store(root: &Path, session: u64) -> Store {
    Store::open(StoreRoots::one(root), StoreOptions { session: Some(session), ..StoreOptions::deterministic() }).expect("open")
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

/// The source's piece file holding item `item`, and the offset and length of the chunk holding it.
fn chunk_of(root: &Path, source: RunId, item: u64) -> (std::path::PathBuf, u64, u32) {
    let r = RunReader::open(&eventfull_store::RunDir::new(root, source), ReadMode::Prefix).expect("open");
    let c = *r
        .events
        .chunks(track_id())
        .iter()
        .find(|c| c.first_item <= item && item < c.first_item + c.count)
        .expect("a chunk");
    let at = r.events.pieces()[c.piece];
    (r.events.sources().paths()[at.source].clone(), c.offset, c.len)
}

/// Unlink the first piece file of the chain in `dir`: what retention does.
fn remove_first_piece(dir: &Path) {
    let mut pieces = eventfull_store::layout::piece_files(dir).expect("pieces");
    pieces.sort();
    std::fs::remove_file(&pieces[0]).expect("remove");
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
    // a byte of a chunk's payload in the source's sixth piece, its index left as it was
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

/// A source of the same id holding other items is changed: by its index's word with the overview, proven by its bytes
/// with a strict check.
#[test]
fn a_source_holding_other_items_is_changed() {
    let root = tempfile::tempdir().expect("scratch");
    let other = tempfile::tempdir().expect("scratch");
    let (source, run) = read_whole(root.path(), true);
    assert_eq!(finished_source(other.path(), b"no", [0; 32]), source, "one run record, one id");
    let dir = eventfull_store::RunDir::new(root.path(), source);
    std::fs::remove_dir_all(dir.path()).expect("remove");
    crate::recover::copy_dir(eventfull_store::RunDir::new(other.path(), source).path(), dir.path());
    all(&checked(root.path(), run, ChunkChecks::Overview), &SpanCheck::Changed { proven: false });
    all(&checked(root.path(), run, ChunkChecks::Strict), &SpanCheck::Changed { proven: true });
}

/// Source pieces removed from the head of its chain leave their ranges gone, never changed; the run's own removed
/// pieces take the lineage of theirs with them.
#[test]
fn removed_pieces_leave_the_source_gone_or_the_lineage_gone() {
    let root = tempfile::tempdir().expect("scratch");
    let (source, run) = read_whole(root.path(), true);
    remove_first_piece(&eventfull_store::RunDir::new(root.path(), source).events());
    let got = spans(&checked(root.path(), run, ChunkChecks::Overview));
    for (first, end, check) in &got {
        let want = if *first < 256 {
            SpanCheck::Absent(Absent::Gone(Gone::HeadPieces))
        } else {
            SpanCheck::StatedEqual
        };
        assert_eq!(*check, want, "{first}..{end}: {got:?}");
    }
    // the run's pieces from its head, until the first checkpoint goes with one
    let own = eventfull_store::RunDir::new(root.path(), run).events();
    for _ in 0..eventfull_store::layout::piece_files(&own).expect("pieces").len() {
        remove_first_piece(&own);
        let got = spans(&checked(root.path(), run, ChunkChecks::Overview));
        if got.first().is_some_and(|(_, _, c)| *c == SpanCheck::Unchecked(Unchecked::LineageGone)) {
            assert!(got.iter().skip(1).all(|(_, _, c)| *c != SpanCheck::Unchecked(Unchecked::LineageGone)), "{got:?}");
            assert_eq!(got.last().map(|(_, end, _)| *end), Some(ITEMS), "{got:?}");
            return;
        }
        assert_eq!(
            got.first().map(|(_, _, c)| c),
            Some(&SpanCheck::Absent(Absent::Gone(Gone::HeadPieces))),
            "the first checkpoint is there: {got:?}"
        );
    }
    panic!("no piece held the first checkpoint");
}

/// A source no run of the store claims is unresolved; one two runs claim is ambiguous; neither is checked.
#[test]
fn a_source_not_here_is_unresolved_and_one_claimed_twice_is_ambiguous() {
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
    std::fs::remove_dir_all(eventfull_store::RunDir::new(root.path(), copy).path()).expect("remove");
    std::fs::remove_dir_all(eventfull_store::RunDir::new(root.path(), source).path()).expect("remove");
    all(&checked(root.path(), run, ChunkChecks::Strict), &SpanCheck::Absent(Absent::Unresolved));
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

/// A track that carries an owner, a ww_tape file of another kind, is refused as an input; a checkpoint whose source
/// now holds such a track is checked as that, never by its id alone.
#[test]
fn a_track_with_an_owner_is_named_by_no_checkpoint() {
    let root = tempfile::tempdir().expect("scratch");
    let owned = tempfile::tempdir().expect("scratch");
    let src = source(owned.path(), [5; 32]);
    let mut w = RunWriter::create(owned.path(), &common::run_record(2), options(16, 0)).expect("create");
    let refused = w
        .open_input(&src.input_source(), track_id(), InputOptions::default(), &cache())
        .expect_err("an owner");
    assert!(
        matches!(refused, StoreError::Refused(Refused::Input(InputRefused::ForeignOwner { owner, .. })) if owner == [5; 32]),
        "{refused:?}"
    );
    drop((w, src));
    let other = tempfile::tempdir().expect("scratch");
    let (source, run) = read_whole(root.path(), true);
    assert_eq!(finished_source(other.path(), b"in", [5; 32]), source, "one run record, one id");
    let dir = eventfull_store::RunDir::new(root.path(), source);
    std::fs::remove_dir_all(dir.path()).expect("remove");
    crate::recover::copy_dir(eventfull_store::RunDir::new(other.path(), source).path(), dir.path());
    all(
        &checked(root.path(), run, ChunkChecks::Strict),
        &SpanCheck::Absent(Absent::ForeignOwner { owner: [5; 32] }),
    );
}

/// A byte of `piece` flipped near the end of the block at `offset` of `len` bytes.
fn flip(piece: &Path, offset: u64, len: u32) {
    let mut bytes = std::fs::read(piece).expect("piece");
    let at = usize::try_from(offset).expect("small") + usize::try_from(len).expect("small") - 8;
    bytes[at] ^= 0xff;
    std::fs::write(piece, bytes).expect("damage");
}

/// A lineage chunk that doesn't read is a fault named by its items, never a shorter answer: the gap it leaves is
/// lineage damaged, and the checkpoints after it are checked still.
#[test]
fn a_damaged_lineage_chunk_is_a_fault_and_the_checkpoints_after_it_stand() {
    let root = tempfile::tempdir().expect("scratch");
    let (_, run) = read_whole(root.path(), true);
    let tmp_root = root.path().to_path_buf();
    let r = RunReader::open(&eventfull_store::RunDir::new(root.path(), run), ReadMode::Prefix).expect("open");
    let id = eventfull_store::describe::track_def_id(r.events.described().tracks.get(&LINEAGE_TRACK).expect("lineage"));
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
        .iter()
        .find(|c| c.first_item <= ordinal && ordinal < c.first_item + c.count)
        .expect("a chunk");
    let piece = r.events.sources().paths()[r.events.pieces()[c.piece].source].clone();
    drop(r);
    // checked on a copy at a fresh path: the verdicts this process keeps of the root it wrote would take the chunk
    // as written
    let fresh = tempfile::tempdir().expect("scratch");
    for e in std::fs::read_dir(root.path()).expect("list") {
        let e = e.expect("entry");
        if e.file_type().expect("type").is_dir() {
            crate::recover::copy_dir(&e.path(), &fresh.path().join(e.file_name()));
        }
    }
    let root = fresh;
    flip(&root.path().join(piece.strip_prefix(&tmp_root).expect("in the root")), c.offset, c.len);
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

/// A source the store's journal knows is gone, never unresolved; a deleted one is checked while its files are kept.
#[test]
fn a_source_the_store_knew_is_gone_never_unresolved() {
    let root = tempfile::tempdir().expect("scratch");
    let s = store(root.path(), 1);
    let src = with_track(common::W::new(s.begin_run(&common::run_record(1), source_options()).expect("begin")), [0; 32]);
    let (source, run) = read_from(src, root.path(), true);
    s.close().expect("close");
    let dir = eventfull_store::RunDir::new(root.path(), source);
    let aside = root.path().join("aside");
    std::fs::rename(dir.path(), &aside).expect("move away");
    all(
        &checked(root.path(), run, ChunkChecks::Strict),
        &SpanCheck::Absent(Absent::Gone(Gone::Run { removed: None })),
    );
    std::fs::rename(&aside, dir.path()).expect("move back");
    let s = store(root.path(), 2);
    // deleted, its files kept until gc: still checked
    s.delete(source).expect("delete");
    all(&checked(root.path(), run, ChunkChecks::Strict), &SpanCheck::ProvenEqual);
    // collected: gc compacts the journal to a snapshot without collected runs, so the store no longer knows it (CORE-90)
    s.gc().expect("gc");
    all(&checked(root.path(), run, ChunkChecks::Strict), &SpanCheck::Absent(Absent::Unresolved));
    drop(s);
}

/// A source piece lost from the middle of its chain leaves its ranges damaged: neither gone nor changed.
#[test]
fn a_source_piece_lost_mid_chain_is_damage() {
    let root = tempfile::tempdir().expect("scratch");
    let (source, run) = read_whole(root.path(), true);
    let mut pieces = eventfull_store::layout::piece_files(&eventfull_store::RunDir::new(root.path(), source).events()).expect("pieces");
    pieces.sort();
    std::fs::remove_file(&pieces[5]).expect("remove");
    let got = spans(&checked(root.path(), run, ChunkChecks::Overview));
    for (first, end, check) in &got {
        let holds = *first < 6 * 256 && *end > 5 * 256;
        assert!(!holds || *check == SpanCheck::Damaged, "{first}..{end}: {got:?}");
        assert!(holds || *first >= 6 * 256 || *check == SpanCheck::StatedEqual, "{first}..{end}: {got:?}");
    }
    assert!(got.iter().any(|(_, _, c)| *c == SpanCheck::Damaged), "{got:?}");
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
    let mut w = RunWriter::create(root.path(), &common::run_record(2), o).expect("create");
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
    src.close(CloseAs::Closed).expect("finish source");
    let r = RunReader::open(&eventfull_store::RunDir::new(root.path(), run), ReadMode::Prefix).expect("open");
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

/// A source copied under a new id that names the old one as its alias stands for it once the original is gone.
#[test]
fn a_source_moved_under_an_alias_is_checked_through_it() {
    let root = tempfile::tempdir().expect("scratch");
    let (source, run) = read_whole(root.path(), true);
    let s = store(root.path(), 3);
    let record = RunRecordOwned { aliases: vec![source], ..common::run_record(7) };
    let mut copy = with_track(common::W::new(s.begin_run(&record, source_options()).expect("begin")), [0; 32]);
    push_source(&mut copy, 0, ITEMS, b"in");
    copy.close(CloseAs::Closed).expect("close");
    s.close().expect("close");
    std::fs::remove_dir_all(eventfull_store::RunDir::new(root.path(), source).path()).expect("remove");
    all(&checked(root.path(), run, ChunkChecks::Overview), &SpanCheck::StatedEqual);
    all(&checked(root.path(), run, ChunkChecks::Strict), &SpanCheck::ProvenEqual);
}
