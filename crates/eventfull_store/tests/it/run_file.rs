//! A run in a project of its own ([RunFile]): created, then opened again to begin the next run, after a close, after
//! a writer killed with SIGKILL, and refused while another writer holds the project.

use std::io::Write;
use std::path::Path;

use eventfull_core::{EventsDef, RunId};
use eventfull_store::{CloseAs, ProjectFile, ProjectLayout, ProjectOptions, RunFile, RunOptions, StoreError};
use eventfull_time::Tick;

use crate::common::{self, HOST};
use crate::procs::spawn_child;

const ROLE: &str = "EVENTFULL_TEST_RUN_FILE";
/// Items each run pushes.
const ITEMS: i64 = 20;

/// The run of `run_record(seed)` begun in the project at `path` by [RunFile::open], with a clock and one events track
/// holding [ITEMS] items.
fn open_and_push(path: &Path, seed: u64) -> Result<RunFile, StoreError> {
    let mut f = RunFile::open(path, ProjectOptions::deterministic(), &common::run_record(seed), RunOptions::deterministic())?;
    f.add_clock(&common::clock(HOST, "host")).expect("clock");
    let mut rx = f.add_events_track(&common::track(1, 1, "rx", "a", EventsDef::INSTANTS)).expect("track");
    for n in 0..ITEMS {
        rx.push(Tick(n), Tick(n), 0, &n.to_le_bytes()).expect("push");
    }
    drop(rx);
    Ok(f)
}

/// The runs of the project at `path` and whether each is closed, and recovered.
fn runs(path: &Path) -> Vec<(RunId, bool, bool)> {
    let state = ProjectFile::read_state(path).expect("the state");
    state.runs.iter().map(|(id, r)| (*id, r.is_closed(), r.recovered)).collect()
}

/// The child: begins a run by [RunFile::open], places its entries, says `ready` and waits to be killed.
#[test]
#[ignore = "the child of run_file's kill test; does nothing when run alone"]
fn run_file_child() {
    let Some(path) = std::env::var_os(ROLE) else { return };
    let f = open_and_push(Path::new(&path), 1).expect("open");
    f.project().flush().expect("flush");
    writeln!(std::io::stdout().lock(), "ready").expect("stdout");
    let mut line = String::new();
    // until killed: the parent never writes
    std::io::stdin().read_line(&mut line).expect("stdin");
    panic!("the child is killed before its stdin ends");
}

#[test]
fn a_run_file_opens_a_closed_project_to_begin_the_next_run() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let first = open_and_push(&path, 1).expect("create when missing");
    let first_id = first.id();
    first.close(CloseAs::Closed).expect("close");
    let second = open_and_push(&path, 2).expect("open the project again");
    let second_id = second.id();
    second.close(CloseAs::Closed).expect("close again");
    let mut want = vec![(first_id, true, false), (second_id, true, false)];
    want.sort_unstable();
    assert_eq!(runs(&path), want, "both runs closed, none recovered");
}

#[test]
fn a_run_file_opens_a_project_whose_writer_was_killed() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let (mut child, _stdin, _lines) = spawn_child("run_file::run_file_child", (ROLE, &path));
    // SIGKILL: no core dump, no chance to close
    child.kill().expect("kill");
    child.wait().expect("reaped");
    let killed = runs(&path);
    assert_eq!(killed.len(), 1, "the killed writer's run: {killed:?}");
    assert!(!killed[0].1, "left open");
    let f = open_and_push(&path, 2).expect("open after the kill");
    let next = f.id();
    f.close(CloseAs::Closed).expect("close");
    let mut want = vec![(killed[0].0, true, true), (next, true, false)];
    want.sort_unstable();
    assert_eq!(runs(&path), want, "the killed run recovered and closed, the next one closed");
}

#[test]
fn a_run_file_is_refused_while_another_writer_holds_the_project() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let first = open_and_push(&path, 1).expect("create");
    let refused = open_and_push(&path, 2).err().expect("the first writer holds the project");
    let held = ProjectFile::open(&path, ProjectOptions::deterministic())
        .err()
        .expect("a project open is refused too");
    assert_eq!(format!("{refused:?}"), format!("{held:?}"), "refused as a project open is");
    first.close(CloseAs::Closed).expect("close");
    assert_eq!(runs(&path).len(), 1, "the refused open wrote nothing");
}

#[test]
fn a_run_file_creating_its_project_names_the_first_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("pieces");
    let project = ProjectOptions {
        layout: ProjectLayout::Pieces,
        label: Some("day-1".to_owned()),
        ..ProjectOptions::deterministic()
    };
    let f = RunFile::open(&path, project, &common::run_record(1), RunOptions::deterministic()).expect("create");
    let labels: Vec<Option<String>> = f.project().pieces().expect("the pieces").into_iter().map(|l| l.label).collect();
    assert_eq!(labels, vec![Some("day-1".to_owned())], "the first piece named with the label");
    f.close(CloseAs::Closed).expect("close");
}
