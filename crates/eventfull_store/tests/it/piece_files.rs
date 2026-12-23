//! A project kept in a folder of piece files (CORE-164): cut with labels, listed, its oldest pieces trimmed on the
//! caller's call, then read, opened and written as cut at its head.

use std::path::{Path, PathBuf};

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use eventfull_core::{CallOwned, EntryRef, FactRef, Missing, PieceCutOwned, Refusal, RunId, Undo};
use eventfull_store::{
    CloseAs, EventItem, Follow, ProjectFile, ProjectLayout, ProjectOptions, ReadMode, Refused, RunOptions, RunReader, Store, StoreError,
    StoreOptions, WallClock, WallSource,
};
use eventfull_time::Tick;
use exact_units::Bytes;

use crate::common::{self, W, Written};
use crate::live::cache;

/// Pieces the tests cut their project into.
const PIECES: usize = 5;
/// Items pushed per track into each piece.
const ITEMS_PER_PIECE: usize = 12;

fn options() -> ProjectOptions {
    ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() }
}

fn run_options() -> RunOptions {
    let mut o = RunOptions::deterministic();
    o.chunk_items = 4;
    o
}

pub(crate) fn folder(root: &Path) -> PathBuf {
    root.join("p")
}

/// A folder project with one run of the [common::workloads] pushed over [PIECES] pieces, each cut with label
/// `piece-<k>` after its items: the run left open, the items written per track. A short run before it, closed in
/// the first piece, is the fourth value.
pub(crate) fn cut_into_pieces(root: &Path) -> (ProjectFile, W<eventfull_store::RunWriter>, Vec<Written>, RunId) {
    let p = ProjectFile::create(&folder(root), options()).expect("create the project");
    let mut early = W::begin_in(&p, &common::run_record(6), run_options()).expect("begin the early run");
    common::add_clocks(&mut early);
    let early_id = early.id();
    early.close(CloseAs::Closed).expect("close the early run");
    let mut w = W::begin_in(&p, &common::run_record(5), run_options()).expect("begin");
    common::add_clocks(&mut w);
    let tracks = common::workloads(PIECES * ITEMS_PER_PIECE, 5);
    for (def, _) in &tracks {
        w.add_events_track(def).expect("track");
    }
    for k in 0..PIECES {
        for i in k * ITEMS_PER_PIECE..(k + 1) * ITEMS_PER_PIECE {
            for (def, items) in &tracks {
                let it = &items[i];
                w.push(
                    def.number.get(),
                    eventfull_time::Tick(it.start),
                    eventfull_time::Tick(it.end),
                    it.flags,
                    &it.payload,
                )
                .expect("push");
            }
        }
        w.seal_all().expect("seal");
        if k + 1 < PIECES {
            p.cut_labelled(Some(&format!("piece-{}", k + 1))).expect("cut");
        }
    }
    let written = tracks.into_iter().map(|(def, items)| Written { def, items }).collect();
    (p, w, written, early_id)
}

/// The items of each written track that run `run` of the folder project under `root` reads now.
fn read_items(root: &Path, run: RunId, written: &[Written]) -> Vec<Vec<EventItem>> {
    let r = RunReader::open(&folder(root), run, ReadMode::Prefix).expect("read the run");
    written
        .iter()
        .map(|w| {
            let id = eventfull_store::describe::track_def_id(&w.def);
            let read = r.chain_of(id).items(id, None).expect("items");
            assert_eq!(read.stopped, None, "a trimmed head is no damage");
            read.items
        })
        .collect()
}

/// Each read track is a tail of what was written, cut at the head: shorter than written when `trimmed`.
fn assert_tails(read: &[Vec<EventItem>], written: &[Written], trimmed: bool) {
    for (got, w) in read.iter().zip(written) {
        assert!(!got.is_empty(), "track {} keeps its newest items", w.def.label);
        assert!(w.items.ends_with(got), "track {} reads a tail of what was written", w.def.label);
        assert_eq!(got.len() < w.items.len(), trimmed, "track {} cut at the head: {}", w.def.label, got.len());
    }
}

