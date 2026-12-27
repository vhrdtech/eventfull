//! Logs longer than a reader keeps of one (131,072 items) in pieces a cut closed under the run (CORE-249): the chunks among
//! them hold most of the items, so no item is lost and nothing counts as damaged.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use eventfull_core::RunId;
use eventfull_store::check::{Verdict, check};
use eventfull_store::{EventItem, Follow, ProjectFile, ReadMode, RunWriter, Store, StoreOptions};

use crate::common::{self, W};
use crate::gather::{Counted, never, unread};
use crate::gather_logs::{LONG, begin_logged_in, items, log_blocks, push_long};
use crate::live::{cache, track_id};

/// The items of run `w` as its writer has them.
fn written(w: &W<RunWriter>) -> Vec<EventItem> {
    w.live().snapshot().tracks[&track_id()].items(None, &cache()).expect("items").items
}

/// The file at `path` as its writer left it: a reader shows `want`, and so does one after the recovery.
fn assert_whole(path: &Path, run: RunId, want: &[EventItem], why: &str) {
    assert!(items(path, run) == want, "{why}: a reader");
    ProjectFile::open(path, never()).expect("recovered").close().expect("closed");
    assert!(items(path, run) == want, "{why}: recovered");
    let checked = check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(checked.verdict(), Verdict::Whole, "{why}: {checked:?}");
}

#[test]
fn a_long_log_in_a_closed_piece_outlasts_a_kill() {
    // the items in order; and up to 7 ticks late, put in order within a window
    for (window, late) in [(0, 0), (16, 7)] {
        let root = tempfile::tempdir().expect("scratch");
        let project = common::project_with(root.path(), never());
        let clock = Arc::new(AtomicU64::new(0));
        let mut w = begin_logged_in(&project, 3, &clock, (4096, window));
        push_long(&mut w, &clock, 0..LONG, |i| i - i % 3 * late / 2);
        project.cut().expect("cut");
        project.flush().expect("flushed");
        let (run, want) = (w.id(), written(&w));
        assert_eq!(i64::try_from(want.len()), Ok(LONG));
        let stopped = unread(&common::project_path(root.path()), "stopped.wwt");
        assert_whole(&stopped, run, &want, &format!("a window of {window}"));
    }
}

/// A reader that finds a piece with such a log begun and closed since it looked, and a store that follows the file.
#[test]
fn a_follower_shows_a_long_log_of_a_closed_piece() {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let project = common::project_with(root.path(), never());
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = begin_logged_in(&project, 3, &clock, (4096, 0));
    let run = w.id();
    push_long(&mut w, &clock, 0..5000, |i| i);
    project.cut().expect("cut");
    let mut reader = common::open_run(root.path(), run, ReadMode::Prefix).expect("the run opens");
    let store = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
    push_long(&mut w, &clock, 5000..5000 + LONG, |i| i);
    project.cut().expect("cut");
    project.flush().expect("flushed");
    let want = written(&w);

    assert!(!reader.refresh().expect("refreshed").reopened);
    assert_eq!((reader.damage(), reader.log().damaged()), (vec![], &[][..]));
    let mut got = reader.items(track_id(), None).expect("items").items;
    if let Some((first, open)) = reader.unsealed(track_id()) {
        open.items(first, None, &mut got);
    }
    assert!(got == want, "a reader: {} of {} items", got.len(), want.len());
    store.refresh().expect("refreshed");
    let snapshot = store.snapshot().expect("a snapshot");
    let followed = snapshot.runs[&run].tracks[&track_id()].items(None, &cache()).expect("items").items;
    assert!(followed == want, "a store: {} of {} items", followed.len(), want.len());
}

/// A closed run's log lies whole in chunks: its reader takes that from the index and reads no block of the log, however long.
#[test]
fn a_long_log_whole_in_chunks_is_not_read() {
    let root = tempfile::tempdir().expect("scratch");
    let project = common::project_with(root.path(), never());
    let clock = Arc::new(AtomicU64::new(0));
    let mut w = begin_logged_in(&project, 3, &clock, (4096, 0));
    push_long(&mut w, &clock, 0..LONG, |i| i);
    let run = w.id();
    w.close(eventfull_store::CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    let path = common::project_path(root.path());
    let logs = log_blocks(&std::fs::read(&path).expect("the file"));
    let files = Arc::new(Counted::default());
    let options = StoreOptions { files: files.clone(), ..StoreOptions::deterministic() };
    let store = Store::open_read(&unread(&path, "once.wwt"), options, Follow::OnRefresh).expect("a store");
    store.read_run(run).expect("the run opens");
    // an opening looks for the pieces' ends in a few places, so some blocks are read with these
    let again = logs.iter().filter(|at| files.times_read(**at as u64) > 1).count();
    assert!(again * 10 < logs.len(), "{again} blocks of {} read again", logs.len());
}
