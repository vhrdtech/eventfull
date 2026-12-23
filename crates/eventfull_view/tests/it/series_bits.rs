//! A series of bits as a digital lane: a row per channel, filled where a bit is set, lighter where zoomed out
//! samples are set and clear both.

use std::sync::OnceLock;

use eventfull_samples::ns_clock;
use eventfull_samples::series::{SeriesRun, bits_run};
use eventfull_store::Answered;
use eventfull_time::{Tick, TickSpan};
use eventfull_view::lane_card::{LaneCard, LaneRow, LaneTime, LaneValue};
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
    let cursor = cursor_s.map(|s| (s * 1e9) as i64);
    lane_ending(start_s, span_s, len_px, (cursor, readout, None))
}

/// [lane_reading], the cursor at tick `cursor` and the run written up to tick `end`.
fn lane_ending(
    start_s: f64,
    span_s: f64,
    len_px: f64,
    (cursor, readout, end): (Option<i64>, CursorReadout, Option<i64>),
) -> (SeriesLane, TimeAxis) {
    lane_pointed((start_s, span_s, len_px), (cursor, None), (readout, end))
}

/// [lane_ending], the pointer at tick `hover`.
fn lane_pointed(
    (start_s, span_s, len_px): (f64, f64, f64),
    (cursor, hover): (Option<i64>, Option<i64>),
    (readout, end): (CursorReadout, Option<i64>),
) -> (SeriesLane, TimeAxis) {
    let (run, track) = flags();
    let a = axis(run.clock(), start_s, span_s, len_px);
    let names = ["slip".to_owned(), "wall".to_owned(), "on".to_owned()];
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        end: end.map(Tick),
        readout,
        axis: &a,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 60.0,
        channels: Channels::Auto,
        unit: "".into(),
        names: &names,
        value: &Default::default(),
        cursor: cursor.map(Tick),
        hover: hover.map(Tick),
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

/// A lane of bits draws its last sample as far as the cursor holds it: one period past it, or up to the run's live
/// edge where that is known; past either the cursor reads no data and nothing is drawn (TRK-2).
#[test]
fn the_last_bits_draw_as_far_as_the_cursor_holds_them() {
    const MS: i64 = 1_000_000;
    let last = 3999 * MS;
    let at = |cursor: i64, end: Option<i64>| {
        let (l, _) = lane_ending(3.9, 0.5, 1000.0, (Some(cursor), CursorReadout::Held, end));
        let c = l.cursor.as_ref().expect("the cursor's values");
        let texts: Vec<String> = l.list(c.texts).map(str::to_owned).collect();
        let reach = runs(&l, 2).last().map(|r| r.along1).expect("always set");
        (c.at, texts.last().cloned(), reach)
    };
    // 3.9 s to 4.4 s over 1000 points
    #[expect(clippy::cast_precision_loss, reason = "ticks of a few seconds")]
    let along = |t: i64| (t as f64 * 1e-9 - 3.9) * 2000.0;
    let (on_it, text, reach) = at(last, None);
    assert_eq!((on_it, text.as_deref()), (CursorSample::Exact(3999), Some("on true")), "on the last tick");
    assert!((reach - along(last + MS)).abs() < 1e-3, "one period past it: {reach}");
    assert_eq!(at(last + MS - 1, None).0, CursorSample::Past(3999), "held while drawn");
    let (gone, text, ..) = at(last + MS, None);
    assert_eq!((gone, text.as_deref()), (CursorSample::NoData, Some("on \u{2013}")), "where the bar ends");
    let edge = last + 250 * MS;
    let (held, text, reach) = at(edge, Some(edge));
    assert_eq!((held, text.as_deref()), (CursorSample::Past(3999), Some("on true")), "on the live edge");
    assert!((reach - along(edge)).abs() < 1e-3, "drawn to the live edge: {reach}");
    assert_eq!(at(edge + 1, Some(edge)).0, CursorSample::NoData, "past the live edge");
}

/// Samples of [long]: 2^21, about 35 minutes at [RATE_HZ].
const LONG_SAMPLES: usize = 1 << 21;

/// Bit `c` of sample `i` of [long]: set over its second quarter, toggling every sample over 3/4 to 7/8, one sample set
/// at 1/8 and a few.
fn long_bit(i: usize, c: usize) -> bool {
    let n = LONG_SAMPLES;
    match c {
        0 => (n / 4..n / 2).contains(&i),
        1 => (3 * n / 4..7 * n / 8).contains(&i) && i.is_multiple_of(2),
        _ => i == n / 8 + 5,
    }
}

/// A long run of bits, with bit summaries.
fn long() -> &'static (SeriesRun, SeriesTrack) {
    static RUN: OnceLock<(SeriesRun, SeriesTrack)> = OnceLock::new();
    RUN.get_or_init(|| {
        let values: Vec<bool> = (0..LONG_SAMPLES).flat_map(|i| (0..CHANNELS).map(move |c| long_bit(i, c))).collect();
        let run = bits_run(ns_clock().expect("a clock"), "long", CHANNELS, RATE_HZ, &values).expect("the run of bits");
        let track = SeriesTrack::open(run.chain(), run.track()).expect("a series of bits opens");
        (run, track)
    })
}

