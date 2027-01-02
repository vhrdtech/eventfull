//! A close that the disk refuses (CORE-277): nothing of a window in memory is lost by it, what a kept stretch names goes to the disk
//! first, the same close finishes once there is room, and only a close that says so gives data up.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use eventfull_core::{NotOnDisk, RunId, TrackId};
use eventfull_store::{
    CloseAs, CloseWaits, EventsChain, FileOp, HoleWhy, InputOptions, KeepHoleWhy, LineageOptions, Loses, OpLog, RunClosed, RunOptions,
    Store, StoreError, StoreWriter,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::Bytes;

use crate::common::{self, W};
use crate::keep_lost::{open, pieces};
use crate::keep_moves::{gone, keep, now};
use crate::keep_window::{MIB, begin, begin_with, push, read, rx_id, set, window, window_on_disk};

/// Items a run has, a KiB each: several pieces, all in the window.
const ITEMS: u64 = 9000;

/// A project whose files are noted, its disk without room for what moves from memory.
struct Full {
    root: tempfile::TempDir,
    log: OpLog,
    store: Store,
}

impl Full {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("scratch");
        let log = OpLog::of(root.path());
        let store = open(root.path());
        log.give_room(Some(0));
        Self { root, log, store }
    }

    /// A run with [ITEMS] in memory, its handles given back.
    fn run(&self) -> W<StoreWriter> {
        self.run_with(RunOptions::deterministic())
    }

    fn run_with(&self, mut options: RunOptions) -> W<StoreWriter> {
        options.cut.bytes = Bytes::new(MIB);
        let mut w = begin_with(&self.store, EventsChain::Pieces, options);
        set(&self.store, w.id(), rx_id(), Some(window(None, Some(64 * MIB))));
        push(&mut w, 0, ITEMS);
        w
    }

    /// The store let go of with no close, and what the next open finds: the items in memory that are lost.
    fn opened_anew(self) -> (tempfile::TempDir, BTreeSet<u64>) {
        let Self { root, log, store } = self;
        drop((store, log));
        let lost = all_or_named(&open(root.path()));
        (root, lost)
    }
}

/// The items lost with the memory; every other one is there once, and none went by the rule.
fn all_or_named(store: &Store) -> BTreeSet<u64> {
    let (by_rule, lost) = gone(store, ITEMS);
    assert!(by_rule.is_empty());
    lost
}

fn waits(closed: Result<impl std::fmt::Debug, StoreError>) -> CloseWaits {
    match closed {
        Err(StoreError::CloseWaits(waits)) => *waits,
        other => panic!("the disk refused: {other:?}"),
    }
}

/// Close the run of `w` with every handle given back; the writer stays.
fn close(w: &mut W<StoreWriter>) -> Result<RunClosed, StoreError> {
    w.events.clear();
    w.w.close(CloseAs::Closed)
}

/// How often each file that came from memory was finished.
fn moved(log: &OpLog) -> BTreeMap<PathBuf, usize> {
    let mut times = BTreeMap::new();
    for (_, op) in (0..log.len()).filter_map(|at| log.op(at)) {
        if let FileOp::Rename(to) = op {
            *times.entry(to).or_default() += 1;
        }
    }
    times
}

fn reasons(store: &Store, run: RunId) -> BTreeSet<String> {
    store.dropped_by_rules(run, rx_id()).iter().map(|h| format!("{:?}", h.why)).collect()
}

fn why(why: NotOnDisk) -> BTreeSet<String> {
    BTreeSet::from([format!("{:?}", KeepHoleWhy::NotOnDisk(why))])
}

/// The run of `w`, whose close left `waits`, is not closed and reads whole, and an app can show what is left.
fn shows_what_waits(store: &Store, w: &W<StoreWriter>, waits: &CloseWaits) {
    let (run, left) = (w.id(), &waits.tracks[0]);
    assert!(all_or_named(store).is_empty());
    assert_eq!(store.dropped_by_rules(run, rx_id()), []);
    assert_eq!(store.run_state(run).expect("the run").closes, 0);
    assert_eq!((w.w.close_waits().as_ref(), store.close_waits().as_ref()), (Some(waits), Some(waits)));
    let shown = now(store, run);
    assert_eq!(shown.in_memory, left.bytes);
    assert_eq!(shown.unwritten.map(|u| u.why), Some(left.why.clone()));
}

