//! Stamps where the store changes between a lane's track and its stamp: no stamp is newer than the items it stands for.

use std::cell::RefCell;

use eventfull_core::{RunId, TrackId};
use eventfull_time::{ClockKey, Tick, TickSpan};
use exact_units::Nanos;

use super::*;
use crate::store::tests::{instants_track, live_writer, live_writer_in};
use crate::timeline::TimelineTrack;
use crate::{Aborted, Apart, CloseAs, EventsChain, Follow, LaneTrack, LiveClock, LiveLog, MemoryBound, RunOptions, StoreOptions};

const NOW: Nanos<u64> = Nanos::new(0);

thread_local! {
    /// What this thread runs once, after the next lane's track is taken and before its stamp is made.
    static BETWEEN: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
}

pub(super) fn between() {
    let run = BETWEEN.with(RefCell::take);
    if let Some(run) = run {
        run();
    }
}

fn track_id() -> TrackId {
    crate::describe::track_def_id(&instants_track(1, "rx"))
}

/// The track's one part of an answer over the closed run's last items, asked with `stamp`.
fn ask(lanes: &LaneItems, stamp: Option<LaneStamp>) -> LanePart {
    let lane = LaneAsk { lane: LaneTrack::of(track_id()), stamp };
    let last = TickSpan::new(Tick(90), Tick(100)).expect("ordered");
    let page = lanes
        .ask(
            &ItemsAsk {
                lanes: vec![lane],
                apart: Apart::new(),
                ranges: LaneRanges::Of(vec![ClockRanges { clock: ClockKey(1), ranges: vec![last] }]),
            },
            NOW,
        )
        .expect("answered");
    assert_eq!(page.next, None, "one page");
    page.parts.into_iter().next().expect("the lane")
}

fn whole(part: &LanePart) -> LaneStamp {
    match part.end {
        Some(LaneEnd::Whole(stamp)) => stamp,
        ref end => panic!("not whole: {end:?}"),
    }
}

/// 4 KiB that no codec makes small.
fn noise(n: i64) -> Vec<u8> {
    (0..128i64).flat_map(|i| *blake3::hash(&(n * 128 + i).to_le_bytes()).as_bytes()).collect()
}

/// The oldest pieces of a closed run in memory are dropped right between the track and its stamp, the entry of it not made yet, so
/// the version does not say so; the ranges asked lie past them. The stamp is that of the track taken, and no longer stands. (Where a
/// range needs what was dropped, the read refuses and the lane is taken again.)
#[test]
fn a_drop_between_a_track_and_its_stamp_is_not_in_the_stamp() {
    let store = Store::memory(StoreOptions::deterministic(), MemoryBound::dropping(1 << 20)).expect("memory");
    let options = RunOptions { chunk_items: 4, ..RunOptions::deterministic() };
    let (mut writer, track) = live_writer_in(&store, options, EventsChain::Pieces);
    for t in 0..100 {
        track.borrow_mut().push(Tick(t), Tick(t), 0, &noise(t)).expect("push");
    }
    drop(track);
    let run = writer.close(CloseAs::Closed).expect("closed").id;
    store.put(run, &[track_id()], None, Aborted::Refuse).expect("put");
    let lanes = store.lane_items(LaneItemsLimits::default());
    let before = ask(&lanes, None);
    assert_eq!((before.items.len(), before.holes.len()), (10, 0));
    let held = store.timeline().expect("timeline").track(track_id()).expect("track");
    let said = mark(&held);

    let (inner, version) = (Arc::clone(&lanes.inner), store.project().version());
    let drops = move || {
        let was = inner.run_stamp(run);
        inner.project.inner().ring().expect("in memory").drop_before(run, 50).expect("dropped");
        assert_ne!(inner.run_stamp(run), was, "a piece of the closed run was dropped");
    };
    BETWEEN.with(|b| b.replace(Some(Box::new(drops))));
    let taken = ask(&lanes, None);
    assert!(BETWEEN.with(|b| b.borrow().is_none()), "the drop came between");
    assert_eq!(store.project().version(), version, "no entry says so yet");
    assert_eq!((&taken.items, &taken.holes), (&before.items, &before.holes));
    assert_eq!(whole(&taken), whole(&before), "a track taken before the drop has the stamp of before");

    let after = ask(&lanes, Some(whole(&taken)));
    assert_ne!(whole(&after), whole(&taken), "read again");
    assert_eq!(after.items, before.items);
    assert_eq!(mark(&held), said, "the mark of a track held moved");
    assert_ne!(mark(&store.timeline().expect("timeline").track(track_id()).expect("track")), said);
}

/// What `track` says its items are.
fn mark(track: &TimelineTrack) -> u64 {
    use std::hash::Hasher;
    let mut h = std::hash::DefaultHasher::new();
    track.mark(&mut h);
    h.finish()
}

/// A run another process writes is closed and written on, with a follower's track of it taken before: the track held says the same
/// as before, and no track of the later session says what it says, though the follower counts its changes from 0 again.
#[test]
fn a_followed_run_closed_after_its_track_was_taken_leaves_its_mark() {
    for items in 1..=6 {
        let root = tempfile::tempdir().expect("scratch");
        let path = root.path().join("p.wwt");
        let store = Store::open(&path, StoreOptions::deterministic()).expect("store");
        let logged = || {
            let live_log = LiveLog { clock: LiveClock::Manual(Arc::default()), ..LiveLog::default() };
            RunOptions {
                live_log: Some(live_log),
                chunk_items: 2,
                ..RunOptions::deterministic()
            }
        };
        let (mut writer, track) = live_writer(&store, logged());
        let run: RunId = writer.id();
        for t in 0..items {
            track.borrow_mut().push(Tick(t), Tick(t), 0, b"x").expect("push");
        }
        store.put(run, &[track_id()], None, Aborted::Refuse).expect("put");
        store.project().flush().expect("flush");
        let reader = Store::open_read(&path, StoreOptions::deterministic(), Follow::OnRefresh).expect("open to read");
        let now = || reader.timeline().expect("timeline").track(track_id()).expect("track");
        let names = |t: &Arc<TimelineTrack>| t.items(None).expect("items").items.into_iter().map(|i| i.name).collect::<Vec<_>>();

        let held = now();
        let (said, held_names) = (mark(&held), names(&held));
        let mut later = vec![];
        drop(track);
        writer.close(CloseAs::Closed).expect("closed");
        drop(writer);
        store.project().flush().expect("flush");
        reader.refresh().expect("refresh");
        later.push(now());
        let again = store.reopen(run, logged()).expect("reopened");
        store.project().flush().expect("flush");
        reader.refresh().expect("refresh");
        later.push(now());
        let mut track = again.track_number(track_id()).and_then(|n| again.events(n)).expect("the track");
        for t in 0..3 {
            track.push(Tick(100 + t), Tick(100 + t), 0, b"y").expect("push");
            store.project().flush().expect("flush");
            reader.refresh().expect("refresh");
            later.push(now());
        }
        assert_eq!(mark(&held), said, "{items} items: the mark of a track held moved");
        for (n, t) in later.iter().enumerate() {
            let is_same = names(t) == held_names;
            assert!(is_same || mark(t) != said, "{items} items: other items under one mark, step {n}");
        }
    }
}
