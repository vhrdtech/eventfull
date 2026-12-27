//! Runs written into one project file through its one writing thread: each run's tracks owned by the run, read back
//! by owner, its facts on its own facts track.

use eventfull_core::RunId;
use eventfull_store::{
    ChainReader, CloseAs, OpenFiles, PROJECT_CUT_BYTES_DEFAULT, PieceFiles, ProjectFile, ProjectOptions, ReadMode, RunOptions, RunWriter,
    TrackOwner,
};
use eventfull_time::{Tick, TickSpan};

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

#[test]
fn a_project_run_holds_its_map_hints_and_state_track() {
    use eventfull_core::{ShownHint, TrackHints};
    use eventfull_time::{ClockMap, MapSegment, Ratio64};
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
    let options = RunOptions { lineage: None, live_log: None, ..RunOptions::deterministic() };
    let mut w = RunWriter::begin_in(&project, &run_record(1), options).expect("begun");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    w.add_clock(&clock(DEV, "dev")).expect("clock");
    let map = ClockMap::new(DEV, HOST, vec![MapSegment::new(Tick(0), None, Tick(500), Ratio64::ONE, 3).expect("segment")]).expect("map");
    w.add_map(&map).expect("map");
    let hidden = TrackHints { shown: ShownHint::Hidden, ..TrackHints::default() };
    let id = crate::common::state_id();
    w.hint(id, hidden).expect("hint");
    let mut h = w.add_events_track(&crate::common::state_track()).expect("state track");
    for (t, mode) in [(10, b"a"), (20, b"a"), (30, b"b")] {
        h.push(Tick(t), Tick(t), 0, mode).expect("put");
    }
    // the mux writes a clock, and a map on it, once a track is on it
    let mut on_dev = w
        .add_events_track(&crate::common::track(3, 2, "dev", "d", ww_tape::EventsDef::INSTANTS))
        .expect("track");
    on_dev.push(Tick(5), Tick(5), 0, b"x").expect("push");
    drop((h, on_dev));
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    drop(w);
    project.close().expect("project closed");

    let r = read(&path, run);
    let d = r.described();
    assert_eq!(d.maps.len(), 1, "the map, on the run's clocks: {:?}", d.maps);
    assert_eq!(d.hints.get(&id), Some(&hidden), "the hints, by track id");
    let at = |t| {
        r.state_at(id, Tick(t))
            .expect("the state reads")
            .and_then(crate::common::whole)
            .map(|i| (i.start, i.payload))
    };
    assert_eq!(at(25), Some((10, b"a".to_vec())), "the same mode put again changes nothing");
    assert_eq!(at(i64::MAX), Some((30, b"b".to_vec())));
}

#[test]
fn a_series_goes_into_the_project_file_with_its_summaries() {
    use crate::series::{V_GAP, V_START, voltage, wave_i32};
    use ww_tape::{Magnitude, SeriesGrid};
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
    let options = RunOptions {
        lineage: None,
        live_log: None,
        chunk_bytes: 2048,
        ..RunOptions::deterministic()
    };
    let mut w = RunWriter::begin_in(&project, &run_record(1), options).expect("begun");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    let v = voltage();
    let codec = eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32));
    let mut h = w
        .add_series_track(&v, Tick(V_START), Some(codec), eventfull_store::SeriesChain::Shared)
        .expect("series");
    let parts = [wave_i32(4000, 1), wave_i32(1500, 2), wave_i32(1000, 3)];
    h.push_samples(&parts[0]).expect("samples");
    h.gap(Tick(V_GAP)).expect("gap");
    h.push_samples(&parts[1]).expect("samples");
    h.rescale(Magnitude::pow10(-6)).expect("rescale");
    h.push_samples(&parts[2]).expect("samples");
    drop(h);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    drop(w);
    project.close().expect("project closed");

    let r = read(&path, run);
    let id = eventfull_store::describe::track_def_id(&v);
    let read = r.samples::<i32>(id, None).expect("samples");
    assert!(read.stopped.is_none(), "{:?}", read.stopped);
    let values: Vec<i32> = read.runs.into_iter().flat_map(|run| run.values).collect();
    assert_eq!(values, parts.concat(), "every sample, in order");
    let (timeline, errors) = r.series_timeline(id).expect("timeline");
    assert!(errors.is_empty(), "{errors:?}");
    let first = SeriesGrid::start(0, V_START, Magnitude::pow10(-3));
    let gap = SeriesGrid::start(4000, V_GAP, Magnitude::pow10(-3));
    let stretches: Vec<_> = timeline.stretches().iter().map(|s| (s.first_item.get(), s.grid)).collect();
    assert_eq!(stretches, [(0, first), (4000, gap), (5500, gap.rescaled(Magnitude::pow10(-6)))]);
    let sums = r.series_summaries(id, 0, 0..6500).expect("summaries");
    assert!(!sums.nodes.is_empty(), "summary nodes from the mux's tree");
    assert!(sums.uncovered.is_empty(), "every sample under a node: {:?}", sums.uncovered);
}

