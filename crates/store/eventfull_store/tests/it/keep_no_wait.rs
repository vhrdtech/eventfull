//! The thread that writes a track with a keep rule never waits for the disk (CORE-277): others sync, make and delete its files and
//! say its numbers ahead, it goes on while the disk stands still up to a bound that is told, and their errors reach it.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

use eventfull_core::{KeepRule, RunId};
use eventfull_store::{CloseAs, EventsChain, FileOp, HoleWhy, Loses, OpLog, ProjectOptions, RunOptions, Store, StoreOptions, StoreWriter};
use eventfull_time::Tick;
use exact_units::Bytes;

use crate::common::{self, W};
use crate::keep_moves::gone;
use crate::keep_window::{MIB, begin_with, push, rx_id, set, window, window_on_disk};

/// A project whose writers do not wait for the threads beside them, as one in use: its bytes are not the same each time.
fn open(root: &Path) -> Store {
    let project = ProjectOptions { deterministic: false, ..ProjectOptions::deterministic() };
    Store::open(&common::project_path(root), StoreOptions::new(project)).expect("open")
}

/// A run with pieces of a MiB under `rule`, `items` written.
fn recording(store: &Store, rule: KeepRule, items: u64) -> W<StoreWriter> {
    let mut options = RunOptions::deterministic();
    options.cut.bytes = Bytes::new(MIB);
    let mut w = begin_with(store, EventsChain::Pieces, options);
    set(store, w.id(), rx_id(), Some(rule));
    push(&mut w, 0, items);
    w
}

/// What the other thread sends; a writer that waits for the disk never does.
fn heard<T>(from: &Receiver<T>, what: &str) -> T {
    from.recv_timeout(Duration::from_secs(60)).unwrap_or_else(|e| panic!("{what}: {e}"))
}

/// Every item up to `to` is there or gone by the rule.
fn all_there(root: &Path, to: u64) {
    let store = open(root);
    let (by_rule, lost) = gone(&store, to);
    assert!(!by_rule.is_empty(), "the rule let go of some");
    assert_eq!(lost, BTreeSet::new());
    store.close().expect("closed");
}

/// Neither a push nor a cut nor a drop syncs, makes or deletes a file on the thread that writes.
fn nothing_on_the_writers_thread(rule: KeepRule) {
    let root = tempfile::tempdir().expect("scratch");
    let log = OpLog::of(root.path());
    let store = open(root.path());
    let mut w = recording(&store, rule, 3000);
    let from = log.len();
    push(&mut w, 3000, 30_000);
    let own = log.waits_of_this_thread(from);
    assert!(own.is_empty(), "{} operations, the first {:?}", own.len(), own.first());
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
    all_there(root.path(), 30_000);
}

#[test]
fn others_sync_and_delete_a_window_on_the_disk() {
    nothing_on_the_writers_thread(window_on_disk(None, Some(4 * MIB)));
}

#[test]
fn others_sync_for_a_window_in_memory() {
    nothing_on_the_writers_thread(window(None, Some(4 * MIB)));
}

/// While the disk stands still the writer goes on, through cuts and drops.
fn goes_on_while_the_disk_stands(rule: KeepRule) {
    let root = tempfile::tempdir().expect("scratch");
    let log = OpLog::of(root.path());
    let store = open(root.path());
    let mut w = recording(&store, rule, 6000);
    let (written, hears) = channel();
    let (go_on, goes) = channel();
    std::thread::scope(|threads| {
        threads.spawn(move || {
            heard(&goes, "the disk is held");
            push(&mut w, 6000, 30_000);
            written.send(()).expect("heard");
            heard(&goes, "the disk is let go");
            w.close(CloseAs::Closed).expect("closed");
        });
        let held = log.hold_disk();
        go_on.send(()).expect("heard");
        heard(&hears, "the writer goes on");
        assert!(log.waiting() > 0, "something waits for the disk");
        drop(held);
        go_on.send(()).expect("heard");
    });
    store.close().expect("closed");
    all_there(root.path(), 30_000);
}

#[test]
fn a_window_on_the_disk_goes_on_while_the_disk_stands() {
    goes_on_while_the_disk_stands(window_on_disk(None, Some(16 * MIB)));
}

#[test]
fn a_window_in_memory_goes_on_while_the_disk_stands() {
    goes_on_while_the_disk_stands(window(None, Some(16 * MIB)));
}

/// How a piece file is after a power failure that came before its sync.
#[derive(Debug, Clone, Copy)]
enum Torn {
    Missing,
    Empty,
    Half,
    /// As long as it was, its second half never written
    Zeros,
}

