//! A project whose oldest piece has a long head: a piece's head has a row for every track of the pieces before it, so that
//! one cut after some 700 tracks is longer than the bytes first read of a file for its id (CORE-139).

use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::project::{HEAD_BYTES_MAX, PIECE_HEAD_BYTES_MAX};
use eventfull_store::{
    CloseAs, Follow, MemoryBound, ProjectFile, ProjectLayout, ProjectOptions, Refused, RunOptions, Store, StoreError, StoreOptions,
};
use eventfull_time::Tick;
use ww_tape::EventsDef;

use crate::common::{self, W};
use crate::piece_files::folder;

/// Tracks of the first run: their rows alone are longer than [HEAD_BYTES_MAX].
const TRACKS: u32 = 800;

fn options() -> ProjectOptions {
    ProjectOptions { layout: ProjectLayout::Pieces, ..ProjectOptions::deterministic() }
}

/// A closed run of `tracks` tracks with an item each.
fn run_of(project: &ProjectFile, tracks: u32, seed: u64) -> RunId {
    let mut w = W::begin_in(project, &common::run_record(seed), RunOptions::deterministic()).expect("begin");
    common::add_clocks(&mut w);
    for number in 1..=tracks {
        w.add_events_track(&common::track(number, 1, &format!("t{number}"), "a", EventsDef::INSTANTS))
            .expect("track");
        w.push(number, Tick(1_000), Tick(1_000), 0, b"item").expect("push");
    }
    let id = w.id();
    w.close(CloseAs::Closed).expect("close the run");
    id
}

/// The bytes of the first piece's head in the file at `path`.
fn head_len(path: &Path) -> u64 {
    let bytes = std::fs::read(path).expect("the file");
    ww_tape::block_len(&bytes).expect("a head block") as u64
}

/// The folder project under `root`, still open, its first piece trimmed: the oldest left has the rows of [TRACKS] tracks.
fn trimmed(root: &Path) -> (ProjectFile, RunId) {
    let p = ProjectFile::create(&folder(root), options()).expect("create");
    run_of(&p, TRACKS, 5);
    p.cut_labelled(None).expect("cut");
    let kept = run_of(&p, 2, 6);
    p.cut_labelled(None).expect("cut again");
    assert_eq!(p.trim(1).expect("trim").removed, 1, "the piece of the many tracks");
    let oldest = p.pieces().expect("the pieces").remove(0).path;
    assert!(head_len(&oldest) > HEAD_BYTES_MAX, "a head longer than the first read");
    (p, kept)
}

/// The project at `path` reads, here and by an application that follows it, and holds run `kept`.
fn assert_opens(path: &Path, kept: RunId) {
    let id = ProjectFile::read_id(path).expect("its id");
    let state = ProjectFile::read_state(path).expect("its state");
    assert!(state.runs.get(&kept).is_some_and(|r| r.is_closed()), "the run kept");
    let store = Store::open_read(path, StoreOptions::deterministic(), Follow::OnRefresh).expect("opens to read");
    assert_eq!(store.project().id(), id);
}

#[test]
fn a_folder_whose_oldest_head_is_long_opens() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, kept) = trimmed(root.path());
    let path = folder(root.path());
    // as a kill leaves it: nothing closed
    let killed = root.path().join("killed");
    p.flush().expect("flush");
    common::copy_tree(&path, &killed);
    p.close().expect("close");

    for path in [&path, &killed] {
        assert_opens(path, kept);
        let p = ProjectFile::open(path, options()).expect("opens to write");
        let next = run_of(&p, 1, 7);
        p.cut_labelled(None).expect("cut after the reopen");
        assert_eq!(p.trim(2).expect("trim again").removed, 1);
        p.close().expect("close again");
        assert_opens(path, next);
        for piece in ww_tape_fs::chain::piece_files(path).expect("listed") {
            ProjectFile::read_state(&piece.path).expect("a piece alone opens");
        }
    }
}

#[test]
fn one_file_joined_of_pieces_with_a_long_head_opens() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, kept) = trimmed(root.path());
    p.close().expect("close");
    let to = root.path().join("joined.wwt");
    Store::join_pieces(&folder(root.path()), &to, StoreOptions::deterministic()).expect("join");
    assert!(head_len(&to) > HEAD_BYTES_MAX, "its first piece is the folder's oldest");
    assert_opens(&to, kept);
    let bytes = std::fs::read(&to).expect("its bytes");
    let store = Store::open(&to, StoreOptions::deterministic()).expect("opens to write");
    let moved = root.path().join("moved.wwt");
    store.transfer(&moved).expect("transfer");
    assert!(head_len(&moved) < HEAD_BYTES_MAX, "a transfer writes a first piece with no piece before it");
    assert_opens(&moved, kept);
    let gone = run_of(store.project(), 2, 8);
    store.delete_run(gone).expect("removed");
    store.compact().expect("compact");
    store.close().expect("close");
    assert!(head_len(&to) < HEAD_BYTES_MAX, "a compact writes a first piece with no piece before it");
    assert_opens(&to, kept);
    let store = Store::from_file_bytes(&bytes, StoreOptions::deterministic(), MemoryBound::dropping(64 << 20)).expect("in memory");
    assert!(store.run_state(kept).is_some_and(|r| r.is_closed()), "the run kept");
}

