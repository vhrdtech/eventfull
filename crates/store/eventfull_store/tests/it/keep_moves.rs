//! A track under a keep rule in a project file, its window in memory (CORE-277): what is kept moves to the disk while it is read,
//! followed and copied, a close writes the window, and a stop takes what was in memory and no more, as an entry says.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_core::{CallOwned, KeptSpan, KeptStretchOwned, NamedByOwned, NotOnDisk, RunId, TrackId};
use eventfull_store::{
    BankChain, BankOptions, CloseAs, EventsChain, HoleWhy, KeepHoleWhy, KeepNow, Measure, OpLog, RunOptions, SeriesChain, Store, StoreError,
};
use eventfull_time::{Tick, TickSpan};
use exact_units::{Bytes, Nanos};
use ww_tape::{Element, ElementDesc};

use crate::common::{self, W};
use crate::keep_copy::Copier;
use crate::keep_files::again;
use crate::keep_lost::{open, open_read, piece, pieces};
use crate::keep_window::{MIB, begin, begin_with, push, read, rx_id, set, window};

fn tick(n: u64) -> Tick {
    Tick(i64::try_from(10 * n).expect("small"))
}

fn keep_of(store: &Store, (run, track): (RunId, TrackId), span: TickSpan) {
    let stretch = KeptStretchOwned {
        run,
        spans: vec![KeptSpan { track, span }],
        by: NamedByOwned::Hand,
        item: None,
        why: None,
        instead_of: None,
    };
    store.call(CallOwned::KeptStretch(stretch)).expect("kept");
}

fn keep(store: &Store, run: RunId, from: u64, to: u64) {
    keep_of(store, (run, rx_id()), TickSpan::new(tick(from), tick(to)).expect("a span"));
}

fn now(store: &Store, run: RunId) -> KeepNow {
    store.keep_now((run, rx_id())).expect("a track of its own")
}

/// What `look` gives once it gives something: another thread works for it.
fn until<T>(mut look: impl FnMut() -> Option<T>) -> T {
    loop {
        if let Some(found) = look() {
            return found;
        }
        std::thread::yield_now();
    }
}

/// The items gone, by the rule and with the memory of a writer that stopped; each of `0..to` is there once or in one of them.
fn gone(store: &Store, to: u64) -> (BTreeSet<u64>, BTreeSet<u64>) {
    let (items, holes) = read(store);
    let (mut by_rule, mut from_memory) = (BTreeSet::new(), BTreeSet::new());
    for h in holes {
        let HoleWhy::Dropped(h) = h else {
            panic!("nothing else is missing: {h:?}")
        };
        let of = if matches!(h.why, KeepHoleWhy::NotOnDisk(_)) {
            &mut from_memory
        } else {
            &mut by_rule
        };
        of.extend(h.items.0..h.items.1);
    }
    let there: Vec<u64> = (0..to).filter(|n| !by_rule.contains(n) && !from_memory.contains(n)).collect();
    assert_eq!(items, there, "every item outside the holes, once");
    (by_rule, from_memory)
}

