//! Where a lane's jumps go (TL-27): the items nearest a window on an event lane, the blocks between gaps on a series
//! lane.

use eventfull_datagen::series::Stretch;
use eventfull_samples::series::stretches_run;
use eventfull_samples::store::SampleStore;
use eventfull_time::{FloatSecs, Tick};
use eventfull_view::events::EventLayers;
use eventfull_view::jump::{Neighbours, event_neighbours, series_blocks, series_neighbours};
use eventfull_view::series::SeriesTrack;

use crate::span;

/// The item starts nearest each window are the last before it and the first at or after its end, as a walk over every
/// item finds them; none past either end of the track.
#[test]
fn an_event_lane_jumps_to_the_items_nearest_the_window() {
    let s = SampleStore::new(5).expect("sample store");
    let frames = s.tracks[0];
    let run = s.store.read_run(s.run).expect("the run reads");
    let reads = run.chain_of(frames).event_reads(frames).expect("event reads");
    let starts: Vec<i64> = reads.iter_times(0..reads.end_ordinal()).map(|t| t.expect("an item reads").start).collect();
    let (first, last) = (*starts.first().expect("items"), *starts.last().expect("items"));
    let walk = |lo: i64, hi: i64| Neighbours {
        before: starts.iter().rev().find(|t| **t < lo).copied().map(Tick),
        after: starts.iter().find(|t| **t >= hi).copied().map(Tick),
    };
    let mid = *starts.get(starts.len() / 2).expect("items");
    for (lo, hi) in [
        (mid, mid + 1_000_000),
        (mid - 50_000_000, mid + 50_000_000),
        (first - 10, first),
        (first, last + 1),
    ] {
        let got = event_neighbours(EventLayers::One(&reads), span(lo, hi)).expect("reads");
        assert_eq!(got, walk(lo, hi), "window {lo}..{hi}");
    }
    let all = event_neighbours(EventLayers::One(&reads), span(first, last + 1)).expect("reads");
    assert_eq!(all, Neighbours::default(), "every item in the window: nowhere to go");
    let past = event_neighbours(EventLayers::One(&reads), span(last + 1, last + 2)).expect("reads");
    assert_eq!(past, Neighbours { before: Some(Tick(last)), after: None });
}

/// 1 ms between samples on the nanosecond clock.
const PERIOD_NS: i64 = 1_000_000;

fn stretch(start_s: Option<f64>, n: usize, per_count: (u32, u32)) -> Stretch {
    Stretch { start: start_s.map(FloatSecs::of), per_count, counts: vec![1; n] }
}

/// A rescale and a restart just after the next sample's tick start no block; a restart after missing samples does. The
/// next jump goes to the first block starting at or past the window's end, the previous to the last sample of the
/// last block ending before its start.
#[test]
fn a_series_lane_jumps_between_blocks_across_gaps() {
    let stretches = [
        stretch(Some(0.0), 1000, (1, 1)),
        // a rescale at 1 s, on the same grid
        stretch(None, 1000, (1, 10)),
        stretch(Some(5.0), 500, (1, 1)),
        // a restart 0.2 ms after where the next sample would be: no sample missing
        stretch(Some(5.5002), 500, (1, 1)),
        stretch(Some(9.0), 100, (1, 1)),
    ];
    let run = stretches_run(eventfull_samples::ns_clock().expect("clock"), "v", 1, 1000, &stretches).expect("a run");
    let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
    let st = track.stretches();
    let mut blocks = Vec::new();
    series_blocks(st, &mut blocks);
    let starts: Vec<Option<i64>> = blocks.iter().map(|b| st.get(*b).and_then(|s| s.first_tick())).collect();
    assert_eq!(starts, [Some(0), Some(5_000_000_000), Some(9_000_000_000)], "{} stretches", st.len());
    let s = 1_000_000_000;
    let at = |lo: i64, hi: i64| series_neighbours(st, &blocks, span(lo, hi));
    let end_of_first = Tick(2 * s - PERIOD_NS);
    assert_eq!(
        at(s + s / 2, 3 * s),
        Neighbours { before: None, after: Some(Tick(5 * s)) },
        "inside the first block"
    );
    assert_eq!(at(3 * s, 4 * s), Neighbours { before: Some(end_of_first), after: Some(Tick(5 * s)) }, "in the gap");
    assert_eq!(at(5 * s + s / 5, 6 * s), Neighbours { before: Some(end_of_first), after: Some(Tick(9 * s)) });
    let end_of_last = Tick(9 * s + 99 * PERIOD_NS);
    assert_eq!(at(9 * s + s / 2, 10 * s), Neighbours { before: Some(end_of_last), after: None }, "past the end");
    assert_eq!(at(-s, 0), Neighbours { before: None, after: Some(Tick(0)) }, "before the start");
}
