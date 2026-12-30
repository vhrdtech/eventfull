//! Summaries over a compact (CORE-265), a copy and a kill (CORE-269). A writer holds the last summary blocks of the runs closed
//! since the last cut until a cut or the close. They are in the copy that a compact or a transfer makes, and in the file of a
//! killed writer once the next one wrote. Each project reads as its twin does that is cut, and never compacted.

use std::fmt::Write as _;
use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::layout::{files_dir, ref_file};
use eventfull_store::{Aborted, CloseAs, Follow, MemoryBound, RunOptions, SeriesChain, Store, StoreOptions, default_codec};
use eventfull_time::Tick;
use ww_tape::{Element, ElementDesc};

use crate::common::{self, HOST, project_path};
use crate::common_paths::open;
use crate::prune::{id, notes, volts};
use crate::references::own_id;
use crate::series::wave_i32;
use crate::spill::kept;

/// Past the last full summary block of each level.
pub(crate) const SAMPLES: usize = 100_000;
const NOTES: u64 = 5_000;

/// A run of seed `seed` with a series and an events track in the project file, not closed yet.
pub(crate) fn begun(store: &Store, seed: u64) -> common::W<eventfull_store::StoreWriter> {
    begun_with(store, seed, RunOptions::deterministic())
}

/// As [begun], with `options`.
pub(crate) fn begun_with(store: &Store, seed: u64, options: RunOptions) -> common::W<eventfull_store::StoreWriter> {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), options).expect("begin"));
    w.chain = SeriesChain::Shared;
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_series_track(&volts(), Tick(0), default_codec(ElementDesc::of(Element::I32))).expect("series");
    w.add_events_track(&notes()).expect("notes");
    w
}

pub(crate) fn written(store: &Store, seed: u64) -> RunId {
    let mut w = begun(store, seed);
    more(&mut w, seed, 0);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

/// Write the samples and notes of part `part` of a run.
pub(crate) fn more(w: &mut common::W<eventfull_store::StoreWriter>, seed: u64, part: u64) {
    w.push_samples(10, &wave_i32(SAMPLES, i32::try_from(seed + part).expect("small"))).expect("samples");
    for i in part * NOTES..(part + 1) * NOTES {
        let at = Tick(i.cast_signed() * 7);
        w.push(2, at, at, 0, b"note").expect("push");
    }
}

/// The summaries of run `run` in the file, its `parts` parts written: nodes of the series at each level, which cover every
/// sample once, and the levels of the events' tree with the items each covers.
pub(crate) fn summaries(store: &Store, run: RunId, parts: usize) -> String {
    let r = store.read_run(run).expect("read");
    let all = 0..(SAMPLES * parts) as u64;
    let v = r.chain_of(id(&volts()));
    let mut told = String::new();
    for level in 0..4 {
        let read = v.series_summaries(id(&volts()), level, all.clone()).expect("summaries");
        assert_eq!(
            (read.stopped, read.uncovered.as_slice()),
            (None, [].as_slice()),
            "level {level} covers every sample"
        );
        assert_eq!(read.nodes.iter().map(|n| n.items).sum::<u64>(), all.end, "each once at level {level}");
        writeln!(told, "{level}: {:?}", read.nodes).expect("a string");
    }
    let n = r.chain_of(id(&notes()));
    told + &format!("{:?}", n.event_tree_levels(id(&notes())).expect("levels"))
}

/// The same runs in a project cut once they are closed.
fn twin(seeds: &[u64]) -> (Store, Vec<RunId>) {
    let store = kept(1 << 30);
    let runs = seeds.iter().map(|seed| written(&store, *seed)).collect();
    store.cut().expect("cut");
    (store, runs)
}

/// Write runs into `store`, some before a cut, compact one away, and the others' summaries are whole: at once, in the file at
/// `path` once closed, and with a run written after.
fn assert_kept(store: &Store, spill: bool, path: &Path) {
    let (twin, of_twin) = twin(&[1, 2, 3, 4]);
    let (a, b) = (written(store, 1), written(store, 2));
    store.cut().expect("cut");
    let c = written(store, 3);
    if spill {
        store.spill(path).expect("spill");
    }
    let c2 = written(store, 4);
    store.compact_runs(&[a]).expect("compacted");
    let want: Vec<String> = of_twin[1..].iter().map(|r| summaries(&twin, *r, 1)).collect();
    let is_whole = |store: &Store, when: &str| {
        for (run, want) in [b, c, c2].into_iter().zip(&want) {
            assert_eq!(&summaries(store, run, 1), want, "{when}");
        }
    };
    is_whole(store, "after the compact");
    // killed here, the file is a whole one
    let killed = path.with_file_name("killed.wwt");
    std::fs::copy(path, &killed).expect("copied");
    is_whole(&open(&killed), "opened after a kill");
    let later = written(store, 5);
    store.compact_runs(&[c]).expect("compacted again");
    summaries(store, later, 1);
    store.close().expect("close");
    let store = open(path);
    for (run, want) in [(b, &want[0]), (c2, &want[2])] {
        assert_eq!(&summaries(&store, run, 1), want, "opened again");
    }
    summaries(&store, later, 1);
}

#[test]
fn a_compact_of_a_file_keeps_the_last_summary_blocks() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    assert_kept(&open(&path), false, &path);
}

