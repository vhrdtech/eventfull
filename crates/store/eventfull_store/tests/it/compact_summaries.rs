//! Summaries over a compact (CORE-265): the last summary blocks of the runs closed since the last cut, which their writer holds
//! until a cut or the close, are in the compact's copy. Each project reads as its twin does that is cut, and never compacted.

use std::fmt::Write as _;
use std::path::Path;

use eventfull_core::RunId;
use eventfull_store::{CloseAs, RunOptions, SeriesChain, Store, default_codec};
use eventfull_time::Tick;
use ww_tape::{Element, ElementDesc};

use crate::common::{self, HOST, project_path};
use crate::common_paths::open;
use crate::prune::{id, notes, volts};
use crate::series::wave_i32;
use crate::spill::kept;

/// Past the last full summary block of each level.
const SAMPLES: usize = 100_000;
const NOTES: u64 = 5_000;

/// A run of seed `seed` with a series and an events track in the project file, not closed yet.
fn begun(store: &Store, seed: u64) -> common::W<eventfull_store::StoreWriter> {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("begin"));
    w.chain = SeriesChain::Shared;
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_series_track(&volts(), Tick(0), default_codec(ElementDesc::of(Element::I32))).expect("series");
    w.add_events_track(&notes()).expect("notes");
    w
}

fn written(store: &Store, seed: u64) -> RunId {
    let mut w = begun(store, seed);
    more(&mut w, seed, 0);
    let run = w.id();
    w.close(CloseAs::Closed).expect("close");
    run
}

/// Write the samples and notes of part `part` of a run.
fn more(w: &mut common::W<eventfull_store::StoreWriter>, seed: u64, part: u64) {
    w.push_samples(10, &wave_i32(SAMPLES, i32::try_from(seed + part).expect("small"))).expect("samples");
    for i in part * NOTES..(part + 1) * NOTES {
        let at = Tick(i.cast_signed() * 7);
        w.push(2, at, at, 0, b"note").expect("push");
    }
}

/// The summaries of run `run` in the file, its `parts` parts written: nodes of the series at each level, which cover every
/// sample once, and the levels of the events' tree with the items each covers.
fn summaries(store: &Store, run: RunId, parts: usize) -> String {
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
        let mut w = common::W::new(store.reopen(run, RunOptions::deterministic()).expect("reopened"));
        let number = |def| w.track_number(id(&def)).expect("a track of the run");
        let (series, events) = (w.series(number(volts())), w.events(number(notes())));
        let mut series = series.expect("the series taken again");
        series.continue_grid().expect("no time passed");
        w.series.insert(10, series);
        w.events.insert(2, events.expect("the events taken again"));
        more(&mut w, 4, part as u64);
        w.close(CloseAs::Closed).expect("close");
    }
    store.close().expect("close");
    summaries(&open(&path), run, 4);
}

/// A copy of the file made beside its writer lacks what only the writer holds.
#[test]
#[ignore = "CORE-269: a transfer's copy lacks the last summary blocks"]
fn a_transfer_keeps_the_last_summary_blocks() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let run = written(&store, 1);
    let to = root.path().join("to.wwt");
    store.transfer(&to).expect("copied");
    summaries(&open(&to), run, 1);
}

/// The next writer makes the summary trees of the runs left unclosed again, not those of closed ones.
#[test]
#[ignore = "CORE-269: a kill before the next cut loses the last summary blocks of closed runs"]
fn a_kill_keeps_the_last_summary_blocks() {
    let root = tempfile::tempdir().expect("scratch");
    let path = project_path(root.path());
    let store = open(&path);
    let run = written(&store, 1);
    store.project().flush().expect("flush");
    let killed = root.path().join("killed.wwt");
    std::fs::copy(&path, &killed).expect("copied");
    let store = open(&killed);
    written(&store, 2);
    store.close().expect("close");
    summaries(&open(&killed), run, 1);
}