/// The run of `w` is closed, and nothing waits.
fn is_closed(store: &Store, w: &mut W<StoreWriter>) {
    let run = w.id();
    assert_eq!((w.w.close_waits(), store.close_waits()), (None, None));
    assert_eq!(store.run_state(run).expect("the run").closes, 1);
    assert_eq!((now(store, run).in_memory, now(store, run).unwritten), (Bytes::new(0), None));
    assert!(matches!(close(w), Err(StoreError::Refused(_))), "closed for good");
}

/// A close on a full disk fails and loses nothing, each further one writes what there is room for, and the last one ends the run.
#[test]
fn a_close_on_a_full_disk_goes_on_once_there_is_room() {
    let full = Full::new();
    let (store, log) = (&full.store, &full.log);
    let mut w = full.run();
    let run = w.id();
    assert_eq!((w.w.close_waits(), store.close_waits()), (None, None));
    log.give_room(Some(3 * MIB + MIB / 2));
    let first = waits(close(&mut w));
    assert_eq!(first.runs, [run]);
    let [left] = &first.tracks[..] else {
        panic!("one track: {first:?}")
    };
    assert_eq!((left.run, left.track, left.kept), (run, rx_id(), Bytes::new(0)));
    assert!(left.why.contains("no room on the disk"), "{left:?}");
    assert!(left.bytes.get() > 4 * MIB, "{left:?}");

    shows_what_waits(store, &w, &first);

    // no more room: the same again, and nothing done twice
    assert_eq!(waits(close(&mut w)), first);
    log.give_room(Some(2 * MIB + MIB / 2));
    let second = waits(close(&mut w));
    assert!(second.bytes() < first.bytes() && second.bytes().get() > 0, "{second:?}");
    assert!(all_or_named(store).is_empty());

    log.give_room(None);
    let closed = close(&mut w).expect("closed");
    assert_eq!(closed.lost, []);
    is_closed(store, &mut w);
    let times = moved(log);
    // the first was a file from the start: no rule was set yet
    assert_eq!(times.len() + 1, pieces(full.root.path(), run).len(), "{times:?}");
    assert!(times.values().all(|n| *n == 1), "each piece written once: {times:?}");
    assert!(all_or_named(store).is_empty());
    drop(w);
    assert!(full.opened_anew().1.is_empty());
}

/// With room for what is kept alone it goes to the disk, though it came after other pieces; the rest waits in memory.
#[test]
fn what_is_kept_goes_first() {
    let full = Full::new();
    let (store, log) = (&full.store, &full.log);
    let mut w = full.run();
    keep(store, w.id(), 5000, 5100);
    let left = waits(close(&mut w));
    let kept = left.tracks[0].kept;
    assert!(kept.get() > MIB / 2 && kept.get() < 3 * MIB, "{left:?}");
    log.give_room(Some(kept.get()));
    let left = waits(close(&mut w));
    assert_eq!(left.tracks[0].kept, Bytes::new(0), "{left:?}");
    assert!(left.bytes().get() > 5 * MIB, "{left:?}");
    let there = pieces(full.root.path(), w.id());
    assert!(
        there.iter().any(|seq| *seq > 2) && !there.contains(&2),
        "behind pieces that are not there: {there:?}"
    );
    assert!(all_or_named(store).is_empty(), "the run reads on");

    // a stop now takes the rest, and the next open says so
    drop(w);
    let (_, lost) = full.opened_anew();
    assert!((5000..5100).all(|n| !lost.contains(&n)), "what is kept is there");
    assert!(lost.contains(&2500) && lost.contains(&(ITEMS - 1)), "{}", lost.len());
}