#[test]
fn a_memory_project_that_dropped_its_first_pieces_opens_from_its_file() {
    let root = tempfile::tempdir().expect("scratch");
    let project = ProjectOptions {
        memory_cut_bytes: Some(exact_units::Bytes::new(128 << 10)),
        ..ProjectOptions::deterministic()
    };
    let options = StoreOptions { project, ..StoreOptions::deterministic() };
    let store = Store::memory(options, MemoryBound::dropping(4 << 20)).expect("memory");
    run_of(store.project(), TRACKS, 5);
    let mut kept = run_of(store.project(), 2, 6);
    let path = root.path().join("saved.wwt");
    for seed in 7..200 {
        let mut bytes = Vec::new();
        store.write_file_bytes(&mut bytes).expect("its bytes");
        if ww_tape::block_len(&bytes).expect("a head block") as u64 > HEAD_BYTES_MAX {
            std::fs::write(&path, &bytes).expect("written");
            break;
        }
        kept = run_of(store.project(), 200, seed);
    }
    assert!(head_len(&path) > HEAD_BYTES_MAX, "the first pieces were dropped");
    assert_opens(&path, kept);
    let spilled = root.path().join("spilled.wwt");
    store.spill(&spilled).expect("spill");
    store.close().expect("close");
    assert_opens(&spilled, kept);
}

#[test]
fn a_head_said_to_be_longer_than_any_is_refused_by_its_length() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, _) = trimmed(root.path());
    let oldest = p.pieces().expect("the pieces").remove(0).path;
    p.close().expect("close");
    let mut bytes = std::fs::read(&oldest).expect("the piece");
    let said = u32::try_from(PIECE_HEAD_BYTES_MAX).expect("small") + 1;
    // the block header's length
    bytes[8..12].copy_from_slice(&said.to_le_bytes());
    std::fs::write(&oldest, &bytes).expect("damaged");
    let want = Refused::PieceHeadAboveMax { bytes: said.into(), max: PIECE_HEAD_BYTES_MAX };
    assert!(matches!(ProjectFile::read_id(&oldest), Err(StoreError::Refused(r)) if r == want));
    assert!(matches!(ProjectFile::open(&folder(root.path()), options()), Err(StoreError::Refused(r)) if r == want));
    let head = usize::try_from(HEAD_BYTES_MAX).expect("small");
    bytes[8..12].copy_from_slice(&u32::try_from(head).expect("small").to_le_bytes());
    std::fs::write(&oldest, &bytes).expect("damaged");
    assert!(matches!(ProjectFile::read_id(&oldest), Err(StoreError::Refused(Refused::NotAProject))));
}

/// The byte in the middle of the head of the piece file at `path`, changed.
fn hurt_head(path: &Path) {
    let mut bytes = std::fs::read(path).expect("the piece");
    let middle = ww_tape::block_len(&bytes).expect("a head block") / 2;
    bytes[middle] ^= 0x55;
    std::fs::write(path, bytes).expect("damaged");
}

/// A piece in the middle whose head doesn't read costs the project nothing while it is not the first: a trim never makes it so.
#[test]
fn a_trim_that_leaves_a_damaged_head_first_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let path = folder(root.path());
    let p = ProjectFile::create(&path, options()).expect("create");
    run_of(&p, 2, 5);
    p.cut_labelled(None).expect("cut");
    run_of(&p, 2, 6);
    p.cut_labelled(None).expect("cut again");
    let kept = run_of(&p, 2, 7);
    let mut recording = W::begin_in(&p, &common::run_record(8), RunOptions::deterministic()).expect("begin");
    common::add_clocks(&mut recording);
    recording.add_events_track(&common::track(1, 1, "t1", "a", EventsDef::INSTANTS)).expect("track");
    hurt_head(&p.pieces().expect("the pieces")[1].path);
    match p.trim(1) {
        Err(StoreError::TrimUnopened(e)) => {
            assert_eq!(e.seq, 1);
            assert!(matches!(e.why, StoreError::Refused(Refused::NotAProject)), "{e:?}");
        }
        other => panic!("refused: {other:?}"),
    }
    assert_eq!(p.pieces().expect("the pieces").len(), 3, "nothing removed");
    // a host that records while its retention is refused goes on, and the next trim past the damage is taken
    recording.push(1, Tick(1_000), Tick(1_000), 0, b"item").expect("an item after the refusal");
    let recorded = recording.id();
    recording.close(CloseAs::Closed).expect("the run goes on to its close");
    run_of(&p, 2, 9);
    assert_eq!(p.trim(2).expect("past the damage").removed, 2);
    p.close().expect("close");
    assert_opens(&path, kept);
    assert_opens(&path, recorded);
}

/// The only piece left ends right after its head, its definitions and slots gone: the project is named and not begun again.
#[test]
fn a_piece_without_the_projects_definitions_says_that_the_state_is_gone() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, _) = trimmed(root.path());
    let newest = p.pieces().expect("the pieces").remove(1).path;
    assert_eq!(p.trim(2).expect("trim").removed, 1);
    p.close().expect("close");
    let head = usize::try_from(head_len(&newest)).expect("small");
    let bytes = std::fs::read(&newest).expect("the piece");
    std::fs::write(&newest, &bytes[..head]).expect("cut short");
    let path = folder(root.path());
    ProjectFile::read_id(&path).expect("its id");
    let not_held = |e: &StoreError| matches!(e, StoreError::Refused(Refused::StateNotHeld));
    let read = ProjectFile::read_state(&path).expect_err("no state");
    assert!(not_held(&read), "{read:?}");
    let opened = ProjectFile::open(&path, options()).err().expect("not begun again");
    assert!(not_held(&opened), "{opened:?}");
}
