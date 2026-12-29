//! Projects that change at the other PC while they are read here: a run that grows, a compaction, and the projects a
//! project references.

use std::time::Duration;

use eventfull_core::{RunId, TrackId};
use eventfull_store::{Aborted, Follow, ReadView, Store, StoreFiles, StoreOptions};

use crate::project::{Writing, closed, hidden, notes_id, packets_id, put, tracks, writer_in};
use crate::reads::{all_paths, items, same, samples_end, timeline_items};
use crate::{PROJECT, World, here, open, shown, until_told};

/// The sealed chunks of each events track of run `run`, which another process writes; empty before the store knows the run.
pub fn sealed(store: &Store, run: RunId) -> Vec<(TrackId, usize)> {
    let snap = store.snapshot().expect("snapshot");
    snap.runs
        .get(&run)
        .map(|r| r.tracks.iter().map(|(id, t)| (*id, t.sealed.iter().count())).collect())
        .unwrap_or_default()
}

/// What `f` reads, at once inside `view`, else waiting.
fn through<R>(view: Option<&ReadView>, f: impl FnOnce() -> R) -> R {
    match view {
        Some(view) => view.read(f),
        None => f(),
    }
}

/// A run read while its writer goes on is the run a local reader sees at the same place of its files, up to its close.
#[test]
fn a_growing_run_reads_as_the_local_one_at_every_step() {
    let (w, writer) = World::new(|folder| {
        let store = writer_in(folder);
        store.project().flush().expect("flush");
        store
    });
    let (local, remote) = (w.local(), w.remote());
    let file = |path: &std::path::Path| w.files.stat(path).expect("the project's file").id;
    let before = file(&shown(PROJECT));
    let mut writing = Writing::begin(&writer, 1);
    let run = writing.run();
    let at_once = ReadView::new();
    for step in 0..4 {
        writing.push(300);
        writing.seal();
        if step == 0 {
            put(&writer, run);
        }
        writer.project().flush().expect("flush");
        w.publish();
        local.refresh().expect("refresh the local one");
        let want = all_paths(&local, run).expect("the local reads");
        let chunks = sealed(&local, run);
        let known: Vec<TrackId> = chunks.iter().map(|(track, _)| *track).collect();
        let mut events = [packets_id(), notes_id()];
        events.sort();
        assert_eq!(known, events, "step {step}: the events tracks are known");
        let samples = samples_end(&local, run).expect("the local series");
        // the writer goes on, which nobody published
        writing.push(100);

        let view = (step % 2 == 1).then_some(&at_once);
        w.bell.until(|| {
            here(through(view, || remote.refresh()))?;
            if sealed(&remote, run) != chunks {
                return None;
            }
            // a snapshot holds no chunk of a series: its file grows here on its own
            let grown = here(through(view, || samples_end(&remote, run)))?;
            (grown == samples).then_some(())
        });
        let got = w.bell.until(|| here(through(view, || all_paths(&remote, run))));
        same(&got, &want, &format!("step {step}"));
    }
    writing.close();
    writer.project().flush().expect("flush");
    w.publish();
    local.refresh().expect("refresh the local one");
    w.bell.until(|| {
        remote.refresh().expect("refresh");
        remote.snapshot().expect("snapshot").closed.contains(&run).then_some(())
    });
    let want = all_paths(&local, run).expect("the local reads");
    same(&all_paths(&remote, run).expect("the reads"), &want, "the closed run");
    assert_eq!(file(&shown(PROJECT)), before, "a file that grows is the same file");
}

/// A project file replaced by a compaction is read anew, and a run read before it reads on.
#[test]
fn a_compaction_is_followed() {
    let (w, (writer, a, b)) = World::new(|folder| {
        let store = writer_in(folder);
        let (a, b) = (hidden(&store, 1), closed(&store, 2));
        store.project().flush().expect("flush");
        (store, a, b)
    });
    let remote = w.remote();
    let want = all_paths(&w.local(), b).expect("the local reads");
    same(&all_paths(&remote, b).expect("the reads"), &want, "before");
    let held = remote.read_run(b).expect("a reader");
    let notes = held.chain_of(notes_id()).items(notes_id(), None).expect("the notes");
    let file = w.files.stat(&shown(PROJECT)).expect("the project's file").id;

    writer.delete_run(a).expect("hide a run");
    assert_eq!(writer.compact().expect("compact").runs, [a], "its bytes are gone");
    let c = closed(&writer, 3);
    writer.project().flush().expect("flush");
    w.publish();
    let local = w.local();
    w.bell.until(|| {
        remote.refresh().expect("refresh");
        let (got, want) = (remote.snapshot().expect("snapshot"), local.snapshot().expect("snapshot"));
        (got.closed == want.closed).then_some(())
    });
    assert_ne!(w.files.stat(&shown(PROJECT)).expect("the project's file").id, file, "another file");
    for run in [b, c] {
        let want = all_paths(&local, run).expect("the local reads");
        same(&all_paths(&remote, run).expect("the reads"), &want, "after");
    }
    let again = held.chain_of(notes_id()).items(notes_id(), None).expect("the notes");
    assert_eq!(again, notes, "the reader taken before");
}

/// A store that follows by itself is woken by the other PC's news.
#[test]
fn a_watched_project_is_read_on_by_itself() {
    let (w, writer) = World::new(|folder| {
        let store = writer_in(folder);
        closed(&store, 1);
        store.project().flush().expect("flush");
        store
    });
    // bounds only how long the store's end waits for its thread
    let remote = open(&w.files, Follow::Watched { poll: Duration::from_millis(10) });
    let mut told = remote.subscribe();
    let run = closed(&writer, 2);
    writer.project().flush().expect("flush");
    w.publish();
    until_told(&mut told, || remote.snapshot().expect("snapshot").closed.contains(&run));
    let want = all_paths(&w.local(), run).expect("the local reads");
    same(&all_paths(&remote, run).expect("the reads"), &want, "a run that came");
    assert!(remote.take_follow_failure().is_none(), "bytes on their way are no failure");
}

/// The projects a project references are found in the other PC's folder and read from there.
#[test]
fn a_referenced_project_is_read_from_the_same_folder() {
    let (w, run) = World::new(|folder| {
        let mut own = StoreOptions::deterministic();
        // an id of its own: the one below must not have the id of the one above
        own.project.deterministic = false;
        std::fs::create_dir(folder.join("lib")).expect("a folder for the one below");
        let below = Store::open(&folder.join("lib/x.wwt"), own.clone()).expect("create the one below");
        let run = closed(&below, 1);
        let id = below.project().id();
        below.close().expect("close the one below");
        let above = Store::open(&folder.join(PROJECT), own).expect("create the one above");
        above.refer(id, "lib/x.wwt", false).expect("refer");
        above.put_from(id, run, &tracks(), None, Aborted::Refuse).expect("put");
        above.close().expect("close the one above");
        run
    });
    let (local, remote) = (w.local(), w.remote());
    let below = remote.source(run).expect("the run's project").path().map(std::path::Path::to_path_buf);
    assert_eq!(below, Some(shown("lib/x.wwt")), "found in the other PC's folder");
    for track in [packets_id(), notes_id()] {
        let got = timeline_items(&remote, track).expect("the timeline");
        assert!(got == timeline_items(&local, track).expect("the local timeline"), "the timeline's items");
    }
    let got = items(&remote, run, packets_id()).expect("the run's items");
    assert!(got == items(&local, run, packets_id()).expect("the local run's items"), "the run's items");
}