#[test]
fn late_items_go_to_a_backfill_run_in_the_same_project() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
    let options = RunOptions { lineage: None, live_log: None, ..RunOptions::deterministic() };
    let mut w = RunWriter::begin_in(&project, &run_record(1), options).expect("begun");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    let def = crate::common::track(3, 1, "rx", "r", ww_tape::EventsDef::INSTANTS);
    let mut h = w
        .add_events_track_with(&def, eventfull_store::EventsOptions { window: Some(0), ..Default::default() })
        .expect("track");
    for t in [10, 20, 5, 30, 7] {
        h.push(Tick(t), Tick(t), 0, &[t as u8]).expect("push");
    }
    drop(h);
    let run = w.id();
    let closed = w.close(CloseAs::Closed).expect("closed");
    drop(w);
    let backfill = closed.backfill.expect("late items made a backfill run");
    assert_eq!(closed.late_items.values().sum::<u64>(), 2);
    project.close().expect("project closed");

    let starts = |r: &ChainReader<PieceFiles>| {
        let id = eventfull_store::describe::track_def_id(&def);
        r.items(id, None).expect("items").items.iter().map(|i| i.start).collect::<Vec<_>>()
    };
    assert_eq!(starts(&read(&path, run)), [10, 20, 30]);
    assert_eq!(starts(&read(&path, backfill.id)), [5, 7], "the late ones, in their own owner's track");
    let project = ProjectFile::open(&path, ProjectOptions::deterministic()).expect("reopened");
    assert!(project.state().runs.contains_key(&backfill.id), "the backfill run is a run of the project");
    project.close().expect("closed");
}

/// All runs of a project share one table of bundles by hash, so bytes under another bundle's hash would change how the
/// other runs' items read (FEED-3).
#[test]
fn a_bundle_of_another_hash_is_refused_at_the_start_and_in_an_open_run() {
    let project =
        ProjectFile::memory(ProjectOptions::deterministic(), eventfull_store::MemoryBound::default()).expect("a project in memory");
    let mut other = eventfull_core::SNAPSHOT_BUNDLE.to_vec();
    *other.last_mut().expect("a bundle has bytes") ^= 1;
    let hash = eventfull_core::SNAPSHOT_API_HASH;
    let refused = |r: Result<(), eventfull_store::StoreError>| {
        matches!(r, Err(eventfull_store::StoreError::Refused(eventfull_store::Refused::BundleHash)))
    };

    let options = RunOptions {
        bundles: vec![(hash.to_vec(), other.clone())],
        ..RunOptions::deterministic()
    };
    assert!(refused(RunWriter::begin_in(&project, &run_record(1), options).map(drop)), "given at the start");

    let mut w = RunWriter::begin_in(&project, &run_record(1), RunOptions::deterministic()).expect("begun");
    assert!(refused(w.add_bundle(&hash, &other)), "added later");
    assert!(refused(w.add_bundle(&hash[..4], eventfull_core::SNAPSHOT_BUNDLE)), "a hash cut short");
    w.add_bundle(&hash, eventfull_core::SNAPSHOT_BUNDLE).expect("its own bytes");
}

