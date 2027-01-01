//! The late items of a run of another PC (CORE-278): the times of all their chunks come in one request.

use eventfull_core::{RunId, TrackId};
use eventfull_store::{Aborted, CloseAs, LateRead, RunOptions, Store, StoreOptions};
use eventfull_time::{Tick, TickSpan};

use crate::project::{begin_packets, noise, packets_id};
use crate::{PROJECT, World};

/// Late items, and those of a chunk.
const LATE: i64 = 6_000;
const CHUNK: u32 = 100;

/// Writes a run of items every 1,000 ticks, then [LATE] late ones between them.
fn write(folder: &std::path::Path) -> (RunId, TrackId) {
    let store = Store::open(&folder.join(PROJECT), StoreOptions::deterministic()).expect("a store");
    let options = RunOptions { chunk_items: CHUNK, window: 0, ..RunOptions::deterministic() };
    let (mut w, mut packets) = begin_packets(&store, options);
    let track = packets_id();
    for i in (0..=LATE).map(|i| i * 1_000).chain((0..LATE).map(|i| i * 1_000 + 500)) {
        packets.push(Tick(i), Tick(i), 0, &noise(i as u64, 24)).expect("push");
    }
    drop(packets);
    let run = w.close(CloseAs::Closed).expect("close").id;
    store.put(run, &[track], None, Aborted::Refuse).expect("put");
    store.project().flush().expect("on disk");
    (run, track)
}

#[test]
fn the_times_of_late_items_come_in_one_request() {
    let (world, (run, track)) = World::new(write);
    world.home.take_ranges(1024);
    let store = world.remote();
    let none = LateRead::Chunks { max: 0, first: TickSpan::instant(Tick(0)) };
    let late = store.late(run, track, none).expect("late items").expect("some");
    assert_eq!((late.len(), late.unread()), (0, LATE as u64), "counted from the index");
    let before = world.home.requests().len();
    let late = store.late(run, track, LateRead::Whole).expect("late items").expect("some");
    assert!(late.is_whole());
    assert_eq!(late.len(), LATE as u64);
    let asked = world.home.requests().split_off(before);
    assert_eq!(asked.len(), 1, "{asked:?} for {} chunks", LATE as u64 / u64::from(CHUNK));
}