#[test]
fn a_project_in_piece_files_lists_its_labelled_pieces() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, _, _) = cut_into_pieces(root.path());
    let listed = p.pieces().expect("the pieces");
    assert_eq!(listed.iter().map(|l| l.seq).collect::<Vec<_>>(), (0..PIECES as u64).collect::<Vec<_>>());
    let labels: Vec<Option<String>> = listed.iter().map(|l| l.label.clone()).collect();
    let want: Vec<Option<String>> = (0..PIECES).map(|k| (k > 0).then(|| format!("piece-{k}"))).collect();
    assert_eq!(labels, want, "each piece named with the label in force at its cut");
    for l in &listed {
        assert_eq!(l.path.parent(), Some(folder(root.path()).as_path()), "piece {} is a file of the folder", l.seq);
        assert_eq!(l.bytes, std::fs::metadata(&l.path).expect("the piece file").len(), "piece {} bytes", l.seq);
    }
    // the first piece holds the project's create and the run's begin; their walls come from the entries
    assert!(
        listed[0].first_wall.is_some() && listed[0].last_wall >= listed[0].first_wall,
        "piece 0 walls: {listed:?}"
    );
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close");
}

/// The last of [ProjectFile::pieces], without its last wall time: an open project says now.
fn last_listed(p: &ProjectFile) -> eventfull_store::PieceListed {
    let mut last = p.pieces().expect("the pieces").pop().expect("a piece");
    last.last_wall = None;
    last
}

/// An open to write and the piece it writes read of the pieces before the newest only where they start and how they
/// end, the head, the final index and the close: here all the data between is garbage.
#[test]
fn an_open_reads_no_data_of_the_pieces_before_the_newest() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, _, _) = cut_into_pieces(root.path());
    let written = |p: &ProjectFile| {
        let mut l = p.piece_written().expect("the piece written").expect("a piece");
        l.last_wall = None;
        l
    };
    assert_eq!(written(&p), last_listed(&p), "in the project that cut it");
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close");
    let p = ProjectFile::open(&folder(root.path()), options()).expect("open");
    let last = last_listed(&p);
    assert_eq!(written(&p), last, "in one opened again");
    p.close().expect("close");

    let mut pieces = ww_tape_fs::chain::piece_files(&folder(root.path())).expect("the pieces");
    pieces.pop();
    for (k, f) in pieces.iter().enumerate() {
        let mut bytes = std::fs::read(&f.path).expect("read");
        let r = ww_tape::TapeReader::open(&bytes[..]).expect("a piece");
        let (close, _) = r.pieces()[0].close.as_ref().expect("a close");
        let end = close.final_index.expect("an index") as usize;
        let mut head = ww_tape::block_len(&bytes).expect("the head");
        if k == 0 {
            // the project's wire line, which the definitions after the first piece's head state
            head += 8 << 10;
        }
        assert!(head + 1024 < end, "piece {k} holds data");
        bytes[head..end].fill(0xa5);
        std::fs::write(&f.path, &bytes).expect("write");
    }
    let p = ProjectFile::open(&folder(root.path()), options()).expect("open with garbage in the pieces before");
    assert_eq!(p.runs_len(), 2);
    assert_eq!(written(&p), last);
    let run = W::begin_in(&p, &common::run_record(9), run_options()).expect("begin");
    run.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close");
}

#[test]
fn trimming_the_oldest_pieces_reads_the_runs_as_cut_at_the_head() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, written, early) = cut_into_pieces(root.path());
    let run = w.id();
    assert_tails(&read_items(root.path(), run, &written), &written, false);
    assert!(p.state().runs.contains_key(&early), "the early run is there before the trim");
    assert_eq!(p.trim(3).expect("trim").removed, 3, "pieces 0 to 2 removed");
    assert!(!p.state().runs.contains_key(&early), "the run closed in the pieces trimmed left with them");
    assert!(p.state().runs.contains_key(&run), "the open run stays");
    assert_eq!(p.trim(3).expect("trim again").removed, 0, "nothing left before piece 3");
    let listed = p.pieces().expect("the pieces");
    assert_eq!(listed.iter().map(|l| l.seq).collect::<Vec<_>>(), vec![3, 4]);
    assert_tails(&read_items(root.path(), run, &written), &written, true);
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close");
}

#[test]
fn a_cut_label_or_trim_is_refused_in_one_file() {
    let root = tempfile::tempdir().expect("scratch");
    let p = common::project(root.path());
    assert!(
        matches!(p.cut_labelled(Some("x")), Err(StoreError::Refused(Refused::Layout { .. }))),
        "a labelled cut in one file"
    );
    assert!(matches!(p.trim(1), Err(StoreError::Refused(Refused::Layout { .. }))), "a trim in one file");
    assert_eq!(p.pieces().expect("one file's pieces").len(), 1, "one file lists its one piece");
    p.close().expect("close");
}