/// A long track of bits zoomed out to its whole length draws from its bit summaries (TL-155): no raw sample is read,
/// edges fall where the bits change, a toggling stretch is mixed, and a single set sample is kept.
#[test]
fn a_long_track_of_bits_zoomed_out_draws_from_summaries() {
    let (run, track) = long();
    #[expect(clippy::cast_precision_loss, reason = "a count of samples")]
    let span_s = LONG_SAMPLES as f64 / f64::from(RATE_HZ);
    let len = 1000.0;
    for (start_s, zoom) in [(0.0, 1.0), (0.0, 4.0), (span_s / 3.0, 16.0)] {
        let a = axis(run.clock(), start_s, span_s / zoom, len);
        let l = layout_whole(run, track, &a);
        let at = format!("{zoom}x from {start_s:.0} s");
        assert_eq!(l.samples_read, 0, "{at}: no raw sample read");
        assert!(l.nodes_read > 0, "{at}: summary nodes read");
        assert!(matches!(l.answered, Some(Answered::Nodes { .. })), "{at}: {:?}", l.answered);
        assert!(
            l.level.is_some() && l.truncated_at.is_none(),
            "{at}: level {:?}, cut at {:?}",
            l.level,
            l.truncated_at
        );
    }
    let a = axis(run.clock(), 0.0, span_s, len);
    let l = layout_whole(run, track, &a);
    // 2^21 samples over 1000 points: a quarter is 250 points
    let set = runs(&l, 0);
    assert_eq!(set.len(), 1, "{set:?}");
    let s = set.first().expect("a run");
    assert!((s.along0 - 250.0).abs() < 1e-6 && (s.along1 - 500.0).abs() < 1e-6 && !s.mixed, "{s:?}");
    let toggled = runs(&l, 1);
    let t = toggled.first().expect("a run");
    assert!(
        toggled.len() == 1 && t.mixed && (t.along0 - 750.0).abs() < 1e-6 && (t.along1 - 875.0).abs() < 1e-6,
        "{toggled:?}"
    );
    let once = runs(&l, 2);
    let o = once.first().expect("the one set sample");
    let group_px = l.column_samples as f64 * len / LONG_SAMPLES as f64;
    assert!(
        once.len() == 1 && o.mixed && o.along0 <= 125.0 && o.along1 >= 125.0 && o.along1 - o.along0 <= group_px + 1e-6,
        "{once:?}"
    );
}

/// The lane of `track` over `a`, its channels unnamed.
fn layout_whole(run: &SeriesRun, track: &SeriesTrack, a: &TimeAxis) -> SeriesLane {
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        end: None,
        readout: CursorReadout::Held,
        axis: a,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 60.0,
        channels: Channels::Auto,
        unit: "".into(),
        names: &[],
        value: &Default::default(),
        cursor: None,
        hover: None,
        wrap: None,
    };
    series::layout(run.chain(), track, &input).expect("a lane of bits")
}

