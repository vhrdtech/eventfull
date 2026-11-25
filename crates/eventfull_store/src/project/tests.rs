use super::*;

use eventfull_core::SetMirrorOwned;

fn options() -> ProjectOptions {
    ProjectOptions::deterministic()
}

/// A project call that needs no run: a mirror of the whole file.
fn marker(label: &str) -> CallOwned {
    CallOwned::SetMirror(SetMirrorOwned { path: label.to_owned(), tracks: None })
}

#[test]
fn a_new_project_reopens_with_its_entries() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let p = ProjectFile::create(&path, options()).expect("created");
    let id = p.id();
    p.call(marker("a")).expect("a marker");
    let state = p.state();
    p.close().expect("closed");

    let p = ProjectFile::open(&path, options()).expect("opened");
    assert_eq!(p.id(), id, "the project's id is its file's owner");
    assert_eq!(p.state(), state, "the entries read back give the same state");
    p.call(marker("b")).expect("another marker");
    let state = p.state();
    p.close().expect("closed again");

    let p = ProjectFile::open(&path, options()).expect("opened again");
    assert_eq!(p.state(), state, "both sessions' entries are read back");
    p.close().expect("closed");
}

#[test]
fn an_open_that_makes_no_call_leaves_the_file_as_it_was() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    ProjectFile::create(&path, options()).expect("created").close().expect("closed");
    let before = std::fs::read(&path).expect("the file");
    ProjectFile::open(&path, options()).expect("opened").close().expect("closed");
    assert_eq!(std::fs::read(&path).expect("the file"), before, "nothing written");
}

#[test]
fn a_second_writer_is_refused() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let p = ProjectFile::create(&path, options()).expect("created");
    assert!(ProjectFile::open(&path, options()).is_err(), "the file is held by its first writer");
    p.close().expect("closed");
    ProjectFile::open(&path, options()).expect("free again").close().expect("closed");
}

#[test]
fn a_refused_call_writes_nothing() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let p = ProjectFile::create(&path, options()).expect("created");
    let undo = CallOwned::Undo(eventfull_core::Undo {
        of: EntryRef::Project(eventfull_core::ProjectRef { project: p.id(), ordinal: 99 }),
    });
    let state = p.state();
    assert!(p.call(undo).is_err(), "nothing to undo");
    assert_eq!(p.state(), state);
    p.close().expect("closed");
}

#[test]
fn run_calls_go_on_each_runs_facts_track_and_replay_in_file_order() {
    use eventfull_core::{RunId, RunOnly, TracksOwned};
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let a = RunId { record: [0xa; 16], nonce: 1 };
    let b = RunId { record: [0xb; 16], nonce: 2 };
    let began = |run| CallOwned::Began(TracksOwned { run, tracks: Vec::new() });
    let p = ProjectFile::create(&path, options()).expect("created");
    p.call(began(a)).expect("a began");
    p.call(began(b)).expect("b began");
    p.call(CallOwned::Closed(RunOnly { run: a })).expect("a closed");
    p.call(CallOwned::Closed(RunOnly { run: b })).expect("b closed");
    p.call(CallOwned::DeleteRun(RunOnly { run: a })).expect("a hidden");
    p.call(marker("m")).expect("a project call between");
    p.call(CallOwned::RestoreRun(RunOnly { run: a })).expect("a back");
    p.call(CallOwned::DeleteRun(RunOnly { run: b })).expect("b hidden");
    let state = p.state();
    p.close().expect("closed");

    let p = ProjectFile::open(&path, options()).expect("opened");
    assert_eq!(p.state(), state, "entries of three tracks replay in the order written");
    p.call(CallOwned::RestoreRun(RunOnly { run: b })).expect("b's facts track numbered as before");
    let state = p.state();
    p.close().expect("closed");
    assert_eq!(ProjectFile::open(&path, options()).expect("opened").state(), state);
}