#[test]
fn a_trimmed_project_opens_to_write_and_to_read() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, written, early) = cut_into_pieces(root.path());
    let run = w.id();
    assert_eq!(p.trim(3).expect("trim").removed, 3, "pieces 0 to 2 removed");
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close");

    // the state as the slots of piece 3 and the entries after them give it
    let read = ProjectFile::read_state(&folder(root.path())).expect("the state of the pieces held");
    assert_eq!(read.runs.keys().copied().collect::<Vec<_>>(), vec![run], "the runs listed: the early one is gone");
    assert!(read.runs[&run].is_closed(), "the run's close is read");
    let p = ProjectFile::open(&folder(root.path()), options()).expect("open to write");
    assert_eq!(p.state(), read, "an open to write reads the same state");
    assert_tails(&read_items(root.path(), run, &written), &written, true);
    // undo stops at the slots: the run's began is before them
    let began = EntryRef::Fact(FactRef { run, ordinal: 0 });
    assert!(
        matches!(
            p.call(CallOwned::Undo(Undo { of: began })),
            Err(StoreError::Project(Refusal::Missing(Missing::BeforeSnapshot(_))))
        ),
        "an undo past the slots is refused as before them"
    );
    let mut next = W::begin_in(&p, &common::run_record(7), run_options()).expect("a new run");
    common::add_clocks(&mut next);
    let next_id = next.id();
    next.close(CloseAs::Closed).expect("close the new run");
    p.close().expect("close again");
    let state = ProjectFile::read_state(&folder(root.path())).expect("the state");
    assert_eq!(state.runs.keys().copied().collect::<std::collections::BTreeSet<_>>(), [run, next_id].into(), "runs");
    assert!(!state.runs.contains_key(&early), "the early run stays gone");
}

/// The items of run `run`'s tracks as `store`, open to read, shows them now.
fn followed(store: &Store, run: RunId, written: &[Written]) -> Vec<Vec<EventItem>> {
    let snap = store.snapshot().expect("snapshot");
    let r = snap.runs.get(&run).expect("the open run is followed");
    written
        .iter()
        .map(|w| {
            let id = eventfull_store::describe::track_def_id(&w.def);
            let read = r.tracks.get(&id).expect("the track is followed").items(None, &cache()).expect("items");
            assert_eq!(read.stopped, None, "a trimmed head is no damage");
            read.items
        })
        .collect()
}

#[test]
fn a_reader_following_during_a_trim_keeps_reading() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, written, early) = cut_into_pieces(root.path());
    let run = w.id();
    let open = || Store::open_read(&folder(root.path()), StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
    let before = open();
    before.refresh().expect("refresh");
    assert_tails(&followed(&before, run, &written), &written, false);
    assert_eq!(p.trim(3).expect("trim").removed, 3, "pieces 0 to 2 removed");
    before.refresh().expect("a refresh after the trim");
    assert!(!before.project().state().runs.contains_key(&early), "the trim's entry is followed");
    assert!(!before.snapshot().expect("snapshot").closed.contains(&early), "the store lets the early run go");
    assert_tails(&followed(&before, run, &written), &written, true);
    // a reader that starts after the trim takes the state from the slots
    let after = open();
    after.refresh().expect("refresh");
    assert!(!after.project().state().runs.contains_key(&early), "the early run is gone");
    assert_tails(&followed(&after, run, &written), &written, true);
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close");
    for s in [before, after] {
        s.refresh().expect("the close is read");
        assert!(s.project().state().runs[&run].is_closed(), "the run's close is followed");
    }
}

/// A writer killed during a trim leaves the pieces before some piece removed, oldest first: each such folder opens,
/// its runs listed and their tracks read as cut at the head, and the trim then goes on.
#[test]
fn a_trim_killed_part_way_opens_to_a_chain_that_reads() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, written, _) = cut_into_pieces(root.path());
    let run = w.id();
    // killed: nothing closed
    drop((w, p));
    let pieces = ww_tape_fs::chain::piece_files(&folder(root.path())).expect("the pieces");
    for gone in 0..=3u64 {
        let scratch = tempfile::tempdir().expect("scratch");
        std::fs::create_dir(folder(scratch.path())).expect("the folder");
        for f in pieces.iter().filter(|f| f.seq >= gone) {
            let name = f.path.file_name().expect("a piece file's name");
            std::fs::copy(&f.path, folder(scratch.path()).join(name)).expect("copy a piece");
        }
        let read =
            ProjectFile::read_state(&folder(scratch.path())).unwrap_or_else(|e| panic!("{gone} gone: the state of the pieces held: {e:?}"));
        assert!(read.runs.get(&run).is_some_and(|r| !r.is_closed()), "{gone} gone: the run is listed open");
        let p = ProjectFile::open(&folder(scratch.path()), options()).expect("open after the kill");
        assert!(p.state().runs[&run].recovered, "{gone} gone: the run is recovered");
        assert_tails(&read_items(scratch.path(), run, &written), &written, gone > 0);
        assert_eq!(p.trim(3).expect("the trim goes on").removed, (3 - gone) as usize, "{gone} gone: the rest removed");
        assert_tails(&read_items(scratch.path(), run, &written), &written, true);
        p.close().expect("close");
    }
}