/// Only what is kept reaches the disk while the run is written, to the byte; the memory holds the window and no more; a close
/// writes the window too, and the project opened anew reads the same.
#[test]
fn the_disk_gets_what_is_kept_and_nothing_else() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    let answer = store.set_keep_rule(None, (run, rx_id()), window(None, Some(4 * MIB))).expect("a rule");
    assert!(!answer.writes_window, "a stop loses the window, which the answer says");
    push(&mut w, 0, 3000);
    assert_eq!(now(&store, run).written, Bytes::new(0), "nothing is kept yet");
    keep(&store, run, 5000, 5100);
    let mut most = 0;
    for n in 3..20 {
        push(&mut w, n * 1000, (n + 1) * 1000);
        most = most.max(now(&store, run).in_memory.get());
        let (by_rule, from_memory) = gone(&store, (n + 1) * 1000);
        assert!(from_memory.is_empty());
        assert!((5000..5100).all(|n| !by_rule.contains(&n)), "what is kept is there at every moment");
    }
    assert!(most >= 4 * MIB, "the window is whole: {most}");
    // a batch on its way out, and the piece being written
    assert!(most <= 9 * MIB, "no more than the window and a batch: {most}");
    let on_disk = until(|| Some(pieces(root.path(), run)).filter(|p| p.len() > 1 && now(&store, run).written.get() > 0));
    let sizes: u64 = on_disk[1..]
        .iter()
        .map(|seq| std::fs::metadata(piece(root.path(), run, *seq)).expect("a file").len())
        .sum();
    assert_eq!(now(&store, run).written.get(), sizes, "the bytes written are those of the pieces kept: {on_disk:?}");
    assert!(sizes < 3 * MIB, "{sizes}");
    assert_eq!(now(&store, run).unwritten, None);

    let before = gone(&store, 20_000);
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(now(&store, run).in_memory, Bytes::new(0), "a close leaves nothing in memory alone");
    let after = gone(&store, 20_000);
    assert!(after.0.is_superset(&before.0) && after.1.is_empty());
    store.close().expect("closed");
    let store = open(root.path());
    assert_eq!(gone(&store, 20_000), after, "opened anew, the same");
    let mut w = again(&store, run);
    push(&mut w, 20_000, 30_000);
    w.close(CloseAs::Closed).expect("close");
    let later = gone(&store, 30_000);
    assert!(
        later.0.len() > after.0.len() && (5000..5100).all(|n| !later.0.contains(&n)),
        "written on under its rule"
    );
}

/// A stop takes what was in memory: each of it is in a hole that says so, what is kept is there, and the track goes on behind the
/// numbers that may have been given out.
#[test]
fn a_stop_takes_what_was_in_memory_and_says_so() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(4 * MIB))));
    keep(&store, run, 5000, 5100);
    push(&mut w, 0, 12_000);
    until(|| (pieces(root.path(), run).len() > 1).then_some(()));
    // stopped with the run open
    drop(w);
    drop(store);
    let store = open(root.path());
    let (by_rule, from_memory) = gone(&store, 12_000);
    assert!(!by_rule.is_empty() && from_memory.contains(&11_999), "the newest were in memory");
    assert!((5000..5100).all(|n| !by_rule.contains(&n) && !from_memory.contains(&n)), "what is kept is there");
    for h in store.dropped_by_rules(run, rx_id()) {
        if matches!(h.why, KeepHoleWhy::NotOnDisk(_)) {
            assert_eq!(h.why, KeepHoleWhy::NotOnDisk(NotOnDisk::WriterStopped));
        }
    }
    let next = from_memory.last().expect("some") + 1;
    let mut w = again(&store, run);
    push(&mut w, 30_000, 30_100);
    w.close(CloseAs::Closed).expect("close");
    let r = store.read_run(run).expect("the run");
    let items = r.chain_of(rx_id()).items(rx_id(), None).expect("items").items;
    let first = items.iter().find(|i| i.start >= tick(30_000).0).map(|i| i.ordinal);
    assert!(first.is_some_and(|n| n >= next), "no number is given twice: {first:?}, {next}");
}