#[test]
fn a_compact_of_a_spilled_store_keeps_the_last_summary_blocks() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    assert_kept(&kept(1 << 30), true, &path);
}

/// Run `run` of `store` taken again with `options`, to be written on.
pub(crate) fn reopened(store: &Store, run: RunId, options: RunOptions) -> common::W<eventfull_store::StoreWriter> {
    let mut w = common::W::new(store.reopen(run, options).expect("reopened"));
    let number = |def| w.track_number(id(&def)).expect("a track of the run");
    let (series, events) = (w.series(number(volts())), w.events(number(notes())));
    let mut series = series.expect("the series taken again");
    series.continue_grid().expect("no time passed");
    w.series.insert(10, series);
    w.events.insert(2, events.expect("the events taken again"));
    w
}

/// A run reopened and written on has two trees in one piece, with a compact before, between and after: no sample is counted twice.
#[test]
fn a_reopened_run_is_summarised_once_over_compacts() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let gone = [1, 2, 3].map(|seed| written(&store, seed));
    let run = written(&store, 4);
    for (part, gone) in (1..).zip(gone) {
        store.compact_runs(&[gone]).expect("compacted");
        summaries(&store, run, part);
        let mut w = reopened(&store, run, RunOptions::deterministic());
        more(&mut w, 4, part as u64);
        w.close(CloseAs::Closed).expect("close");
    }
    store.close().expect("close");
    summaries(&open(&path), run, 4);
}

/// Every sample and event that the file holds of run `run` is in one node of each level.
pub(crate) fn assert_covered(store: &Store, run: RunId, when: &str) {
    let r = store.read_run(run).expect("read");
    let (v, n) = (r.chain_of(id(&volts())), r.chain_of(id(&notes())));
    let samples: u64 = v.chunks(id(&volts())).expect("chunks").iter().map(|c| c.count).sum();
    let events: u64 = n.chunks(id(&notes())).expect("chunks").iter().map(|c| c.count).sum();
    assert!(samples > 0 && events > 0, "{when}: {samples} samples, {events} events");
    for level in 0..4 {
        let read = v.series_summaries(id(&volts()), level, 0..samples).expect("summaries");
        assert_eq!((read.stopped, read.uncovered.as_slice()), (None, [].as_slice()), "{when}: level {level}");
        assert_eq!(read.nodes.iter().map(|n| n.items).sum::<u64>(), samples, "{when}: level {level}");
        let read = n.event_tree(id(&notes()), level, 0..events).expect("a tree");
        assert_eq!((read.stopped, read.uncovered.as_slice()), (None, [].as_slice()), "{when}: tree level {level}");
        assert_eq!(read.nodes.iter().map(|n| n.items).sum::<u64>(), events, "{when}: tree level {level}");
    }
}

