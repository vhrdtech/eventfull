//! A track with holes through the module and back: items left out, items that came too late, a relation, and a feed that
//! begins in the middle of the run (FEED-10).
//!
//! An item's payload is its number in the run, so each says where it belongs whatever number it comes back with.

use std::sync::Arc;

use eventfull_core::{LeftOut, LeftOutCause, RunId, TrackId};
use eventfull_feed_store::{FeedNumbers, StoreSource, StoreTrack, StoredItem};
use eventfull_store::describe::track_def_id;
use eventfull_store::{Behind, CloseAs, EventItem, EventsOptions, EventsWriter, Placed, Pressure, Store, StoreWriter};
use eventfull_time::Tick;
use ww_tape::samples::Scalar;
use ww_tape::{
    EventsDef, ItemNum, RelationDefOwned, RelationIndex, RelationTarget, RelationValues, TrackDefOwned, TrackKindOwned, TrackNum,
};

use super::host::{Back, Feed, Halting, Stopped, request_of};
use super::made::{add_host_clock, begin, def, defined, memory};
use super::{Module, output, within};

/// The number of the track in the feed.
const TRACK: TrackNum = TrackNum::new(7);
/// How many items a reader in real time may be behind.
const BEHIND_MAX: u64 = 20;
/// Items that come back before the reader is kept waiting: fewer than [BEHIND_MAX].
const KEPT_UP: u64 = 15;
/// Items recorded while nobody reads: far more than [BEHIND_MAX].
const BURST: u64 = 500;
/// Items that come too late for the run.
const LATE: u64 = 3;

/// The value of the relation of item `number`: it goes up and down.
fn related(number: u64) -> u64 {
    number.wrapping_mul(7919) % 1000
}

/// A run while it is recorded: one track, each item final as it comes.
struct Numbered {
    writer: StoreWriter,
    track: Option<EventsWriter>,
    id: TrackId,
    /// The number of the next item
    next: u64,
}

impl Numbered {
    fn begin(store: &Store) -> Self {
        let mut writer = begin(store, "recorder");
        add_host_clock(&mut writer);
        let target = RelationTarget { run: [7; 16], track: ww_tape::TrackId::new(99) };
        let def = TrackDefOwned {
            relations: vec![RelationDefOwned {
                name: "parent".into(),
                target: Some(target),
                values: RelationValues::Stored,
                monotone: false,
                index: RelationIndex::None,
            }],
            ..def(1, "numbered", Scalar::U8, TrackKindOwned::Events(EventsDef::INSTANTS))
        };
        let in_order = EventsOptions { window: Some(0), ..EventsOptions::default() };
        let track = writer.add_events_track_with(&def, in_order).expect("a track");
        Self { writer, track: Some(track), id: track_def_id(&def), next: 0 }
    }

    fn push(&mut self, at: u64, number: u64) {
        let at = Tick(i64::try_from(at).expect("small"));
        let track = self.track.as_mut().expect("the run is open");
        track.push_related(at, at, 0, &number.to_le_bytes(), &[related(number)]).expect("an item");
    }

    /// Records `count` items more.
    fn record(&mut self, count: u64) {
        for number in self.next..self.next + count {
            self.push(1000 + number * 10, number);
        }
        self.next += count;
    }

    /// Records [LATE] items from before the first one: the run does not take them.
    fn record_late(&mut self) {
        (0..LATE).for_each(|i| self.push(i, u64::MAX - i));
    }

    fn close(&mut self) {
        self.track = None;
        self.writer.close(CloseAs::Closed).expect("the run closes");
    }
}