/// A device found while a run is written brings its API: the run's readers have it at once, its file and the file of
/// its late items hold it (CORE-221).
#[test]
fn a_bundle_added_to_an_open_run_is_read_from_it_and_from_its_file() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
    let options = RunOptions { lineage: None, live_log: None, ..RunOptions::deterministic() };
    let mut w = RunWriter::begin_in(&project, &run_record(1), options).expect("begun");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    let (hash, bytes) = (eventfull_core::SNAPSHOT_API_HASH.to_vec(), eventfull_core::SNAPSHOT_BUNDLE);
    w.add_bundle(&hash, bytes).expect("added");
    w.add_bundle(&hash, bytes).expect("held already");
    assert!(
        w.live().described().expect("read live").bundles.contains_key(&hash),
        "read while the run is written"
    );

    let mut def = crate::common::track(3, 1, "rx", "r", ww_tape::EventsDef::INSTANTS);
    let ww_tape::ItemsOwned::WireWeaver { bundle, .. } = &mut def.items else {
        unreachable!("track() gives wire_weaver items")
    };
    bundle.clone_from(&hash);
    let options = eventfull_store::EventsOptions { window: Some(0), ..Default::default() };
    let mut h = w.add_events_track_with(&def, options).expect("track");
    for t in [10, 20, 5] {
        h.push(Tick(t), Tick(t), 0, &[1]).expect("push");
    }
    drop(h);
    let run = w.id();
    let backfill = w.close(CloseAs::Closed).expect("closed").backfill.expect("a late item made a backfill run");
    drop(w);
    project.close().expect("project closed");
    for id in [run, backfill.id] {
        assert_eq!(read(&path, id).described().bundles.get(&hash).map(|held| &**held), Some(bytes));
    }
}

#[test]
fn a_project_runs_slow_items_are_in_the_file_before_their_chunk() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;
    let latency = Duration::from_millis(50);
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
    let clock_ns = Arc::new(AtomicU64::new(0));
    let options = RunOptions {
        lineage: None,
        chunk_items: 16,
        live_log: Some(eventfull_store::LiveLog {
            latency,
            clock: eventfull_store::LiveClock::Manual(Arc::clone(&clock_ns)),
        }),
        ..RunOptions::deterministic()
    };
    let mut w = RunWriter::begin_in(&project, &run_record(1), options).expect("begun");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    let def = crate::common::track(1, 1, "rx", "r", ww_tape::EventsDef::INSTANTS);
    let id = eventfull_store::describe::track_def_id(&def);
    let mut h = w
        .add_events_track_with(&def, eventfull_store::EventsOptions { window: Some(0), ..Default::default() })
        .expect("track");
    for i in 0..40i64 {
        h.push(Tick(i), Tick(i), 0, &[i as u8]).expect("push");
        clock_ns.fetch_add(u64::try_from(latency.as_nanos()).expect("short"), Ordering::Release);
        w.tick().expect("tick");
    }
    // read from the file while the run is open: two chunks sealed, the rest in the live log
    let r = read(&path, w.id());
    let sealed = r.items(id, None).expect("items").items;
    assert_eq!(sealed.len(), 32, "two chunks sealed");
    let (first, open) = r.unsealed(id).expect("logged items");
    assert_eq!(first, 32);
    assert_eq!(open.starts, (32..40).collect::<Vec<i64>>());
    assert!(r.tracks().all(|(t, _)| t == id), "the live log is no track of the run");
    drop(h);
    w.close(CloseAs::Closed).expect("closed");
    drop(w);
    project.close().expect("project closed");
}