/// Readers in the process that look all the time, held and opened anew, while pieces move and go: each item is there once or gone by
/// the rule.
#[test]
fn readers_see_no_gap_and_no_double_while_pieces_move() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Arc::new(open(root.path()));
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(2 * MIB))));
    push(&mut w, 0, 100);
    w.seal_all().expect("sealed");
    let (is_done, looked) = (AtomicBool::new(false), AtomicBool::new(false));
    std::thread::scope(|s| {
        s.spawn(|| {
            let mut held = store.read_run(run).expect("the run");
            while !is_done.load(Ordering::Acquire) {
                let (items, holes) = read(&store);
                let end = items.last().map_or(0, |n| n + 1);
                let went: BTreeSet<u64> = holes
                    .iter()
                    .flat_map(|h| match h {
                        HoleWhy::Dropped(h) => h.items.0..h.items.1,
                        why => panic!("nothing else is missing: {why:?}"),
                    })
                    .collect();
                assert_eq!(items, (0..end).filter(|n| !went.contains(n)).collect::<Vec<_>>(), "{holes:?}");
                let refreshed = store.refresh_held(&mut held);
                assert!(refreshed.failed.is_none(), "{:?}", refreshed.failed);
                for r in [&*held, &store.read_run(run).expect("the run")] {
                    let chain = r.chain_of(rx_id());
                    assert_eq!(chain.damage(), []);
                    // a piece may go between the look and the read: then the reader says that it is behind
                    match chain.items(rx_id(), None) {
                        Ok(got) => assert!(got.items.windows(2).all(|p| p[0].ordinal < p[1].ordinal), "in order, once"),
                        Err(e) => assert!(matches!(e, StoreError::NoLongerHeld { .. }), "{e:?}"),
                    }
                }
                looked.store(true, Ordering::Release);
            }
        });
        for n in 0..40u64 {
            push(&mut w, 100 + n * 300, 100 + (n + 1) * 300);
            if n % 3 == 0 {
                keep(&store, run, 20 + n * 300, 60 + n * 300);
            }
            looked.store(false, Ordering::Release);
            until(|| looked.load(Ordering::Acquire).then_some(()));
        }
        is_done.store(true, Ordering::Release);
    });
    w.close(CloseAs::Closed).expect("close");
    assert!(pieces(root.path(), run).len() > 10);
    gone(&store, 12_100);
}

/// Another process follows the run while pieces come to the folder in any order, older ones behind newer ones: it reads each once
/// and calls nothing lost, and has all once the run is closed. A copy made by measures at the same moments has the same.
#[test]
fn followers_and_copies_take_pieces_in_any_order() {
    let (root, copy) = (tempfile::tempdir().expect("scratch"), tempfile::tempdir().expect("scratch"));
    let store = open(root.path());
    let mut w = begin(&store);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(64 * MIB))));
    push(&mut w, 0, 12_000);
    w.seal_all().expect("sealed");
    let reader = open_read(root.path());
    let mut measure = Measure::new(&common::project_path(root.path()), 10);
    let mut copier = Copier::new(root.path(), copy.path());
    assert_eq!(pieces(root.path(), run).len(), 1, "the definitions alone");
    let look = |reader: &Store, kept: &[u64], what: &str| {
        for _ in 0..2 {
            reader.refresh().expect("refreshed");
        }
        let (items, holes) = read(reader);
        assert!(holes.iter().all(|h| matches!(h, HoleWhy::Dropped(_))), "{what}: {holes:?}");
        assert!(items.windows(2).all(|p| p[0] < p[1]), "{what}: in order, once");
        for from in kept {
            assert!((*from..from + 50).all(|n| items.binary_search(&n).is_ok()), "{what}: the one kept at {from}");
        }
        items
    };
    let mut kept = Vec::new();
    for from in [9000, 2000, 6000, 200, 4000] {
        keep(&store, run, from, from + 50);
        kept.push(from);
        // the pieces of one stretch come one by one: all are there once a project opened now reads it
        until(|| {
            let (items, _) = read(&open_read(root.path()));
            (from..from + 50).all(|n| items.binary_search(&n).is_ok()).then_some(())
        });
        look(&reader, &kept, "followed");
        copier.take(&measure.measure().expect("measured"));
        look(&open_read(copy.path()), &kept, "the copy");
    }
    w.close(CloseAs::Closed).expect("close");
    store.close().expect("closed");
    let all: Vec<u64> = (0..12_000).collect();
    assert_eq!(look(&reader, &kept, "closed"), all);
    copier.take(&measure.measure().expect("measured"));
    assert_eq!(look(&open_read(copy.path()), &kept, "the copy closed"), all);
}

