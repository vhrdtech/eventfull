//! A project file cut at a size far below what each piece carries of the project's state (CORE-296): the carry, which grows with
//! the runs and their tracks, must not bring the next cut by itself.

use crate::common::{self, HOST, W};
use eventfull_core::{EventsDef, InputReadOwned, RunId, TrackIdentityOwned, TrackReadOwned};
use eventfull_store::{Aborted, CloseAs, RunOptions, Store, StoreOptions};
use eventfull_time::{ClockSpan, Tick, TickSpan};

fn identity(label: &str) -> TrackIdentityOwned {
    let def = common::track(1, 1, label, "a", EventsDef::INSTANTS);
    let dimensions = def.dimensions.iter().map(|d| (d.name.clone(), d.value.clone()));
    TrackIdentityOwned::new(def.key.get(), dimensions).expect("unique names")
}
/// A closed run of four small items on each of `labels`.
fn run(store: &Store, seed: u64, labels: &[String], at: ClockSpan, inputs: Vec<InputReadOwned>) -> RunId {
    let mut record = common::run_record(seed);
    record.inputs = inputs;
    let mut w = W::new(store.begin_run(&record, RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    for (number, label) in (1..).zip(labels) {
        w.add_events_track(&common::track(number, 1, label, "a", EventsDef::INSTANTS)).expect("track");
        for i in 0..4 {
            let t = Tick(at.span.start().0 + i);
            w.push(number, t, t, 0, &[7; 16]).expect("push");
        }
    }
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    id
}

/// Put `run`'s tracks on the timeline.
fn put(store: &Store, id: RunId, labels: &[String], at: ClockSpan) {
    let tracks: Vec<_> = labels.iter().map(|l| identity(l).id()).collect();
    store.put(id, &tracks, Some(at), Aborted::Refuse).expect("put");
}
/// Each pass is a capture of [TRACKS] tracks and a run made from it.
const PASSES: u64 = 50;
const TRACKS: usize = 24;

/// Far below the carry, which takes over 1 MB after [PASSES].
const SMALL: u64 = 64 << 10;

/// The pieces' lengths of a project file of [PASSES] passes cut at `cut` bytes, 0 for one piece, and after a compact that
/// removes the newest run.
fn lengths(cut: u64) -> (Vec<u64>, Vec<u64>) {
    let root = tempfile::tempdir().expect("scratch");
    let path = common::project_path(root.path());
    let mut options = StoreOptions::deterministic();
    options.project.cut.bytes = exact_units::Bytes::new(cut);
    let store = Store::open(&path, options.clone()).expect("open");
    let labels: Vec<String> = (0..TRACKS).map(|t| format!("rx{t}")).collect();
    let mut last = None;
    for pass in 0..PASSES {
        let start = pass.cast_signed() * 1000;
        let at = ClockSpan {
            clock: HOST,
            span: TickSpan::new(Tick(start), Tick(start + 1000)).expect("a span"),
        };
        let capture = run(&store, 2 * pass + 1, &labels, at, vec![]);
        put(&store, capture, &labels, at);
        let read = TrackReadOwned { identity: identity("rx0"), range: None };
        let input = InputReadOwned { run: capture, tracks: vec![read], last_close: None };
        let made = ["det".to_owned()];
        let id = run(&store, 2 * pass + 2, &made, at, vec![input]);
        // the newest stays off the timeline, so that it can go
        if pass + 1 < PASSES {
            put(&store, id, &made, at);
        }
        last = Some(id);
    }
    let of_file = || common::pieces_of(&path).iter().map(|p| p.len() as u64).collect();
    // closed: an open piece has no final index yet
    store.close().expect("close");
    let written = of_file();
    let store = Store::open(&path, options).expect("open");
    store.delete_run(last.expect("a pass")).expect("hidden");
    store.end_undo().expect("ended");
    store.compact().expect("compact");
    store.close().expect("close");
    (written, of_file())
}

/// A cut size below the carry takes at most twice the bytes of one piece, and no more pieces than the data has budgets, as
/// written and as a compact copies it. When the copies of the carry counted as data, it took 306 pieces and 44 times the bytes.
#[test]
fn a_cut_below_the_carry_takes_at_most_twice_the_bytes_of_one_piece() {
    let (one, one_compacted) = lengths(0);
    let (small, small_compacted) = lengths(SMALL);
    for (what, one, small) in [("written", one, small), ("compacted", one_compacted, small_compacted)] {
        assert_eq!(one.len(), 1, "{what}: no cut");
        let (one, bytes) = (one[0], small.iter().sum::<u64>());
        assert!(small.len() > 2, "{what}: the case: cuts, {} pieces", small.len());
        assert!(small.len() as u64 <= 1 + one / SMALL, "{what}: {} pieces for {one} bytes", small.len());
        assert!(bytes <= 2 * one, "{what}: {bytes} bytes in {} pieces, {one} in one", small.len());
    }
}
