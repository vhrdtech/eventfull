//! Where a lane's jumps go (TL-27, TL-297): from a tick to the next and the previous stop of each lane kind.

use eventfull_datagen::series::Stretch;
use eventfull_samples::kinds::SPANS;
use eventfull_samples::series::stretches_run;
use eventfull_samples::store::SampleStore;
use eventfull_time::{FloatSecs, Tick};
use eventfull_view::events::EventLayers;
use eventfull_view::jump::{Neighbours, STOP_GAP_PX, Step, StepClock, event_neighbours, series_blocks, series_neighbours};
use eventfull_view::series::SeriesTrack;

/// Nanoseconds in a millisecond.
const MS: i64 = 1_000_000;

/// A step from `from` at `ticks_per_px`, on a lane of the view's clock.
pub(crate) fn step(from: i64, ticks_per_px: f64) -> Step<'static> {
    Step {
        from: Tick(from),
        view_ticks_per_px: ticks_per_px,
        lane_ticks_per_px: ticks_per_px,
        clock: StepClock::Same,
    }
}

/// The ticks of `n`, before and after.
pub(crate) fn ends(n: Neighbours) -> (Option<i64>, Option<i64>) {
    (n.before.map(|t| t.0), n.after.map(|t| t.0))
}

/// Zoomed in to a tick a point, every item apart is a stop: the nearest starts on both sides, as a walk over every
/// item finds them, from between two items, from an item and from past either end.
#[test]
fn events_step_to_the_nearest_starts() {
    let s = SampleStore::new(5).expect("sample store");
    let frames = s.tracks[0];
    let run = s.store.read_run(s.run).expect("the run reads");
    let reads = eventfull_store::JoinedReads::alone(&run, frames).expect("event reads");
    let starts: Vec<i64> = reads.own().iter_times(0..reads.end()).map(|t| t.expect("an item reads").start).collect();
    let (first, last) = (*starts.first().expect("items"), *starts.last().expect("items"));
    let mid = *starts.get(starts.len() / 2).expect("items");
    for from in [first - 10, first, mid - 1, mid, mid + 1, last, last + 10] {
        let got = event_neighbours(EventLayers::One(&reads), false, &step(from, 1.0)).expect("reads");
        let want = (starts.iter().rev().find(|t| **t < from).copied(), starts.iter().find(|t| **t > from).copied());
        assert_eq!(ends(got), want, "from {from}");
        assert!(!got.coarse, "items step one by one");
    }
}

/// Items nearer than [STOP_GAP_PX] draw as one mark: a step from one of them passes the others, and with nothing past
/// them goes to the farthest.
#[test]
fn items_drawn_as_one_mark_take_one_step() {
    let s = SampleStore::new(5).expect("sample store");
    let frames = s.tracks[0];
    let run = s.store.read_run(s.run).expect("the run reads");
    let reads = eventfull_store::JoinedReads::alone(&run, frames).expect("event reads");
    let starts: Vec<i64> = reads.own().iter_times(0..reads.end()).map(|t| t.expect("an item reads").start).collect();
    let (first, last) = (*starts.first().expect("items"), *starts.last().expect("items"));
    let px = 100_000.0;
    let gap = 300_000;
    assert!((px * STOP_GAP_PX - 300_000.0).abs() < 1e-6, "the gap in ticks");
    let after = event_neighbours(EventLayers::One(&reads), false, &step(first, px)).expect("reads").after;
    let want = starts.iter().find(|t| **t >= first + gap).copied();
    assert_eq!(after.map(|t| t.0), want);
    assert_ne!(want, starts.get(1).copied(), "the second item draws in the first one's mark");
    // the whole track in a few points: the last item from the first, and back
    let wide = (last - first) as f64;
    let on = event_neighbours(EventLayers::One(&reads), false, &step(first, wide)).expect("reads");
    assert_eq!(ends(on), (None, Some(last)));
    let back = event_neighbours(EventLayers::One(&reads), false, &step(last, wide)).expect("reads");
    assert_eq!(ends(back), (Some(first), None));
}

/// A span lane stops at each start and each end in order, a span within another too, forth and back.
#[test]
fn spans_step_by_their_starts_and_ends() {
    let s = SampleStore::with_every_kind(5).expect("sample store");
    let steps = *s.more.iter().rev().nth(1).expect("job.steps");
    let run = s.store.read_run(s.run).expect("the run reads");
    let reads = eventfull_store::JoinedReads::alone(&run, steps).expect("event reads");
    let mut stops: Vec<i64> = SPANS.iter().flat_map(|(a, b)| [a.0, b.0]).collect();
    stops.sort_unstable();
    let at = |from: i64| ends(event_neighbours(EventLayers::One(&reads), true, &step(from, 1.0)).expect("reads"));
    for (k, from) in stops.iter().enumerate() {
        let before = k.checked_sub(1).and_then(|b| stops.get(b)).copied();
        assert_eq!(at(*from), (before, stops.get(k + 1).copied()), "from stop {k}");
    }
}

fn stretch(start_s: Option<f64>, n: usize, per_count: (u32, u32)) -> Stretch {
    Stretch { start: start_s.map(FloatSecs::of), per_count, counts: vec![1; n] }
}

/// A rescale and a restart just after the next sample's tick start no block; a restart after missing samples does.
/// With samples apart on screen a step goes to the next sample; drawn close, to the next round time, and it always
/// stops at both edges of a gap.
#[test]
fn a_series_steps_by_samples_round_times_and_gap_edges() {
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
    assert_eq!(starts, [Some(0), Some(5000 * MS), Some(9000 * MS)], "{} stretches", st.len());
    let at = |from: i64, px: f64| series_neighbours(st, &blocks, &step(from, px)).expect("reads");

    // 10 points a sample: each one
    let near = at(1500 * MS, 100_000.0);
    assert_eq!((ends(near), near.coarse), ((Some(1499 * MS), Some(1501 * MS)), false));
    // a sample a point: 48 points round up to 50 ms
    let wide = at(1500 * MS, 1_000_000.0);
    assert_eq!((ends(wide), wide.coarse), ((Some(1450 * MS), Some(1550 * MS)), true));
    // the same places from between them
    assert_eq!(ends(at(1520 * MS, 1_000_000.0)), (Some(1500 * MS), Some(1550 * MS)));

    for px in [100_000.0, 1_000_000.0] {
        assert_eq!(at(1999 * MS, px).after, Some(Tick(5000 * MS)), "over the gap at {px}");
        assert_eq!(at(5000 * MS, px).before, Some(Tick(1999 * MS)), "back over it at {px}");
        assert_eq!(ends(at(3000 * MS, px)), (Some(1999 * MS), Some(5000 * MS)), "from inside it at {px}");
        assert_eq!(ends(at(-MS, px)), (None, Some(0)), "before the start");
        assert_eq!(ends(at(9500 * MS, px)), (Some(9099 * MS), None), "past the end");
    }
    assert_eq!(
        at(1990 * MS, 1_000_000.0).after,
        Some(Tick(1999 * MS)),
        "the last sample before a gap, off the round times"
    );
}
