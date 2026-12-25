//! A dense group's density bars while zooming (TL-30): the picture stays and only stretches, a steady signal is level,
//! a burst and a pause keep their place, and a pan changes nothing.

use eventfull_samples::EventsRun;
use eventfull_view::events::{self, BIN_PX, BinCache, CountScale, EventLane, EventLaneInput, Glyph, GroupGlyph, GroupShape, LEVEL_MIN};
use eventfull_view::{Orientation, Texts};
use exact_units::Magnitude;

use crate::events::{LANE_PX, LINE_PX, axis, plain, run_of, width};

/// The lane's length, in points.
const LEN: f64 = 1000.0;
/// Zoom steps an octave in the sweeps.
const STEPS: u32 = 64;
/// The most a bar's height changes at one time over one of [STEPS], as a share of the band.
const STEP_MAX: f64 = 0.03;
/// The most the bars of a steady signal differ, as a share of the band.
const LEVEL_WITHIN: f64 = 0.01;

/// A run of instants at `ticks` of a nanosecond clock.
fn run(ticks: impl IntoIterator<Item = i64>) -> EventsRun {
    let items: Vec<_> = ticks.into_iter().map(|t| (t, t, 0)).collect();
    run_of(Magnitude::pow10(9), &items)
}

/// Seconds as ticks.
#[expect(clippy::cast_possible_truncation, reason = "test times are small")]
fn ns(s: f64) -> i64 {
    (s * 1e9).round() as i64
}