/// The project at `path` as a kill of its writer now leaves it, in the file `name` beside it.
pub(crate) fn killed(store: &Store, path: &Path, name: &str) -> std::path::PathBuf {
    store.project().flush().expect("flush");
    let killed = path.with_file_name(name);
    std::fs::copy(path, &killed).expect("copied");
    killed
}

/// A copy of the project is whole, and its writer cuts once for two of them.
#[test]
fn a_transfer_keeps_the_last_summary_blocks() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let (twin, of_twin) = twin(&[1]);
    let run = written(&store, 1);
    let mut pieces = Vec::new();
    for name in ["to.wwt", "again.wwt"] {
        let to = root.path().join(name);
        store.transfer(&to).expect("copied");
        assert_eq!(summaries(&open(&to), run, 1), summaries(&twin, of_twin[0], 1), "{name}");
        pieces.push(common::piece_spans(&path).len());
    }
    assert_eq!(pieces, [2, 2], "one cut");
    let later = written(&store, 2);
    store.close().expect("close");
    let store = open(&path);
    for run in [run, later] {
        summaries(&store, run, 1);
        assert_covered(&store, run, "the project copied");
    }
}

/// A file whose writer is elsewhere, or was killed, is copied whole too and stays as it is.
#[test]
fn a_copy_of_a_referenced_project_keeps_the_last_summary_blocks() {
    let root = tempfile::tempdir().expect("scratch");
    let path = root.path().join("library.wwt");
    let library = Store::open(&path, own_id()).expect("open");
    let run = written(&library, 1);
    let killed = killed(&library, &path, "killed.wwt");
    let before = std::fs::read(&killed).expect("the file");
    let p = root.path().join("p.wwt");
    let store = Store::open(&p, own_id()).expect("open");
    let project = library.project().id();
    store.refer(project, "killed.wwt", true).expect("referenced");
    store.put_from(project, run, &[id(&notes())], None, Aborted::Refuse).expect("put");
    store.self_contain().expect("contained");
    assert!(std::fs::read(&killed).expect("the file") == before, "only read");
    let copy = ref_file(&files_dir(&p), project);
    let folder = copy.parent().expect("a folder");
    let names: Vec<_> = std::fs::read_dir(folder).expect("listed").map(|e| e.expect("an entry").file_name()).collect();
    assert_eq!(names, [copy.file_name().expect("a name")], "nothing is left beside the copy");
    let copy = Store::open_read(&copy, own_id(), Follow::OnRefresh).expect("a copy");
    summaries(&copy, run, 1);
    assert_covered(&copy, run, "the copy");
}

/// The next writer makes the summary trees of every run again, whichever writes first.
#[test]
fn a_kill_keeps_the_last_summary_blocks() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let (twin, of_twin) = twin(&[1, 2, 3]);
    let first = written(&store, 1);
    store.cut().expect("cut");
    let second = written(&store, 2);
    // two left unclosed: the first one taken again writes before the second is
    let mut unclosed = [begun(&store, 4), begun(&store, 5)];
    for (w, seed) in unclosed.iter_mut().zip([4, 5]) {
        more(w, seed, 0);
        w.seal_all().expect("sealed");
    }
    let left = unclosed.each_ref().map(|w| w.id());
    let once = killed(&store, &path, "once.wwt");
    let store = open(&once);
    let third = written(&store, 3);
    let twice = killed(&store, &once, "twice.wwt");
    drop(store);
    for (path, runs) in [(once, 2), (twice, 3)] {
        // a kill without a write between changes nothing, and neither does an open that writes nothing itself
        open(&path).close().expect("close");
        let store = open(&path);
        let later = written(&store, 6);
        store.close().expect("close");
        let store = open(&path);
        for (run, of_twin) in [first, second, third].into_iter().zip(&of_twin).take(runs) {
            assert_eq!(summaries(&store, run, 1), summaries(&twin, *of_twin, 1), "{path:?}");
            assert_covered(&store, run, "a closed run");
        }
        for run in left {
            assert_covered(&store, run, "a run left unclosed");
        }
        assert_covered(&store, later, "a run written after");
    }
}

