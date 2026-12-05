//! A series lane over a track's layers (CORE-116): each stretch from the layer owning its ticks, seams marked, and a
//! warm frame allocates nothing.

use eventfull_samples::store::{PHASE_SAMPLES, RERUN_OFFSET, SampleStore};
use eventfull_store::{ChainReader, ProjectPieces, SeriesMerge, TimelineTrack};
use eventfull_time::Clock;
use eventfull_view::Orientation;
use eventfull_view::series::{self, Channels, RangeRule, SeriesLane, SeriesLaneInput, SeriesTrack, ValueAxisState};

use crate::events::axis;

/// The rerun's samples of the phase, at 10 kHz: 0.5 s to 0.7 s.
const RERUN: (u32, u32) = (5000, 2000);

/// The sample store with the rerun layered over its phase, and the phase's layers.
fn layered() -> (SampleStore, std::sync::Arc<TimelineTrack>) {
    let s = SampleStore::new(3).expect("a store");
    s.rerun_phase(RERUN.0, RERUN.1).expect("a rerun");
    let t = s.store.timeline().expect("timeline").track(s.tracks[2]).expect("the phase");
    (s, t)
}

fn chains<'t>(t: &'t TimelineTrack, merge: &SeriesMerge) -> Vec<&'t ChainReader<ProjectPieces>> {
    merge.sources.iter().map(|s| t.series_chain(s.run).expect("a chain")).collect()
}

fn lane(t: &TimelineTrack, clock: &Clock, (start_s, span_s): (f64, f64)) -> (SeriesLane, u64) {
    let merge = t.series_merge().expect("a series");
    let chains = chains(t, &merge);
    let track = SeriesTrack::open_merged(chains.as_slice(), t.id, &merge, RangeRule::default()).expect("a track");
    let a = axis(clock, start_s, span_s, 1320.0);
    let value = ValueAxisState::default();
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        covered: None,
        axis: &a,
        clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 72.0,
        channels: Channels::Overlay,
        unit: "A".into(),
        names: &[],
        value: &value,
        cursor: None,
        hover: None,
        wrap: None,
    };
    let mut out = SeriesLane::default();
    series::layout_into(chains.as_slice(), &track, &input, &mut out).expect("a lane");
    let first = out.clone();
    let before = crate::alloc::count();
    series::layout_into(chains.as_slice(), &track, &input, &mut out).expect("a lane");
    let warm = crate::alloc::count() - before;
    assert_eq!(out, first, "the same lane again");
    (out, warm)
}

fn clock() -> Clock {
    eventfull_samples::ns_clock().expect("a clock")
}

#[test]
fn the_rerun_draws_over_its_ticks_with_seams() {
    let (_s, t) = layered();
    let merge = t.series_merge().expect("a series");
    assert_eq!(merge.stretches.len(), 3, "the phase, the rerun, the phase again");
    let (whole, warm) = lane(&t, &clock(), (0.0, 2.0));
    assert_eq!(warm, 0, "a warm frame allocates nothing");
    assert_eq!(whole.seams.len(), 2, "a seam at each end of the rerun");
    let high = f64::from(RERUN_OFFSET) * 1e-3 - 2.5;
    let rerun_ticks = (i64::from(RERUN.0) * 100_000, i64::from(RERUN.0 + RERUN.1) * 100_000);
    let along1 = |k: usize| whole.seams.get(k).expect("a seam").along1;
    let (a0, a1) = (along1(0), along1(1));
    assert!(a0 < a1);
    for e in &whole.envelopes {
        for c in whole.columns_of(e) {
            let inside = c.along > a0 + 1.0 && c.along < a1 - 1.0;
            let outside = c.along < a0 - 1.0 || c.along > a1 + 1.0;
            if inside {
                assert!(c.min > high, "a column inside the rerun is its: {c:?}");
            } else if outside {
                assert!(c.max < high, "a column outside the rerun is the phase's: {c:?}");
            }
        }
    }
    assert!(rerun_ticks.0 < rerun_ticks.1);
    assert!(PHASE_SAMPLES > (RERUN.0 + RERUN.1) as usize);
}

#[test]
fn a_line_across_a_seam_breaks_there() {
    let (_s, t) = layered();
    let (near, warm) = lane(&t, &clock(), (0.4995, 0.001));
    assert_eq!(warm, 0, "a warm frame allocates nothing");
    assert_eq!(near.seams.len(), 1);
    assert!(near.traces.len() >= 2, "a line per layer: {}", near.traces.len());
    let high = f64::from(RERUN_OFFSET) * 1e-3 - 2.5;
    let at = near.seams.first().expect("a seam").along1;
    for p in &near.points {
        if p.along >= at {
            assert!(p.value > high, "after the seam the rerun's samples: {p:?}");
        } else {
            assert!(p.value < high, "before it the phase's: {p:?}");
        }
    }
}

/// A track written a run per chunk, each run put over its chunk: one line over the chunks, no seam.
fn chunked() -> (SampleStore, std::sync::Arc<TimelineTrack>) {
    let s = SampleStore::new(3).expect("a store");
    let id = s.chunk_series("pass.level", CHUNKS).expect("chunk runs");
    let t = s.store.timeline().expect("timeline").track(id).expect("the track");
    (s, t)
}

/// Chunks of [chunked]'s track.
const CHUNKS: u32 = 4;

#[test]
fn chunk_runs_join_with_no_seam() {
    let (_s, t) = chunked();
    let merge = t.series_merge().expect("a series");
    assert_eq!(merge.stretches.len(), CHUNKS as usize, "a stretch per chunk");
    assert!(merge.stretches.iter().all(|s| !s.seam), "no seam where runs abut");
    assert!(merge.stretches.iter().skip(1).all(|s| s.joins), "each chunk joins the one before");
    let (whole, warm) = lane(&t, &clock(), (0.0, f64::from(CHUNKS)));
    assert_eq!(warm, 0, "a warm frame allocates nothing");
    assert!(
        whole.seams.is_empty() && whole.cuts.is_empty(),
        "no seam or cut: {:?} {:?}",
        whole.seams,
        whole.cuts
    );
    assert_eq!(
        whole.envelopes.len(),
        1,
        "one envelope over the chunks: {:?}",
        whole.envelopes.iter().map(|e| whole.columns_of(e).first().map(|c| c.along)).collect::<Vec<_>>()
    );
    // samples one by one across the edge of chunks 0 and 1
    let (near, _) = lane(&t, &clock(), (0.9995, 0.001));
    assert!(near.seams.is_empty() && near.cuts.is_empty(), "no seam or cut at the edge");
    assert_eq!(near.traces.len(), 1, "one line across the edge");
    let edge = near.points.iter().position(|p| p.tick >= 1_000_000_000).expect("a sample past the edge");
    assert!(edge > 0, "samples on both sides of the edge in the one line");
}