/// The lane of `run` from `start` for `span` seconds, read from `bins` where the window is dense.
fn lane(run: &EventsRun, (start, span): (f64, f64), bins: &mut BinCache) -> EventLane {
    let flags = plain();
    let look = |_: u64, _: u32, _: &mut Texts| {};
    let a = axis(run.clock(), start, span, LEN);
    let input = EventLaneInput {
        axis: &a,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: LANE_PX,
        flags: &flags,
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: false,
        width: &width,
        line_px: LINE_PX,
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    let mut lane = EventLane::default();
    events::layout_into(&run.reads().expect("reads"), &input, Some(bins), &mut lane).expect("a lane");
    lane
}

/// The height of the bar drawn at `x` points along `lane`; None outside a histogram, as at a cell line.
fn height(lane: &EventLane, x: f64) -> Option<f64> {
    let group = lane.marks.iter().find_map(|m| match &m.glyph {
        Glyph::Group(g) if g.shape == GroupShape::Histogram && m.along0 <= x && x < m.along1 => Some(g),
        _ => None,
    });
    let g = group?;
    let k = ((x - g.bins_from) / g.bin_px).floor();
    Some(lane.bins(g).get(k as usize).copied().unwrap_or(0.0))
}

/// The spans of a sweep zooming in from `span` over two octaves.
fn zooms(span: f64) -> impl Iterator<Item = f64> {
    (0..=2 * STEPS).map(move |k| span * (-f64::from(k) / f64::from(STEPS)).exp2())
}

/// The least and the greatest height of the groups over `at` seconds of the view from `start` for `span`.
fn extremes(l: &EventLane, (start, span): (f64, f64), at: impl Iterator<Item = f64>) -> (f64, f64) {
    at.filter_map(|t| height(l, (t - start) / span * LEN))
        .fold((f64::MAX, 0.0), |(lo, hi), h| (lo.min(h), hi.max(h)))
}

/// Times over the middle of a window centred on `mid` for `span` seconds.
fn times(mid: f64, span: f64) -> impl Iterator<Item = f64> {
    (0..400).map(move |i| mid + span * 0.9 * (f64::from(i) / 400.0 - 0.5))
}

/// Items a point at the zoomed-out end of the sweeps: from a group that is about to part, over the lane read from the
/// store's segments, to the one read from bins.
const DENSITIES: [f64; 4] = [2.0, 6.0, 25.0, 100.0];
/// Items a second, about those of the CAN track the bars were seen to jump on.
const PER_S: f64 = 6.0;

/// Steady items draw level bars at every zoom.
#[test]
fn steady_items_draw_level_bars_at_every_zoom() {
    for per_px in DENSITIES {
        let widest = LEN * per_px / PER_S;
        let r = run((0..).map(|i| f64::from(i) / PER_S).take_while(|t| *t < widest * 1.2).map(ns));
        let (mid, mut bins) = (widest * 0.6, BinCache::default());
        for span in zooms(widest) {
            let view = (mid - span / 2.0, span);
            let l = lane(&r, view, &mut bins);
            let (lo, hi) = extremes(&l, view, times(mid, span));
            assert!(lo > 0.0 && hi - lo <= LEVEL_WITHIN, "{per_px} a point over {span} s: {lo} to {hi}");
        }
    }
}

/// Over a zoom in small steps, the height at one time changes by little from a frame to the next, on a steady signal
/// and on a random one, across the changes of level too.
#[test]
fn heights_stay_while_zooming() {
    for (per_px, random) in DENSITIES.into_iter().flat_map(|d| [(d, false), (d, true)]) {
        let widest = LEN * per_px / PER_S;
        let (mut rng, mut t) = (eventfull_datagen::Rng::new(5), 0.0);
        let mut ticks = Vec::new();
        while t < widest * 1.2 {
            ticks.push(ns(t));
            t += if random { -(1.0 - rng.unit()).ln() } else { 1.0 } / PER_S;
        }
        let r = run(ticks);
        let (mid, mut bins) = (widest * 0.6, BinCache::default());
        let at: Vec<f64> = times(mid, widest / 4.0).collect();
        let mut was: Option<Vec<Option<f64>>> = None;
        for span in zooms(widest) {
            let l = lane(&r, (mid - span / 2.0, span), &mut bins);
            let now: Vec<Option<f64>> = at.iter().map(|t| height(&l, (t - mid + span / 2.0) / span * LEN)).collect();
            if let Some(was) = &was {
                let most = now.iter().zip(was).filter_map(|(a, b)| Some(((*a)? - (*b)?).abs())).fold(0.0, f64::max);
                assert!(most <= STEP_MAX, "{per_px} a point, random {random}, {span} s: a height moved by {most}");
            }
            was = Some(now);
        }
    }
}

/// The bars of a group hold its items at every zoom, an uneven group's too: their heights, read back as items in
/// [BIN_PX] points of time, sum to its count.
#[test]
fn the_bars_hold_every_item() {
    // one block of the item tree, so one group: 1000 items over 100 s and 1000 more within 5 s of them
    let mut ticks: Vec<i64> = (0..1000).map(|i| ns(100.0 + f64::from(i) / 10.0)).collect();
    ticks.extend((0..1000).map(|i| ns(130.0 + f64::from(i) / 200.0)));
    ticks.sort_unstable();
    let (r, mut bins) = (run(ticks), BinCache::default());
    for span in zooms(1000.0) {
        let l = lane(&r, (150.0 - span / 2.0, span), &mut bins);
        let [m] = l.marks.as_slice() else {
            panic!("one group, not {}", l.marks.len())
        };
        let Glyph::Group(g) = &m.glyph else { panic!("a group") };
        let full = (CountScale::default().full_count() as f64).log10();
        let items = |h: f64| 10f64.powf((h - LEVEL_MIN) / (1.0 - LEVEL_MIN) * full) * g.bin_px / BIN_PX;
        let sum: f64 = l.bins(g).iter().filter(|h| **h > 0.0).map(|h| items(*h)).sum();
        // a bar at either end holds part of an item and is drawn as one
        assert!((sum - 2000.0).abs() <= 8.0, "{span} s: {sum} items");
    }
}

/// A burst stands over the steady items round it and a pause is empty, each at its place, at every zoom.
#[test]
fn a_burst_and_a_pause_keep_their_place() {
    // 20 items a second, a burst of 200 a second in [300, 303), a pause in [320, 330)
    let mut ticks: Vec<i64> = (0..13_000).map(|i| ns(f64::from(i) / 20.0)).collect();
    ticks.extend((0..600).map(|i| ns(300.0 + f64::from(i) / 200.0)));
    ticks.retain(|t| !(ns(320.0)..ns(330.0)).contains(t));
    ticks.sort_unstable();
    let r = run(ticks);
    let mut bins = BinCache::default();
    for span in zooms(300.0) {
        let view = (315.0 - span / 2.0, span);
        let l = lane(&r, view, &mut bins);
        // a bar is under 4 points wide, and an item shows at most one bar from its time
        let off = 8.0 * span / LEN;
        let over = |from: f64, to: f64| extremes(&l, view, (0..200).map(move |i| from + (to - from) * f64::from(i) / 200.0));
        let burst = over(300.0 + off.min(1.4), 303.0 - off.min(1.4));
        let round = over(304.0 + off, 319.0 - off);
        assert!(burst.1 > round.1 + 0.08, "{span} s: the burst {burst:?} over {round:?}");
        assert!(round.1 - round.0 <= LEVEL_WITHIN, "{span} s: no burst after it: {round:?}");
        assert_eq!(over(320.0 + off, 330.0 - off).1, 0.0, "{span} s: the pause is empty");
    }
}

/// A pan moves the bars with their items and changes no height.
#[test]
fn a_pan_changes_no_bar() {
    let r = run((0..12_000).map(|i| ns(f64::from(i) / 6.0 + 0.05 * f64::from(i % 7))));
    let (span, mut bins) = (400.0, BinCache::default());
    let first = lane(&r, (800.0, span), &mut bins);
    for k in 1..200 {
        let by = f64::from(k) * 0.37 * span / LEN;
        let l = lane(&r, (800.0 + by, span), &mut bins);
        for i in 0..800 {
            // away from a bar's edge, where the rounding of the axis picks one side or the other
            let t = 850.0 + f64::from(i) * 0.37;
            let (a, b) = (height(&first, (t - 800.0) / span * LEN), height(&l, (t - 800.0 - by) / span * LEN));
            assert!(a.zip(b).is_none_or(|(a, b)| (a - b).abs() < 1e-9), "pan {k}, {t} s: {a:?} then {b:?}");
        }
    }
}