#[test]
fn a_project_run_keeps_the_lineage_of_another_runs_track() {
    use eventfull_store::{InputOptions, LineageOptions, LiveClock, RunLineage};
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
    let plain = RunOptions {
        lineage: None,
        live_log: None,
        chunk_items: 16,
        ..RunOptions::deterministic()
    };
    let mut src = RunWriter::begin_in(&project, &run_record(1), plain.clone()).expect("source");
    src.add_clock(&clock(HOST, "host")).expect("clock");
    let def = crate::common::track(1, 1, "rx", "r", ww_tape::EventsDef::INSTANTS);
    let id = eventfull_store::describe::track_def_id(&def);
    let mut h = src
        .add_events_track_with(&def, eventfull_store::EventsOptions { window: Some(0), ..Default::default() })
        .expect("track");
    let lineage = LineageOptions {
        checkpoint_chunks: 1,
        checkpoint_interval: None,
        clock: LiveClock::Manual(Arc::new(AtomicU64::new(0))),
    };
    let mut w = RunWriter::begin_in(&project, &run_record(2), RunOptions { lineage: Some(lineage), ..plain }).expect("consumer");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    let cache = eventfull_store::ChunkCache::new(1 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    let mut input = w.open_input(&src.input_source(), id, InputOptions::default(), &cache).expect("input");
    for i in 0..64i64 {
        h.push(Tick(i), Tick(i), 0, &[i as u8]).expect("push");
    }
    drop(h);
    let src_id = src.id();
    src.close(CloseAs::Closed).expect("source closed");
    let mut got = 0;
    loop {
        let batch = input.read(64).expect("read");
        if batch.is_empty() {
            break;
        }
        got += batch.len();
    }
    assert_eq!(got, 64);
    drop(input);
    let run = w.id();
    w.close(CloseAs::Closed).expect("closed");
    drop((src, w));
    project.close().expect("project closed");

    let lineage = eventfull_store::run_lineage(&read(&path, run)).expect("lineage");
    let RunLineage::Kept { readers, .. } = lineage else {
        panic!("the consumer's lineage is kept: {lineage:?}");
    };
    assert_eq!(readers.len(), 1);
    assert_eq!((readers[0].run, readers[0].track), (src_id, id));
    assert!(!readers[0].checkpoints.is_empty(), "checkpoints of what it read");
}

/// Each piece the project file's mux starts carries every reader's newest checkpoint: a piece read alone holds the
/// lineage as it was when the piece began, through cuts by policy between two changes of it.
#[test]
fn a_piece_read_alone_carries_the_current_lineage() {
    use eventfull_store::{InputOptions, LineageOptions, LiveClock};
    use std::sync::Arc;
    use std::sync::atomic::AtomicU64;
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let mut options = ProjectOptions::deterministic();
    options.cut.chunks = exact_units::Count::new(2);
    let project = ProjectFile::create(&path, options).expect("created");
    let plain = RunOptions {
        lineage: None,
        live_log: None,
        chunk_items: 16,
        ..RunOptions::deterministic()
    };
    let mut src = RunWriter::begin_in(&project, &run_record(1), plain.clone()).expect("source");
    src.add_clock(&clock(HOST, "host")).expect("clock");
    let def = crate::common::track(1, 1, "rx", "r", ww_tape::EventsDef::INSTANTS);
    let id = eventfull_store::describe::track_def_id(&def);
    let mut h = src
        .add_events_track_with(&def, eventfull_store::EventsOptions { window: Some(0), ..Default::default() })
        .expect("track");
    let lineage = LineageOptions {
        checkpoint_chunks: 1,
        checkpoint_interval: None,
        clock: LiveClock::Manual(Arc::new(AtomicU64::new(0))),
    };
    let mut w = RunWriter::begin_in(&project, &run_record(2), RunOptions { lineage: Some(lineage), ..plain }).expect("consumer");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    let cache = eventfull_store::ChunkCache::new(1 << 20, OpenFiles::new(eventfull_store::OPEN_FILES_MAX));
    let mut input = w.open_input(&src.input_source(), id, InputOptions::default(), &cache).expect("input");
    let mut pushed = 0i64;
    // the source writes `n` chunks, the consumer reads all of them, then the source writes 6 more chunks (3 cuts)
    // that the consumer doesn't read: the newest piece holds no checkpoint of its own
    let mut step = |n: i64| {
        for _ in 0..n * 16 {
            h.push(Tick(pushed), Tick(pushed), 0, &[pushed as u8]).expect("push");
            pushed += 1;
        }
        while !input.read(1024).expect("read").is_empty() {}
        w.checkpoint().expect("checkpoint");
        let read_end = pushed as u64;
        for _ in 0..6 * 16 {
            h.push(Tick(pushed), Tick(pushed), 0, &[pushed as u8]).expect("push");
            pushed += 1;
        }
        let r = read(&path, w.id());
        let last = r.pieces().len() - 2;
        let info = r.piece_info(last).expect("the last whole piece");
        let bytes = std::fs::read(&path).expect("the file");
        let alone = dir.path().join(format!("alone-{read_end}.wwt"));
        std::fs::write(&alone, &bytes[info.start as usize..info.end as usize]).expect("one piece");
        let now = eventfull_store::lineage_now(&read(&alone, w.id())).expect("lineage");
        assert_eq!(now.len(), 1, "one reader: {now:?}");
        // what was read whole and hashed, then what was read past it
        let read = now[0].end + now[0].tail.map_or(0, |t| t.count);
        assert_eq!((now[0].run, now[0].track, read), (src.id(), id, read_end), "the lineage as of the piece's start");
    };
    step(2);
    step(3);
    drop((h, input));
    w.close(CloseAs::Closed).expect("closed");
    src.close(CloseAs::Closed).expect("source closed");
    drop((src, w));
    project.close().expect("project closed");
}

#[test]
fn a_close_ends_the_runs_still_written_and_their_writers_refuse_from_then_on() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
    let (mut a, ha, wa) = begin(&project, 1);
    let (b, mut hb, wb) = begin(&project, 2);
    // a: every handle back, so it closes whole; b: a handle out, so it is aborted
    for (h, w) in ha.into_iter().zip(&wa) {
        let mut h = h;
        for it in &w.items {
            h.push(Tick(it.start), Tick(it.end), it.flags, &it.payload).expect("push");
        }
    }
    let first = &wb[0].items[0];
    hb[0].push(Tick(first.start), Tick(first.end), first.flags, &first.payload).expect("push");
    let (ida, idb) = (a.id(), b.id());
    project.close().expect("closed with two runs written");
    assert!(
        matches!(
            hb[0].push(Tick(first.start), Tick(first.end), 0, &first.payload),
            Err(eventfull_store::StoreError::Refused(_))
        ),
        "a handle out refuses once its run is ended"
    );
    assert!(a.close(CloseAs::Closed).is_err(), "the run was closed by the project");
    drop((a, b, hb));

    assert_items(&read(&path, ida), &wa);
    let project = ProjectFile::open(&path, ProjectOptions::deterministic()).expect("reopened");
    assert!(project.holes().is_empty(), "nothing left to recover: {:?}", project.holes());
    let state = project.state();
    let (ra, rb) = (&state.runs[&ida], &state.runs[&idb]);
    assert!(ra.is_closed() && ra.abort.is_none(), "{ra:?}");
    assert!(rb.is_closed() && rb.abort.is_some(), "a run with a handle out is aborted: {rb:?}");
    project.close().expect("closed");
}

