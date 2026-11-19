//! A run's lineage checked against its sources: stated equal by the source's index, proven equal by its bytes,
//! changed, gone, unresolved, ambiguous, and the ranges the lineage can't speak for.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{EventsDef, RunId, RunRecordOwned};
use eventfull_store::{
    ChunkChecks, InputOptions, InputReader, InputRefused, LineageCheck, LineageOptions, LiveClock, ReadMode, ReaderCheck, ReadsAfter,
    Refused, RunReader, RunWriter, SpanCheck, Store, StoreError, StoreOptions, StoreRoots,
};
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

/// The source run (always the same id), its items holding `payload`, its track owned by `owner`; not finished.
fn source(root: &Path, owner: [u8; 32]) -> common::W {
    let mut o = options(16, 0);
    o.cut.chunks = 16;
    let mut w = common::W::create(root, &common::run_record(1), o).expect("create");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&source_def(owner)).expect("track");
    w
}

fn push_source(src: &mut common::W, from: u64, to: u64, payload: &[u8]) {
    for i in from..to {
        let t = Tick(i64::try_from(i).expect("small"));
        src.push(1, t, t, 0, payload).expect("push");
    }
}

/// A source written whole and finished, its items holding `payload`, its track owned by `owner`.
fn finished_source(root: &Path, payload: &[u8], owner: [u8; 32]) -> RunId {
    let mut src = source(root, owner);
    push_source(&mut src, 0, ITEMS, payload);
    src.finish().expect("finish").dir.id()
}

fn drain(r: &mut InputReader) {
    while !r.read(100).expect("read").is_empty() {}
}

/// A source and a run reading all of it as it is written, a checkpoint every 1024 items, its own pieces cut every
/// two chunks of its output; `finish` says whether the reading run finishes.
fn read_whole(root: &Path, finish: bool) -> (RunId, RunId) {
    let mut src = source(root, [0; 32]);
    let mut o = options(16, 0);
    o.cut.chunks = 2;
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
    let source = src.dir().id();
    src.finish().expect("finish source");
    drain(&mut input);
    drop((input, out));
    let id = w.dir().id();
    if finish {
        w.finish().expect("finish");
    }
    (source, id)
}

fn store(root: &Path, session: u64) -> Store {
    Store::open(StoreRoots::one(root), StoreOptions { session: Some(session), ..StoreOptions::deterministic() }).expect("open")
}

/// The one reader of run `id`, its lineage checked with `checks` by a store opened now.
fn checked(root: &Path, id: RunId, checks: ChunkChecks) -> ReaderCheck {
    match store(root, 9).verify_lineage(id, checks).expect("verify") {
        LineageCheck::Checked { mut readers, lost } if readers.len() == 1 && lost.is_empty() => readers.remove(0),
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
            SpanCheck::SourceGone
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
        if got.first().is_some_and(|(_, _, c)| *c == SpanCheck::LineageGone) {
            assert!(got.iter().skip(1).all(|(_, _, c)| *c != SpanCheck::LineageGone), "{got:?}");
            assert_eq!(got.last().map(|(_, end, _)| *end), Some(ITEMS), "{got:?}");
            return;
        }
        assert_eq!(
            got.first().map(|(_, _, c)| c),
            Some(&SpanCheck::SourceGone),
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
        w.finish().expect("finish").dir.id()
    };
    let mut both = vec![source, copy];
    both.sort();
    all(&checked(root.path(), run, ChunkChecks::Strict), &SpanCheck::Ambiguous { claimants: both });
    std::fs::remove_dir_all(eventfull_store::RunDir::new(root.path(), copy).path()).expect("remove");
    std::fs::remove_dir_all(eventfull_store::RunDir::new(root.path(), source).path()).expect("remove");
    all(&checked(root.path(), run, ChunkChecks::Strict), &SpanCheck::Unresolved);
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
    all(&checked(root.path(), run, ChunkChecks::Strict), &SpanCheck::ForeignOwner { owner: [5; 32] });
}
