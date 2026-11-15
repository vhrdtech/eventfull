//! A store: two roots, the journal of each session, subscribers, results of another store followed.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::time::Duration;

use eventfull_core::{EventsDef, JournalKindOwned};
use eventfull_store::{Change, Refused, Store, StoreError, StoreOptions, StoreRoots, StoreWriter};
use eventfull_time::Tick;

use crate::common::{self, HOST};
use crate::live::{cache, options, track_id};

fn begin(store: &Store, seed: u64, chunk: u32) -> StoreWriter {
    let mut w = store.begin_result(&common::run_record(seed), options(chunk, 0)).expect("begin");
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    w
}

fn session(n: u64) -> StoreOptions {
    StoreOptions { session: Some(n), ..StoreOptions::deterministic() }
}

static WALL: AtomicI64 = AtomicI64::new(0);

fn counting_wall() -> i64 {
    WALL.fetch_add(10, Ordering::Relaxed)
}

#[test]
fn each_session_journals_the_results_it_starts_and_finishes() {
    let root = tempfile::tempdir().expect("scratch");
    let roots = StoreRoots {
        results: root.path().join("results"),
        user: root.path().join("user"),
    };
    let store = Store::open(roots.clone(), StoreOptions { wall_ns: counting_wall, ..session(7) }).expect("open");
    assert!(roots.user.is_dir(), "the user root is made");
    let w = begin(&store, 1, 4);
    let a = w.dir().id();
    assert!(w.dir().path().starts_with(&roots.results));
    w.finish().expect("finish");
    let w = begin(&store, 2, 4);
    let b = w.dir().id();
    w.abort("cable pulled").expect("abort");
    assert!(
        matches!(Store::open(roots.clone(), session(7)), Err(StoreError::Refused(Refused::Exists))),
        "a session's journal has one writer"
    );
    store.close().expect("close");
    // a store dropped without close leaves its journal partial, read all the same
    let other = Store::open(roots.clone(), session(8)).expect("open");
    let w = begin(&other, 3, 4);
    let c = w.dir().id();
    drop(other);
    drop(w);
    let read = Store::open(roots, session(9)).expect("open").journal().expect("journal");
    assert!(read.damage.is_empty(), "{:?}", read.damage);
    let kinds: Vec<_> = read.sessions[&7].iter().map(|e| e.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            JournalKindOwned::Started { result: a },
            JournalKindOwned::Finished { result: a, complete: true },
            JournalKindOwned::Started { result: b },
            JournalKindOwned::Finished { result: b, complete: false },
        ]
    );
    let walls: Vec<i64> = read.sessions[&7].iter().map(|e| e.wall.0).collect();
    assert!(walls.windows(2).all(|w| w[0] < w[1]), "{walls:?}");
    assert_eq!(
        read.sessions[&8].iter().map(|e| e.kind.clone()).collect::<Vec<_>>(),
        [JournalKindOwned::Started { result: c }]
    );
    assert_eq!(read.sessions[&9], []);
}

#[test]
fn a_subscriber_sees_each_change_once() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(0)).expect("open");
    let mut sub = store.subscribe();
    assert_eq!(sub.take(), []);
    let woken = Arc::new(AtomicUsize::new(0));
    let n = Arc::clone(&woken);
    sub.on_change(move || {
        n.fetch_add(1, Ordering::Relaxed);
    });
    let mut w = begin(&store, 1, 4);
    let id = w.dir().id();
    let first = sub.take();
    assert!(first.contains(&Change::Result { result: id, finished: false }), "{first:?}");
    assert_eq!(sub.take(), [], "nothing new");
    for i in 0..10i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    assert_eq!(woken.load(Ordering::Relaxed), 2, "one wake for the start, one for the ten pushes");
    let changes = sub.take();
    assert!(
        matches!(changes[..], [Change::Track { result, track, .. }] if result == id && track == track_id()),
        "{changes:?}"
    );
    w.finish().expect("finish");
    assert_eq!(sub.wait(Duration::from_secs(3600)), [Change::Result { result: id, finished: true }]);
    assert!(store.snapshot().finished.contains(&id));
}

#[test]
fn a_store_follows_a_result_another_store_writes() {
    let root = tempfile::tempdir().expect("scratch");
    let writing = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let reading = Store::open(StoreRoots::one(root.path()), session(2)).expect("open");
    let mut sub = reading.subscribe();
    sub.take();
    let mut w = begin(&writing, 1, 4);
    let id = w.dir().id();
    for i in 0..10i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
    }
    assert!(reading.poll().expect("poll"));
    let changes = sub.take();
    assert!(changes.contains(&Change::Result { result: id, finished: false }), "{changes:?}");
    assert!(changes.iter().any(|c| matches!(c, Change::Track { result, .. } if *result == id)), "{changes:?}");
    let snap = reading.snapshot();
    let items = snap.results[&id].tracks[&track_id()].items(None, &cache()).expect("items").items;
    // two chunks of 4 sealed; two items open, seen only by the writer's process
    assert_eq!(items.iter().map(|i| i.start).collect::<Vec<_>>(), (0..8).collect::<Vec<_>>());
    assert!(!reading.poll().expect("poll"), "nothing new");
    w.finish().expect("finish");
    assert!(reading.poll().expect("poll"));
    assert!(sub.take().contains(&Change::Result { result: id, finished: true }));
    let r = reading.read_result(id).expect("read");
    assert_eq!(r.events.items(track_id(), None).expect("items").items.len(), 10);
    assert!(reading.take_watch_failures().is_empty());
}

#[test]
fn the_watcher_thread_finds_a_new_result_by_itself() {
    let root = tempfile::tempdir().expect("scratch");
    let writing = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let reading =
        Store::open(StoreRoots::one(root.path()), StoreOptions { watch: Some(Duration::from_millis(1)), ..session(2) }).expect("open");
    let mut sub = reading.subscribe();
    let mut w = begin(&writing, 1, 4);
    let id = w.dir().id();
    for i in 0..4i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    // waits for the watcher's raise: the hour is never reached
    loop {
        let changes = sub.wait(Duration::from_secs(3600));
        if changes.iter().any(|c| matches!(c, Change::Track { result, .. } if *result == id)) {
            break;
        }
    }
    assert_eq!(reading.snapshot().results[&id].tracks[&track_id()].len(), 4);
    w.finish().expect("finish");
    reading.close().expect("close");
}

#[test]
fn a_result_folder_seen_before_its_first_piece_is_looked_at_again() {
    let root = tempfile::tempdir().expect("scratch");
    let writing = Store::open(StoreRoots::one(root.path().join("a")), session(1)).expect("open");
    let mut w = begin(&writing, 1, 4);
    for i in 0..4i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let from = w.dir().clone();
    let id = from.id();
    let reading = Store::open(StoreRoots::one(root.path().join("b")), session(2)).expect("open");
    let to = eventfull_store::ResultDir::new(&reading.roots().results, id);
    std::fs::create_dir_all(to.events()).expect("an empty chain folder");
    assert!(!reading.poll().expect("poll"), "nothing to follow yet");
    // the first piece appears, being written
    for e in std::fs::read_dir(from.events()).expect("list") {
        let p = e.expect("entry").path();
        std::fs::copy(&p, to.events().join(p.file_name().expect("a name"))).expect("copy");
    }
    assert!(reading.poll().expect("poll"));
    assert_eq!(reading.snapshot().results[&id].tracks[&track_id()].len(), 4);
    w.finish().expect("finish");
}