#[test]
fn a_store_closes_with_a_writer_still_held() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let store = eventfull_store::Store::open(&path, eventfull_store::StoreOptions::deterministic()).expect("opened");
    let mut w = store.begin_run(&run_record(3), RunOptions::deterministic()).expect("begun");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    let id = w.id();
    store.close().expect("closed while a writer holds it");
    assert!(w.add_clock(&clock(DEV, "dev")).is_err(), "the run was ended by the close");
    drop(w);
    let state = ProjectFile::read_state(&path).expect("state");
    assert!(state.runs[&id].is_closed(), "{:?}", state.runs[&id]);
}

/// What a writer resuming a copy of the project file at `path` takes over of its last piece.
fn resumed_copy(path: &std::path::Path, id: eventfull_core::ProjectId) -> ww_tape::Resumed {
    let dir = tempfile::tempdir().expect("a folder");
    let copy = dir.path().join("copy.wwt");
    std::fs::copy(path, &copy).expect("copied");
    let tapes = ww_tape_fs::FilePieces::file(&copy);
    let options = ww_tape::ChainOptions {
        tapes: ww_tape::PieceTapes::One,
        ..ww_tape::ChainOptions::default()
    };
    let (mux, resumed) =
        ww_tape_mux::TapeMux::resume(tapes, id.to_tape(), 0, options, ww_tape_mux::MuxOptions::default()).expect("resumed");
    drop(mux);
    resumed
}