/// A store closes what is kept of every run before anything else, stays open while it waits, and closes once there is room.
#[test]
fn a_store_that_waits_stays_open() {
    let full = Full::new();
    let (store, log) = (&full.store, &full.log);
    let (mut plain, mut kept) = (full.run(), full.run_with(RunOptions { nonce: 1, ..RunOptions::deterministic() }));
    keep(store, kept.id(), 5000, 5100);
    plain.events.clear();
    kept.events.clear();
    let of = |waits: &CloseWaits, run: RunId| waits.tracks.iter().find(|t| t.run == run).cloned().expect("its track");
    let left = waits(store.close());
    assert_eq!(left.runs, [plain.id(), kept.id()]);
    let first = of(&left, kept.id()).kept;
    assert!(first.get() > 0);
    log.give_room(Some(first.get()));
    let left = waits(store.close());
    assert_eq!(of(&left, kept.id()).kept, Bytes::new(0), "{left:?}");
    assert_eq!(pieces(full.root.path(), plain.id()).len(), 1, "no room was spent on the run without");

    // one is finished by its own writer, one by the store, and another run goes on meanwhile
    let other = store.begin_run(&common::run_record(9), RunOptions::deterministic()).expect("a run begins");
    log.give_room(None);
    close(&mut plain).expect("closed");
    assert_eq!(store.close_waits().map(|w| w.runs), Some(vec![kept.id()]));
    store.close().expect("closed");
    assert_eq!(store.close_waits(), None);
    let runs = [plain.id(), kept.id()];
    drop((plain, kept, other));
    let Full { root, log, store } = full;
    drop((store, log));
    let store = open(root.path());
    for run in runs {
        assert_eq!(store.run_state(run).map(|s| (s.closes, s.recovered)), Some((1, false)));
        assert_eq!(store.dropped_by_rules(run, rx_id()), []);
    }
}

/// Only a close that says so loses what the disk refuses: a hole that names why, with its overview.
#[test]
fn giving_up_names_what_is_lost() {
    for by_store in [false, true] {
        let full = Full::new();
        let store = &full.store;
        let mut w = full.run();
        let run = w.id();
        full.log.give_room(Some(4 * MIB + MIB / 2));
        let left = waits(close(&mut w));
        if by_store {
            store.close_losing_unwritten().expect("closed");
        } else {
            let closed = w.w.close_losing_unwritten(CloseAs::Closed).expect("closed");
            assert_eq!(closed.lost, left.tracks, "what was left went");
            assert_eq!(store.close_waits(), None);
            assert_eq!(now(store, run).in_memory, Bytes::new(0));
        }
        drop(w);
        let lost = all_or_named(store);
        assert!(*lost.first().expect("some") > 2000 && lost.contains(&(ITEMS - 1)));
        assert_eq!(reasons(store, run), why(NotOnDisk::DiskRefused));
        let counted = |store: &Store| -> u64 {
            let all = TickSpan::new(Tick(0), Tick(i64::MAX)).expect("a span");
            store.overview((run, rx_id()), all, std::num::NonZeroU32::MIN).spans().iter().map(|s| s.count).sum()
        };
        assert_eq!(counted(store), lost.len() as u64, "what did not fit leaves its overview");
        let has = |first, end| store.has_overview((run, rx_id()), (first, end));
        assert!(has(ITEMS - 1, ITEMS) && has(0, ITEMS), "of what went");
        assert!(!has(0, 1) && !has(ITEMS, ITEMS + 1), "and of nothing else");
        assert!(!store.has_overview((run, TrackId(1)), (0, ITEMS)), "nor of another track");
        let Full { root, log, store } = full;
        drop((store, log));
        let store = open(root.path());
        assert_eq!(all_or_named(&store), lost, "opened anew, the same");
        assert_eq!(counted(&store), lost.len() as u64, "opened anew, its overview too");
        store.close().expect("closed");
    }
}

