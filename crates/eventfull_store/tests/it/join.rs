//! A folder project joined into one project file (CORE-197): the file reads every run as the folder did, takes new
//! runs, and a last piece left open is closed first; a folder missing a piece is refused and leaves no file.

use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::{CloseAs, EventItem, Store, StoreError, StoreOptions};

use crate::common::{self, W, Written};
use crate::piece_files::{cut_into_pieces, folder};

/// The items of each written track that run `run` of the store reads.
fn items(store: &Store, run: RunId, written: &[Written]) -> Vec<Vec<EventItem>> {
    let r = store.read_run(run).expect("read the run");
    written
        .iter()
        .map(|w| {
            let id = eventfull_store::describe::track_def_id(&w.def);
            r.chain_of(id).items(id, None).expect("items").items
        })
        .collect()
}

/// The items of run `run` in the folder project under `root`, as a store opened on it reads them.
fn folder_items(root: &Path, run: RunId, written: &[Written]) -> Vec<Vec<EventItem>> {
    let store = Store::open(&folder(root), StoreOptions::deterministic()).expect("open the folder");
    let read = items(&store, run, written);
    store.close().expect("close");
    read
}

#[test]
fn a_folder_project_joins_into_one_file_that_reads_the_same_and_writes_on() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, written, early) = cut_into_pieces(root.path());
    let run = w.id();
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close the project");
    let before = folder_items(root.path(), run, &written);
    let pieces = ww_tape_fs::chain::piece_files(&folder(root.path())).expect("listed").len();

    let to = root.path().join("joined.wwt");
    Store::join_pieces(&folder(root.path()), &to, StoreOptions::deterministic()).expect("join");
    assert_eq!(common::piece_spans(&to).len(), pieces, "every piece, back to back");
    assert_eq!(
        ww_tape_fs::chain::piece_files(&folder(root.path())).expect("listed").len(),
        pieces,
        "the folder is the caller's"
    );
    let joined = Store::open(&to, StoreOptions::deterministic()).expect("the file opens as the project");
    assert_eq!(items(&joined, run, &written), before, "every item as the folder read it");
    assert!(joined.run_state(early).is_some_and(|s| s.is_closed()), "the early run too");
    let mut next = W::new(
        joined
            .begin_run(&common::run_record(9), eventfull_store::RunOptions::deterministic())
            .expect("begin"),
    );
    common::add_clocks(&mut next);
    let next = next.close(CloseAs::Closed).expect("close").id;
    joined.close().expect("close");
    let again = Store::open(&to, StoreOptions::deterministic()).expect("reopen");
    assert!(again.run_state(next).is_some_and(|s| s.is_closed()), "a run written after the join");
    assert_eq!(items(&again, run, &written), before, "and the joined ones");
}

/// A last piece torn by a kill is closed by the join's open of the folder: the file reads what the folder reads
/// once recovered.
#[test]
fn a_join_closes_a_last_piece_left_open_first() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, written, _) = cut_into_pieces(root.path());
    let run = w.id();
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close the project");
    let last = ww_tape_fs::chain::piece_files(&folder(root.path())).expect("listed").pop().expect("a piece");
    let len = std::fs::metadata(&last.path).expect("metadata").len();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&last.path)
        .and_then(|f| f.set_len(len - 100))
        .expect("torn");

    let to = root.path().join("joined.wwt");
    Store::join_pieces(&folder(root.path()), &to, StoreOptions::deterministic()).expect("join");
    let joined = Store::open(&to, StoreOptions::deterministic()).expect("the file opens as the project");
    let read = items(&joined, run, &written);
    joined.close().expect("close");
    assert_eq!(read, folder_items(root.path(), run, &written), "what the folder reads, recovered");
}

#[test]
fn a_folder_missing_a_piece_is_refused_and_leaves_no_file() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, _, _) = cut_into_pieces(root.path());
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close the project");
    let files = ww_tape_fs::chain::piece_files(&folder(root.path())).expect("listed");
    let gone = files.get(files.len() - 2).expect("pieces");
    std::fs::remove_file(&gone.path).expect("removed");

    let to = root.path().join("joined.wwt");
    match Store::join_pieces(&folder(root.path()), &to, StoreOptions::deterministic()) {
        Err(StoreError::Mux(_)) => {}
        other => panic!("a piece missing: {other:?}"),
    }
    assert!(!to.exists(), "no file left");
}

/// An open store of a folder project, a second handle of it held, closes and joins: the project opens from the
/// file, and the handle refuses to write.
#[test]
fn an_open_folder_store_closes_and_joins_into_one_file() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, written, _) = cut_into_pieces(root.path());
    let run = w.id();
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close the project");
    let before = folder_items(root.path(), run, &written);
    let store = std::sync::Arc::new(Store::open(&folder(root.path()), StoreOptions::deterministic()).expect("open"));
    let held = std::sync::Arc::clone(&store);

    let to = root.path().join("joined.wwt");
    store.join_into(&to).expect("join");
    assert!(held.cut().is_err(), "a handle of the closed store writes no more");
    let joined = Store::open(&to, StoreOptions::deterministic()).expect("the file opens as the project");
    assert_eq!(items(&joined, run, &written), before, "every item as the folder read it");
}

#[test]
fn a_store_with_a_run_open_is_not_joined_and_stays_open() {
    let root = tempfile::tempdir().expect("scratch");
    let (p, w, _, _) = cut_into_pieces(root.path());
    w.close(CloseAs::Closed).expect("close the run");
    p.close().expect("close the project");
    let store = Store::open(&folder(root.path()), StoreOptions::deterministic()).expect("open");
    let open = W::new(
        store
            .begin_run(&common::run_record(9), eventfull_store::RunOptions::deterministic())
            .expect("begin"),
    );

    let to = root.path().join("joined.wwt");
    assert!(matches!(store.join_into(&to), Err(StoreError::Reference(_))), "an open run");
    assert!(!to.exists(), "no file made");
    open.close(CloseAs::Closed).expect("the store still writes");
}

#[test]
fn a_store_of_one_file_is_not_joined() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(&root.path().join("p.wwt"), StoreOptions::deterministic()).expect("create");
    let to = root.path().join("joined.wwt");
    assert!(matches!(store.join_into(&to), Err(StoreError::Refused(_))), "a file is no folder");
    store.cut().expect("the store still writes");
}