/// The card with the pointer at tick `hover` on the row of `channel`, over `span_s` from `start_s` on 1000 points.
fn card_on(channel: usize, (start_s, span_s): (f64, f64), hover: i64) -> LaneCard {
    let (l, _) = lane_pointed((start_s, span_s, 1000.0), (None, Some(hover)), (CursorReadout::Held, None));
    let row = l.lanes.get(channel).expect("the channel's row");
    l.card(f64::midpoint(row.across0, row.across1)).expect("a card over data")
}

/// What `card` says beside its title.
fn key(card: &LaneCard) -> &str {
    card.key.as_ref().map_or("", |k| k.value.as_str())
}

/// The number and the unit of row `name` of `card`.
fn row<'a>(card: &'a LaneCard, name: &str) -> Option<(f64, &'a str)> {
    let number = |r: &'a LaneRow| match &r.value {
        LaneValue::One(v) => Some((v.parse().ok()?, r.unit.as_str())),
        LaneValue::Spread { .. } => None,
    };
    card.rows.iter().find(|r| r.name == name).and_then(number)
}

/// The card of a line of bits says its level and from when to when it holds, the others' levels in one row (TL-350).
#[test]
fn the_card_of_a_line_says_its_level_and_how_long_it_holds() {
    let card = card_on(0, (0.9, 1.3), 1_500_000_000);
    assert_eq!((card.title.as_str(), key(&card)), ("slip", "high"));
    let held = TickSpan::new(Tick(1_000_000_000), Tick(2_000_000_000)).expect("a span");
    assert_eq!(card.time, LaneTime::From(held));
    assert_eq!(row(&card, "period"), None, "it changes twice in the run");
    let levels = card.rows.last().map(|r| &r.value);
    assert_eq!(levels, Some(&LaneValue::One("1 0 1".to_owned())), "{:?}", card.rows);

    let card = card_on(2, (0.9, 1.3), 1_500_000_000);
    assert_eq!((card.title.as_str(), key(&card)), ("on", "high"));
    assert_eq!(card.time, LaneTime::At(Tick(1_500_000_000)), "it changes nowhere");
}

/// A line that repeats says its period and its duty (TL-350).
#[test]
fn the_card_of_a_line_that_repeats_says_its_period_and_duty() {
    let card = card_on(1, (3.19, 0.02), 3_200_500_000);
    assert_eq!((card.title.as_str(), key(&card)), ("wall", "high"));
    let held = TickSpan::new(Tick(3_200_000_000), Tick(3_201_000_000)).expect("a span");
    assert_eq!(card.time, LaneTime::From(held));
    assert_eq!(row(&card, "period"), Some((2.0, "ms")));
    assert_eq!(row(&card, "duty"), Some((50.0, "%")));
}

/// Zoomed out over samples of both levels the card says both and what a point covers, no one level (TL-350).
#[test]
fn zoomed_out_the_card_of_a_line_says_both_levels() {
    let card = card_on(1, (0.0, 40.0), 3_250_000_000);
    assert_eq!(key(&card), "low \u{2026} high");
    assert_eq!(card.time, LaneTime::At(Tick(3_250_000_000)));
    assert!(card.beside.as_deref().is_some_and(|b| b.ends_with(" a point")), "{:?}", card.beside);
}

/// Zoomed out, a line whose point covers both levels has a dash among the other lines' levels, no 0 or 1 (TL-350).
#[test]
fn the_other_lines_say_no_level_for_one_of_both() {
    let card = card_on(0, (0.0, 40.0), 3_250_000_000);
    assert_eq!((card.title.as_str(), key(&card)), ("slip", "low"));
    let levels = card.rows.last().map(|r| &r.value);
    assert_eq!(levels, Some(&LaneValue::One("0 \u{2013} 1".to_owned())), "{:?}", card.rows);
}