/// A delete a read-only folder refuses leaves the trimmed pieces' files: the trim names them, the project writes on,
/// and the next trim deletes them.
#[test]
fn a_piece_file_a_trim_could_not_delete_is_deleted_by_the_next_trim() {
    use std::os::unix::fs::PermissionsExt;
    let root = tempfile::tempdir().expect("scratch");
    let (p, mut w, mut written, _) = cut_into_pieces(root.path());
    let run = w.id();
    let dir = folder(root.path());
    let mode = |m| std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(m)).expect("the folder's mode");
    let seqs = |p: &ProjectFile| p.pieces().expect("the pieces").iter().map(|l| l.seq).collect::<Vec<_>>();
    let held = p.pieces().expect("the pieces");
    mode(0o555);
    if std::fs::File::create(dir.join("probe")).is_ok() {
        // root: a read-only folder refuses no delete, so none fails here
        std::fs::remove_file(dir.join("probe")).expect("the probe");
        mode(0o755);
        return;
    }
    let trimmed = p.trim(3).expect("a failed delete is no refusal");
    assert_eq!(trimmed.removed, 3, "pieces 0 to 2 taken off the project");
    let left = trimmed.left.expect("the files left");
    assert_eq!(left.seqs, vec![0, 1, 2], "the first that failed and those after it");
    let paths: Vec<PathBuf> = held[..3].iter().map(|l| l.path.clone()).collect();
    assert_eq!(left.paths, paths, "their files");
    assert!(matches!(left.error, StoreError::Write(_)), "the delete's error: {:?}", left.error);
    assert_eq!(seqs(&p), (0..PIECES as u64).collect::<Vec<_>>(), "the files left are still listed");

    // the project writes on
    let w0 = &mut written[0];
    let mut next = w0.items.last().expect("an item").clone();
    next.ordinal += 1;
    next.start += 1_000;
    next.end += 1_000;
    w.push(w0.def.number.get(), Tick(next.start), Tick(next.end), next.flags, &next.payload)
        .expect("push after the trim");
    w0.items.push(next);
    w.seal_all().expect("seal");
    p.flush().expect("flush");

    mode(0o755);
    let again = p.trim(3).expect("the next trim");
    assert_eq!((again.removed, again.left.is_none()), (0, true), "the files left deleted, named in no second entry");
    assert_eq!(seqs(&p), (3..PIECES as u64).collect::<Vec<_>>(), "the pieces held");
    p.cut().expect("a cut makes a piece file again");
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close");
    assert_tails(&read_items(root.path(), run, &written), &written, true);
}

/// A wall clock the test sets.
#[derive(Debug, Default)]
struct SetWall(AtomicI64);

impl WallSource for SetWall {
    fn now(&self) -> Tick {
        Tick(self.0.load(Ordering::Relaxed))
    }
}

impl SetWall {
    fn set(&self, at: Tick) {
        self.0.store(at.0, Ordering::Relaxed);
    }
}

/// The start of piece `k` of [a_project_cut_under_a_set_clock_dates_each_piece]: an hour after the one before.
fn piece_start(k: u64) -> Tick {
    const START: i64 = 1_800_000_000_000_000_000;
    const HOUR: i64 = 3_600_000_000_000;
    Tick(START + HOUR * k.cast_signed())
}

/// The seqs and first walls of `listed`, once each piece is checked to end where the next starts, the newest at `now`.
fn walls(listed: &[eventfull_store::PieceListed], now: Tick) -> Vec<(u64, Option<Tick>)> {
    let firsts: Vec<(u64, Option<Tick>)> = listed.iter().map(|l| (l.seq, l.first_wall)).collect();
    let lasts: Vec<Option<Tick>> = listed.iter().map(|l| l.last_wall).collect();
    let want_lasts: Vec<Option<Tick>> = firsts.iter().skip(1).map(|(_, f)| *f).chain([Some(now)]).collect();
    assert_eq!(lasts, want_lasts, "each piece ends where the next starts, the newest now");
    firsts
}

