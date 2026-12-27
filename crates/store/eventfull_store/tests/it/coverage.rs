//! Up to where a run's writer says it has written: by track, by clock, and the live edge made of both (FEED-7).

use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use eventfull_core::{EventsDef, RunId, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{CloseAs, EventsWriter, MemoryBound, OpenItems, Pressure, RunCursor, Store, StoreOptions, StoreWriter};
use eventfull_time::{ClockKey, Tick};

use crate::common::{self, DEV, HOST};
use crate::live::options;

/// A run in memory with two tracks on the host clock and one on the device's.
struct Run {
    store: Arc<Store>,
    writer: StoreWriter,
    tracks: Vec<(TrackId, EventsWriter)>,
}

impl Run {
    fn begin() -> Self {
        let store = Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store"));
        let mut writer = store.begin_run(&common::run_record(1), options(4, 0)).expect("begin");
        writer.add_clock(&common::clock(HOST, "host")).expect("clock");
        writer.add_clock(&common::clock(DEV, "dev")).expect("clock");
        let mut run = Self { store, writer, tracks: Vec::new() };
        for clock in [1, 1, 2] {
            run.add(clock);
        }
        run
    }

    /// One track more, on the clock numbered `clock`.
    fn add(&mut self, clock: u32) {
        let number = u32::try_from(self.tracks.len()).expect("few") + 1;
        let def = common::track(number, clock, &format!("track.{number}"), "a", EventsDef::INSTANTS);
        let items = self.writer.add_events_track(&def).expect("a track");
        self.tracks.push((track_def_id(&def), items));
    }

    fn id(&self, track: usize) -> TrackId {
        self.tracks.get(track).expect("a track of the run").0
    }

    fn run(&self) -> RunId {
        self.writer.id()
    }

    fn cover(&self, track: usize, t: i64) {
        self.writer.cover_track_to(self.id(track), Tick(t));
    }

    fn edge(&self, clock: ClockKey) -> Option<i64> {
        self.store.covered(self.run(), clock).map(|t| t.0)
    }

    /// Up to where a cursor over all tracks says each is complete, once it gave what there is.
    fn complete(&self) -> Vec<Option<i64>> {
        let tracks: Vec<(TrackId, u64)> = self.tracks.iter().map(|(id, _)| (*id, 0)).collect();
        let mut cursor = RunCursor::new(Arc::clone(&self.store), self.run(), &tracks, Pressure::Everything).expect("a cursor");
        let mut cx = Context::from_waker(Waker::noop());
        while let Poll::Ready(given) = cursor.poll_next(&mut cx, OpenItems::Take) {
            if given.expect("the cursor reads").is_none() {
                break;
            }
        }
        tracks.iter().map(|(id, _)| cursor.complete_to(*id).map(|t| t.0)).collect()
    }
}

#[test]
fn what_is_said_of_a_track_reaches_no_other() {
    let run = Run::begin();
    run.cover(0, 100);
    assert_eq!(run.complete(), [Some(100), None, None], "one track");
    run.writer.end_track(run.id(0));
    assert_eq!(run.complete(), [Some(100), None, None], "its end says nothing more");
    run.writer.cover_to(&common::clock(HOST, "host"), Tick(60));
    assert_eq!(run.complete(), [Some(100), Some(60), None], "the later of both, on the clock said");
    run.writer.cover_to(&common::clock(HOST, "host"), Tick(150));
    assert_eq!(run.complete(), [Some(150), Some(150), None], "the app vouches for the whole run");
    run.cover(0, 20);
    assert_eq!(run.complete(), [Some(150), Some(150), None], "it never goes back");
}

#[test]
fn a_track_added_later_is_complete_to_nothing() {
    let mut run = Run::begin();
    run.cover(0, 100);
    run.cover(1, 100);
    run.add(1);
    assert_eq!(run.edge(HOST), Some(100), "the edge for drawing does not go back");
    assert_eq!(run.complete(), [Some(100), Some(100), None, None], "and promises nothing for the new track");
    run.cover(0, 200);
    run.cover(1, 200);
    assert_eq!(run.edge(HOST), Some(100), "the new track holds it");
    run.cover(3, 150);
    assert_eq!(run.edge(HOST), Some(150), "until something is said of it");
}

#[test]
fn the_live_edge_is_the_least_of_the_tracks_that_go_on() {
    let run = Run::begin();
    assert_eq!((run.edge(HOST), run.edge(DEV)), (None, None), "nothing said");
    run.cover(0, 100);
    assert_eq!(run.edge(HOST), None, "a track of which nothing is said holds it back");
    run.cover(2, 7);
    assert_eq!((run.edge(HOST), run.edge(DEV)), (None, Some(7)), "a clock has the tracks on it");
    run.cover(1, 40);
    assert_eq!(run.edge(HOST), Some(40), "the least");
    run.writer.end_track(run.id(1));
    assert_eq!(run.edge(HOST), Some(100), "a track that ended holds nothing back");
    run.writer.end_track(run.id(0));
    assert_eq!(run.edge(HOST), Some(100), "it stays once every track ended");
    run.writer.cover_to(&common::clock(HOST, "host"), Tick(500));
    assert_eq!(run.edge(HOST), Some(500), "what is said of the whole run");
    run.writer.cover_track_to(TrackId(0xdead), Tick(9_000));
    run.writer.end_track(TrackId(0xdead));
    assert_eq!(run.edge(HOST), Some(500), "no track of the run");
}

#[test]
fn how_far_a_track_is_written_is_read_whatever_the_others_say() {
    let run = Run::begin();
    let of = |track: usize, clock| run.store.covered_of(run.run(), run.id(track), clock).map(|t| t.0);
    assert_eq!(of(0, HOST), None, "nothing said");
    run.cover(0, 100);
    assert_eq!((of(0, HOST), of(1, HOST), run.edge(HOST)), (Some(100), None, None));
    run.cover(1, 40);
    assert_eq!((of(0, HOST), run.edge(HOST)), (Some(100), Some(40)));
    run.writer.cover_to(&common::clock(HOST, "host"), Tick(150));
    assert_eq!((of(0, HOST), of(1, HOST)), (Some(150), Some(150)), "what is said of the whole run");
    assert_eq!((of(2, HOST), of(0, DEV)), (None, None), "a clock the track does not count");
}

/// A run taken again has its tracks already, of which its writer said nothing yet.
#[test]
fn a_reopened_run_is_covered_by_track() {
    let mut run = Run::begin();
    let ids: Vec<TrackId> = (0..3).map(|t| run.id(t)).collect();
    for (_, items) in &mut run.tracks {
        items.push(Tick(1), Tick(1), 0, b"x").expect("an item");
    }
    let id = run.run();
    run.tracks.clear();
    run.writer.close(CloseAs::Closed).expect("closes");
    let again = run.store.reopen(id, options(4, 0)).expect("reopens");
    let edge = || run.store.covered(id, HOST).map(|t| t.0);
    let [one, two, _] = ids.as_slice() else { panic!("three tracks") };
    again.cover_track_to(*one, Tick(50));
    assert_eq!(edge(), None, "the other track holds it back");
    again.cover_track_to(*two, Tick(30));
    assert_eq!(edge(), Some(30), "the least of both");
}

/// What a relation points into is read on where a run being written grew.
#[test]
fn relations_held_are_read_on_as_the_run_grows() {
    let mut run = Run::begin();
    let id = run.run();
    let count = |held: &eventfull_store::HeldRelations, track: TrackId| {
        let chain = held.run().chain_of(track);
        chain.items(track, None).expect("reads").items.len()
    };
    let track = run.id(0);
    let push = |run: &mut Run, at: i64| {
        let items = &mut run.tracks.first_mut().expect("a track").1;
        items.push(Tick(at), Tick(at), 0, b"x").expect("an item");
        items.seal().expect("sealed");
    };
    push(&mut run, 1);
    let mut held = run.store.read_relations(id).expect("reads");
    let before = count(&held, track);
    push(&mut run, 2);
    push(&mut run, 3);
    run.store.refresh_relations(&mut held).expect("reads on");
    assert_eq!((before, count(&held, track)), (1, 3), "the items sealed since");
}
