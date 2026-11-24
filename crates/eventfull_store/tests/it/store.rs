//! A store: two roots, the journal of each session, subscribers, runs of another store followed.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::time::Duration;

use eventfull_core::EventsDef;
use eventfull_store::journal::JournalKindOwned;
use eventfull_store::{Change, CloseAs, FollowOthers, Refused, Store, StoreError, StoreOptions, StoreRoots, StoreWriter};
use eventfull_time::Tick;

use crate::common::{self, HOST};
use crate::live::{cache, options, track_id};

fn begin(store: &Store, seed: u64, chunk: u32) -> common::W<StoreWriter> {
    let mut w = common::W::new(store.begin_run(&common::run_record(seed), options(chunk, 0)).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    w.add_events_track(&def).expect("track");
    w
}

fn session(n: u64) -> StoreOptions {
    StoreOptions { session: Some(n), ..StoreOptions::deterministic() }
}

/// A store that follows other processes' runs at each poll.
fn following(n: u64) -> StoreOptions {
    StoreOptions { follow: FollowOthers::OnPoll, ..session(n) }
}

static WALL: AtomicI64 = AtomicI64::new(0);

fn counting_wall() -> i64 {
    WALL.fetch_add(10, Ordering::Relaxed)
}

#[test]
fn each_session_journals_the_runs_it_starts_and_finishes() {
    let root = tempfile::tempdir().expect("scratch");
    let roots = StoreRoots { runs: root.path().join("runs"), user: root.path().join("user") };
    let store = Store::open(roots.clone(), StoreOptions { wall_ns: counting_wall, ..session(7) }).expect("open");
    assert!(roots.user.is_dir(), "the user root is made");
    let w = begin(&store, 1, 4);
    let a = w.id();
    assert!(w.dir().expect("a folder").path().starts_with(&roots.runs));
    w.close(CloseAs::Closed).expect("close");
    let w = begin(&store, 2, 4);
    let b = w.id();
    w.close(CloseAs::Aborted { why: "cable pulled" }).expect("close");
    let twin = Store::open(roots.clone(), session(7)).expect("a session number opens again");
    assert!(
        matches!(twin.delete(a), Err(StoreError::Refused(Refused::Exists))),
        "a session's journal has one writer at a time"
    );
    drop(twin);
    store.close().expect("close");
    // a store dropped without close leaves its journal partial, read all the same
    let other = Store::open(roots.clone(), session(8)).expect("open");
    let w = begin(&other, 3, 4);
    let c = w.id();
    drop(other);
    drop(w);
    let read = Store::open(roots, session(9)).expect("open").journal().expect("journal");
    assert!(read.damage.is_empty(), "{:?}", read.damage);
    let kinds: Vec<_> = read.sessions[&7].iter().map(|e| e.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            JournalKindOwned::Format { version: eventfull_store::journal::JOURNAL_FORMAT },
            JournalKindOwned::Started { run: a },
            JournalKindOwned::Finished { run: a, complete: true },
            JournalKindOwned::Extent { run: a, covers: None, spans: vec![] },
            JournalKindOwned::Started { run: b },
            JournalKindOwned::Finished { run: b, complete: false },
            JournalKindOwned::Extent { run: b, covers: None, spans: vec![] },
        ]
    );
    let walls: Vec<i64> = read.sessions[&7].iter().map(|e| e.wall.0).collect();
    assert!(walls.windows(2).all(|w| w[0] < w[1]), "{walls:?}");
    assert_eq!(
        read.sessions[&8].iter().map(|e| e.kind.clone()).collect::<Vec<_>>(),
        [
            JournalKindOwned::Format { version: eventfull_store::journal::JOURNAL_FORMAT },
            JournalKindOwned::Started { run: c }
        ]
    );
    assert!(!read.sessions.contains_key(&9), "a store that only read writes no journal");
}