#[test]
fn a_project_cut_under_a_set_clock_dates_each_piece() {
    const CUTS: u64 = 7;
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(SetWall::default());
    let options = ProjectOptions { wall: WallClock::Source(clock.clone()), ..options() };
    clock.set(piece_start(0));
    let p = ProjectFile::create(&folder(root.path()), options.clone()).expect("create the project");
    for k in 1..=CUTS {
        clock.set(piece_start(k));
        p.cut_labelled(Some(&format!("h{k}"))).expect("cut");
    }
    let now = Tick(piece_start(CUTS).0 + 60);
    clock.set(now);
    let want: Vec<(u64, Option<Tick>)> = (0..=CUTS).map(|k| (k, Some(piece_start(k)))).collect();
    assert_eq!(walls(&p.pieces().expect("the pieces"), now), want, "each piece starts at its cut");
    assert!(
        matches!(
            p.call(CallOwned::PieceCut(PieceCutOwned { label: None })),
            Err(StoreError::Refused(Refused::OwnApi { .. }))
        ),
        "a cut's entry is the store's own"
    );
    p.close().expect("close");

    // the dates are the entries': an open later reads the same
    let later = Tick(now.0 + 3_600);
    clock.set(later);
    let p = ProjectFile::open(&folder(root.path()), options).expect("open again");
    assert_eq!(walls(&p.pieces().expect("the pieces"), later), want, "the same dates after a reopen");

    // a trim keeps the dates of the pieces held
    assert_eq!(p.trim(1).expect("trim").removed, 1, "piece 0 removed");
    let listed = p.pieces().expect("the pieces");
    assert_eq!(listed.len(), CUTS as usize, "one piece per cut held");
    assert_eq!(walls(&listed, later), want[1..], "the pieces held keep their dates");
    p.close().expect("close again");
}

#[test]
fn a_project_created_with_a_label_names_its_first_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let labelled = ProjectOptions { label: Some("day-1".to_owned()), ..options() };
    let p = ProjectFile::create(&folder(root.path()), labelled).expect("create");
    p.cut().expect("a cut keeps the label in force");
    let labels: Vec<Option<String>> = p.pieces().expect("the pieces").into_iter().map(|l| l.label).collect();
    assert_eq!(labels, vec![Some("day-1".to_owned()); 2], "the first piece and the next named with it");
    p.close().expect("close");

    let bad = ProjectOptions { label: Some("a/b".to_owned()), ..options() };
    let other = root.path().join("bad");
    assert!(ProjectFile::create(&other, bad).is_err(), "a label a file name can't hold");
    assert!(!other.exists(), "a label refused leaves no folder");
    let one_file = ProjectOptions {
        label: Some("day-1".to_owned()),
        ..ProjectOptions::deterministic()
    };
    assert!(
        matches!(
            ProjectFile::create(&root.path().join("one.wwt"), one_file),
            Err(StoreError::Refused(Refused::Layout { .. }))
        ),
        "a label in one file"
    );
}

/// Most bytes a closed piece of [cut_into_pieces] holds beside its copies of `eventfull_core`'s bundle: entries,
/// definitions, items and the close padding to 4 KiB. eventfull 0.108 wrote 16,716.
const PIECE_REST_MAX: Bytes<u64> = Bytes::new(20 << 10);

/// Copies of `bundle` in `bytes`.
fn copies(bytes: &[u8], bundle: &[u8]) -> usize {
    bytes.windows(bundle.len()).filter(|w| *w == bundle).count()
}

/// A piece holds `eventfull_core`'s bundle twice at most (its record and ww_tape's first copy) and little beside it.
#[test]
fn each_piece_holds_the_core_bundle_twice_at_most_and_little_else() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, _, _) = cut_into_pieces(root.path());
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close");
    let bundle = eventfull_core::SNAPSHOT_BUNDLE;
    let mut files: Vec<PathBuf> = std::fs::read_dir(folder(root.path()))
        .expect("the folder")
        .map(|e| e.expect("an entry").path())
        .collect();
    files.sort();
    assert_eq!(files.len(), PIECES, "a file per piece");
    for f in &files {
        let bytes = std::fs::read(f).expect("the piece");
        let n = copies(&bytes, bundle);
        assert!((1..=2).contains(&n), "{}: {n} copies of the bundle", f.display());
        let rest = Bytes::new((bytes.len() - n * bundle.len()) as u64);
        assert!(rest <= PIECE_REST_MAX, "{}: {rest:?} beside the bundle", f.display());
    }
}
