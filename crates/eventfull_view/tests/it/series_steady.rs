//! A lane played as a live one is: from frame to frame nothing it writes moves. The digits, the decimal point, the
//! unit and the values beside keep their places as the value changes (TL-157).

use eventfull_samples::store::SampleStore;
use eventfull_store::SeriesChain;
use eventfull_time::{Clock, Tick};
use eventfull_view::lane_card::LaneValue;
use eventfull_view::series::{
    self, AutoRange, Channels, CursorReadout, CursorSample, Digits, DigitsFrom, NumberWidth, Padding, RangeRule, SeriesLane,
    SeriesLaneInput, SeriesTrack, ValueAxisState, ValueBounds,
};
use eventfull_view::{Orientation, TimeAxis};

use crate::series_runs::{axis, phase};

const ZEROS: NumberWidth = NumberWidth::Fixed { padding: Padding::Zeros };
const READOUTS: [CursorReadout; 3] = [CursorReadout::Held, CursorReadout::Interpolated, CursorReadout::Neighbours];

/// A lane in A over `a` with the cursor at `t`.
fn input<'a>(
    (a, clock): (&'a TimeAxis, &'a Clock),
    value: &'a ValueAxisState,
    t: Tick,
    (width, readout): (NumberWidth, CursorReadout),
) -> SeriesLaneInput<'a> {
    SeriesLaneInput {
        budget: Default::default(),
        digits: Digits::DEFAULT,
        digits_from: DigitsFrom::Span,
        width,
        readout,
        end: None,
        axis: a,
        clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 72.0,
        channels: Channels::Overlay,
        unit: "A".into(),
        names: &[],
        value,
        cursor: Some(t),
        hover: Some(t),
        wrap: None,
    }
}

/// What `lane` writes at the cursor and under the pointer, one value after another.
fn line(lane: &SeriesLane) -> String {
    let at = |c: &Option<series::CursorValue>| c.as_ref().map(|c| lane.list(c.texts).collect::<Vec<_>>().join("|"));
    [at(&lane.cursor), at(&lane.hover)].map(|t| t.expect("on the axis")).join("|")
}

/// `line` with one letter per kind of character: where its points, units and separators stand. A digit, a sign and the
/// spaces of their width are one kind.
fn places(line: &str) -> String {
    line.chars()
        .map(|c| match c {
            '0'..='9' | '\u{2007}' | '\u{2212}' | '\u{2013}' => '0',
            '\u{2008}' => '.',
            c => c,
        })
        .collect()
}

/// The cursor played over a track of three channels: every character that is not a digit or a sign stands still.
#[test]
fn a_played_cursor_moves_no_character() {
    let (run, track) = phase();
    let value = ValueAxisState::default();
    let a = axis(run.clock(), 12.55, 0.1, 1320.0);
    for width in [NumberWidth::Natural, ZEROS] {
        for readout in READOUTS {
            let mut lane = SeriesLane::default();
            let mut frame = |t: i64| {
                series::layout_into(run.chain(), track, &input((&a, run.clock()), &value, Tick(t), (width, readout)), &mut lane)
                    .expect("a lane");
                let on_sample = lane.cursor.as_ref().is_some_and(|c| matches!(c.at, CursorSample::Exact(_)));
                (line(&lane), on_sample)
            };
            let (first, _) = frame(12_550_050_000);
            let (mut negative, mut wide) = (false, false);
            for k in 1..300 {
                let (now, on_sample) = frame(12_550_050_000 + k * 330_000);
                // neighbours are two values between samples, one on a sample
                if on_sample && readout == CursorReadout::Neighbours {
                    continue;
                }
                assert_eq!(places(&now), places(&first), "{width:?} {readout:?}: {first:?} then {now:?}");
                negative |= now.starts_with(['\u{2212}', '\u{2007}']) && now.contains('\u{2212}');
                wide |= now.contains("10.") || now.contains("11.");
            }
            // a load step at 12.6 s
            assert!(negative && wide, "the play passes through signs and two integer digits");
        }
    }
}