/// A series of a run written in this process moves its version at each chunk sealed into the files: a subscriber is
/// raised for it as for an events track's items (TL-92).
#[test]
fn a_subscriber_sees_a_series_seal() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(0)).expect("open");
    let mut sub = store.subscribe();
    let mut w = begin(&store, 1, 4);
    let id = w.id();
    w.chain = eventfull_store::SeriesChain::Own;
    let def = crate::series::series_track(
        10,
        1,
        "adc.v",
        ww_tape::SampleShape::scalar(ww_tape::ElementDesc::of(ww_tape::Element::I32)),
        exact_units::Ratio64::new(1000, 1).expect("positive"),
        exact_units::Magnitude::ONE,
    );
    w.add_series_track(&def, Tick(0), eventfull_store::default_codec(ww_tape::ElementDesc::of(ww_tape::Element::I32)))
        .expect("track");
    sub.take();
    w.push_samples(10, &[1i32, 2, 3]).expect("samples");
    assert_eq!(sub.take(), [], "nothing sealed yet");
    w.seal_all().expect("seal");
    let changes = sub.take();
    let series = eventfull_store::describe::track_def_id(&def);
    assert!(
        matches!(changes[..], [Change::Track { run, track, version: 1 }] if run == id && track == series),
        "{changes:?}"
    );
    w.close(CloseAs::Closed).expect("close");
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
    let id = w.id();
    let first = sub.take();
    assert!(first.contains(&Change::Run { run: id, writer: true }), "{first:?}");
    assert_eq!(sub.take(), [], "nothing new");
    for i in 0..10i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    assert_eq!(woken.load(Ordering::Relaxed), 2, "one wake for the start, one for the ten pushes");
    let changes = sub.take();
    assert!(
        matches!(changes[..], [Change::Track { run, track, .. }] if run == id && track == track_id()),
        "{changes:?}"
    );
    w.close(CloseAs::Closed).expect("close");
    assert_eq!(sub.wait(Duration::from_secs(3600)), [Change::Run { run: id, writer: false }]);
    assert!(store.snapshot().expect("snapshot").closed.contains(&id));
}

#[test]
fn a_store_follows_a_run_another_store_writes() {
    let root = tempfile::tempdir().expect("scratch");
    let writing = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let reading = Store::open(StoreRoots::one(root.path()), following(2)).expect("open");
    let mut sub = reading.subscribe();
    sub.take();
    let mut w = begin(&writing, 1, 4);
    let id = w.id();
    for i in 0..10i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
    }
    assert!(reading.poll().expect("poll"));
    let changes = sub.take();
    assert!(changes.contains(&Change::Run { run: id, writer: true }), "{changes:?}");
    assert!(changes.iter().any(|c| matches!(c, Change::Track { run, .. } if *run == id)), "{changes:?}");
    let snap = reading.snapshot().expect("snapshot");
    let items = snap.runs[&id].tracks[&track_id()].items(None, &cache()).expect("items").items;
    // two chunks of 4 sealed; two items open, seen only by the writer's process
    assert_eq!(items.iter().map(|i| i.start).collect::<Vec<_>>(), (0..8).collect::<Vec<_>>());
    assert!(!reading.poll().expect("poll"), "nothing new");
    w.close(CloseAs::Closed).expect("close");
    assert!(reading.poll().expect("poll"));
    assert!(sub.take().contains(&Change::Run { run: id, writer: false }));
    let r = reading.read_run(id).expect("read");
    assert_eq!(r.events.items(track_id(), None).expect("items").items.len(), 10);
    assert!(reading.take_watch_failures().is_empty());
}