/// With [32 pieces](eventfull_store::WriterWaits::syncs) not synced the writer waits, which it tells, and goes on once the disk does.
#[test]
fn a_writer_waits_for_a_disk_that_lacks_its_most() {
    let root = tempfile::tempdir().expect("scratch");
    let log = OpLog::of(root.path());
    let store = open(root.path());
    // nothing is let go of: that is another wait
    let mut w = recording(&store, window_on_disk(Some(1 << 50), None), 100);
    let run = w.id();
    let before = log.len();
    let held = log.hold_disk();
    std::thread::scope(|threads| {
        let writes = threads.spawn(move || {
            push(&mut w, 100, 100 + 90 * 1024);
            w
        });
        let now = || store.keep_now((run, rx_id())).expect("its rule");
        while now().waits.syncs.times == 0 {
            assert!(!writes.is_finished(), "the writer has a bound");
            std::thread::yield_now();
        }
        let begun = (before..log.len()).filter(|at| matches!(log.op(*at), Some((_, FileOp::Begin)))).count();
        assert!((32..=34).contains(&begun), "{begun} pieces not synced");
        assert!(now().unsynced.get() > 24 * MIB, "{:?}", now().unsynced);
        drop(held);
        let w = writes.join().expect("written");
        let waits = now().waits;
        assert!(waits.syncs.longest.get() > 0, "{waits:?}");
        assert_eq!((waits.numbers.times, waits.drops.times), (0, 0), "{waits:?}");
        w.close(CloseAs::Closed).expect("closed");
    });
    store.close().expect("closed");
}

/// The first numbers said to be in memory reach past the first chunks, however many items one has: a track's start waits for one
/// entry, not for one a chunk.
#[test]
fn a_tracks_start_waits_for_no_further_numbers() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let (mut w, key) = crate::overview::series(&store, window(None, Some(64 * MIB)));
    for _ in 0..8 {
        w.push_samples(20, &vec![7_i32; 50_000]).expect("pushed");
        w.seal_all().expect("sealed");
    }
    let now = store.keep_now(key).expect("its rule");
    assert!(now.in_memory.get() > 0, "{now:?}");
    assert_eq!(now.waits.numbers.times, 0, "{:?}", now.waits);
    w.close(CloseAs::Closed).expect("closed");
}

/// A sync that fails beside the writer ends its track: a later push or the close says so, and nothing behind it is deleted.
#[test]
fn a_sync_that_fails_reaches_the_writer() {
    let root = tempfile::tempdir().expect("scratch");
    let log = OpLog::of(root.path());
    let store = open(root.path());
    let mut w = recording(&store, window_on_disk(None, Some(4 * MIB)), 100);
    let run = w.id();
    log.refuse_syncs_of(&crate::keep_lost::piece(root.path(), run, 3));
    let failed = (100..30_000u64).find_map(|n| {
        let t = Tick(i64::try_from(10 * n).expect("small"));
        let mut payload = [7u8; 1024];
        payload[..8].copy_from_slice(&n.to_le_bytes());
        w.push(1, t, Tick(t.0 + 5), 0, &payload).err()
    });
    let closed = w.close(CloseAs::Closed);
    let why = format!("{:?}", failed.or(closed.err()).expect("one of them fails"));
    assert!(why.contains("the disk does not take it"), "{why}");
}

/// Power fails while the disk is behind by some pieces: of the oldest not synced some or all is lost, and those after it are there
/// or not. What is lost before others is told by number, and the run goes on behind all that is there.
#[test]
fn power_that_fails_while_the_disk_is_behind_loses_by_number() {
    let root = tempfile::tempdir().expect("scratch");
    let log = OpLog::of(root.path());
    // the project is on the disk before
    open(root.path()).close().expect("closed");
    let store = open(root.path());
    let mut w = recording(&store, window_on_disk(None, Some(64 * MIB)), 3000);
    let run = w.id();
    store.project().sync().expect("the run is on the disk");
    let from = log.len();
    let held = log.hold_disk();
    push(&mut w, 3000, 9000);
    let behind = log.len();
    drop(held);
    push(&mut w, 9000, 12_000);
    w.seal_all().expect("sealed");
    let ops = log.len();
    let mut lost_between = 0;
    // some stops while the disk stood, and some as it caught up
    let stops = (from..behind)
        .step_by(((behind - from) / 6).max(1))
        .chain((behind..=ops).step_by(((ops - behind) / 14).max(1)));
    for (count, loses) in stops.flat_map(|count| [(count, Loses::OldestUnsynced), (count, Loses::Unsynced)]) {
        let what = format!("{loses:?} after {count} of {ops}");
        let whole = tempfile::tempdir().expect("scratch");
        log.stop_after(count, Loses::Nothing, whole.path()).expect("the files");
        let (all, _) = numbers(&open(whole.path()));
        let stopped = tempfile::tempdir().expect("scratch");
        log.stop_after(count, loses, stopped.path()).expect("the files");
        let store = open(stopped.path());
        let (there, by_rule) = numbers(&store);
        assert!(by_rule.is_empty(), "{what}");
        let to = there.last().map_or(0, |n| n + 1);
        let missing = to - there.len() as u64;
        if loses == Loses::OldestUnsynced {
            // one piece at most went
            let gone = all.len() - there.len();
            assert!(gone <= 2100, "{what}: {gone} items went of {}", all.len());
            lost_between += u64::from(missing > 0);
        }
        let mut w = crate::keep_files::again(&store, run);
        assert_eq!(lost(&store, run, to), missing, "{what}: told as lost");
        push(&mut w, to, to + 1500);
        w.close(CloseAs::Closed).unwrap_or_else(|e| panic!("{what}: {e}"));
        store.close().unwrap_or_else(|e| panic!("{what}: {e}"));
        let store = open(stopped.path());
        let (after, _) = numbers(&store);
        assert_eq!(after, [there, (to..to + 1500).collect()].concat(), "{what}: nothing more is gone");
        store.close().expect("closed");
    }
    assert!(lost_between > 3, "stops with a piece lost before whole ones: {lost_between}");
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
}