/// A disk that refuses a piece as the run is closed: the close says so, what was written before stays, and the rest is a hole that
/// says why.
#[test]
fn a_close_on_a_full_disk_says_what_did_not_fit() {
    let root = tempfile::tempdir().expect("scratch");
    let log = OpLog::of(root.path());
    let store = open(root.path());
    let mut options = RunOptions::deterministic();
    options.cut.bytes = Bytes::new(MIB);
    let mut w = begin_with(&store, EventsChain::Pieces, options);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(64 * MIB))));
    push(&mut w, 0, 9000);
    let mut part = piece(root.path(), run, 4).into_os_string();
    part.push(".part");
    log.refuse_syncs_of(Path::new(&part));
    w.close(CloseAs::Closed).expect_err("the disk refused");
    assert_eq!(pieces(root.path(), run), [0, 1, 2, 3], "those before it are there, and no part of it");
    let (by_rule, lost) = gone(&store, 9000);
    assert!(by_rule.is_empty());
    let first = *lost.first().expect("some");
    assert!(first > 2000 && lost.contains(&8999), "{first}");
    let why = |store: &Store| -> Vec<KeepHoleWhy> { store.dropped_by_rules(run, rx_id()).iter().map(|h| h.why).collect() };
    assert!(why(&store).iter().all(|w| *w == KeepHoleWhy::NotOnDisk(NotOnDisk::DiskRefused)));
    let counted = |store: &Store| -> u64 {
        let read = store.overview((run, rx_id()), TickSpan::new(Tick(0), Tick(i64::MAX)).expect("a span"), std::num::NonZeroU32::MIN);
        read.spans().iter().map(|s| s.count).sum()
    };
    assert_eq!(counted(&store), lost.len() as u64, "what did not fit leaves its overview");
    let has = |first, end| store.has_overview((run, rx_id()), (first, end));
    assert!(
        has(8999, 9000) && has(0, 9000) && !has(0, 1) && !has(9000, 9001),
        "of what went, and of nothing else"
    );
    assert!(!store.has_overview((run, TrackId(1)), (0, 9000)), "nor of another track");
    assert_eq!(now(&store, run).in_memory, Bytes::new(0));
    drop(store);
    drop(log);
    let store = open(root.path());
    assert_eq!(gone(&store, 9000).1, lost, "opened anew, the same");
    assert_eq!(counted(&store), lost.len() as u64, "opened anew, its overview too");
    store.close().expect("closed");
}

/// A piece that the disk refuses while the run is written stays in memory and is told, and moves once the disk takes it.
#[test]
fn a_piece_the_disk_refuses_stays_and_is_told() {
    let root = tempfile::tempdir().expect("scratch");
    let log = OpLog::of(root.path());
    let store = open(root.path());
    let mut options = RunOptions::deterministic();
    options.cut.bytes = Bytes::new(MIB);
    let mut w = begin_with(&store, EventsChain::Pieces, options);
    let run = w.id();
    set(&store, run, rx_id(), Some(window(None, Some(2 * MIB))));
    let mut part = piece(root.path(), run, 2).into_os_string();
    part.push(".part");
    log.refuse_syncs_of(Path::new(&part));
    keep(&store, run, 1100, 1200);
    push(&mut w, 0, 9000);
    let left = until(|| now(&store, run).unwritten);
    assert_eq!(left.pieces, [2], "{left:?}");
    assert_ne!(left.why, "", "the disk said why");
    assert!(gone(&store, 9000).1.is_empty());
    assert!((1100..1200).all(|n| !gone(&store, 9000).0.contains(&n)), "it is read from memory");
    log.refuse_syncs_of(Path::new("none"));
    // the next pieces that go have those left tried again
    push(&mut w, 9000, 14_000);
    until(|| now(&store, run).unwritten.is_none().then_some(()));
    assert!(pieces(root.path(), run).contains(&2));
    w.close(CloseAs::Closed).expect("close");
}