/// The bytes a killed store left are read back into memory.
#[test]
fn a_killed_store_read_into_memory_keeps_the_last_summary_blocks() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let run = written(&store, 1);
    let bytes = std::fs::read(killed(&store, &path, "killed.wwt")).expect("the file");
    let store = Store::from_file_bytes(&bytes, StoreOptions::deterministic(), MemoryBound::keeping(1 << 30, 1 << 29)).expect("opened");
    store.cut().expect("cut");
    summaries(&store, run, 1);
    assert_covered(&store, run, "in memory");
}

/// The chunks of a backfill run overlap: its writer made no tree of them, and neither does the next one.
#[test]
fn a_kill_gives_a_backfill_run_no_tree() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let mut w = begun(&store, 1);
    more(&mut w, 1, 0);
    let from = i64::try_from(NOTES).expect("small") * 7;
    // each before the one before it, so all but the first are late
    for i in 0..from {
        w.push(2, Tick(-i), Tick(-i), 0, b"late").expect("push");
    }
    let run = w.id();
    let done = w.close(CloseAs::Closed).expect("close");
    let backfill = done.backfill.expect("late items").id;
    let nodes = |store: &Store| {
        let r = store.read_run(backfill).expect("read");
        let read = r.chain_of(id(&notes())).event_tree(id(&notes()), 0, 0..from.unsigned_abs()).expect("a tree");
        (read.nodes, read.blocks)
    };
    let killed = killed(&store, &path, "killed.wwt");
    store.cut().expect("cut");
    assert_eq!(nodes(&store), (vec![], 0), "its writer makes none");
    let store = open(&killed);
    written(&store, 2);
    store.close().expect("close");
    let store = open(&killed);
    assert_covered(&store, run, "its run");
    assert_eq!(nodes(&store), (vec![], 0), "as its writer left it");
}

/// `why` says that a file could not grow.
#[cfg(unix)]
pub(crate) fn assert_full(failed: &eventfull_store::StoreError, when: &str) {
    let why: Vec<String> = std::iter::successors(Some(failed as &dyn std::error::Error), |e| e.source())
        .map(ToString::to_string)
        .collect();
    assert!(why.iter().any(|w| w.contains("File too large")), "{when}: {why:?}");
}

/// Compact run `a` of `store` while its file at `path` may grow by `room` bytes: it fails, says why and removes nothing.
#[cfg(unix)]
fn compacted_without_room(store: &Store, path: &Path, a: RunId, room: u64) {
    store.project().flush().expect("flush");
    let before = store.project().state();
    let len = std::fs::metadata(path).expect("the file").len();
    let full = eventfull_testfork::FileSizeMax::set(len + room);
    let failed = store.compact_runs(&[a]);
    drop(full);
    assert_full(&failed.expect_err("no room"), &format!("{room} bytes of room"));
    assert_eq!(store.project().state(), before, "{room} bytes of room: nothing is removed");
}

