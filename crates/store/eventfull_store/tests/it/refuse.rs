//! A project whose state lacks calls it holds is not rewritten from that state (CORE-210): a compact, a self-contain,
//! a transfer and a trim refuse it by the calls lacking, and change nothing.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use eventfull_core::{CallOwned, RunId, RunOnly};
use eventfull_store::check::{StateRefused, Undecided, UnsureState};
use eventfull_store::{CloseAs, ProjectLayout, ProjectOptions, RunOptions, Store, StoreError, StoreOptions, StoreWriter};

use crate::check::{is_put_of, marker, options, run, three_runs, unseen, unseen_in};
use crate::common;
use crate::contain::Scene;
use crate::references::own_id;

/// Every file under `dir` and its bytes.
fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for e in std::fs::read_dir(dir).expect("list") {
        let path = e.expect("an entry").path();
        if path.is_dir() {
            found.extend(files(&path));
        } else {
            found.insert(path.clone(), std::fs::read(&path).expect("read"));
        }
    }
    found
}

fn refused<T: std::fmt::Debug>(r: Result<T, StoreError>) -> StateRefused {
    match r {
        Err(StoreError::State(r)) => *r,
        other => panic!("not refused for its state: {other:?}"),
    }
}

/// The calls lacking, by name.
fn lacking(r: &StateRefused) -> Vec<(Option<RunId>, &str)> {
    r.lacks.iter().flat_map(|l| &l.among).map(|a| (a.run, a.call.as_str())).collect()
}

fn is_restore_of(run: RunId) -> impl Fn(&CallOwned) -> bool {
    move |c| matches!(c, CallOwned::RestoreRun(r) if r.run == run)
}

/// A closed run on no timeline: one that can be deleted.
fn loose_run(store: &Store, seed: u64) -> RunId {
    let mut w = store.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("begin");
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    id
}

/// A project whose loose run was deleted and restored, the restore lost from the state written after.
fn restore_lost(root: &Path) -> (PathBuf, RunId) {
    let (path, _) = three_runs(root);
    let store = Store::open(&path, options()).expect("open");
    let run = loose_run(&store, 9);
    store.delete_run(run).expect("delete");
    store.project().call(CallOwned::RestoreRun(RunOnly { run })).expect("restore");
    store.close().expect("close");
    unseen(&path, is_restore_of(run), |s| s.cut().expect("cut"));
    (path, run)
}

#[test]
fn a_compact_of_a_state_that_lacks_a_restore_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, run) = restore_lost(root.path());
    let store = Store::open(&path, options()).expect("open");
    store.project().flush().expect("flush");
    let before = files(root.path());
    let r = refused(store.compact());
    assert_eq!(files(root.path()), before, "nothing written, no part file left");
    assert_eq!((r.what, &r.path, r.calls_lacking()), ("a compact", &path, 1));
    assert_eq!(lacking(&r), [(Some(run), "RestoreRun")]);
    let text = StoreError::State(Box::new(r)).to_string();
    assert!(
        text.contains("was refused, and nothing was changed: its state lacks 1 call the project still holds"),
        "{text}"
    );
    assert!(text.contains("Lacking: RestoreRun (call "), "{text}");
    // the store writes on
    marker(&store, "after");
    store.close().expect("close");
}

#[test]
fn a_compact_of_a_whole_project_goes_on_and_is_sure() {
    let root = tempfile::tempdir().expect("scratch");
    let (path, _) = three_runs(root.path());
    let options = StoreOptions { unsure_state: UnsureState::Refuse, ..options() };
    let store = Store::open(&path, options).expect("open");
    marker(&store, "unsealed");
    let gone = loose_run(&store, 9);
    store.delete_run(gone).expect("delete");
    let done = store.compact().expect("compact");
    assert_eq!((done.runs, done.unsure), (vec![gone], vec![]));
    store.close().expect("close");
}

/// Cut the first piece off the project file at `path`.
fn behead(path: &Path) {
    let bytes = std::fs::read(path).expect("read");
    let second = eventfull_store::ProjectFile::open(path, options().project).expect("open");
    let first = second.pieces().expect("pieces")[0].bytes;
    second.close().expect("close");
    std::fs::write(path, &bytes[usize::try_from(first).expect("in memory")..]).expect("write");
}