/// A run another store closed and reopens: the following store sees the writer go, come back with the items of the
/// new session, and go again.
#[test]
fn a_store_follows_a_run_another_store_reopens() {
    let root = tempfile::tempdir().expect("scratch");
    let writing = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let reading = Store::open(StoreRoots::one(root.path()), following(2)).expect("open");
    let mut sub = reading.subscribe();
    let mut w = begin(&writing, 1, 4);
    let id = w.id();
    for i in 0..8i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
    }
    // followed while written, then seen closed
    assert!(reading.poll().expect("poll"));
    w.close(CloseAs::Closed).expect("close");
    assert!(reading.poll().expect("poll"));
    assert!(reading.snapshot().expect("snapshot").closed.contains(&id));
    sub.take();

    let mut w = common::W::new(writing.reopen(id, options(4, 0)).expect("reopen"));
    w.events.insert(1, w.w.events(1).expect("the track's handle"));
    for i in 8..16i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
    }
    assert!(reading.poll().expect("poll"));
    let changes = sub.take();
    assert!(changes.contains(&Change::Run { run: id, writer: true }), "{changes:?}");
    let snap = reading.snapshot().expect("snapshot");
    let items = snap.runs[&id].tracks[&track_id()].items(None, &cache()).expect("items").items;
    assert_eq!(
        items.iter().map(|i| i.start).collect::<Vec<_>>(),
        (0..16).collect::<Vec<_>>(),
        "both sessions' sealed chunks"
    );

    drop(w.events.remove(&1));
    w.w.close(CloseAs::Closed).expect("close");
    assert!(reading.poll().expect("poll"));
    assert!(sub.take().contains(&Change::Run { run: id, writer: false }));
    let r = reading.read_run(id).expect("read");
    assert_eq!(r.events.items(track_id(), None).expect("items").items.len(), 16);
    assert!(reading.take_watch_failures().is_empty());
}

#[test]
fn the_watcher_thread_finds_a_new_run_by_itself() {
    let root = tempfile::tempdir().expect("scratch");
    let writing = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let reading = Store::open(
        StoreRoots::one(root.path()),
        StoreOptions {
            follow: FollowOthers::Every(Duration::from_millis(1)),
            ..session(2)
        },
    )
    .expect("open");
    let mut sub = reading.subscribe();
    let mut w = begin(&writing, 1, 4);
    let id = w.id();
    for i in 0..4i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    // the watcher raises a change for each thing it finds, the run's empty track before the chunk of its items: wait
    // for the items, woken by its raises; the hour is never reached
    let held = || {
        reading
            .snapshot()
            .expect("snapshot")
            .runs
            .get(&id)
            .and_then(|r| r.tracks.get(&track_id()).map(|t| t.len()))
    };
    while held() != Some(4) {
        sub.wait(Duration::from_secs(3600));
    }
    w.close(CloseAs::Closed).expect("close");
    reading.close().expect("close");
}

#[test]
fn a_run_folder_seen_before_its_first_piece_is_looked_at_again() {
    let root = tempfile::tempdir().expect("scratch");
    let writing = Store::open(StoreRoots::one(root.path().join("a")), session(1)).expect("open");
    let mut w = begin(&writing, 1, 4);
    for i in 0..4i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let from = w.dir().expect("a folder").clone();
    let id = from.id();
    let reading = Store::open(StoreRoots::one(root.path().join("b")), following(2)).expect("open");
    let to = eventfull_store::RunDir::new(&reading.roots().runs, id);
    std::fs::create_dir_all(to.events()).expect("an empty chain folder");
    assert!(!reading.poll().expect("poll"), "nothing to follow yet");
    // the first piece appears, being written; never its lock file, which only its writer opens
    for p in eventfull_store::layout::piece_files(&from.events()).expect("list") {
        std::fs::copy(&p, to.events().join(p.file_name().expect("a name"))).expect("copy");
    }
    assert!(reading.poll().expect("poll"));
    assert_eq!(reading.snapshot().expect("snapshot").runs[&id].tracks[&track_id()].len(), 4);
    w.close(CloseAs::Closed).expect("close");
}

