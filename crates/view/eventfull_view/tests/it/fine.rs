//! Times finer than the clock's tick (CORE-62): texts of exact points and differences, and zooming down to 1 fs.

use eventfull_time::{
    AxisAnchor, Clock, ClockKey, ClockMap, ClockOrigin, ExactTicks, FloatSecs, MapSegment, Moment, Rate, Ratio64, Tick, Ticks,
};
use eventfull_view::ruler::{self, LabelFit, OffsetReference, RulerInput, RulerStyle, Scale, THIN_SPACE};
use eventfull_view::time_text::{clock_time, duration_exact};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, ViewState, Viewport, Window};
use exact_units::Magnitude;

use crate::ns;

/// 2 h 30 min in ns.
const FAR: i64 = 9_000_000_000_000;

fn plain(s: &str) -> String {
    s.replace(THIN_SPACE, "")
}

fn apart(whole: i64, num: u128, den: u128) -> ExactTicks {
    ExactTicks::new(Ticks(whole), num, den).expect("below one")
}

#[test]
fn an_exact_difference_reads_in_a_fitting_unit() {
    let clock = ns();
    // ticks of 1 ns, a millionth of one is 1 fs
    let cases: &[(ExactTicks, &str)] = &[
        (apart(3_000_000_000, 0, 1), "3 s"),
        (apart(1_200_000, 0, 1), "1.2 ms"),
        (apart(-1_200_000, 0, 1), "\u{2212}1.2 ms"),
        (apart(1_200_000, 1, 1_000_000), "1.200000000001 ms"),
        (apart(999_999, 999_999, 1_000_000), "999.999999999 \u{b5}s"),
        (apart(-1_200_001, 999_999, 1_000_000), "\u{2212}1.200000000001 ms"),
        (apart(5_000, 0, 1), "5 \u{b5}s"),
        (apart(5, 0, 1), "5 ns"),
        (apart(0, 5, 1_000), "5 ps"),
        (apart(-1, 3, 4), "\u{2212}250 ps"),
        (apart(0, 1, 1_000_000), "1 fs"),
        (apart(-1, 999_999, 1_000_000), "\u{2212}1 fs"),
        (apart(0, 1, 3), "~333.333 ps"),
        (apart(200_000_000_000, 1, 1_000_000), "3 min 20.000000000000001 s"),
        (apart(0, 0, 1), "0 s"),
    ];
    for (d, want) in cases {
        assert_eq!(plain(&duration_exact(&clock, *d, None).to_string()), *want, "{d:?}");
    }
    let at = |d, point| plain(&duration_exact(&clock, d, Some(FloatSecs::of(point))).to_string());
    assert_eq!(at(apart(1_200_000, 1, 1_000_000), 1e-9), "~1.2 ms", "the zoom has no room for the femtosecond");
    assert_eq!(at(apart(1_200_000, 1, 1_000_000), 1e-15), "1.200000000001 ms");
    assert_eq!(at(apart(1_200_000, 0, 1), 1e-4), "1.2 ms", "exactly that");
    assert_eq!(at(apart(1_200_000, 0, 1), 1e-3), "~1 ms", "a point is a millisecond");
    assert_eq!(at(apart(-1, 3, 4), 1e-12), "\u{2212}250 ps");
}

#[test]
fn an_exact_point_reads_as_a_clock_time() {
    let clock = ns();
    let moment = |tick, num, den| Moment::new(Tick(tick), num, den).expect("below one");
    let cases = [
        (moment(3_400_000_000, 0, 1), None, "0:00:03.400"),
        (moment(3_400_000_000, 1, 1_000_000), None, "0:00:03.400000000000001"),
        (moment(3_399_999_999, 999_999, 1_000_000), None, "0:00:03.399999999999999"),
        (moment(3_400_000_000, 1, 2), None, "0:00:03.400000000500"),
        (moment(3_400_000_000, 1, 3), None, "~0:00:03.400000000333"),
        (moment(-1, 1, 2), None, "\u{2212}0:00:00.000000000500"),
        (moment(-1_000_001, 999_999, 1_000_000), None, "\u{2212}0:00:00.001000000000001"),
        (moment(3_400_000_000, 1, 1_000_000), Some(1.0), "~0:00:03.400"),
        (moment(3_400_000_000, 1, 1_000_000), Some(1e-15), "0:00:03.400000000000001"),
        (moment(3_400_000_000, 1, 2), Some(1e-18), "0:00:03.400000000500"),
        (moment(59_999_999_999, 999_999, 1_000_000), Some(1e-3), "~0:01:00.000"),
    ];
    for (t, point, want) in cases {
        let text = clock_time(&clock, t, point.map(FloatSecs::of)).to_string();
        assert_eq!(plain(&text), want, "{t:?} at {point:?}");
    }
}

fn width(text: &str, _: bool) -> f64 {
    text.chars().count() as f64 * 6.5
}

fn input(clock: &Clock) -> RulerInput<'_> {
    RulerInput {
        style: RulerStyle::Instrument,
        clock,
        cursor: None,
        selection: None,
        markers: &[],
        data: NO_SPANS,
        idle: NO_SPANS,
        reference: OffsetReference::WindowStart,
        played_from: None,
        looping: false,
        date: eventfull_view::ruler::DateStyle::Iso,
        wall_zero: None,
        extent: eventfull_view::HeldExtent::default(),
    }
}