#[test]
fn a_compact_of_a_file_cut_on_purpose_says_so_or_is_refused_when_asked() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let store = Store::open(&path, options()).expect("open");
    for n in 0..3 {
        run(&store, n);
        store.cut().expect("cut");
    }
    let gone = loose_run(&store, 9);
    store.close().expect("close");
    behead(&path);
    let store = Store::open(&path, StoreOptions { unsure_state: UnsureState::Refuse, ..options() }).expect("open");
    store.delete_run(gone).expect("delete");
    let r = refused(store.compact());
    assert_eq!((r.calls_lacking(), &r.undecided[..]), (0, &[Undecided::FirstPiecesGone][..]));
    assert!(StoreError::State(Box::new(r)).to_string().contains("can't be told"));
    store.close().expect("close");
    let store = Store::open(&path, options()).expect("open");
    let done = store.compact().expect("compact");
    assert_eq!((done.runs, done.unsure), (vec![gone], vec![Undecided::FirstPiecesGone]));
    store.close().expect("close");
}

#[test]
fn a_self_contain_and_a_transfer_of_a_state_that_lacks_a_put_are_refused() {
    let dir = tempfile::tempdir().expect("scratch");
    let s = Scene::new(dir.path());
    let run = s.z.1;
    unseen(&s.p, is_put_of(run), |p| p.cut().expect("cut"));
    let p = Store::open(&s.p, own_id()).expect("open");
    p.project().flush().expect("flush");
    let before = files(dir.path());
    let r = refused(p.self_contain());
    assert_eq!((r.what, lacking(&r)), ("a self-contain", vec![(Some(run), "Put")]));
    let r = refused(p.transfer(&dir.path().join("new.wwt")));
    assert_eq!((r.what, lacking(&r)), ("a transfer", vec![(Some(run), "Put")]));
    assert_eq!(files(dir.path()), before, "nothing copied, nothing left");
    p.close().expect("close");
}

/// The pieces after a trim carry the state alone: calls it lacks would be gone with the pieces trimmed.
#[test]
fn a_trim_of_a_state_that_lacks_a_call_is_refused() {
    let root = tempfile::tempdir().expect("scratch");
    let folder = root.path().join("pieces");
    let pieces = StoreOptions::new(ProjectOptions { layout: ProjectLayout::Pieces, ..options().project });
    let open = || Store::open(&folder, pieces.clone()).expect("open");
    let store = open();
    run(&store, 0);
    store.project().cut().expect("cut");
    let lost = run(&store, 1).run;
    let newest = store.project().pieces().expect("pieces").last().expect("a piece").path.clone();
    store.close().expect("close");
    unseen_in(&newest, is_put_of(lost), || {
        let s = open();
        s.project().cut().expect("cut");
        s.close().expect("close");
    });
    let store = open();
    store.project().flush().expect("flush");
    let before = files(root.path());
    for upto in [1, 2] {
        let r = refused(store.project().trim(upto));
        assert_eq!((r.what, r.calls_lacking()), ("a trim", 1));
        assert!(lacking(&r).contains(&(Some(lost), "Put")), "{r:?}");
        assert_eq!(files(root.path()), before, "no piece removed, nothing written");
    }
    store.close().expect("close");
}

/// Runs begun, deleted and put, cut and trimmed again and again, over opens: a state that lacks nothing trims.
#[test]
fn a_whole_state_trims_each_time() {
    let root = tempfile::tempdir().expect("scratch");
    let folder = root.path().join("pieces");
    let pieces = StoreOptions::new(ProjectOptions { layout: ProjectLayout::Pieces, ..options().project });
    let mut open_run: Option<StoreWriter> = None;
    let mut store = Store::open(&folder, pieces.clone()).expect("open");
    for n in 0..8 {
        run(&store, 10 * n);
        let gone = loose_run(&store, 10 * n + 1);
        store.delete_run(gone).expect("delete");
        marker(&store, "m");
        if let Some(mut w) = open_run.take() {
            w.close(CloseAs::Closed).expect("close");
        }
        // one run is open over each cut but those an open of the project follows
        if n % 3 != 2 {
            open_run = Some(store.begin_run(&common::run_record(10 * n + 2), RunOptions::deterministic()).expect("begin"));
        }
        store.cut().expect("cut");
        marker(&store, "after the cut");
        assert_eq!(store.project().trim(n).expect("trim").removed, usize::from(n > 0), "trim {n}");
        if n % 3 == 2 {
            store.close().expect("close");
            store = Store::open(&folder, pieces.clone()).expect("open again");
        }
    }
    if let Some(mut w) = open_run {
        w.close(CloseAs::Closed).expect("close");
    }
    store.close().expect("close");
}
