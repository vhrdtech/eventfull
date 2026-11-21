//! Repeats found in a track read back from a run, written as a track of another run and read back.

use eventfull_core::{Ends, EventsDef, RepeatedSequenceOwned};
use eventfull_store::{
    CloseAs, EventItem, ItemRule, Refused, RepeatOptions, RepeatRefused, RunOptions, StoreError, describe::track_def_id, find_repeats,
    write_repeats,
};
use eventfull_time::Tick;
use shrink_wrap::prelude::*;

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
        let t = Tick(1000 * (i as u64).cast_signed());
        w.push(1, t, t, *flags, payload).expect("push");
    }
    let done = w.close(CloseAs::Closed).expect("close");

    let read = common::read_dir(&done.dir.as_ref().expect("a folder").events())
        .items(track_def_id(&input), None)
        .expect("items");
    assert_eq!((read.items.len(), read.stopped), (frames.len(), None));
    let options = RepeatOptions {
        propagate_flags: true,
        compare_flags: true,
        ..RepeatOptions::new(4)
    };
    let found = find_repeats(&read.items, &options).expect("depth above 0");
    assert_eq!(found.len(), 50, "one repeat per burst");
    for (burst, r) in (0u8..50).zip(&found) {
        assert_eq!(r.sequence, [vec![0x10], vec![0x20, burst % 3]], "a poll and its answer");
        assert_eq!(r.cycles, u64::from(2 + burst % 4));
    }
    let flagged: Vec<u32> = (0u8..50).map(|b| u32::from(b % 5 == 0)).collect();
    assert_eq!(found.iter().map(|r| r.flags).collect::<Vec<_>>(), flagged);

    let output = common::track(1, 1, "bus.polls", "a", EventsDef { ends: Ends::Spans, flags: true });
    let mut w = common::start(root.path(), 2, RunOptions::deterministic());
    w.add_events_track(&output).expect("track");
    let handle = w.events.get_mut(&1).expect("the handle");
    assert_eq!(write_repeats(&read.items, &options, handle).expect("write"), found.len());
    let done = w.close(CloseAs::Closed).expect("close");

    let back = common::read_dir(&done.dir.as_ref().expect("a folder").events())
        .items(track_def_id(&output), None)
        .expect("items")
        .items;
    let back: Vec<_> = back
        .into_iter()
        .map(|i| (i.start, i.end, i.flags, RepeatedSequenceOwned::from_ww_bytes_owned(&i.payload).expect("decodes")))
        .collect();
    let want: Vec<_> = found
        .into_iter()
        .map(|r| (r.start, r.end, r.flags, RepeatedSequenceOwned { cycles: r.cycles, sequence: r.sequence }))
        .collect();
    assert_eq!(back, want);
}

/// B5: a destination of instants, or without flags when flags are asked for, is refused before any push.
#[test]
fn repeats_refuse_a_destination_that_cannot_take_them() {
    let root = tempfile::tempdir().expect("scratch");
    let polls: Vec<EventItem> = (0..6)
        .map(|i| EventItem {
            ordinal: i,
            start: i.cast_signed(),
            end: i.cast_signed(),
            flags: 0,
            payload: vec![(i % 2) as u8],
            suspect: false,
        })
        .collect();
    let instants = common::track(1, 1, "polls.instants", "a", EventsDef { ends: Ends::Instants, flags: true });
    let unflagged = common::track(2, 1, "polls.unflagged", "a", EventsDef { ends: Ends::Spans, flags: false });
    let mut w = common::start(root.path(), 3, RunOptions::deterministic());
    w.add_events_track(&instants).expect("track");
    w.add_events_track(&unflagged).expect("track");
    let flags = RepeatOptions { propagate_flags: true, ..RepeatOptions::new(2) };
    let refused = |r: Result<usize, StoreError>| match r {
        Err(StoreError::Refused(Refused::Repeat(RepeatRefused::Output { why, .. }))) => why,
        other => panic!("not refused: {other:?}"),
    };
    let out = w.events.get_mut(&1).expect("the handle");
    assert_eq!(refused(write_repeats(&polls, &RepeatOptions::new(2), out)), ItemRule::SpanOnInstants);
    let out = w.events.get_mut(&2).expect("the handle");
    assert_eq!(refused(write_repeats(&polls, &flags, out)), ItemRule::FlagsWithout);
    assert_eq!(write_repeats(&polls, &RepeatOptions::new(2), out).expect("no flags asked"), 1);
    let done = w.close(CloseAs::Closed).expect("close");
    let r = common::read_dir(&done.dir.as_ref().expect("a folder").events());
    assert_eq!(r.items(track_def_id(&instants), None).expect("items").items, vec![], "nothing pushed");
    let back = r.items(track_def_id(&unflagged), None).expect("items").items;
    assert_eq!(
        back.iter().map(|i| (i.start, i.end)).collect::<Vec<_>>(),
        vec![(0, 5)],
        "the last instant is the end tick"
    );
}