/// A project its writer left unclosed, opened and closed again with no call, ends at a close: the next open takes
/// over no block. An open and close of a closed project then leaves its bytes as they were.
#[test]
fn an_open_closes_the_piece_a_stopped_writer_left() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = crate::common::project_path(dir.path());
    let mut w = crate::common::start(dir.path(), 3, RunOptions::deterministic());
    let written = crate::common::push_events(&mut w, 50, 3);
    let (closed, project) = w.close_run(CloseAs::Closed).expect("the run closed");
    let id = project.id();
    // the writing process stops: its piece stays unclosed
    drop(project);
    assert!(!resumed_copy(&path, id).entries.is_empty(), "the stopped writer left blocks after the last close");

    let project = ProjectFile::open(&path, ProjectOptions::deterministic()).expect("opened");
    project.close().expect("closed");
    let resumed = resumed_copy(&path, id);
    assert!(
        resumed.entries.is_empty(),
        "the open's close closed the piece: {} blocks after it",
        resumed.entries.len()
    );
    assert!(resumed.after_close.is_some(), "the piece ends at a close");
    assert_items(&crate::common::read_run(dir.path(), closed.id), &written);

    let before = std::fs::read(&path).expect("the project file");
    let project = ProjectFile::open(&path, ProjectOptions::deterministic()).expect("opened");
    project.close().expect("closed");
    assert_eq!(std::fs::read(&path).expect("the project file"), before, "an open with no call changes no byte");
}

/// A project file is cut by no size, count or age unless the options say so.
#[test]
fn a_project_is_not_cut_by_size_by_default() {
    for options in [
        ProjectOptions::deterministic(),
        ProjectOptions::new(eventfull_core::Actor { id: eventfull_core::ActorId(1), session: 1 }, "m"),
    ] {
        assert_eq!(options.cut, ww_tape::CutPolicy::default());
    }
    let sized = ww_tape::CutPolicy {
        bytes: PROJECT_CUT_BYTES_DEFAULT,
        ..ww_tape::CutPolicy::default()
    };
    assert_ne!(sized, ww_tape::CutPolicy::default(), "the size cut a recording may set is one");
}

/// A memory project with a large keeping bound and the default options reserves no more than a size-cut piece up
/// front: no cut by size in a file does not make a memory store allocate an eighth of its bound at once.
#[test]
fn a_memory_project_reserves_at_most_a_cut_piece_up_front() {
    let bound = eventfull_store::MemoryBound::keeping(1 << 30, 1 << 30);
    let before = crate::alloc::live_bytes();
    let project = ProjectFile::memory(ProjectOptions::deterministic(), bound).expect("a memory project");
    let held = crate::alloc::live_bytes() - before;
    let most = i64::try_from(PROJECT_CUT_BYTES_DEFAULT.get() + PROJECT_CUT_BYTES_DEFAULT.get() / 2).expect("fits");
    assert!(held < most, "a new memory project holds {held} bytes, more than {most}");
    drop(project);
}