/// A disk too full for the cut before the copy, or for the copy: the compact fails, says why and changes nothing, and the store
/// at `path`, spilled there where `spill`, goes on once there is room.
#[cfg(unix)]
fn assert_goes_on_after_a_full_disk(store: &Store, spill: bool, path: &Path) {
    let (twin, of_twin) = twin(&[1, 2, 3]);
    let whole = summaries(&twin, of_twin[1], 1);
    let a = written(store, 1);
    store.cut().expect("cut");
    if spill {
        store.spill(path).expect("spill");
    }
    let b = written(store, 2);
    store.project().flush().expect("flush");
    let mut held = store.read_run(b).expect("a reader");
    let read = |held: &eventfull_store::RunReader| {
        let samples = held.chain_of(id(&volts())).samples::<i32>(id(&volts()), None).expect("samples");
        assert_eq!(samples.stopped, None);
        let notes = held.chain_of(id(&notes())).items(id(&notes()), None).expect("items").items;
        (samples.runs.into_iter().flat_map(|r| r.values).collect::<Vec<_>>(), notes)
    };
    let of_held = read(&held);
    assert_eq!((of_held.0.len(), of_held.1.len() as u64), (SAMPLES, NOTES));
    // from no room at all to more than the cut takes
    for room in [0, 1, 500, 5_000] {
        compacted_without_room(store, path, a, room);
        // nothing kept: each read goes to the file
        store.cache().set_budget(0);
        assert!(read(&held) == of_held, "{room} bytes of room: a reader held over it");
        // it goes on in the same file, and what it writes is there after a kill
        store.put(b, &[id(&notes())], None, Aborted::Refuse).expect("it goes on");
        let killed = killed(store, path, &format!("{room}.wwt"));
        let after = open(&killed);
        assert_eq!(after.project().state().runs, store.project().state().runs, "{room} bytes of room");
        written(&after, 4);
        after.close().expect("close");
        let after = open(&killed);
        for (run, of_twin) in [a, b].into_iter().zip(&of_twin) {
            assert_eq!(summaries(&after, run, 1), summaries(&twin, *of_twin, 1), "{room} bytes of room");
        }
        store.refresh_held(&mut held);
        assert!(read(&held) == of_held, "{room} bytes of room: refreshed");
    }
    let c = written(store, 3);
    store.compact_runs(&[a]).expect("compacted");
    assert!(read(&held) == of_held, "over the compact with room");
    assert_eq!(summaries(store, b, 1), whole);
    if spill {
        let in_memory = store.memory_held().expect("in memory").expect("held");
        assert_eq!((in_memory.pieces, in_memory.full), (0, false), "all of it is in the file");
    }
    store.close().expect("close");
    assert_state_whole(path);
    let store = open(path);
    for (run, of_twin) in [b, c].into_iter().zip(&of_twin[1..]) {
        assert_eq!(summaries(&store, run, 1), summaries(&twin, *of_twin, 1), "with room again");
    }
}

#[cfg(unix)]
#[test]
fn a_compact_on_a_full_disk_leaves_the_store_as_it_was() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    assert_goes_on_after_a_full_disk(&open(&path), false, &path);
}

#[cfg(unix)]
#[test]
fn a_compact_on_a_full_disk_leaves_a_spilled_store_as_it_was() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = kept(1 << 30);
    assert_goes_on_after_a_full_disk(&store, true, &path);
}

