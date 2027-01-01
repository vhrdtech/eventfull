//! Lanes over a run kept in memory whose bound dropped its oldest pieces: the stretch up to the start of the last item
//! dropped is marked dropped with its count, in an event lane and a series lane alike, never drawn as no items, and
//! no time the run still holds is marked.

use eventfull_samples::series::LiveSeries;
use eventfull_store::{MEMORY_BYTES_MIN, MemoryBound};
use eventfull_view::events::{self, CountScale, EventLaneInput, FlagTable, GroupGlyph};
use eventfull_view::series::{self, Channels, SeriesLaneInput, SeriesTrack};
use eventfull_view::{Orientation, TimeAxis};

use crate::events::axis;

const LANE_PX: f64 = 40.0;
const LEN_PX: f64 = 1000.0;
/// Seconds written: past the smallest bound several times.
const SECONDS: u64 = 600;

/// The run written for [SECONDS] seconds in memory at the smallest bound.
fn dropped_run() -> LiveSeries {
    let mut live = LiveSeries::in_memory(MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("a run in memory");
    for _ in 0..SECONDS {
        live.second().expect("a second");
    }
    let held = live.memory_held().expect("in memory").expect("held");
    assert!(held.dropped_pieces > 0, "the bound dropped pieces: {held:?}");
    live
}

fn event_lane(live: &LiveSeries, axis: &TimeAxis) -> events::EventLane {
    let r = live.memory_reader().expect("in memory").expect("a reader");
    let run = eventfull_core::RunId { record: [0; 16], nonce: 0 };
    let reads = eventfull_store::JoinedReads::new(run, r.event_reads(live.events()).expect("reads"), None);
    let width = |s: &str| s.len() as f64 * 7.0;
    let look = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
    let flags = FlagTable::default();
    let input = EventLaneInput {
        axis,
        clock: &eventfull_samples::ns_clock().expect("the clock"),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        flags: &flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: false,
        width: &width,
        line_px: 14.0,
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    events::layout(&reads, &input).expect("a lane")
}

fn series_lane(live: &LiveSeries, axis: &TimeAxis) -> series::SeriesLane {
    let r = live.memory_reader().expect("in memory").expect("a reader");
    let t = *live.series().first().expect("a series");
    let track = SeriesTrack::open(&r, t).expect("a track");
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis,
        clock: &eventfull_samples::ns_clock().expect("the clock"),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        channels: Channels::Overlay,
        unit: "".into(),
        names: &[],
        value: &Default::default(),
        cursor: None,
        hover: None,
        wrap: None,
    };
    series::layout(&r, &track, &input).expect("a lane")
}

/// Over the whole run, both lanes mark the stretch up to the start of the last item dropped, with every item
/// dropped; what they draw of the items starts after it.
#[test]
fn lanes_mark_what_the_bound_dropped() {
    let live = dropped_run();
    let r = live.memory_reader().expect("in memory").expect("a reader");
    let clock = eventfull_samples::ns_clock().expect("the clock");
    #[expect(clippy::cast_precision_loss, reason = "a few hundred seconds")]
    let a = axis(&clock, 0.0, SECONDS as f64, LEN_PX);
    for (what, track, mark) in [
        ("events", live.events(), event_lane(&live, &a).dropped),
        ("series", *live.series().first().expect("a series"), series_lane(&live, &a).dropped),
    ] {
        let d = r.dropped(track).expect("reads").expect("dropped");
        let mark = mark.unwrap_or_else(|| panic!("{what}: a dropped mark"));
        assert_eq!(mark.items, d.items.end, "{what}: every item before the first held");
        assert!(mark.items > 0, "{what}: some dropped");
        #[expect(clippy::cast_precision_loss, reason = "ticks of a few hundred seconds")]
        let at = d.last_tick_dropped as f64 / 1e9 / SECONDS as f64 * LEN_PX;
        assert_eq!(mark.along.0, 0.0, "{what}: from the axis' start");
        assert!((mark.along.1 - at).abs() < 1.0, "{what}: to the last item dropped, {} against {at}", mark.along.1);
        let held = d.first_tick_held.expect("items held");
        assert!(d.last_tick_dropped < held, "{what}: the last dropped starts before the first held");
    }
    let ev = event_lane(&live, &a);
    let first_mark = ev.marks.iter().map(|m| m.reach.0).fold(f64::INFINITY, f64::min);
    let end = ev.dropped.expect("dropped").along.1;
    assert!(first_mark >= end - 1.0, "no item drawn in the dropped stretch: {first_mark} before {end}");
}

/// A track that went quiet and whose items were all dropped, while the run still holds the other tracks' newer data:
/// its lane is marked up to the start of its last item dropped, and a window over the time held marks nothing.
#[test]
fn a_quiet_track_wholly_dropped_marks_only_what_it_dropped() {
    let mut live = LiveSeries::in_memory(MemoryBound::dropping(MEMORY_BYTES_MIN)).expect("a run in memory");
    let busy = 20u64;
    for _ in 0..busy {
        live.second().expect("a second");
    }
    for _ in busy..SECONDS {
        live.second_without_events().expect("a second");
    }
    let r = live.memory_reader().expect("in memory").expect("a reader");
    let d = r.dropped(live.events()).expect("reads").expect("the events dropped");
    assert_eq!(d.first_tick_held, None, "none held: {d:?}");
    let clock = eventfull_samples::ns_clock().expect("the clock");
    #[expect(clippy::cast_precision_loss, reason = "a few hundred seconds")]
    let whole = axis(&clock, 0.0, SECONDS as f64, LEN_PX);
    let mark = event_lane(&live, &whole).dropped.expect("a dropped mark");
    #[expect(clippy::cast_precision_loss, reason = "ticks of a few hundred seconds")]
    let at = d.last_tick_dropped as f64 / 1e9 / SECONDS as f64 * LEN_PX;
    assert!((mark.along.1 - at).abs() < 1.0, "to the last item dropped: {} against {at}", mark.along.1);
    assert!(mark.along.1 < LEN_PX / 10.0, "not across the time held: {mark:?}");
    #[expect(clippy::cast_precision_loss, reason = "a few hundred seconds")]
    let late = axis(&clock, SECONDS as f64 - 10.0, 10.0, LEN_PX);
    assert_eq!(event_lane(&live, &late).dropped, None, "the last 10 s hold nothing dropped");
}

/// A window after the first item held marks nothing.
#[test]
fn a_window_of_items_held_marks_nothing() {
    let live = dropped_run();
    let clock = eventfull_samples::ns_clock().expect("the clock");
    #[expect(clippy::cast_precision_loss, reason = "a few hundred seconds")]
    let a = axis(&clock, SECONDS as f64 - 10.0, 10.0, LEN_PX);
    assert_eq!(event_lane(&live, &a).dropped, None);
    assert_eq!(series_lane(&live, &a).dropped, None);
}