/// More than 256 MiB written into a project with the default options stay one piece, written and read back while
/// the process holds a bounded number of bytes. The payloads don't compress: the file's bytes are the items'.
#[test]
fn a_project_of_more_than_256_mib_is_one_piece() {
    let held_bytes_max: i64 = 64 << 20;
    let file_bytes = (256u64 << 20) + (16 << 20);
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let project = ProjectFile::create(&path, ProjectOptions::deterministic()).expect("created");
    let options = RunOptions { live_log: None, ..RunOptions::deterministic() };
    let mut w = RunWriter::begin_in(&project, &run_record(9), options).expect("begun");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    let (def, _) = workloads(1, 9).into_iter().next().expect("a workload");
    let mut h = w.add_events_track(&def).expect("track");
    // a xorshift stream
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    let mut payload = vec![0u8; 64 << 10];
    let mut held_peak = 0;
    let mut pushed = 0;
    while std::fs::metadata(&path).expect("the project file").len() < file_bytes {
        for b in &mut payload {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x.to_le_bytes()[0];
        }
        h.push(Tick(pushed), Tick(pushed), 0, &payload).expect("push");
        pushed += 1;
        held_peak = held_peak.max(crate::alloc::live_bytes());
    }
    drop(h);
    let id = w.id();
    w.close(CloseAs::Closed).expect("closed");
    project.close().expect("closed");
    assert!(held_peak < held_bytes_max, "writing {file_bytes} bytes held at most {held_peak} bytes");
    // the second piece is the close's own: it gathers what the next opening needs (CORE-248)
    let pieces = crate::common::piece_spans(&path);
    assert_eq!(pieces.len(), 2, "one piece written, and the one its close gathered");
    assert!(pieces[0].len() as u64 >= file_bytes, "one piece holds all {file_bytes} bytes written");
    assert!(pieces[1].len() < 1 << 20, "the gathered piece is small: {:?}", pieces[1]);
    let r = crate::common::read_run(dir.path(), id);
    let track = eventfull_store::describe::track_def_id(&def);
    let listed: u64 = r.chunks(track).expect("chunks").iter().map(|c| c.count).sum();
    assert_eq!(i64::try_from(listed).expect("fits"), pushed, "the chunks list every item");
    let tail = TickSpan::new(Tick(pushed - 16), Tick(pushed)).expect("a span");
    let items = r.items(track, Some(tail)).expect("items").items;
    assert_eq!(items.len(), 16, "the last items read back");
    assert!(items.iter().all(|i| i.payload.len() == payload.len()), "each payload reads back whole");
    let held = crate::alloc::live_bytes();
    assert!(held < held_bytes_max, "reading the file's end holds {held} bytes");
}

/// A project cut by size and written past it: a writer stopped then leaves one piece of at most about the cut's
/// bytes for the next open to take over, not the whole file.
#[test]
fn a_stopped_writer_of_a_cut_project_leaves_one_piece() {
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("p.wwt");
    let cut_bytes = 1u64 << 20;
    let mut options = ProjectOptions::deterministic();
    options.cut.bytes = exact_units::Bytes::new(cut_bytes);
    let project = ProjectFile::create(&path, options).expect("created");
    let id = project.id();
    let options = RunOptions { live_log: None, ..RunOptions::deterministic() };
    let mut w = RunWriter::begin_in(&project, &run_record(9), options).expect("begun");
    w.add_clock(&clock(HOST, "host")).expect("clock");
    let (def, _) = workloads(1, 9).into_iter().next().expect("a workload");
    let mut h = w.add_events_track(&def).expect("track");
    let payload = vec![7u8; 16 << 10];
    let file_bytes = cut_bytes * 5 / 2;
    let mut i = 0;
    while std::fs::metadata(&path).expect("the project file").len() < file_bytes {
        h.push(Tick(i), Tick(i), 0, &payload).expect("push");
        i += 1;
    }
    drop(h);
    // the writing process stops: its run and its piece stay open
    drop((w, project));
    let pieces = crate::common::pieces_of(&path).len();
    assert!(pieces >= 3, "{pieces} pieces in a file of {file_bytes} bytes");
    let resumed = resumed_copy(&path, id);
    let slack = ww_tape::piece::CUT_SLACK.get();
    assert!(resumed.kept_bytes <= cut_bytes + slack, "the last piece holds {} bytes", resumed.kept_bytes);
}