/// A process killed between two tries, or a PC without power, keeps what was written, and the next open names the rest.
#[test]
fn a_kill_between_two_tries_names_the_rest() {
    let full = Full::new();
    let mut w = full.run();
    let run = w.id();
    full.log.give_room(Some(3 * MIB + MIB / 2));
    waits(close(&mut w));
    let there = pieces(full.root.path(), run);
    for loses in [Loses::Nothing, Loses::Unsynced] {
        let stopped = tempfile::tempdir().expect("scratch");
        full.log.stop_after(full.log.len(), loses, stopped.path()).expect("the files");
        assert_eq!(pieces(stopped.path(), run), there, "{loses:?}");
        let store = open(stopped.path());
        let lost = all_or_named(&store);
        assert!(*lost.first().expect("some") > 2000 && lost.contains(&(ITEMS - 1)), "{loses:?}");
        assert_eq!(reasons(&store, run), why(NotOnDisk::WriterStopped), "{loses:?}");
        assert!(store.run_state(run).expect("the run").recovered, "{loses:?}");
    }
}

/// A writer and a store let go of while a close waits try what is kept once more, and end though the disk takes nothing.
#[test]
fn a_drop_tries_what_is_kept_once_more() {
    for has_room in [true, false] {
        let full = Full::new();
        let mut w = full.run();
        let run = w.id();
        keep(&full.store, run, 5000, 5100);
        waits(close(&mut w));
        drop(w);
        if has_room {
            full.log.give_room(None);
        }
        let (root, lost) = full.opened_anew();
        assert!(lost.contains(&2500) && lost.contains(&(ITEMS - 1)), "the rest is named");
        assert_eq!((5000..5100).all(|n| !lost.contains(&n)), has_room);
        assert_eq!(reasons(&open(root.path()), run), why(NotOnDisk::WriterStopped));
    }
}

/// A source whose file is away, as the run that read it is to count late items in it.
struct LostInput {
    _root: tempfile::TempDir,
    path: PathBuf,
    _source: W,
}

impl LostInput {
    /// Read by the run of `w` past its final items, then moved away.
    fn of(w: &mut W<StoreWriter>) -> Self {
        let root = tempfile::tempdir().expect("scratch");
        let mut source = crate::live::writer(root.path(), 1, crate::live::options(4, 4));
        let past = InputOptions { past_stable: true };
        let cache = crate::live::cache();
        let mut input = w.w.open_input(&source.input_source(), crate::live::track_id(), past, &cache).expect("open");
        let mut push = |ticks: &[i64]| ticks.iter().for_each(|t| source.push(1, Tick(*t), Tick(*t), 0, b"x").expect("push"));
        push(&[10, 20, 30]);
        assert_eq!(input.read(100).expect("read").len(), 3);
        w.w.checkpoint().expect("a checkpoint of items that are not final");
        push(&[40]);
        assert_eq!(input.read(100).expect("read").len(), 1);
        // the chunk they are in is sealed now, and a close counts in it what came late
        push(&[50, 60, 70, 80, 90]);
        source.w.project.flush().expect("flushed");
        let path = common::project_path(root.path());
        std::fs::rename(&path, path.with_extension("away")).expect("moved away");
        Self { _root: root, path, _source: source }
    }

    fn is_back(&self) {
        std::fs::rename(self.path.with_extension("away"), &self.path).expect("the input is back");
    }
}

/// A store with a run whose close can't begin, as an input it read does not read any more: it stays open with the window in memory,
/// and closes once the input is back. Giving up writes the window all the same.
#[test]
fn a_run_that_cannot_begin_its_close_keeps_its_window() {
    for gives_up in [false, true] {
        let full = Full::new();
        full.log.give_room(None);
        let lineage = Some(LineageOptions::deterministic());
        let mut w = full.run_with(RunOptions { lineage, ..RunOptions::deterministic() });
        let input = LostInput::of(&mut w);
        w.events.get_mut(&1).expect("the handle").seal().expect("sealed");
        w.events.clear();
        let run = w.id();
        let refused = full.store.close().expect_err("the input does not read");
        assert!(!matches!(refused, StoreError::CloseWaits(_)), "{refused:?}");
        assert_eq!(full.store.close_waits(), None);
        assert!(all_or_named(&full.store).is_empty());
        assert!(now(&full.store, run).in_memory.get() > 4 * MIB, "the window is in memory still");
        if gives_up {
            full.store.close_losing_unwritten().expect_err("the run is not closed");
        } else {
            input.is_back();
            full.store.close().expect("closed");
            assert_eq!(full.store.run_state(run).expect("the run").closes, 1);
        }
        drop(w);
        assert!(full.opened_anew().1.is_empty());
    }
}