/// A disk with room for the end of the piece a compact cuts, and none for the start of the next: a spilled store has no writer
/// until there is room, and says why. The next call then goes on in the same file, be it a put or the compact again.
#[cfg(unix)]
#[test]
fn a_spilled_store_without_room_for_a_writer_goes_on_once_there_is() {
    let laid = |path: &Path| {
        let store = kept(1 << 30);
        let a = written(&store, 1);
        store.spill(path).expect("spill");
        let b = written(&store, 2);
        store.project().flush().expect("flush");
        (store, a, b)
    };
    let root = tempfile::tempdir().expect("scratch");
    let of_twin = root.path().join("twin.wwt");
    let (twin, _, twin_b) = laid(&of_twin);
    twin.cut().expect("cut");
    let whole = summaries(&twin, twin_b, 1);
    twin.project().flush().expect("flush");
    let spans = common::piece_spans(&of_twin);
    let end = spans[spans.len() - 2].end as u64;
    for compacts_first in [false, true] {
        let path = root.path().join(format!("{compacts_first}.wwt"));
        let (store, a, b) = laid(&path);
        // the piece's end is there, and a part of the next one's head
        let full = eventfull_testfork::FileSizeMax::set(end + 100);
        assert_full(&store.compact_runs(&[a]).expect_err("no room"), "the compact");
        let before = store.project().state();
        assert_full(&store.set_current(b).expect_err("no room"), "a call while the disk is full");
        assert_full(&store.compact_runs(&[a]).expect_err("no room"), "a compact while the disk is full");
        assert_eq!(store.project().state(), before, "a call refused changes nothing");
        drop(full);
        if compacts_first {
            store.compact_runs(&[a]).expect("compacted");
        }
        store.set_current(b).expect("it goes on");
        let c = written(&store, 3);
        let killed = killed(&store, &path, "killed.wwt");
        assert_eq!(open(&killed).project().state().runs, store.project().state().runs);
        if !compacts_first {
            store.compact_runs(&[a]).expect("compacted");
        }
        store.close().expect("close");
        assert_state_whole(&path);
        let store = open(&path);
        assert_eq!(summaries(&store, b, 1), whole);
        summaries(&store, c, 1);
        drop(store);
        // closed without room, it stays closed
        let path = root.path().join(format!("{compacts_first}-closed.wwt"));
        let (store, a, b) = laid(&path);
        let full = eventfull_testfork::FileSizeMax::set(end + 100);
        store.compact_runs(&[a]).expect_err("no room");
        // the end of a project without a writer has nothing left to write
        drop(store.close());
        drop(full);
        let refused = store.set_current(b);
        let closed = eventfull_store::StoreError::Refused(eventfull_store::Refused::ProjectClosed);
        assert_eq!(format!("{:?}", refused.expect_err("closed")), format!("{closed:?}"));
        assert_eq!(samples_of(&open(&path), b), SAMPLES);
    }
}

/// The state of the project at `path` is the one its entries make.
#[cfg(unix)]
pub(crate) fn assert_state_whole(path: &Path) {
    let found = eventfull_store::check::check(path, &StoreOptions::deterministic()).expect("checked");
    assert_eq!(found.verdict(), eventfull_store::check::Verdict::Whole, "{found:?}");
}

/// A cut asked for on a full disk fails, and a store in one file goes on writing in it.
#[cfg(unix)]
#[test]
fn a_cut_on_a_full_disk_leaves_the_store_writing() {
    let (twin, of_twin) = twin(&[1, 2]);
    for spill in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        let path = project_path(root.path());
        let store = if spill { kept(1 << 30) } else { open(&path) };
        let mut runs = vec![written(&store, 1)];
        if spill {
            store.spill(&path).expect("spill");
        }
        runs.push(written(&store, 2));
        for room in [0, 1, 500, 5_000] {
            let when = format!("spilled {spill}, {room} bytes of room");
            store.set_current(runs[0]).expect("shown");
            let before = store.project().state();
            store.project().flush().expect("flush");
            let full = eventfull_testfork::FileSizeMax::set(std::fs::metadata(&path).expect("the file").len() + room);
            let failed = store.cut();
            drop(full);
            assert_full(&failed.expect_err("no room"), &when);
            assert_eq!(store.project().state(), before, "{when}");
            store.set_current(runs[1]).expect("it goes on");
            let killed = killed(&store, &path, &format!("{room}.wwt"));
            assert_state_whole(&killed);
            assert_eq!(open(&killed).project().state().runs, store.project().state().runs, "{when}");
        }
        store.cut().expect("cut");
        store.undo().expect("undo stays over the cuts");
        store.close().expect("close");
        assert_state_whole(&path);
        let store = open(&path);
        for (run, of_twin) in runs.into_iter().zip(&of_twin) {
            assert_eq!(summaries(&store, run, 1), summaries(&twin, *of_twin, 1), "spilled {spill}");
        }
    }
}