/// The numbers of the items in track `id` of `copy`, whose first is item `first` of the run. Each has its time, its
/// relation and its place in `numbers`.
fn came_back(store: &Store, copy: RunId, id: TrackId, numbers: &FeedNumbers, first: u64) -> Vec<u64> {
    let held = store.read_relations(copy).expect("a run to read");
    let read = held.run().chain_of(id).items(id, None).expect("the track reads");
    assert!(read.stopped.is_none(), "every item reads");
    let relations = held.relations(id).expect("the relations read");
    let check = |item: &EventItem| {
        let number = u64::from_le_bytes(item.payload.as_slice().try_into().expect("8 bytes"));
        assert_eq!(item.start, i64::try_from(1000 + number * 10).expect("small"), "item {number} has its time");
        let stored = StoredItem::Here(ItemNum::new(item.ordinal));
        assert_eq!(numbers.stored_item(ItemNum::new(number - first)), stored, "where item {number} is");
        let name = relations.name(Placed::Run(item.ordinal)).expect("the item is there");
        assert_eq!(relations.value(&name, 0).expect("it reads"), Some(related(number)), "item {number}");
        number
    };
    read.items.iter().map(check).collect()
}

/// Feeds a run from item `first` on. The reader keeps up at first, then falls behind once.
async fn with_a_hole(first: u64) {
    let (from, into) = (memory(), memory());
    let mut run = Numbered::begin(&from);
    run.record(first + KEPT_UP);
    run.record_late();
    let track = StoreTrack {
        number: TRACK,
        run: run.writer.id(),
        id: run.id,
        first_item: ItemNum::new(first),
        known_to: None,
    };
    let module = Module::start().await;
    let request = request_of(&[track], output(first, 1));
    let (carrier, answer) = module.attach(&request).await.expect("the module attaches");
    assert_eq!(answer.go_on, vec![], "a module holds nothing of a new feed");
    let pressure = Pressure::RealTime { behind_max: Behind::Items(BEHIND_MAX) };
    let source = StoreSource::new(Arc::clone(&from), vec![track], pressure);
    let mut feed = Feed::of(source, &into, request, &answer, Halting::new(carrier, u64::MAX));
    let kept_up = Back { frames: usize::try_from(KEPT_UP).expect("small"), values: 0 };
    assert_eq!(within(feed.go(Some(kept_up))).await, Stopped::Back);
    assert_eq!(feed.back(), kept_up, "from the first item asked for on");
    run.record(BURST);
    run.close();
    assert_eq!(within(feed.go(None)).await, Stopped::Over);
    let copy = feed.copy();
    assert_eq!(feed.late_items(TRACK), Some(LATE), "the app hears how many came too late");
    feed.close_whole();
    assert_eq!(defined(&into, copy, run.id), defined(&from, run.writer.id(), run.id), "the relation comes back too");

    // the output counts from 0, whatever item the input begins at
    let numbers = FeedNumbers::read(&into, copy, run.id).expect("the numbers of the copy");
    let came = came_back(&into, copy, run.id, &numbers, first);
    one_hole(came, &numbers, first);
}

/// The items `came` are all of those from `first` on but one hole, which `numbers` names.
fn one_hole(mut came: Vec<u64>, numbers: &FeedNumbers, first: u64) {
    let last = first + KEPT_UP + BURST - 1;
    let after = came.split_off(came.len().min(usize::try_from(KEPT_UP).expect("small")));
    assert_eq!(came, (first..first + KEPT_UP).collect::<Vec<_>>(), "all of it while the reader kept up");
    let goes_on = *after.first().expect("the newest item at least");
    assert_eq!(after, (goes_on..=last).collect::<Vec<_>>(), "then the newest, and no hole after it");

    let [hole] = numbers.missing() else {
        panic!("one hole: {:?}", numbers.missing());
    };
    let items = goes_on - first - KEPT_UP;
    assert!(items > 0, "the reader fell behind");
    assert_eq!((hole.before.get(), hole.first_item.get(), hole.items), (KEPT_UP, KEPT_UP, items));
    assert_eq!(hole.left_out, vec![LeftOut { cause: LeftOutCause::FellBehind, items }], "and why");
}

#[tokio::test]
async fn items_left_out_are_a_hole_in_what_comes_back() {
    with_a_hole(0).await;
}

#[tokio::test]
async fn a_feed_from_a_later_item_on_comes_back_from_item_0_with_its_hole() {
    with_a_hole(30).await;
}