/// A span on the host clock, as an extent names it.
fn host(a: i64, b: i64) -> eventfull_core::ClockSpan {
    eventfull_core::ClockSpan {
        clock: crate::common::HOST,
        span: eventfull_time::TickSpan::new(Tick(a), Tick(b)).expect("ordered"),
    }
}

#[test]
fn a_backfill_run_is_shown_inside_its_run_and_journalled() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), following(3)).expect("open");
    let mut w = begin(&store, 1, 4);
    let id = w.id();
    for i in 0..8i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), 0, b"x").expect("push");
    }
    // before the sealed items: late, to the backfill run
    w.push(1, Tick(5), Tick(5), 0, b"late").expect("push");
    assert!(!store.poll().expect("poll"), "the store's own runs are not followed");
    let snap = store.snapshot().expect("snapshot");
    assert_eq!(snap.runs.keys().copied().collect::<Vec<_>>(), [id], "the backfill run only inside its run");
    let backfill = snap.runs[&id].backfill.as_ref().expect("a backfill run");
    assert_eq!(backfill.tracks[&track_id()].len(), 1);
    let b = backfill.run;
    w.close(CloseAs::Closed).expect("close");
    let kinds: Vec<_> = store.journal().expect("journal").sessions[&3].iter().map(|e| e.kind.clone()).collect();
    assert_eq!(
        kinds,
        [
            JournalKindOwned::Format { version: eventfull_store::journal::JOURNAL_FORMAT },
            JournalKindOwned::Started { run: id },
            JournalKindOwned::Started { run: b },
            JournalKindOwned::Finished { run: id, complete: true },
            JournalKindOwned::Extent { run: id, covers: None, spans: vec![host(0, 71)] },
            JournalKindOwned::Finished { run: b, complete: true },
            JournalKindOwned::Extent { run: b, covers: None, spans: vec![host(5, 6)] },
        ]
    );
    assert_eq!(
        store.snapshot().expect("snapshot").closed,
        [id, b].into_iter().collect(),
        "the backfill runs that never came are let go"
    );
}

#[test]
fn a_backfill_run_that_fails_to_start_leaves_nothing_behind() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(4)).expect("open");
    let mut w = begin(&store, 1, 4);
    for i in 0..8i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), 0, b"x").expect("push");
    }
    let runs = || {
        std::fs::read_dir(root.path())
            .expect("list")
            .filter(|e| {
                eventfull_store::layout::parse_run_dir_name(e.as_ref().expect("entry").file_name().to_str().expect("utf-8")).is_some()
            })
            .count()
    };
    assert_eq!(runs(), 1);
    // with the journal finished the backfill run's start can't be journalled
    store.close().expect("close");
    for _ in 0..2 {
        let e = w.push(1, Tick(5), Tick(5), 0, b"late").expect_err("no journal");
        assert!(matches!(e, StoreError::Write(_)), "the journal's failure each time, never Exists: {e}");
        assert_eq!(runs(), 1, "the backfill run's folder is removed");
    }
}

