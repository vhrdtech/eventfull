//! The reorder window's guarantees (CORE-85): a stable item never changes in the writer's process, a durable one
//! survives a crash of the writer, late items are counted, and the window is bounded.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_core::EventsDef;
use eventfull_store::write::REORDER_WINDOW_MAX;
use eventfull_store::{
    ChunkCache, CloseAs, EventItem, EventsOptions, LiveClock, LiveLog, OpenFiles, ReadMode, Refused, RunFollower, RunReader, RunSnapshot,
    RunWriter, StoreError,
};
use eventfull_time::Tick;
use proptest::prelude::*;

use crate::common;
use crate::live::{cache, options, track_id, writer};

/// The stable items of track `id` in `snap`, checked to be at most its items and at least its durable ones.
fn stable_of(snap: &RunSnapshot, id: eventfull_core::TrackId, cache: &ChunkCache) -> Vec<EventItem> {
    let t = &snap.tracks[&id];
    let items = t.items(None, cache).expect("items").items;
    let n = usize::try_from(t.stable_items()).expect("small");
    assert!(n <= items.len(), "stable {n} > len {}", items.len());
    assert!(t.durable_items() <= t.stable_items(), "durable past stable");
    assert!(t.sealed_items() <= t.durable_items(), "sealed items are durable");
    items[..n].to_vec()
}

/// A writer of run `seed` with `o` and the handle of its track 1, with its own reorder window `own` when given.
fn track_writer(
    root: &std::path::Path,
    seed: u64,
    o: eventfull_store::RunOptions,
    own: Option<u32>,
) -> (common::W, eventfull_store::EventsWriter) {
    let mut w = common::W::create(root, &common::run_record(seed), o).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef { ends: eventfull_core::Ends::Instants, flags: true });
    let h = w.add_events_track_with(&def, EventsOptions { window: own }).expect("track");
    (w, h)
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 256, ..ProptestConfig::default() })]

    /// Stable prefixes of snapshots taken at random points nest: every item of an older stable prefix keeps its
    /// ordinal, start, end, flags and payload in every newer snapshot, through seals and late items.
    #[test]
    fn stable_prefixes_nest(
        chunk in 1u32..10,
        window in 0u32..10,
        steps in prop::collection::vec((0i64..120, 0u32..4, 0usize..4, any::<bool>(), 0u8..20), 1..250),
    ) {
        let root = tempfile::tempdir().expect("scratch");
        let cache = cache();
        let mut w = writer(root.path(), 11, options(chunk, window));
        let live = w.live();
        let mut prev: Vec<EventItem> = Vec::new();
        let mut held: Vec<RunSnapshot> = Vec::new();
        for (i, (jitter, flags, len, snap_now, op)) in steps.iter().enumerate() {
            let start = (i as u64).cast_signed() * 10 - jitter;
            let payload: Vec<u8> = (0..*len).map(|b| (i + b) as u8).collect();
            w.push(1, Tick(start), Tick(start), *flags, &payload).expect("push");
            if *op == 0 {
                w.seal_all().expect("seal");
            }
            if *snap_now {
                let snap = live.snapshot();
                let now = stable_of(&snap, track_id(), &cache);
                prop_assert!(now.len() >= prev.len(), "stable count fell {} -> {} at step {i}", prev.len(), now.len());
                prop_assert_eq!(&now[..prev.len()], &prev[..], "a stable item changed at step {}", i);
                prev = now;
                if *op == 1 {
                    held.push(snap);
                }
            }
        }
        // a snapshot held across later writes reads the same stable prefix as a newer one
        let fin = stable_of(&live.snapshot(), track_id(), &cache);
        for s in &held {
            let old = stable_of(s, track_id(), &cache);
            prop_assert_eq!(&fin[..old.len()], &old[..]);
        }
        w.close(CloseAs::Closed).expect("close");
    }
}

#[test]
fn an_item_at_the_newest_final_start_stays_and_one_tick_before_is_late() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 12, options(100, 2));
    let live = w.live();
    for s in [10, 20, 30, 40] {
        w.push(1, Tick(s), Tick(s), 0, b"x").expect("push");
    }
    w.push(1, Tick(20), Tick(20), 0, b"eq").expect("push");
    let s = live.snapshot();
    assert!(s.backfill.is_none(), "a start equal to the newest final start is not late");
    assert_eq!(s.tracks[&track_id()].stable_items(), 3, "10, 20 and the second 20");
    w.push(1, Tick(19), Tick(19), 0, b"late").expect("push");
    let s = live.snapshot();
    assert!(s.backfill.is_some(), "one tick before is late");
    assert_eq!((s.tracks[&track_id()].len(), s.tracks[&track_id()].late_items()), (5, 1));
    let done = w.close(CloseAs::Closed).expect("close");
    assert_eq!(done.late_items.get(&track_id()), Some(&1));
}