/// A series drawn while it is written, the cursor at its newest sample and past it: its texts move only where its
/// range changed, and then only wider.
#[test]
fn a_live_series_moves_nothing_until_its_range_grows() {
    let sample = SampleStore::new(3).expect("a store");
    let mut live = sample.live_series("motor.live", SeriesChain::Shared).expect("a live run");
    live.push(40).expect("a push");
    let mut held = sample.store.read_run(live.run()).expect("the run");
    let mut track = SeriesTrack::open(held.chain_of(live.track), live.track).expect("a track");
    let c = eventfull_samples::ns_clock().expect("the clock");
    let value = ValueAxisState { auto: AutoRange::Round, ..ValueAxisState::default() };
    let mut lane = SeriesLane::default();
    let mut before: Option<(series::ValueRange, String)> = None;
    let (mut same, mut dashes) = (0, 0);
    for k in 1..400_i64 {
        live.push_open(3).expect("a push");
        assert!(sample.store.refresh_held(&mut held).failed.is_none(), "refreshed");
        let chain = held.chain_of(live.track);
        track.refresh(chain).expect("a refresh");
        // the newest 60 ms; now and then the pointer is ahead of the newest sample
        let newest = (40 + 3 * k - 1) * 100_000;
        let t = Tick(if k % 7 == 0 { newest + 1_000_000 } else { newest });
        let a = axis(&c, newest as f64 * 1e-9 - 0.055, 0.06, 1320.0);
        series::layout_into(chain, &track, &input((&a, &c), &value, t, (NumberWidth::Natural, CursorReadout::Held)), &mut lane)
            .expect("a lane");
        dashes += usize::from(lane.cursor.as_ref().is_some_and(|c| c.at == CursorSample::NoData));
        let (range, now) = (lane.axis.expect("an axis").range, line(&lane));
        if let Some((r, text)) = &before
            && *r == range
        {
            assert_eq!(places(&now), places(text), "frame {k}: {text:?} then {now:?}");
            same += 1;
        }
        before = Some((range, now));
    }
    assert!(same > 300 && dashes > 30, "{same} frames in one range, {dashes} without a value");
}

/// A range that goes to and fro around 1 A from frame to frame: the unit and the point stay, on the ticks too.
#[test]
fn a_range_around_a_prefix_keeps_the_unit() {
    let run = &phase().0;
    let value = ValueAxisState::default();
    let a = axis(run.clock(), 14.4, 0.1, 1320.0);
    let mut lane = SeriesLane::default();
    let mut frame = |hi: f64| {
        let given = RangeRule::Bounds(ValueBounds::new(-hi, hi).expect("in order"));
        let track = SeriesTrack::open_with(run.chain(), run.track(), given).expect("a track");
        let i = input((&a, run.clock()), &value, Tick(14_450_000_000), (NumberWidth::Natural, CursorReadout::Held));
        series::layout_into(run.chain(), &track, &i, &mut lane).expect("a lane");
        let units = |t: &str| t.split('|').filter_map(|t| t.split_once(' ')).map(|(_, u)| u.to_owned()).collect::<Vec<_>>();
        let mut all = units(&line(&lane));
        all.extend(lane.ticks.iter().filter_map(|t| lane.text(t.text).split_once(' ')).map(|(_, u)| u.to_owned()));
        all.dedup();
        all
    };
    assert_eq!(frame(0.95), ["mA"]);
    for hi in [1.05, 0.98, 1.15, 0.9] {
        assert_eq!(frame(hi), ["mA"], "±{hi} A: under 1 200 mA");
    }
    assert_eq!(frame(1.3), ["A"], "past the margin");
    for hi in [1.05, 0.98, 0.85] {
        assert_eq!(frame(hi), ["A"], "±{hi} A: over 0.8 A");
    }
    assert_eq!(frame(0.7), ["mA"], "past the margin back");
}

/// A number as a lane writes it, read back.
fn number(text: &str) -> f64 {
    text.replace(['\u{2007}', '\u{2008}', '\u{2009}'], "")
        .replace('\u{2212}', "-")
        .parse()
        .expect("a number")
}

/// The card has a row per channel: its value zoomed in, the least, mean and most under the point zoomed out, with the
/// unit once beside the title (TL-350).
#[test]
fn the_card_has_each_channel_s_value_or_its_spread() {
    let (run, track) = phase();
    let value = ValueAxisState::default();
    let card = |span_s: f64, len: f64| {
        let a = axis(run.clock(), 12.55, span_s, len);
        let mut lane = SeriesLane::default();
        let at = input((&a, run.clock()), &value, Tick(12_551_000_000), (NumberWidth::Natural, CursorReadout::Held));
        series::layout_into(run.chain(), track, &at, &mut lane).expect("a lane");
        lane.card(30.0).expect("the pointer over data")
    };
    let near = card(0.003, 1320.0);
    assert_eq!((near.rows.len(), near.rows_all), (3, 3));
    for r in &near.rows {
        let LaneValue::One(v) = &r.value else { panic!("one sample: {r:?}") };
        assert!(number(v).is_finite() && r.unit.ends_with('A') && !r.name.is_empty(), "{r:?}");
    }
    let far = card(2.0, 1000.0);
    assert_eq!(far.rows.len(), 3);
    for r in &far.rows {
        let LaneValue::Spread { least, mean, most } = &r.value else {
            panic!("many samples: {r:?}")
        };
        let [least, mean, most] = [least, mean, most].map(|v| number(v));
        assert!(least <= mean && mean <= most && least < most, "{r:?}");
        assert_eq!(r.unit, "", "the unit stands beside the title");
    }
    let key = far.key.as_ref().expect("the unit");
    assert!(key.value.is_empty() && key.unit.ends_with('A'), "{key:?}");
    assert!(far.beside.as_deref().is_some_and(|b| b.ends_with(" a point")), "{:?}", far.beside);
}