#[test]
fn a_run_seen_while_a_piece_is_cut_is_looked_at_again() {
    let root = tempfile::tempdir().expect("scratch");
    let writing = Store::open(StoreRoots::one(root.path().join("a")), session(1)).expect("open");
    let mut o = options(4, 0);
    o.cut.chunks = exact_units::Count::new(1);
    let mut w = common::W::new(writing.begin_run(&common::run_record(1), o).expect("begin"));
    w.add_clock(&common::clock(HOST, "host")).expect("clock");
    w.add_events_track(&common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true }))
        .expect("track");
    for i in 0..12i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let from = w.dir().expect("a folder").clone();
    let id = from.id();
    let reading = Store::open(StoreRoots::one(root.path().join("b")), following(2)).expect("open");
    let to = eventfull_store::RunDir::new(&reading.roots().runs, id);
    std::fs::create_dir_all(to.events()).expect("the chain folder");
    let pieces = eventfull_store::layout::piece_files(&from.events()).expect("list");
    let partial: Vec<_> = crate::common::unfinished(&pieces).into_iter().collect();
    let finished: Vec<_> = pieces.into_iter().filter(|p| !partial.contains(p)).collect();
    assert!(finished.len() >= 2, "{finished:?}");
    let copy = |p: &std::path::Path| std::fs::copy(p, to.events().join(p.file_name().expect("a name"))).expect("copy");
    // the moment between a piece's finish and the next piece's start: every piece there is finished and continued
    for p in &finished {
        copy(p);
    }
    assert!(!reading.poll().expect("poll"), "nothing to follow yet");
    for p in &partial {
        copy(p);
    }
    assert!(reading.poll().expect("poll"), "the next piece is there");
    assert_eq!(reading.snapshot().expect("snapshot").runs[&id].tracks[&track_id()].len(), 12);
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn a_journal_that_does_not_open_is_damage_of_its_session_only() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(5)).expect("open");
    let w = begin(&store, 1, 4);
    let id = w.id();
    w.close(CloseAs::Closed).expect("close");
    // a journal file of session 6 that points nowhere
    std::os::unix::fs::symlink(root.path().join("gone"), root.path().join("journal").join(format!("{:016x}.wwt", 6))).expect("link");
    let read = store.journal().expect("the other journals read");
    assert_eq!(read.damage, [(6, 0)]);
    assert_eq!(read.sessions[&6], []);
    assert_eq!(
        read.sessions[&5].iter().map(|e| e.kind.clone()).collect::<Vec<_>>(),
        [
            JournalKindOwned::Format { version: eventfull_store::journal::JOURNAL_FORMAT },
            JournalKindOwned::Started { run: id },
            JournalKindOwned::Finished { run: id, complete: true },
            JournalKindOwned::Extent { run: id, covers: None, spans: vec![] },
        ]
    );
}

/// The store's verdicts outlive each reader: damage a snapshot's read found while the run was written shows in the
/// reads of its files after it is done, in each reader opened again and in one opened on the folder alone, and
/// stays when the bytes read again; a salvaging reader, with a table of its own, sees none of it (CORE-79).
#[test]
fn damage_found_while_written_stays_after_the_run_is_done() {
    let root = tempfile::tempdir().expect("scratch");
    let store = Store::open(StoreRoots::one(root.path()), session(11)).expect("open");
    let mut w = begin(&store, 11, 50);
    for i in 0..200i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8; 32]).expect("push");
    }
    let snap = store.snapshot().expect("snapshot");
    let (run, live) = snap.runs.iter().next().expect("the run written");
    let t = live.tracks.get(&track_id()).expect("the track");
    let c = t.sealed.iter().next().expect("chunk 0").clone();
    let done = c.piece.path().expect("a file");
    let path = done;
    let whole = std::fs::read(&path).expect("the piece");
    let mut bad = whole.clone();
    bad[(c.offset + u64::from(c.len) - 8) as usize] ^= 0x20;
    std::fs::write(&path, &bad).expect("write");
    assert!(t.items(None, store.cache()).expect("items").stopped.is_some());
    std::fs::write(&path, &whole).expect("write");
    let run = *run;
    drop(snap);
    let done = w.close(CloseAs::Closed).expect("close");
    let damaged =
        |r: &eventfull_store::RunReader| matches!(r.events.event_reads(track_id()).expect("reads").get(5), Err(StoreError::Damaged(_)));
    for _ in 0..2 {
        let r = store.read_run(run).expect("open");
        assert!(damaged(&r), "the store's verdict, found before the hand-over");
        assert!(r.events.items(track_id(), None).expect("items").stopped.is_some());
    }
    let verdicts = store.verdicts().run(run);
    assert!(
        verdicts
            .iter()
            .any(|v| v.track == track_id() && v.first_item == 0 && v.verdict == eventfull_store::Verdict::Failed),
        "a read that doesn't salvage finds the chunk failed: {verdicts:?}"
    );
    let alone = eventfull_store::RunReader::open(done.dir.as_ref().expect("a folder"), eventfull_store::ReadMode::Prefix).expect("open");
    assert!(damaged(&alone), "a reader opened on the folder alone uses the root's table");
    let salvage = eventfull_store::RunReader::open(done.dir.as_ref().expect("a folder"), eventfull_store::ReadMode::Salvage).expect("open");
    assert!(!damaged(&salvage), "a salvaging reader, with a table of its own, reads the bytes as they are");
}