/// The femtoseconds of a wall text of a free clock, "02:30:00.000 000 000 000 003".
fn femtos(text: &str) -> i128 {
    let text = plain(text);
    let (hms, frac) = text.split_once('.').expect("a fraction");
    let s = hms.split(':').fold(0, |a, x| a * 60 + x.parse::<i128>().expect("a number"));
    assert_eq!(frac.len(), 15, "to femtoseconds: {text}");
    s * 1_000_000_000_000_000 + frac.parse::<i128>().expect("digits")
}

/// Every wall label and tick of `a`, whose window starts `start` tenths of a femtosecond after tick `anchor` and is
/// `span` of them long over 1000 points, stands where exact arithmetic puts it.
fn stands_exactly(a: &TimeAxis, clock: &Clock, anchor: i64, start: i128, span: i128) {
    let l = ruler::layout(a, &input(clock), &LabelFit::new(Orientation::Horizontal, &width));
    let px_per_tenth = 1000.0 / span as f64;
    let first = i128::from(anchor) * 10_000_000 + start;
    let labels: Vec<_> = l.labels.iter().filter(|x| x.scale == Scale::Wall && !x.edge).collect();
    assert!(!labels.is_empty(), "a wall label at {anchor}: {l:?}");
    for x in labels {
        let at = femtos(&format!("{}{}", l.prefix, x.text));
        let want = (10 * at - first) as f64 * px_per_tenth;
        assert!((x.along - want).abs() < 1e-3, "{}{} at {} not {want}", l.prefix, x.text, x.along);
    }
    let ticks: Vec<_> = l.ticks.iter().filter(|t| t.scale == Scale::Wall).collect();
    assert!(!ticks.is_empty(), "ticks at {anchor}");
    for t in ticks {
        let fs = (t.along / px_per_tenth + start as f64) / 10.0;
        assert!((fs - fs.round()).abs() < 1e-3, "a tick at {fs} fs from the anchor {anchor}");
    }
}

#[test]
fn the_ruler_steps_by_femtoseconds_near_zero_and_hours_in() {
    let clock = ns();
    for anchor in [0, FAR, FAR + 123_456_789] {
        // 1 fs, 10 fs and 100 fs, across a nanosecond and in the middle of one
        for (start, span) in [(5, 10), (30, 100), (9_999_950, 100), (5_000_000, 1_000)] {
            let w = Window::new(
                AxisAnchor::new(ClockKey(1), Tick(anchor)),
                FloatSecs::of(start as f64 * 1e-16),
                FloatSecs::of(span as f64 * 1e-16),
            )
            .expect("valid");
            let a = TimeAxis::new(&clock, w, Viewport::new(1000.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
            stands_exactly(&a, &clock, anchor, start, span);
        }
    }
}

#[test]
fn a_view_zooms_to_a_femtosecond_hours_in() {
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(9_000.0), FloatSecs::of(10.0)).expect("valid");
    let mut v = ViewState::new(ns(), w).expect("same clock");
    let vp = Viewport::new(1000.0).expect("positive");
    for _ in 0..60 {
        v.zoom_about_px(300.0, 2.0, vp).expect("zooms");
    }
    let w = v.window();
    assert!((w.span().get() - 1e-15).abs() < 1e-18, "{w:?}");
    assert!(w.anchor().tick.0 >= FAR && w.start().get().abs() < 2e-9, "anchored near: {w:?}");
    let a = v.axis(vp).expect("an axis");
    let l = ruler::layout(&a, &input(&ns()), &LabelFit::new(Orientation::Horizontal, &width));
    assert!(l.labels.iter().any(|x| x.scale == Scale::Wall), "{l:?}");
    for _ in 0..60 {
        v.zoom_about_px(300.0, 0.5, vp).expect("zooms out");
    }
    let start = v.window().start().get() + v.window().anchor().tick.0 as f64 * 1e-9;
    assert!(start < 9_003.0 && v.window().span().get() > 5.0, "back out: {:?}", v.window());
}

#[test]
fn a_second_clock_steps_by_femtoseconds_hours_in() {
    let host = ns();
    let device =
        Clock::with_tick_resolution(ClockKey(2), ClockOrigin::Free, Rate::new(Magnitude::pow10(12)), "ps".to_owned()).expect("valid");
    let seg = MapSegment::new(Tick(0), None, Tick(0), Ratio64::new(1, 1000).expect("a rate"), 0).expect("a segment");
    let map = ClockMap::new(ClockKey(2), ClockKey(1), vec![seg]).expect("a map");
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(FAR)), FloatSecs::of(3e-15), FloatSecs::of(1e-14)).expect("valid");
    let a = TimeAxis::new(&host, w, Viewport::new(1000.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
    let comb = ruler::mapped_comb(&a, &host, &device, &map, &LabelFit::new(Orientation::Horizontal, &width));
    assert!(comb.ticks.len() >= 9, "{comb:?}");
    for t in &comb.ticks {
        let fs = t.along / 100.0 + 3.0;
        assert!((fs - fs.round()).abs() < 1e-3, "a tick {fs} fs after the anchor: {comb:?}");
    }
}