/// Late items wait with their run, and both are closed together.
#[test]
fn late_items_wait_with_their_run() {
    const LATE: u64 = 3000;
    let full = Full::new();
    let (store, log) = (&full.store, &full.log);
    let mut w = full.run();
    let mut payload = [9u8; 1024];
    for n in 0..LATE {
        payload[..8].copy_from_slice(&n.to_le_bytes());
        w.push(1, Tick(10 * n.cast_signed()), Tick(10 * n.cast_signed() + 5), 0, &payload)
            .expect("a late item");
    }
    let left = waits(close(&mut w));
    assert_eq!(left.runs.len(), 2, "{left:?}");
    assert_eq!(left.tracks.len(), 2, "{left:?}");
    let all = |store: &Store| {
        let (items, holes) = read(store);
        assert_eq!((items.len() as u64, holes), (ITEMS + LATE, Vec::<HoleWhy>::new()));
        assert_eq!(items.iter().filter(|n| **n == 7).count(), 2);
    };
    all(store);
    log.give_room(None);
    let closed = close(&mut w).expect("closed");
    assert_eq!(closed.backfill.map(|b| b.id), left.runs.get(1).copied());
    all(store);
    for run in &left.runs {
        assert_eq!(store.run_state(*run).expect("the run").closes, 1);
    }
    drop(w);
    let Full { root, log, store } = full;
    drop((store, log));
    all(&open(root.path()));
}

/// Where the disk holds the window nothing moves from memory, and a close has nothing to wait for.
#[test]
fn a_window_on_the_disk_has_nothing_to_wait_for() {
    let full = Full::new();
    let mut w = begin(&full.store);
    set(&full.store, w.id(), rx_id(), Some(window_on_disk(None, Some(64 * MIB))));
    push(&mut w, 0, ITEMS);
    close(&mut w).expect("closed");
    assert_eq!(moved(&full.log), BTreeMap::new());
    drop(w);
    assert!(full.opened_anew().1.is_empty());
}

/// A close that aborts the run while the handle of a track is out writes what the handle sealed: its last piece has no end.
#[test]
fn an_abort_with_a_handle_out_loses_no_sealed_item() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(64 * MIB))));
    push(&mut w, 0, 3000);
    w.events.get_mut(&1).expect("the handle").seal().expect("sealed");
    w.w.close(CloseAs::Aborted { why: "a test" }).expect("aborted");
    let (by_rule, lost) = gone(&store, 3000);
    assert!(by_rule.is_empty() && lost.is_empty(), "{lost:?}");
    drop(w);
    drop(store);
    let (by_rule, lost) = gone(&open(root.path()), 3000);
    assert!(by_rule.is_empty() && lost.is_empty(), "opened anew: {lost:?}");
}

/// The same where the disk refuses: the piece without an end waits with the others.
#[test]
fn an_abort_with_a_handle_out_waits_too() {
    let full = Full::new();
    let mut w = full.run();
    w.events.get_mut(&1).expect("the handle").seal().expect("sealed");
    waits(w.w.close(CloseAs::Aborted { why: "a test" }));
    full.log.give_room(None);
    w.w.close(CloseAs::Closed).expect("closed as the first close said");
    let run = w.id();
    assert!(full.store.run_state(run).expect("the run").aborted);
    assert!(all_or_named(&full.store).is_empty());
    drop(w);
    assert!(full.opened_anew().1.is_empty());
}