/// A run this store closed, reopened and closed again by a writer outside it (another process's place): a wait for
/// items is not answered from the counts at this store's close, and a following store says the run changed.
#[test]
fn a_run_written_on_elsewhere_is_not_counted_from_its_close() {
    for follow in [FollowOthers::Off, FollowOthers::OnPoll] {
        let root = tempfile::tempdir().expect("scratch");
        let store = Store::open(StoreRoots::one(root.path()), StoreOptions { follow, ..session(1) }).expect("open");
        let mut sub = store.subscribe();
        let mut w = begin(&store, 1, 4);
        let id = w.id();
        for i in 0..40i64 {
            w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
        }
        w.close(CloseAs::Closed).expect("close");
        store.poll().expect("poll");
        sub.take();

        let mut other = eventfull_store::RunWriter::reopen(root.path(), id, options(4, 0)).expect("reopen");
        let mut h = other.events(1).expect("the track's handle");
        for i in 40..60i64 {
            h.push(Tick(i), Tick(i), 0, &[i as u8]).expect("push");
        }
        drop(h);
        other.close(CloseAs::Closed).expect("close");
        store.poll().expect("poll");
        if follow == FollowOthers::OnPoll {
            assert!(sub.take().contains(&Change::Run { run: id, writer: false }), "the files changed");
        }
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        let got = sub.poll_items(id, track_id(), 41, eventfull_store::Count::Sealed, &mut cx);
        assert!(
            matches!(got, std::task::Poll::Ready(eventfull_store::store::ItemsWait::ReadFiles)),
            "{follow:?}: {got:?}"
        );
        assert_eq!(store.read_run(id).expect("read").events.items(track_id(), None).expect("items").items.len(), 60);
        assert!(!store.poll().expect("poll"), "{follow:?}: idle after");
    }
}

/// A store that first sees a run already closed, then two sessions of another writer between its polls: it says the
/// run changed, though it kept no entry for it.
#[test]
fn a_run_first_seen_closed_is_reported_when_it_grows() {
    let root = tempfile::tempdir().expect("scratch");
    let writer = Store::open(StoreRoots::one(root.path()), session(1)).expect("open");
    let watcher = Store::open(StoreRoots::one(root.path()), StoreOptions { follow: FollowOthers::OnPoll, ..session(2) }).expect("open");
    let mut sub = watcher.subscribe();
    let mut w = begin(&writer, 1, 4);
    let id = w.id();
    for i in 0..40i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
    }
    w.close(CloseAs::Closed).expect("close");
    watcher.poll().expect("poll");
    sub.take();
    for session in 0..2i64 {
        let mut other = eventfull_store::RunWriter::reopen(root.path(), id, options(4, 0)).expect("reopen");
        let mut h = other.events(1).expect("the track's handle");
        for i in 0..10i64 {
            let t = 40 + session * 10 + i;
            h.push(Tick(t), Tick(t), 0, &[t as u8]).expect("push");
        }
        drop(h);
        other.close(CloseAs::Closed).expect("close");
    }
    assert!(watcher.poll().expect("poll"), "the run grew");
    assert!(sub.take().contains(&Change::Run { run: id, writer: false }), "the files changed");
    assert!(!watcher.poll().expect("poll"), "idle after");
}
