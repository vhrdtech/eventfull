//! A project kept in a folder of piece files (CORE-164): cut with labels, listed, its oldest pieces trimmed on the
//! caller's call, then read, opened and written as cut at its head.

use std::path::{Path, PathBuf};

use eventfull_core::RunId;
use eventfull_store::{
    CloseAs, EventItem, ProjectFile, ProjectLayout, ProjectOptions, ReadMode, Refused, RunOptions, RunReader, StoreError,
};

use crate::common::{self, W, Written};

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

fn folder(root: &Path) -> PathBuf {
    root.join("p")
}

/// A folder project with one run of the [common::workloads] pushed over [PIECES] pieces, each cut with label
/// `piece-<k>` after its items: the run left open, the items written per track.
fn cut_into_pieces(root: &Path) -> (ProjectFile, W<eventfull_store::RunWriter>, Vec<Written>) {
    let p = ProjectFile::create(&folder(root), options()).expect("create the project");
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
    (p, w, written)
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
    let (p, w, _) = cut_into_pieces(root.path());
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

#[test]
fn trimming_the_oldest_pieces_reads_the_runs_as_cut_at_the_head() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, written) = cut_into_pieces(root.path());
    let run = w.id();
    assert_tails(&read_items(root.path(), run, &written), &written, false);
    assert_eq!(p.trim(3).expect("trim"), 3, "pieces 0 to 2 removed");
    assert_eq!(p.trim(3).expect("trim again"), 0, "nothing left before piece 3");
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
