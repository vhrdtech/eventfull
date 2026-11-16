//! The live log: slow tracks' open items reach a reader in another process, and outlive a writer that stops.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use eventfull_store::{EventItem, LiveClock, LiveLog, OpenFiles, ReadMode, ResultFollower, ResultOptions, ResultReader, ResultWriter};
use eventfull_time::Tick;
use proptest::prelude::*;

use crate::live::{cache, options, track_id, writer};

const LATENCY: Duration = Duration::from_millis(50);

/// A writer whose live log runs on a clock the test moves.
fn logged(root: &std::path::Path, seed: u64, chunk: u32, window: u32) -> (ResultWriter, Arc<AtomicU64>) {
    let clock = Arc::new(AtomicU64::new(0));
    let mut o: ResultOptions = options(chunk, window);
    o.live_log = Some(LiveLog { latency: LATENCY, clock: LiveClock::Manual(Arc::clone(&clock)) });
    (writer(root, seed, o), clock)
}

fn advance(clock: &AtomicU64, by: Duration) {
    clock.fetch_add(u64::try_from(by.as_nanos()).expect("short"), Ordering::Release);
}

fn files() -> Arc<OpenFiles> {
    OpenFiles::new(std::num::NonZeroUsize::new(4).expect("4"))
}

fn followed(f: &ResultFollower) -> Vec<EventItem> {
    let snap = f.snapshot();
    let Some(t) = snap.tracks.get(&track_id()) else { return Vec::new() };
    let read = t.items(None, &cache()).expect("items");
    assert_eq!(read.stopped, None);
    read.items
}

fn written(w: &ResultWriter) -> Vec<EventItem> {
    w.live().snapshot().tracks[&track_id()].items(None, &cache()).expect("items").items
}

#[test]
fn a_slow_tracks_items_reach_a_follower_before_their_chunk() {
    let root = tempfile::tempdir().expect("scratch");
    let (mut w, clock) = logged(root.path(), 21, 16, 4);
    let mut f = ResultFollower::new(w.dir(), files());
    for i in 0..3i64 {
        w.push(1, Tick(i * 10), Tick(i * 10), 1, &[i as u8]).expect("push");
    }
    f.refresh().expect("refresh");
    assert_eq!(followed(&f), [], "the log waits for half the latency");
    advance(&clock, LATENCY / 2);
    w.tick().expect("tick");
    assert!(f.refresh().expect("refresh"));
    assert_eq!(followed(&f), written(&w));
    assert_eq!(followed(&f).len(), 3);
    // slow on: every push, seal and tick keeps the follower level with the writer once the log is written
    for i in 3..100i64 {
        w.push(1, Tick(i * 10 - (i % 3)), Tick(i * 10 - (i % 3)), 0, &[i as u8]).expect("push");
        advance(&clock, LATENCY);
        w.tick().expect("tick");
        f.refresh().expect("refresh");
        assert_eq!(followed(&f), written(&w), "after item {i}");
    }
}

#[test]
fn a_fast_track_stops_logging_and_starts_again_when_it_slows() {
    let root = tempfile::tempdir().expect("scratch");
    let (mut w, clock) = logged(root.path(), 22, 8, 2);
    let mut f = ResultFollower::new(w.dir(), files());
    // ten items at once: the first chunk fills within the latency, the log switches off
    for i in 0..10i64 {
        w.push(1, Tick(i), Tick(i), 0, b"fast").expect("push");
    }
    advance(&clock, LATENCY / 2);
    w.tick().expect("tick");
    f.refresh().expect("refresh");
    assert_eq!(followed(&f), written(&w)[..8], "the open items are not logged any more");
    // then nothing for a while: the open chunk is old, the log switches on with every open item
    advance(&clock, LATENCY);
    w.tick().expect("tick");
    f.refresh().expect("refresh");
    assert_eq!(followed(&f), written(&w));
    assert_eq!(followed(&f).len(), 10);
}

#[test]
fn a_writer_that_stops_leaves_its_logged_items_to_read() {
    let root = tempfile::tempdir().expect("scratch");
    let (mut w, clock) = logged(root.path(), 23, 16, 0);
    for i in 0..40i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
        advance(&clock, LATENCY);
        w.tick().expect("tick");
    }
    let want = written(&w);
    let dir = w.dir().clone();
    // no finish: the pieces stay partial, as after a kill
    drop(w);
    let r = ResultReader::open(&dir, ReadMode::Prefix).expect("open");
    let sealed = r.events.items(track_id(), None).expect("items").items;
    assert_eq!(sealed.len(), 32, "two chunks sealed");
    let (first, open) = r.events.unsealed(track_id()).expect("logged items");
    assert_eq!(first, 32);
    assert_eq!(open.starts, (32..40).collect::<Vec<i64>>());
    let mut all = sealed;
    open.items(first, None, &mut all);
    assert_eq!(all, want);
}