/// The numbers of the items that are there, and of those told as gone by the rule.
fn numbers(store: &Store) -> (Vec<u64>, BTreeSet<u64>) {
    let got = store.timeline().expect("timeline").track(rx_id()).expect("track").items(None).expect("items");
    let there = got.items.iter().map(|i| u64::from_le_bytes(i.payload[..8].try_into().expect("eight"))).collect();
    let mut by_rule = BTreeSet::new();
    for h in &got.holes {
        if let HoleWhy::Dropped(h) = &h.why {
            by_rule.extend(h.items.0..h.items.1);
        }
    }
    (there, by_rule)
}

/// Of the items `0..to`, those counted as lost.
fn lost(store: &Store, run: RunId, to: u64) -> u64 {
    crate::keep_lost::missing(store, run, to).0
}

/// A power failure took a part of a piece, and the one after it is whole: what is missing is lost by its numbers, and nothing behind
/// it goes, however often the run is written on.
fn a_torn_piece_is_lost_by_number(torn: Torn) {
    const ITEMS: u64 = 9000;
    let root = tempfile::tempdir().expect("scratch");
    let stopped = tempfile::tempdir().expect("scratch");
    let log = OpLog::of(root.path());
    let store = open(root.path());
    let mut w = recording(&store, window_on_disk(None, Some(20 * MIB)), ITEMS);
    let run = w.id();
    w.seal_all().expect("sealed");
    log.stop_after(log.len(), Loses::Nothing, stopped.path()).expect("the files");
    let path = crate::keep_lost::piece(stopped.path(), run, 2);
    let bytes = std::fs::read(&path).expect("the piece");
    let half = bytes.len() / 2;
    match torn {
        Torn::Missing => std::fs::remove_file(&path),
        Torn::Empty => std::fs::write(&path, []),
        Torn::Half => std::fs::write(&path, &bytes[..half]),
        Torn::Zeros => std::fs::write(&path, [&bytes[..half], &vec![0; bytes.len() - half][..]].concat()),
    }
    .expect("torn");
    let mut to = ITEMS;
    let mut gap = None;
    for round in 0..4 {
        let store = open(stopped.path());
        let (there, by_rule) = numbers(&store);
        assert!(by_rule.is_empty(), "{round}: no rule let go of any");
        assert_eq!((there.first(), there.last()), (Some(&0), Some(&(to - 1))), "{round}: all behind it is there");
        let missing: Vec<u64> = (0..to).filter(|n| there.binary_search(n).is_err()).collect();
        assert!(!missing.is_empty(), "{round}: some are lost");
        assert_eq!(missing[missing.len() - 1] - missing[0] + 1, missing.len() as u64, "{round}: one stretch");
        assert_eq!(*gap.get_or_insert_with(|| missing.clone()), missing, "{round}: the same ones each time");
        let mut w = crate::keep_files::again(&store, run);
        assert_eq!(lost(&store, run, to), missing.len() as u64, "{round}: told as lost");
        push(&mut w, to, to + 2000);
        to += 2000;
        w.close(CloseAs::Closed).expect("closed");
        store.close().expect("closed");
    }
    // what lies before the torn piece goes by the rule like the rest, and its files with it
    let store = open(stopped.path());
    let mut w = crate::keep_files::again(&store, run);
    push(&mut w, to, to + 20_000);
    w.close(CloseAs::Closed).expect("closed");
    store.close().expect("closed");
    let files = crate::keep_lost::pieces(stopped.path(), run);
    assert!(files[0] > 3, "the files before it went: {files:?}");
}

#[test]
fn a_missing_piece_before_whole_ones_is_lost_by_number() {
    a_torn_piece_is_lost_by_number(Torn::Missing);
}

#[test]
fn an_empty_piece_before_whole_ones_is_lost_by_number() {
    a_torn_piece_is_lost_by_number(Torn::Empty);
}

#[test]
fn half_a_piece_before_whole_ones_is_lost_by_number() {
    a_torn_piece_is_lost_by_number(Torn::Half);
}

#[test]
fn a_piece_that_ends_in_zeros_before_whole_ones_is_lost_by_number() {
    a_torn_piece_is_lost_by_number(Torn::Zeros);
}
