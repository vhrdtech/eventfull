//! Runs written into one project file through its one writing thread: each run's tracks owned by the run, read back
//! by owner, its facts on its own facts track.

use eventfull_core::RunId;
use eventfull_store::{
    ChainReader, CloseAs, OpenFiles, PieceFiles, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunWriter, TrackOwner,
};
use eventfull_time::Tick;

use crate::common::{DEV, HOST, Written, assert_items, clock, run_record, workloads};

/// Items per track.
const N: usize = 300;

/// A run of `run_record(seed)` in `project` with the host and device clocks and the [workloads] as events tracks.
fn begin(project: &ProjectFile, seed: u64) -> (RunWriter, Vec<eventfull_store::EventsWriter>, Vec<Written>) {
    let options = RunOptions {
        lineage: None,
        live_log: None,
        chunk_items: 32,
        ..RunOptions::deterministic()
    };
    let mut w = RunWriter::begin_in(project, &run_record(seed), options).expect("begun");
    assert_eq!(w.add_clock(&clock(HOST, "host")).expect("clock"), 1);
    assert_eq!(w.add_clock(&clock(DEV, "dev")).expect("clock"), 2);
    let tracks = workloads(N, seed);
    let handles = tracks.iter().map(|(def, _)| w.add_events_track(def).expect("track")).collect();
    let written = tracks.into_iter().map(|(def, items)| Written { def, items }).collect();
    (w, handles, written)
}

fn read(path: &std::path::Path, run: RunId) -> ChainReader<PieceFiles> {
    let files = PieceFiles::new(vec![path.to_path_buf()], OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    ChainReader::open_as(files, ReadMode::Prefix, TrackOwner::Of(run.to_tape())).expect("open")
}

#[test]
fn two_runs_written_at_once_read_back_by_owner() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
    let (mut a, mut ha, wa) = begin(&project, 1);
    let (mut b, mut hb, wb) = begin(&project, 2);
    for i in 0..N {
        for (h, w) in ha.iter_mut().zip(&wa).chain(hb.iter_mut().zip(&wb)) {
            let it = &w.items[i];
            h.push(Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
        }
    }
    // while written: a reader in the process reads the sealed chunks back from the file by their placement
    let cache = eventfull_store::ChunkCache::new(1 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    let snap = a.live().snapshot();
    for w in &wa {
        let t = &snap.tracks[&eventfull_store::describe::track_def_id(&w.def)];
        assert!(t.sealed_items() > 0, "{}: chunks sealed while written", w.def.label);
        assert_eq!(t.items(None, &cache).expect("items").items, w.items, "{}: live items", w.def.label);
    }
    drop((ha, hb));
    let (ida, idb) = (a.id(), b.id());
    a.close(CloseAs::Closed).expect("a closed");
    b.close(CloseAs::Closed).expect("b closed");
    drop((a, b));
    project.close().expect("project closed");

    assert_items(&read(&path, ida), &wa);
    assert_items(&read(&path, idb), &wb);
    let r = read(&path, ida);
    assert_eq!(r.tracks().count(), wa.len(), "only a's tracks");

    let project = ProjectFile::open(&path, ProjectOptions::deterministic()).expect("reopened");
    let state = project.state();
    for id in [ida, idb] {
        let run = state.runs.get(&id).expect("each run is in the project");
        assert_eq!(run.closes, 1, "{id:?} closed once");
        assert_eq!(run.tracks.len(), 3, "{id:?}: its tracks named by its entries");
    }
    project.close().expect("closed");
}
