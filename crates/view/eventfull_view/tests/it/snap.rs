//! Where the pointer puts the cursor on a track's samples (TL-156): the nearest sample of a series track over its
//! rescales, restarts and gaps, and the nearest item start of an events track, as a walk over all of them finds it.

use eventfull_datagen::series::Stretch;
use eventfull_samples::series::stretches_run;
use eventfull_samples::store::SampleStore;
use eventfull_time::{FloatSecs, Tick};
use eventfull_view::events::EventLayers;
use eventfull_view::series::SeriesTrack;
use eventfull_view::snap::{event_nearest, series_nearest};

/// The nearest of `ticks` to `t`, the earlier on a tie.
fn walk(ticks: &[i64], t: i64) -> Option<Tick> {
    ticks.iter().copied().min_by_key(|c| (c.abs_diff(t), *c)).map(Tick)
}

/// The points to try around each of `ticks`: on it, either side of it and halfway to the next.
fn around(ticks: &[i64]) -> Vec<i64> {
    let mut out = vec![i64::MIN / 2, i64::MAX / 2];
    for (&a, &b) in ticks.iter().zip(ticks.iter().skip(1)) {
        out.extend([a - 1, a, a + 1, a + (b - a) / 2, a + (b - a + 1) / 2, b - 1]);
    }
    out
}

#[test]
fn a_series_track_snaps_to_its_nearest_sample() {
    let stretches = [
        Stretch {
            start: Some(FloatSecs::of(0.0)),
            per_count: (1, 1),
            counts: vec![1; 300],
        },
        // a rescale on the same grid, then a restart after a gap, then one with no sample missing
        Stretch { start: None, per_count: (1, 10), counts: vec![1; 200] },
        Stretch {
            start: Some(FloatSecs::of(5.0)),
            per_count: (1, 1),
            counts: vec![1; 100],
        },
        Stretch {
            start: Some(FloatSecs::of(5.1002)),
            per_count: (1, 1),
            counts: vec![1; 100],
        },
    ];
    let run = stretches_run(eventfull_samples::ns_clock().expect("clock"), "v", 1, 1000, &stretches).expect("a run");
    let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
    let st = track.stretches();
    let ticks: Vec<i64> = st.iter().flat_map(|s| s.samples().filter_map(|j| s.tick(j))).collect();
    assert_eq!(ticks.len(), 700, "every sample has a tick");
    for t in around(&ticks) {
        assert_eq!(series_nearest(st, t), walk(&ticks, t), "at {t}");
    }
    assert_eq!(series_nearest(&[], 0), None, "no samples");
}

#[test]
fn an_events_track_snaps_to_its_nearest_item_start() {
    let s = SampleStore::new(5).expect("sample store");
    let frames = s.tracks[0];
    let run = s.store.read_run(s.run).expect("the run reads");
    let reads = eventfull_store::JoinedReads::alone(&run, frames).expect("event reads");
    let starts: Vec<i64> = reads.own().iter_times(0..reads.end()).map(|t| t.expect("an item reads").start).collect();
    let points = around(&starts);
    for t in points.iter().copied().step_by((points.len() / 600).max(1)) {
        assert_eq!(event_nearest(EventLayers::One(&reads), t).expect("reads"), walk(&starts, t), "at {t}");
    }
}
