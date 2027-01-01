//! What a judge wrote into a run that was left without a close may be lost (CORE-277): no mark of it counts from then on, so the
//! data it read stays for the next judge of its name.

use std::path::Path;
use std::sync::Arc;

use eventfull_core::{KeepRule, OnHungJudge, RunId, TrackId};
use eventfull_store::{CloseAs, EventsChain, EventsOptions, Judge, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::Tick;
use exact_units::Bytes;

use crate::common::{self, W};
use crate::keep_window::{MIB, begin, push, read, rx_id, set, window};

/// The judge's mark in every test: all before this item.
const PASSED: u64 = 4000;
/// Enough items behind it that the window lets go of some before it.
const ITEMS: u64 = 7000;

fn open(root: &Path) -> Arc<Store> {
    Arc::new(Store::open(&common::project_path(root), StoreOptions::deterministic()).expect("the project"))
}

fn rule() -> KeepRule {
    KeepRule {
        wait_max: Bytes::new(64 * MIB),
        hung: OnHungJudge::DropAndTell,
        ..window(None, Some(2 * MIB))
    }
}

fn tick(n: u64) -> Tick {
    Tick(i64::try_from(10 * n).expect("small"))
}

/// An output run of a judge, its run record of `seed`, with one track and some items that no file has yet.
fn output(store: &Store, seed: u64) -> (W<StoreWriter>, (RunId, TrackId)) {
    let found = common::track(2, 1, "found", "a", found_kind());
    let mut w = W::new(store.begin_run(&common::run_record(seed), RunOptions::deterministic()).expect("an output"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let options = EventsOptions { window: None, chain: EventsChain::Pieces };
    let h = w.add_events_track_with(&found, options).expect("track");
    w.events.insert(2, h);
    find(&mut w, 0);
    let at = (w.id(), eventfull_store::describe::track_def_id(&found));
    (w, at)
}

fn found_kind() -> eventfull_core::EventsDef {
    eventfull_core::EventsDef { ends: eventfull_core::Ends::Spans, flags: false }
}

/// The judge writes ten items from item `from` on.
fn find(w: &mut W<StoreWriter>, from: u64) {
    for n in from..from + 10 {
        w.push(2, tick(n), tick(n + 1), 0, &[1]).expect("push");
    }
}

/// Every item written is there still, now and after the project is opened anew, and the judge is written down without a mark.
fn all_stays(store: Arc<Store>, mut w: W<StoreWriter>, judge: Option<Judge>, root: &Path) {
    let run = w.id();
    push(&mut w, ITEMS, ITEMS + 1000);
    let all: Vec<u64> = (0..ITEMS + 1000).collect();
    assert_eq!(read(&store).0, all, "nothing it read goes");
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    drop((judge, store));
    let store = open(root);
    assert_eq!(read(&store).0, all, "opened anew");
    let state = store.run_state(run).expect("the run");
    let judges = state.keep.judges.get(&rx_id()).expect("its judge");
    assert!(judges.len() == 1 && judges[0].mark.is_none(), "{judges:?}");
}

/// An input with a rule, its items written.
fn input(store: &Store) -> W<StoreWriter> {
    let mut w = begin(store);
    set(store, w.id(), rx_id(), Some(rule()));
    push(&mut w, 0, 10);
    w
}

#[test]
fn a_mark_after_its_output_was_left_does_not_count() {
    for finishes in [false, true] {
        let root = tempfile::tempdir().expect("scratch");
        let store = open(root.path());
        let mut w = input(&store);
        let (out, at) = output(&store, 8);
        let mut judge = store.add_judge((w.id(), rx_id()), "errors").expect("a judge");
        judge.makes(at).expect("its output");
        push(&mut w, 10, ITEMS);
        drop(out);
        let judge = if finishes {
            judge.finished();
            None
        } else {
            judge.passed(tick(PASSED)).expect("a mark");
            Some(judge)
        };
        all_stays(store, w, judge, root.path());
    }
}

/// A mark that waits for an output as it is left never counts, neither as the judge finishes.
#[test]
fn a_mark_that_waits_as_its_output_is_left_does_not_count() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = input(&store);
    let (out, at) = output(&store, 8);
    let mut judge = store.add_judge((w.id(), rx_id()), "errors").expect("a judge");
    judge.makes(at).expect("its output");
    push(&mut w, 10, ITEMS);
    judge.passed(tick(PASSED)).expect("a mark");
    drop(out);
    judge.finished();
    all_stays(store, w, None, root.path());
}

/// Neither a second output that is whole nor a start anew makes up for the first, which was left.
#[test]
fn no_later_output_makes_up_for_one_left() {
    for (begins_anew, was_passed) in [(false, true), (true, true), (true, false)] {
        let root = tempfile::tempdir().expect("scratch");
        let store = open(root.path());
        let mut w = input(&store);
        let (out, at) = output(&store, 8);
        let mut judge = store.around_judge((w.id(), rx_id()), "errors").expect("a judge");
        judge.makes(at).expect("its output");
        push(&mut w, 10, ITEMS);
        if was_passed {
            judge.passed(tick(PASSED - 1)).expect("a mark");
        }
        drop(out);
        if begins_anew {
            judge.resume();
        }
        let (mut out, at) = output(&store, 9);
        judge.makes(at).expect("its output");
        find(&mut out, 100);
        judge.passed(tick(PASSED)).expect("a mark");
        out.close(CloseAs::Closed).expect("closed");
        judge.passed(tick(PASSED + 1)).expect("a mark");
        drop(judge);
        all_stays(store, w, None, root.path());
    }
}

/// The next judge of the name begins where the last mark counted, and once it is through the data goes.
#[test]
fn the_next_of_its_name_makes_it_again() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = input(&store);
    let (out, at) = output(&store, 8);
    let mut judge = store.add_judge((w.id(), rx_id()), "errors").expect("a judge");
    judge.makes(at).expect("its output");
    push(&mut w, 10, ITEMS);
    drop(out);
    judge.passed(tick(PASSED)).expect("a mark");
    drop(judge);
    let (out, at) = output(&store, 9);
    let mut judge = store.add_judge((w.id(), rx_id()), "errors").expect("its place");
    assert_eq!(judge.mark(), None, "from the start");
    judge.makes(at).expect("its output");
    judge.passed(tick(PASSED)).expect("a mark");
    out.close(CloseAs::Closed).expect("closed");
    push(&mut w, ITEMS, ITEMS + 1000);
    assert!(read(&store).0.len() < 6000, "what it passed goes");
}

/// A close writes everything, an aborted one too: the marks that waited for the run count, and so do later ones.
#[test]
fn a_closed_output_counts() {
    for how in [CloseAs::Closed, CloseAs::Aborted { why: "no device" }] {
        let root = tempfile::tempdir().expect("scratch");
        let store = open(root.path());
        let mut w = input(&store);
        let (out, at) = output(&store, 8);
        let mut judge = store.add_judge((w.id(), rx_id()), "errors").expect("a judge");
        judge.makes(at).expect("its output");
        push(&mut w, 10, ITEMS);
        judge.passed(tick(PASSED - 1000)).expect("a mark");
        assert_eq!(read(&store).0.len() as u64, ITEMS, "its items are in no file yet");
        out.close(how).expect("closed");
        push(&mut w, ITEMS, ITEMS + 1000);
        let first = read(&store).0.len();
        assert!(first < 6000, "{first}");
        judge.passed(tick(PASSED)).expect("a mark");
        push(&mut w, ITEMS + 1000, ITEMS + 1500);
        let items = read(&store).0;
        assert!(items[0] > PASSED - 1000, "{}", items[0]);
    }
}