/// A copy needs no room beside the project: where the cut before it finds none, the copy is made of what the file holds, and the
/// project keeps its last summary blocks for the next cut.
#[cfg(unix)]
#[test]
fn a_copy_from_a_full_disk_is_made_without_the_cut() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let (run, left) = (written(&store, 1), written(&store, 2));
    store.project().flush().expect("flush");
    let to = root.path().join("to.wwt");
    let full = eventfull_testfork::FileSizeMax::set(std::fs::metadata(&path).expect("the file").len());
    // the limit holds for the copy too, which is smaller by the run it leaves out
    let copied = store.copy_runs(store.project().id(), &[run].into(), &to);
    drop(full);
    copied.expect("copied");
    assert_eq!(common::piece_spans(&path).len(), 1, "the cut found no room");
    assert_eq!(samples_of(&open(&to), run), SAMPLES, "every sample is in the copy");
    let later = written(&store, 3);
    store.close().expect("close");
    let store = open(&path);
    for run in [run, left, later] {
        summaries(&store, run, 1);
        assert_covered(&store, run, "the project copied");
    }
}

/// A copy beside a run being written has its last summary blocks, and the source is left as it is.
#[test]
fn a_copy_beside_an_open_run_keeps_the_last_summary_blocks() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let (twin, of_twin) = twin(&[1]);
    let run = written(&store, 1);
    let mut w = begun(&store, 2);
    more(&mut w, 2, 0);
    w.seal_all().expect("sealed");
    store.project().flush().expect("flush");
    let before = std::fs::read(&path).expect("the file");
    let to = root.path().join("to.wwt");
    store.copy_runs(store.project().id(), &[run].into(), &to).expect("copied");
    assert!(std::fs::read(&path).expect("the file") == before, "the source has no new piece");
    let copy = Store::open_read(&to, StoreOptions::deterministic(), Follow::OnRefresh).expect("a copy");
    assert_eq!(summaries(&copy, run, 1), summaries(&twin, of_twin[0], 1), "the copy");
    assert_covered(&copy, run, "the copy");
    assert_goes_on(w, &store, &path, run);
}

/// A copy beside a run being written on a full disk is made of what the file holds, and never stops that run.
#[cfg(unix)]
#[test]
fn a_copy_from_a_full_disk_leaves_an_open_run_writing() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let run = written(&store, 1);
    let mut w = begun(&store, 2);
    more(&mut w, 2, 0);
    w.seal_all().expect("sealed");
    store.project().flush().expect("flush");
    let to = root.path().join("to.wwt");
    let full = eventfull_testfork::FileSizeMax::set(std::fs::metadata(&path).expect("the file").len());
    let copied = store.copy_runs(store.project().id(), &[run].into(), &to);
    drop(full);
    copied.expect("copied");
    let copy = Store::open_read(&to, StoreOptions::deterministic(), Follow::OnRefresh).expect("a copy");
    assert_eq!(samples_of(&copy, run), SAMPLES, "every sample is in the copy");
    assert_goes_on(w, &store, &path, run);
}

/// The samples that the file holds of run `run`.
fn samples_of(store: &Store, run: RunId) -> usize {
    let r = store.read_run(run).expect("read");
    let chunks = r.chain_of(id(&volts())).chunks(id(&volts())).expect("chunks").iter().map(|c| c.count).sum::<u64>();
    usize::try_from(chunks).expect("in memory")
}

/// The run of `w`, of seed 2 with one part written, takes another and closes; it and `run` read whole at the next open.
fn assert_goes_on(mut w: common::W<eventfull_store::StoreWriter>, store: &Store, path: &Path, run: RunId) {
    let open_run = w.id();
    more(&mut w, 2, 1);
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("close");
    let store = open(path);
    for (run, parts) in [(run, 1), (open_run, 2)] {
        assert_eq!(samples_of(&store, run), SAMPLES * parts, "every sample");
        summaries(&store, run, parts);
        assert_covered(&store, run, "the source");
        let r = store.read_run(run).expect("read");
        let notes_read = r.chain_of(id(&notes())).items(id(&notes()), None).expect("items").items.len();
        assert_eq!(notes_read as u64, NOTES * parts as u64, "every note");
    }
}