/// The samples of a series that were in memory as its writer stopped are a hole, and it goes on behind them on a new grid.
#[test]
fn a_series_stopped_with_its_window_in_memory_goes_on() {
    let root = tempfile::tempdir().expect("scratch");
    let store = open(root.path());
    let mut w = W::new(store.begin_run(&common::run_record(8), RunOptions::deterministic()).expect("begin"));
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = crate::refresh::ms_series(0);
    let id = crate::series::id(&def);
    w.chain = SeriesChain::Pieces;
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ElementDesc::of(Element::I32)))
        .expect("series");
    let run = w.id();
    store.set_current(run).expect("current");
    set(&store, run, id, Some(window(None, Some(MIB))));
    let at = |sample: i64| Tick(sample * 1_000_000);
    keep_of(&store, (run, id), TickSpan::new(at(1_000_000), at(1_010_000)).expect("a span"));
    for s in 0..3000 {
        w.push_samples(20, &crate::series::wave_i32(1000, s)).expect("samples");
    }
    until(|| (store.keep_now((run, id)).expect("its own").written.get() > 0).then_some(()));
    drop(w);
    drop(store);
    let store = open(root.path());
    let holes = store.dropped_by_rules(run, id);
    let last = holes.last().expect("holes");
    assert_eq!(last.why, KeepHoleWhy::NotOnDisk(NotOnDisk::WriterStopped));
    assert!(last.items.1 >= 3_000_000, "{holes:?}");
    let count = |store: &Store| {
        let r = store.read_run(run).expect("the run");
        let chain = r.chain_of(id);
        assert_eq!(chain.damage(), []);
        let read = chain.samples::<i32>(id, None).expect("samples");
        read.runs.iter().map(|r| (r.first_index, r.values.len())).collect::<Vec<_>>()
    };
    let kept = count(&store);
    assert!(kept.iter().any(|(first, n)| *first <= 1_000_000 && first + *n as u64 >= 1_010_000), "{kept:?}");
    let mut w = W::new(store.reopen(run, RunOptions::deterministic()).expect("reopened"));
    let number = w.track_number(id).expect("its track");
    let h = w.series(number).expect("its handle");
    w.series.insert(20, h);
    w.series_gap(20, at(9_000_000)).expect("a time");
    w.push_samples(20, &crate::series::wave_i32(1000, 0)).expect("samples");
    w.close(CloseAs::Closed).expect("close");
    let all = count(&store);
    assert!(all.last().is_some_and(|(first, n)| *first >= last.items.1 && *n == 1000), "{all:?}");
}

/// A bank stopped with its window in memory: the ticks gone are a hole, changes or none.
#[test]
fn a_bank_stopped_with_its_window_in_memory_says_so() {
    for changes in [true, false] {
        let root = tempfile::tempdir().expect("scratch");
        let store = open(root.path());
        let mut w = store.begin_run(&common::run_record(7), RunOptions::deterministic()).expect("begin");
        w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
        let id = eventfull_store::describe::track_def_id(&crate::banks::def(2));
        let options = BankOptions { chain: BankChain::Pieces, ..BankOptions::default() };
        let mut bank = w.add_bank_track(&crate::banks::def(2), Tick(0), options).expect("a bank");
        let run = w.id();
        store.set_current(run).expect("current");
        let mut rule = window(None, None);
        rule.window.age = Some(Nanos::new(100_000));
        store.set_keep_rule(None, (run, id), rule).expect("a rule");
        keep_of(&store, (run, id), TickSpan::new(Tick(500), Tick(520)).expect("a span"));
        for n in 0..200i64 {
            if changes {
                bank.push_word(0, Tick(10 * n + 3), u64::try_from(n & 1).expect("a bit")).expect("in order");
            }
            bank.advance(Tick(10 * (n + 1))).expect("in order");
            bank.seal().expect("a chunk");
        }
        drop(bank);
        drop(w);
        drop(store);
        let store = open(root.path());
        let holes = store.dropped_by_rules(run, id);
        let last = holes.last().expect("a hole");
        assert_eq!(last.why, KeepHoleWhy::NotOnDisk(NotOnDisk::WriterStopped), "{holes:?}");
        assert!(holes.iter().all(|h| h.span.start() >= Tick(0)), "{holes:?}");
        store
            .reopen(run, RunOptions::deterministic())
            .expect("reopened")
            .close(CloseAs::Closed)
            .expect("close");
    }
}
