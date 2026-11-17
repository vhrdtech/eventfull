//! Repeats found in a track read back from a run, written as a track of another run and read back.

use eventfull_core::{Ends, EventsDef};
use eventfull_store::{RepeatOptions, RunOptions, describe::track_def_id, find_repeats, write_repeats};
use eventfull_time::Tick;

use crate::common;

#[test]
fn repeats_of_a_written_track_round_trip_as_a_track() {
    let root = tempfile::tempdir().expect("scratch");
    // polls answered alike, each burst of polls broken by one distinct frame
    let input = common::track(1, 1, "bus.frames", "a", EventsDef { ends: Ends::Instants, flags: true });
    let mut w = common::start(root.path(), 1, RunOptions::deterministic());
    w.add_events_track(&input).expect("track");
    let mut frames = vec![];
    for burst in 0u8..50 {
        for _ in 0..(2 + burst % 4) {
            frames.extend([(vec![0x10], 0), (vec![0x20, burst % 3], u32::from(burst % 5 == 0))]);
        }
        frames.push((vec![0xff, burst], 0));
    }
    for (i, (payload, flags)) in frames.iter().enumerate() {
        let t = Tick(1000 * i as i64);
        w.push(1, t, t, *flags, payload).expect("push");
    }
    let done = w.finish().expect("finish");

    let read = common::read_dir(&done.dir.events()).items(track_def_id(&input), None).expect("items");
    assert_eq!((read.items.len(), read.stopped), (frames.len(), None));
    let options = RepeatOptions {
        depth: 4,
        propagate_flags: true,
        compare_flags: true,
        unit_payload: false,
    };
    let found = find_repeats(&read.items, &options);
    assert_eq!(found.len(), 50, "one repeat per burst");
    assert!(found.iter().all(|r| r.payload == [0x10]), "every repeat starts on a poll");
    let flagged: Vec<u32> = (0u8..50).map(|b| u32::from(b % 5 == 0)).collect();
    assert_eq!(found.iter().map(|r| r.flags).collect::<Vec<_>>(), flagged);

    let output = common::track(1, 1, "bus.polls", "a", EventsDef { ends: Ends::Spans, flags: true });
    let mut w = common::start(root.path(), 2, RunOptions::deterministic());
    w.add_events_track(&output).expect("track");
    let handle = w.events.get_mut(&1).expect("the handle");
    assert_eq!(write_repeats(&read.items, &options, handle).expect("write"), found.len());
    let done = w.finish().expect("finish");

    let back = common::read_dir(&done.dir.events()).items(track_def_id(&output), None).expect("items").items;
    let back: Vec<_> = back.into_iter().map(|i| (i.start, i.end, i.flags, i.payload)).collect();
    let want: Vec<_> = found.into_iter().map(|r| (r.start, r.end, r.flags, r.payload)).collect();
    assert_eq!(back, want);
}
