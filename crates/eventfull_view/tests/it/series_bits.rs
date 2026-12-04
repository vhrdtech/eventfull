//! A series of bits as a digital lane: a row per channel, filled where a bit is set, lighter where zoomed out
//! samples are set and clear both.

use std::sync::OnceLock;

use eventfull_samples::ns_clock;
use eventfull_samples::series::{SeriesRun, bits_run};
use eventfull_time::Tick;
use eventfull_view::series::{
    self, BIT_ROW_MAX_PX, BitRun, Channels, CursorReadout, CursorSample, SeriesLane, SeriesLaneInput, SeriesTrack,
};
use eventfull_view::{Orientation, TimeAxis};

use crate::events::axis;

/// Samples a second.
const RATE_HZ: u32 = 1000;
/// Samples in the run: 4 s.
const SAMPLES: usize = 4000;
/// Channels: one set from 1 s to 2 s, one toggling every sample from 3 s to 3.5 s, one always set.
const CHANNELS: usize = 3;

fn bit(i: usize, c: usize) -> bool {
    match c {
        0 => (1000..2000).contains(&i),
        1 => (3000..3500).contains(&i) && i.is_multiple_of(2),
        _ => true,
    }
}

fn flags() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let values: Vec<bool> = (0..SAMPLES).flat_map(|i| (0..CHANNELS).map(move |c| bit(i, c))).collect();
        let run = bits_run(ns_clock().expect("a clock"), "flags", CHANNELS, RATE_HZ, &values).expect("the run of bits");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a series of bits opens");
        (run, track)
    })
}

/// The lane over `start_s` for `span_s` seconds, `len_px` long, the cursor at `cursor_s`.
fn lane(start_s: f64, span_s: f64, len_px: f64, cursor_s: Option<f64>) -> (SeriesLane, TimeAxis) {
    lane_reading(start_s, span_s, len_px, (cursor_s, CursorReadout::Held))
}

/// [lane], the cursor's value between two samples written as `readout` says.
fn lane_reading(start_s: f64, span_s: f64, len_px: f64, (cursor_s, readout): (Option<f64>, CursorReadout)) -> (SeriesLane, TimeAxis) {
    let (run, track) = flags();
    let a = axis(run.clock(), start_s, span_s, len_px);
    let names = ["slip".to_owned(), "wall".to_owned(), "on".to_owned()];
    let input = SeriesLaneInput {
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        end: None,
        readout,
        axis: &a,
        clock: run.clock(),
        orientation: Orientation::Horizontal,
        across_px: 60.0,
        channels: Channels::Auto,
        unit: "",
        names: &names,
        value: &Default::default(),
        cursor: cursor_s.map(|s| Tick((s * 1e9) as i64)),
        hover: None,
        wrap: None,
    };
    (series::layout(run.chain(), track, &input).expect("a lane of bits"), a)
}

fn runs(l: &SeriesLane, channel: usize) -> Vec<BitRun> {
    l.bits.iter().filter(|r| r.channel == channel).copied().collect()
}

/// A Bool series lays out as a digital lane: a thin named row per channel, a run where a bit is set, none where clear.
#[test]
fn bits_draw_as_a_row_per_channel() {
    let (l, _) = lane(0.9, 0.2, 1000.0, Some(1.5));
    assert!(l.digital, "a lane of bits");
    assert_eq!(l.lanes.len(), CHANNELS, "a row per channel");
    for (row, name) in l.lanes.iter().zip(["slip", "wall", "on"]) {
        assert!(row.across1 - row.across0 <= BIT_ROW_MAX_PX, "row {name} is thin: {row:?}");
        assert_eq!(l.name(row), Some(name));
    }
    assert!(l.envelopes.is_empty() && l.traces.is_empty(), "no line of bits");
    let set = runs(&l, 0);
    assert_eq!(set.len(), 1, "{set:?}");
    let r = set.first().expect("a run");
    assert!((r.along0 - 500.0).abs() < 1e-6, "set from 1 s: {r:?}");
    assert!(r.along1 >= 1000.0 && !r.mixed, "{r:?}");
    assert!(runs(&l, 1).is_empty(), "clear all the window");
    assert!(runs(&l, 2).first().is_some_and(|r| r.along0 <= 0.0 && r.along1 >= 1000.0), "always set");
}

/// Zoomed out, samples are folded on a grid: a channel that toggles draws lighter where it toggles, one set for a
/// second keeps its edges.
#[test]
fn zoomed_out_bits_fold_into_mixed_runs() {
    let (l, _) = lane(0.0, 4.0, 400.0, None);
    assert!(l.column_samples > 1, "folded: {} samples a group", l.column_samples);
    let set = runs(&l, 0);
    assert_eq!(set.len(), 1, "{set:?}");
    let r = set.first().expect("a run");
    assert!((r.along0 - 100.0).abs() < 1e-6 && (r.along1 - 200.0).abs() < 1e-6 && !r.mixed, "{r:?}");
    let toggled = runs(&l, 1);
    assert_eq!(toggled.len(), 1, "{toggled:?}");
    let t = toggled.first().expect("a run");
    // 3.5 s falls inside a group, which holds toggling and clear samples: the run ends with that group
    let group_px = l.column_samples as f64 / 10.0;
    assert!(
        t.mixed && (t.along0 - 300.0).abs() < 1e-6 && t.along1 >= 350.0 && t.along1 <= 350.0 + group_px,
        "{t:?}"
    );
}

/// The cursor reads each bit as true or false.
#[test]
fn the_cursor_reads_bits_by_name() {
    let (l, _) = lane(0.9, 0.2, 1000.0, Some(1.05));
    let c = l.cursor.as_ref().expect("the cursor's values");
    let texts: Vec<&str> = l.list(c.texts).collect();
    assert_eq!(texts, ["slip true", "wall false", "on true"]);
}

/// Between two samples a bit reads one value under the held readout, the default, and the interpolated one, which
/// has no line between bits to read; both under neighbours (TRK-2).
#[test]
fn bits_between_samples_read_one_value_held() {
    let read = |readout| {
        let (l, _) = lane_reading(0.9, 0.2, 1000.0, (Some(1.0505), readout));
        let c = l.cursor.as_ref().expect("the cursor's values");
        assert!(matches!(c.at, CursorSample::Between(..)), "between two samples: {:?}", c.at);
        l.list(c.texts).map(str::to_owned).collect::<Vec<_>>()
    };
    assert_eq!(read(CursorReadout::Held), ["slip true", "wall false", "on true"]);
    assert_eq!(read(CursorReadout::Interpolated), read(CursorReadout::Held), "bits hold");
    assert_eq!(
        read(CursorReadout::Neighbours),
        ["slip true \u{2026} true", "wall false \u{2026} false", "on true \u{2026} true"]
    );
}
