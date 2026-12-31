//! The runs of a project read through the project file's index read once for all of them
//! ([RunReader::open_project]): each run reads as a reader of the file by itself reads it, whatever other runs the
//! file holds.

use eventfull_core::{EventsDef, RunId};
use eventfull_store::{CloseAs, Follow, ReadMode, RunOptions, RunReader, Store, StoreOptions};
use eventfull_time::Tick;

use crate::common;

/// The number of the state track each run adds after the [common::workloads].
const STATE: u32 = 4;

/// A run as written.
struct Run {
    id: RunId,
    /// Its workloads' tracks
    written: Vec<common::Written>,
    /// Its state track's puts, (tick, payload)
    puts: Vec<(i64, Vec<u8>)>,
}

/// Runs of seeds `seeds` written to the project under `root`, one after the other: each with the workloads' tracks
/// and a state track of puts.
fn runs(root: &std::path::Path, seeds: std::ops::Range<u64>) -> Vec<Run> {
    seeds
        .map(|seed| {
            let mut w = common::start(root, seed, RunOptions::deterministic());
            let written = common::push_events(&mut w, 40, seed);
            let state = ww_tape::TrackDefOwned {
                repeat: ww_tape::TrackRepeat::STATE,
                ..common::track(STATE, 1, "mode", "m", EventsDef::INSTANTS)
            };
            w.add_events_track(&state).expect("state track");
            let mut puts = Vec::new();
            for i in 0..5u8 {
                let t = Tick(i64::from(i) * 100 + i64::try_from(seed).expect("a small seed"));
                w.push(STATE, t, t, 0, &[i, u8::try_from(seed).expect("a small seed")]).expect("put");
                puts.push((t.0, vec![i, u8::try_from(seed).expect("a small seed")]));
            }
            let done = w.close(CloseAs::Closed).expect("closed");
            Run { id: done.id, written, puts }
        })
        .collect()
}

/// Run `run`'s tracks in the project file under `root`, read through the shared index.
fn indexed(root: &std::path::Path, run: RunId) -> RunReader {
    let path = common::project_path(root);
    let open = eventfull_store::OpenFiles::new(eventfull_store::OPEN_FILES_MAX);
    let verdicts = eventfull_store::VerdictTable::of_project(&path);
    RunReader::open_project(&path, run, ReadMode::Prefix, (&open, &eventfull_store::ChunkCache::process()), &verdicts, false)
        .expect("the run opens")
}

#[test]
fn each_run_of_many_reads_through_the_shared_index_as_it_reads_alone() {
    let root = tempfile::tempdir().expect("scratch");
    let runs = runs(root.path(), 1..7);
    for Run { id, written, puts } in &runs {
        let shared = indexed(root.path(), *id).events;
        let alone = common::read_run(root.path(), *id);
        assert_eq!(shared.described(), alone.described(), "run {id:?}");
        assert_eq!(shared.damage(), alone.damage());
        common::assert_items(&shared, written);
        let state = shared
            .described()
            .tracks
            .values()
            .find(|t| t.label == "mode")
            .expect("the state track")
            .number
            .get();
        let read = shared.state_records(state).expect("the puts read");
        assert_eq!(read, alone.state_records(state).expect("the puts read"));
        // the copy a piece keeps of a put it holds once is a record too
        let mut read = read;
        read.dedup();
        assert_eq!(&read, puts, "the run's own puts, no other run's");
    }
}

#[test]
fn a_run_written_after_the_index_was_read_reads_from_the_file_written_on() {
    let root = tempfile::tempdir().expect("scratch");
    let first = runs(root.path(), 1..3);
    let one = &first.first().expect("a run").id;
    // the index of the file as it is now, read and kept
    drop(indexed(root.path(), *one));
    let later = runs(root.path(), 3..4);
    let Run { id, written, puts } = later.first().expect("the later run");
    let shared = indexed(root.path(), *id).events;
    common::assert_items(&shared, written);
    let state = shared
        .described()
        .tracks
        .values()
        .find(|t| t.label == "mode")
        .expect("the state track")
        .number
        .get();
    assert_eq!(shared.state_records(state).expect("the puts read"), *puts);
    assert_eq!(
        indexed(root.path(), *one).events.described(),
        common::read_run(root.path(), *one).described(),
        "the first run as the file says now, the later run's tracks among the others"
    );
}

/// The first run's open walks the same part of the index in a file of 4 runs and of 24, by a reader of its own and by
/// a store: its own definitions, entries and pages, not the other runs' (CORE-209).
#[test]
fn an_open_walks_as_much_of_the_index_however_many_runs_the_file_holds() {
    let walked = |n: u64| {
        let root = tempfile::tempdir().expect("scratch");
        let runs = runs(root.path(), 1..n + 1);
        let id = runs.first().expect("a run").id;
        let store =
            Store::open_read(&common::project_path(root.path()), StoreOptions::deterministic(), Follow::OnRefresh).expect("a store");
        let r = indexed(root.path(), id).events;
        assert_eq!(r.described().tracks.len(), 4, "the run's own tracks");
        (r.work().indexed, store.read_run(id).expect("the run").events.work().indexed)
    };
    let (few, many) = (walked(4), walked(24));
    assert!(few.0 > 0 && few.1 > 0, "an open walks the run's own part: {few:?}");
    assert_eq!(few, many, "entries walked by a reader and by a store, in a file of 4 runs and of 24");
}
