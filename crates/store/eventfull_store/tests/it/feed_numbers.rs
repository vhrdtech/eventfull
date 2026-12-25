//! The track that holds the numbers a feed gave another track: noted when it is added, no lane, no put.

use eventfull_core::{EventsDef, FeedStretchOwned, ItemRef, LeftOut, LeftOutCause, RunId, StoreNote, TrackId};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Aborted, Catalogue, CloseAs, RunRefused, Store, StoreError, StoreOptions, StoreWriter};
use eventfull_time::Tick;
use shrink_wrap::traits::{DeserializeShrinkWrapOwned as _, SerializeShrinkWrapOwned as _};
use ww_tape::TrackDefOwned;

use crate::common;
use crate::live::options;

fn data() -> TrackDefOwned {
    common::track(1, 1, "link.rx", "a", EventsDef::INSTANTS)
}

fn numbers() -> TrackDefOwned {
    common::track(2, 1, "link.rx", "numbers", EventsDef::INSTANTS)
}

fn stretch() -> FeedStretchOwned {
    FeedStretchOwned {
        item: ItemRef {
            run: RunId { record: [3; 16], nonce: 1 },
            track: TrackId(7),
            ordinal: 40,
        },
        left_out: vec![
            LeftOut { cause: LeftOutCause::FellBehind, items: 12 },
            LeftOut { cause: LeftOutCause::Damaged, items: 1 },
        ],
    }
}

/// A run with the track of data and the one of its numbers, an item in each; the ids of both.
fn begin(store: &Store) -> (StoreWriter, TrackId, TrackId) {
    let mut w = store.begin_run(&common::run_record(1), options(1, 0)).expect("begin");
    w.add_clock(&common::clock(common::HOST, "host")).expect("clock");
    let (of, map) = (track_def_id(&data()), track_def_id(&numbers()));
    let mut items = w.add_events_track(&data()).expect("track");
    items.push(Tick(5), Tick(5), 0, &[1]).expect("push");
    let mut stretches = w.add_feed_numbers_track(&numbers(), of).expect("numbers");
    stretches.push(Tick(5), Tick(5), 0, &stretch().to_ww_bytes_owned().expect("encodes")).expect("push");
    (w, of, map)
}

fn refused(e: &StoreError, run: RunId, track: TrackId) -> bool {
    matches!(e, StoreError::Runs(RunRefused::OriginTrack { run: r, track: t }) if (*r, *t) == (run, track))
}

/// While it is written and after its close: a put of the numbers is refused, showing the run leaves them out, and no
/// list of tracks has them.
#[test]
fn the_numbers_of_a_feed_are_no_lane() {
    let dir = tempfile::tempdir().expect("scratch");
    let store = Store::open(&common::project_path(dir.path()), StoreOptions::deterministic()).expect("open");
    let (mut w, of, map) = begin(&store);
    let run = w.id();
    let hidden = |when: &str| {
        assert_eq!(store.own_tracks(run).expect("reads").into_iter().collect::<Vec<_>>(), [map], "{when}");
        let e = store.put(run, &[map], None, Aborted::Refuse).expect_err("no lane");
        assert!(refused(&e, run, map), "{when}: {e:?}");
        let mut catalogue = Catalogue::new();
        catalogue.refresh(&store, &[]).expect("reads");
        assert!(catalogue.tracks().get(map).is_none(), "{when}: listed");
        assert_eq!(store.set_current(run).expect("shows"), [of], "{when}");
        catalogue.refresh(&store, &[]).expect("reads");
        assert!(catalogue.tracks().get(of).is_some(), "{when}: the data is a lane");
    };
    hidden("while written");
    w.close(CloseAs::Closed).expect("close");
    hidden("closed");
}

/// The note and the stretches are there when the writer stopped without a close.
#[test]
fn a_run_without_its_close_has_the_numbers_of_its_feed() {
    let dir = tempfile::tempdir().expect("scratch");
    let path = common::project_path(dir.path());
    let store = Store::open(&path, StoreOptions::deterministic()).expect("open");
    let (w, of, map) = begin(&store);
    let run = w.id();
    drop(w);
    drop(store);
    let store = Store::open(&path, StoreOptions::deterministic()).expect("recovers");
    assert!(store.described(run).expect("reads").notes.contains(&StoreNote::FeedNumbers { map, of }));
    assert_eq!(store.own_tracks(run).expect("reads").into_iter().collect::<Vec<_>>(), [map]);
    let items = store.read_run(run).expect("reads").events.items(map, None).expect("items").items;
    let [item] = items.as_slice() else {
        panic!("one stretch: {items:?}")
    };
    assert_eq!(FeedStretchOwned::from_ww_bytes_owned(&item.payload).expect("decodes"), stretch());
}