/// A writer of run `seed` with a state track, its puts (100, a), (50, b), (100, c) made; the writer, the live run.
fn three_puts(root: &std::path::Path, seed: u64) -> (common::W, Arc<eventfull_store::LiveRun>) {
    let mut w = common::W::create(root, &common::run_record(seed), options(100, 64)).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    w.add_events_track(&common::state_track()).expect("track");
    let live = w.live();
    for (t, payload) in [(100, b"a"), (50, b"b"), (100, b"c")] {
        w.push(2, Tick(t), Tick(t), 0, payload).expect("put");
    }
    (w, live)
}

/// The state in force at 70 and at 200 in the run's files.
fn states(dir: &eventfull_store::RunDir) -> [Option<Vec<u8>>; 2] {
    let r = common::read_dir(&dir.events());
    [70, 200].map(|t| r.state_at(common::state_id(), Tick(t)).and_then(common::whole).map(|i| i.payload))
}

#[test]
fn a_state_put_before_the_newest_stays_in_the_run_and_is_counted_late() {
    let root = tempfile::tempdir().expect("scratch");
    let (w, live) = three_puts(root.path(), 13);
    let snap = live.snapshot();
    let t = &snap.tracks[&common::state_id()];
    assert_eq!(
        (t.len(), t.stable_items(), t.durable_items(), t.late_items()),
        (3, 0, 0, 1),
        "read by tick, never stable"
    );
    assert!(snap.backfill.is_none(), "nothing rerouted");
    let mut f = RunFollower::new(w.dir().expect("a folder"), OpenFiles::new(std::num::NonZeroUsize::new(4).expect("4")));
    f.refresh().expect("refresh");
    let theirs = f.snapshot();
    let theirs = &theirs.tracks[&common::state_id()];
    assert_eq!((theirs.len(), theirs.stable_items()), (3, 0), "a follower's state items are never stable either");
    let done = w.close(CloseAs::Closed).expect("close");
    assert!(done.backfill.is_none(), "nothing in a backfill run");
    assert_eq!(done.late_items.get(&common::state_id()), Some(&1));
    assert_eq!(states(done.dir.as_ref().expect("a folder")), [Some(b"b".to_vec()), Some(b"c".to_vec())]);
}

#[test]
fn a_recovered_run_reads_the_state_a_late_put_set() {
    let root = tempfile::tempdir().expect("scratch");
    let (w, _) = three_puts(root.path(), 20);
    let dir = w.dir().expect("a folder").clone();
    drop(w);
    let done = RunWriter::recover(root.path(), dir.id(), &options(100, 64)).expect("recover");
    assert!(done.backfill.is_none());
    assert_eq!(states(&dir), [Some(b"b".to_vec()), Some(b"c".to_vec())]);
}

#[test]
fn a_window_above_the_max_is_refused_for_a_track_and_for_a_run() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = common::W::create(root.path(), &common::run_record(14), options(4, 64)).expect("create");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let def = common::track(1, 1, "rx", "a", EventsDef::INSTANTS);
    let refused = w.add_events_track_with(&def, EventsOptions { window: Some(REORDER_WINDOW_MAX + 1) });
    assert!(
        matches!(refused, Err(StoreError::Refused(Refused::WindowAboveMax { window, max })) if window == REORDER_WINDOW_MAX + 1 && max == REORDER_WINDOW_MAX)
    );
    w.add_events_track_with(&def, EventsOptions { window: Some(REORDER_WINDOW_MAX) })
        .expect("the max is taken");
    let mut o = options(4, REORDER_WINDOW_MAX + 1);
    o.nonce = 1;
    let run = RunWriter::create(root.path(), &common::run_record(15), o);
    assert!(matches!(run, Err(StoreError::Refused(Refused::WindowAboveMax { .. }))), "{:?}", run.err());
}

