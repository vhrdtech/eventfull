//! An event lane over a track of many small chunks (CORE-251): its cells are cut by the chunks' index entries, and the
//! lane is the one the same items give in a single chunk, where every cell below the track's whole is read from it.

use eventfull_samples::{EventsRun, Item};
use eventfull_time::{ClockKey, Tick};
use eventfull_view::Orientation;
use eventfull_view::events::{EventLane, GroupGlyph};
use exact_units::Magnitude;

use crate::events::{KHZ, LANE_PX, PANEL_PX, axis, layout_lane, plain};

/// Items of the tracks compared, a tick a millisecond.
const ITEMS: i64 = 700;

/// What the items of a track are.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Instants,
    Spans,
    Flagged,
}

/// Item `i` of a track of `kind`: bursts of three a tick apart every 40 ms. Of spans every 13th reaches past many of
/// the items after it, so past its chunk's last start; of flagged items every seventh has a flag.
fn item(kind: Kind, i: i64) -> Item {
    let start = i / 3 * 40 + i % 3;
    let (end, flags) = match kind {
        Kind::Instants => (start, 0),
        Kind::Spans if i % 13 == 0 => (start + 900, 0),
        Kind::Spans => (start + i % 5, 0),
        Kind::Flagged => (start + i % 2, if i % 7 == 0 { 1 << (i % 2) } else { 0 }),
    };
    Item { start: Tick(start), end: Tick(end), flags, payload: vec![] }
}

/// The track of `kind` written in chunks of `chunk_items`.
fn run(kind: Kind, chunk_items: u32) -> EventsRun {
    let clock = eventfull_samples::clock(ClockKey(7), Magnitude::pow10(3), "c").expect("a clock");
    eventfull_samples::events_run_in_chunks(clock, "t", chunk_items, (0..ITEMS).map(|i| item(kind, i))).expect("a run")
}

/// The lane of `run` over `span_s` seconds from `start_s`, its groups as histograms and as blocks.
fn lanes(run: &EventsRun, start_s: f64, span_s: f64) -> [EventLane; 2] {
    let a = axis(run.clock(), start_s, span_s, PANEL_PX);
    [GroupGlyph::Histogram, GroupGlyph::Block].map(|glyph| layout_lane(run, &a, Orientation::Horizontal, LANE_PX, glyph, &plain()))
}

/// A lane of instants, of spans and of flagged items is the same over chunks of 3 items and of 7 as over one chunk,
/// zoomed out to the whole track, at windows in its middle down to a few items, and past its ends.
#[test]
fn a_lane_over_small_chunks_is_the_lane_over_one_chunk() {
    const _: () = assert!(KHZ == 1000, "the tracks' clock ticks a millisecond");
    let whole_s = (ITEMS / 3 * 40) as f64 / 1000.0;
    let windows = [
        (-1.0, whole_s + 2.0),
        (0.0, whole_s),
        (whole_s / 3.0, whole_s / 3.0),
        (whole_s / 2.0, 1.0),
        (whole_s / 2.0 + 0.013, 0.2),
        (whole_s / 2.0, 0.045),
        (whole_s - 0.1, 0.5),
    ];
    for kind in [Kind::Instants, Kind::Spans, Kind::Flagged] {
        let one = run(kind, 4096);
        for chunk_items in [3, 7] {
            let small = run(kind, chunk_items);
            for (start_s, span_s) in windows {
                let (want, got) = (lanes(&one, start_s, span_s), lanes(&small, start_s, span_s));
                assert!(want.iter().any(|l| !l.marks.is_empty()), "{kind:?}: {span_s} s from {start_s} s shows items");
                assert_eq!(got, want, "{kind:?} in chunks of {chunk_items}: {span_s} s from {start_s} s");
            }
        }
    }
}
