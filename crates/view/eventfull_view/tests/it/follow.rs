//! A series track followed while its run is written: after its reader's refresh, [SeriesTrack::refresh] takes the
//! new samples at a cost that doesn't grow with the run.

use eventfull_samples::series::LiveSeries;
use eventfull_view::series::{SeriesTrack, ValueScale};

/// The median over 14 seconds of the allocations a track's refresh makes and the bytes it reads, after its reader's
/// refresh, on a run of `seconds` seconds; each time the track equals one opened on the reader then.
fn follow_work(seconds: u64) -> (u64, u64) {
    let mut live = LiveSeries::new(0).expect("a live run");
    for _ in 0..seconds {
        live.second().expect("a second");
    }
    let mut r = live.counted_reader().expect("a run in a file").expect("open");
    let t = *live.series().first().expect("a series");
    let mut track = SeriesTrack::open(&r, t).expect("a track");
    let mut steps = Vec::new();
    for _ in 0..14 {
        live.second().expect("a second");
        assert!(!r.refresh().expect("refresh").reopened);
        let (allocs, read) = (crate::alloc::count(), r.sources().bytes_read());
        track.refresh(&r).expect("a track refresh");
        steps.push((crate::alloc::count() - allocs, r.sources().bytes_read() - read));
        let opened = SeriesTrack::open(&r, t).expect("a track");
        assert_eq!(opened.stretches(), track.stretches());
        for scale in [ValueScale::Linear, ValueScale::Log] {
            assert_eq!(opened.axis(scale), track.axis(scale), "{scale:?}");
        }
    }
    let median = |mut v: Vec<u64>| {
        v.sort_unstable();
        *v.get(v.len() / 2).expect("14 steps")
    };
    (median(steps.iter().map(|s| s.0).collect()), median(steps.iter().map(|s| s.1).collect()))
}

/// 30 times the seconds, the same allocations and bytes read within a quarter: a track's refresh reads its new
/// samples and the reader's kept timeline, not the run.
#[test]
fn a_followed_series_track_does_the_same_work_however_long_the_run() {
    let short = follow_work(100);
    let long = follow_work(3000);
    assert!(long.0 <= short.0 + short.0 / 4, "allocations: {short:?} after 100 seconds, {long:?} after 3000");
    assert!(long.1 <= short.1 + short.1 / 4, "bytes read: {short:?} after 100 seconds, {long:?} after 3000");
}