#[test]
fn the_byte_cap_seals_final_items_at_the_largest_window() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = options(4096, 0);
    o.chunk_bytes = 1024;
    let (w, mut h) = track_writer(root.path(), 16, o, Some(REORDER_WINDOW_MAX));
    let live = w.live();
    let n = i64::from(REORDER_WINDOW_MAX) + 2000;
    for i in 0..n {
        h.push(Tick(i), Tick(i), 0, &[0u8; 256]).expect("push");
    }
    let s = live.snapshot();
    let t = &s.tracks[&track_id()];
    // 2000 final items of 256 bytes, sealed four at a time by the cap of 1024 bytes
    assert_eq!((t.sealed_items(), t.stable_items(), t.len()), (2000, 2000, n as u64));
    drop(h);
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn a_follower_takes_the_sealed_items_as_stable() {
    let root = tempfile::tempdir().expect("scratch");
    let mut w = writer(root.path(), 17, options(8, 4));
    for i in 0..30i64 {
        w.push(1, Tick(i), Tick(i), 0, b"x").expect("push");
    }
    let mut f = RunFollower::new(w.dir().expect("a folder"), OpenFiles::new(std::num::NonZeroUsize::new(4).expect("4")));
    f.refresh().expect("refresh");
    let mine = w.live().snapshot();
    let theirs = f.snapshot();
    let (mine, theirs) = (&mine.tracks[&track_id()], &theirs.tracks[&track_id()]);
    assert_eq!((mine.sealed_items(), mine.stable_items()), (24, 26), "26 final, 24 of them sealed in chunks of 8");
    assert_eq!((theirs.stable_items(), theirs.durable_items()), (24, 24), "a follower knows no window");
    w.close(CloseAs::Closed).expect("close");
}

const LATENCY: Duration = Duration::from_millis(50);

#[test]
fn a_crash_keeps_the_durable_items_and_may_shift_the_stable_ones_past_them() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut o = options(100, 1);
    o.live_log = Some(LiveLog { latency: LATENCY, clock: LiveClock::Manual(Arc::clone(&clock)) });
    let mut w = writer(root.path(), 18, o.clone());
    let live = w.live();
    let cache = cache();
    for s in [10, 30] {
        w.push(1, Tick(s), Tick(s), 0, b"logged").expect("push");
    }
    // the log is written: 10 and 30 are in the files
    clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
    w.tick().expect("tick");
    // out of order and final at once (W = 1), its record still waiting
    w.push(1, Tick(20), Tick(20), 0, b"waiting").expect("push");
    let snap = live.snapshot();
    let t = &snap.tracks[&track_id()];
    let items = t.items(None, &cache).expect("items").items;
    assert_eq!((t.sealed_items(), t.durable_items(), t.stable_items()), (0, 1, 2));
    let dir = w.dir().expect("a folder").clone();
    // the writer stops without a finish: its waiting records are lost
    drop(w);
    RunWriter::recover(root.path(), dir.id(), &o).expect("recover");
    let r = RunReader::open(&dir, ReadMode::Prefix).expect("open");
    let got = r.events.items(track_id(), None).expect("items").items;
    let durable = usize::try_from(t.durable_items()).expect("small");
    assert_eq!(got[..durable], items[..durable], "durable items survive the crash as they were");
    assert_eq!(common::starts_payloads(&got), [(10, b"logged".to_vec()), (30, b"logged".to_vec())]);
    assert_ne!(got[1].start, items[1].start, "the stable item past them was lost: ordinal 1 now names 30");
}

#[test]
fn with_the_log_written_every_final_item_is_durable() {
    let root = tempfile::tempdir().expect("scratch");
    let clock = Arc::new(AtomicU64::new(0));
    let mut o = options(100, 2);
    o.live_log = Some(LiveLog { latency: LATENCY, clock: LiveClock::Manual(Arc::clone(&clock)) });
    let mut w = writer(root.path(), 19, o);
    let live = w.live();
    for s in [10, 30, 20, 40, 35] {
        w.push(1, Tick(s), Tick(s), 0, b"x").expect("push");
    }
    let t = live.snapshot().tracks[&track_id()].clone();
    assert_eq!((t.durable_items(), t.stable_items()), (0, 3), "nothing written yet");
    clock.fetch_add(u64::try_from(LATENCY.as_nanos()).expect("short"), Ordering::Release);
    w.tick().expect("tick");
    let t = live.snapshot().tracks[&track_id()].clone();
    assert_eq!((t.durable_items(), t.stable_items()), (3, 3));
    w.close(CloseAs::Closed).expect("close");
}

#[test]
fn a_backfill_runs_open_items_are_sealed_by_the_byte_cap() {
    let root = tempfile::tempdir().expect("scratch");
    let mut o = options(4096, 0);
    o.chunk_bytes = 1024;
    let mut w = writer(root.path(), 21, o);
    let live = w.live();
    w.push(1, Tick(1_000_000), Tick(1_000_000), 0, b"x").expect("push");
    for i in 0..3000i64 {
        w.push(1, Tick(i), Tick(i), 0, &[0u8; 256]).expect("a late item");
    }
    let snap = live.snapshot();
    let b = &snap.backfill.as_deref().expect("a backfill run").tracks[&track_id()];
    // sealed four at a time by the cap of 1024 bytes: fewer than four left open
    assert!(b.len() == 3000 && b.sealed_items() > 2996, "sealed {} of {}", b.sealed_items(), b.len());
    w.close(CloseAs::Closed).expect("close");
}