#[test]
fn a_finished_result_reads_the_same_with_or_without_the_log() {
    let root = tempfile::tempdir().expect("scratch");
    let other = tempfile::tempdir().expect("scratch");
    let (mut w, clock) = logged(root.path(), 24, 8, 2);
    let mut plain = writer(other.path(), 24, options(8, 2));
    for i in 0..50i64 {
        w.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
        plain.push(1, Tick(i), Tick(i), 0, &[i as u8]).expect("push");
        advance(&clock, LATENCY / 4);
        w.tick().expect("tick");
    }
    let (a, b) = (w.finish().expect("finish"), plain.finish().expect("finish"));
    let ra = ResultReader::open(&a.dir, ReadMode::Prefix).expect("open");
    let rb = ResultReader::open(&b.dir, ReadMode::Prefix).expect("open");
    assert_eq!(ra.events.items(track_id(), None).expect("items"), rb.events.items(track_id(), None).expect("items"));
    assert_eq!(ra.events.unsealed(track_id()), None, "everything is sealed at the finish");
    let rs = ResultReader::open(&a.dir, ReadMode::Salvage).expect("salvage");
    assert_eq!(rs.events.items(track_id(), None).expect("items").items.len(), 50);
    assert_eq!(rs.events.unsealed(track_id()), None);
}

#[test]
fn tracks_on_several_clocks_are_logged_in_one_block() {
    let root = tempfile::tempdir().expect("scratch");
    let (mut w, clock) = logged(root.path(), 26, 16, 4);
    let dev = w.add_clock(&crate::common::clock(crate::common::DEV, "dev")).expect("clock");
    let def = crate::common::track(2, dev, "tx", "b", eventfull_core::EventsDef::INSTANTS);
    let id = eventfull_store::describe::track_def_id(&def);
    w.add_events_track(&def).expect("track");
    let mut f = ResultFollower::new(w.dir(), files());
    // the tracks' marks go first, then a block whose first record is on the later clock
    advance(&clock, LATENCY / 2);
    w.tick().expect("tick");
    w.push(2, Tick(7), Tick(7), 0, b"dev").expect("push");
    w.push(1, Tick(3), Tick(3), 1, b"host").expect("push");
    advance(&clock, LATENCY / 2);
    w.tick().expect("tick");
    f.refresh().expect("refresh");
    assert_eq!(followed(&f), written(&w));
    let snap = f.snapshot();
    assert_eq!(snap.tracks[&id].items(None, &cache()).expect("items").items.len(), 1);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 32, ..ProptestConfig::default() })]

    /// Items now and then, time passing between them by any amount: after the latency and a tick, a follower holds
    /// exactly what the writer holds, sealed or not.
    #[test]
    fn a_follower_is_level_with_the_writer_after_each_latency(
        chunk in 1u32..10,
        window in 0u32..4,
        steps in prop::collection::vec((0i64..30, 0u64..120, 1usize..4), 1..120),
    ) {
        let root = tempfile::tempdir().expect("scratch");
        let (mut w, clock) = logged(root.path(), 25, chunk, window);
        let mut f = ResultFollower::new(w.dir(), files());
        let mut at = 0i64;
        for (jitter, wait_ms, burst) in steps {
            for _ in 0..burst {
                at += 10;
                let start = at - jitter;
                // late items go to the backfill result, not followed here; the deepest refuses
                match w.push(1, Tick(start), Tick(start), 0, &start.to_le_bytes()) {
                    Ok(()) | Err(eventfull_store::StoreError::Refused(eventfull_store::Refused::BadItem {
                        why: eventfull_store::ItemRule::TooLate, ..
                    })) => {}
                    Err(e) => panic!("push: {e}"),
                }
            }
            advance(&clock, Duration::from_millis(wait_ms));
            w.tick().expect("tick");
            advance(&clock, LATENCY);
            w.tick().expect("tick");
            f.refresh().expect("refresh");
            prop_assert_eq!(followed(&f), written(&w));
        }
    }
}
