//! The time ruler's layout (E2, frame 12): ladder, tick life, label fit, folds and a second clock's comb.

use std::time::Instant;

use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, ClockOrigin, MapSegment, Rate, Ratio64, Tick, TickSpan};
use eventfull_view::ruler::{
    self, LADDER_NS, LabelFit, LandmarkKind, OffsetReference, Reference, RulerInput, RulerLayout, RulerStyle, Scale, SpineKind, levels,
    tick_len,
};
use eventfull_view::{FOLD_ALONG_PX, IdleMode, Orientation, TimeAxis, Viewport, Window};
use exact_units::Magnitude;

use crate::span;

/// 18 Nov 2026 12:03:14 UTC in ns since the Unix epoch.
const BASE: i64 = 1_795_003_394_000_000_000;

fn utc() -> Clock {
    Clock::with_tick_resolution(ClockKey(1), ClockOrigin::UnixEpoch, Rate::new(Magnitude::pow10(9)), "host".to_owned()).expect("valid")
}

/// A width like the tick font's: 6.5 points a character, 7 bold.
fn width(text: &str, bold: bool) -> f64 {
    text.chars().count() as f64 * if bold { 7.0 } else { 6.5 }
}

fn fit(o: Orientation) -> LabelFit<'static> {
    LabelFit { orientation: o, width: &width }
}

/// The axis of `span_s` seconds around `centre` (ns from BASE) over `len` points: 55 % before it, 45 % after.
fn axis(centre: i64, span_s: f64, len: f64) -> TimeAxis {
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE + centre)), -0.55 * span_s, span_s).expect("valid");
    TimeAxis::new(&utc(), w, Viewport::new(len).expect("positive"), &[], IdleMode::Folded).expect("on the clock")
}

fn input<'a>(
    clock: &'a Clock,
    style: RulerStyle,
    cursor: Option<Tick>,
    selection: Option<TickSpan>,
    markers: &'a [(Tick, u32)],
) -> RulerInput<'a> {
    RulerInput {
        style,
        clock,
        cursor,
        selection,
        markers,
        data: &[],
        idle: &[],
        reference: OffsetReference::CursorElseStart,
    }
}

#[test]
fn the_ladder_nests() {
    for (a, b) in LADDER_NS.iter().zip(LADDER_NS.iter().skip(1)) {
        assert!(b > a && b % a == 0, "{a} does not divide {b}");
    }
    assert_eq!(LADDER_NS.last(), Some(&86_400_000_000_000));
}

/// The tick heights of frame 12's table.
#[test]
fn ticks_grow_as_the_table_says() {
    assert_eq!(tick_len(2.9), 0.0);
    assert_eq!(tick_len(3.0), 2.0);
    assert!((tick_len(4.4) - 4.0).abs() < 1e-9);
    assert!((tick_len(22.0) - 9.592).abs() < 1e-3);
    assert_eq!(tick_len(44.0), 12.0);
    assert_eq!(tick_len(1000.0), 12.0);
    // 180 ms over 1000 points: 1 ms is 5.6 points apart, the finest level drawn
    let lv = levels(0.18 / 1000.0);
    assert_eq!(lv.first().map(|l| l.step_ns), Some(1_000_000));
    assert!(lv.iter().all(|l| l.spacing_px >= 3.0));
}

/// Labels at the finest level whose label fits: width + 14 horizontally, 20 points vertically, so vertical labels
/// come one level finer; the level two steps coarser is bold; the prefix shows once.
#[test]
fn labels_fit_by_orientation() {
    let clock = utc();
    let a = axis(452_837_400, 0.18, 1000.0);
    let h = ruler::layout(&a, &input(&clock, RulerStyle::Instrument, None, None, &[]), &fit(Orientation::Horizontal));
    let v = ruler::layout(&a, &input(&clock, RulerStyle::Instrument, None, None, &[]), &fit(Orientation::Vertical));
    let wall = |l: &RulerLayout| l.labels.iter().filter(|l| l.scale == Scale::Wall).cloned().collect::<Vec<_>>();
    let (hw, vw) = (wall(&h), wall(&v));
    // every label keeps five characters past the prefix: "14.360"
    assert_eq!(h.prefix, "12:03:");
    assert!(hw.iter().all(|l| l.text.starts_with("14.") && l.text.chars().count() == 6), "{hw:?}");
    // 10 ms horizontally (55.6 points against 39 + 14), 5 ms vertically (27.8 points against 20)
    let step = |l: &[eventfull_view::ruler::RulerLabel]| match l {
        [a, b, ..] => b.along - a.along,
        _ => panic!("fewer than two labels: {l:?}"),
    };
    assert!((step(&hw) - 10e-3 / 0.18 * 1000.0).abs() < 1e-6, "{hw:?}");
    assert!((step(&vw) - 5e-3 / 0.18 * 1000.0).abs() < 1e-6, "{vw:?}");
    assert!(hw.iter().any(|l| l.bold) && hw.iter().any(|l| !l.bold));
    assert!(hw.iter().filter(|l| l.bold).all(|l| l.text.ends_with("00")));
}

/// A 34 µs window 12 h into the day still lands on whole nanoseconds of the ladder.
#[test]
fn ticks_land_on_exact_nanoseconds() {
    let a = axis(452_837_400, 34e-6, 1000.0);
    let clock = utc();
    let l = ruler::layout(&a, &input(&clock, RulerStyle::Instrument, None, None, &[]), &fit(Orientation::Horizontal));
    let fine = i128::from(levels(a.s_per_px()).first().expect("a level").step_ns);
    let walls: Vec<_> = l.ticks.iter().filter(|t| t.scale == Scale::Wall).collect();
    assert!(walls.len() > 10);
    for t in walls {
        let ns = a.ns_floor(a.seconds_at(t.along) + 1e-10);
        let off = ns.rem_euclid(fine);
        assert!(off == 0 || off == fine - 1, "tick at {ns} is not on {fine}");
    }
}

/// Offsets count from the cursor, else from the window start (OQ14 (a)).
#[test]
fn offsets_count_from_the_cursor_else_the_start() {
    let clock = utc();
    let a = axis(0, 0.18, 1000.0);
    let cur = Tick(BASE);
    let l = ruler::layout(&a, &input(&clock, RulerStyle::Instrument, Some(cur), None, &[]), &fit(Orientation::Horizontal));
    assert_eq!(l.reference, Reference::Cursor);
    assert!(l.labels.iter().any(|x| x.scale == Scale::Offset && x.text == "0"));
    let flag = l.cursor.expect("on the axis");
    assert!((flag.along - 550.0).abs() < 1e-6);
    assert_eq!(flag.text, "12:03:14.000\u{2009}000");
    let l = ruler::layout(&a, &input(&clock, RulerStyle::Instrument, None, None, &[]), &fit(Orientation::Horizontal));
    assert_eq!((l.reference, l.reference_along), (Reference::WindowStart, Some(0.0)));
    assert!(l.cursor.is_none());
}

/// The instrument style's landmarks: the extent with its rate inside the selection, edges' offsets outside, a
/// marker on its tick; the spine accent over the selection.
#[test]
fn landmarks_mark_the_selection_and_markers() {
    let clock = utc();
    let a = axis(0, 0.18, 2000.0);
    let sel = span(BASE - 15_800_000, BASE + 7_700_000);
    let markers = [(Tick(BASE - 59_400_000), 1), (Tick(BASE + 10_800_000), 2)];
    let l = ruler::layout(
        &a,
        &input(&clock, RulerStyle::Instrument, Some(Tick(BASE)), Some(sel), &markers),
        &fit(Orientation::Horizontal),
    );
    let texts: Vec<_> = l.landmarks.iter().map(|m| (m.kind, m.text.as_str())).collect();
    assert!(texts.contains(&(LandmarkKind::Span, "Δ 23.5 ms · 42.6 Hz")), "{texts:?}");
    assert!(texts.contains(&(LandmarkKind::Edge, "\u{2212}15.8 ms")), "{texts:?}");
    assert!(texts.contains(&(LandmarkKind::Marker, "M1 \u{2212}59.4 ms")), "{texts:?}");
    assert!(l.spine.iter().any(|s| s.kind == SpineKind::Selection));
    let v = ruler::layout(
        &a,
        &input(&clock, RulerStyle::Instrument, Some(Tick(BASE)), Some(sel), &markers),
        &fit(Orientation::Vertical),
    );
    assert!(v.landmarks.iter().any(|m| m.text == "Δ 23.5 ms\n42.6 Hz"), "Δ and rate on two lines vertically");
}

/// What each style draws: the instrument and vernier two combs, the compact one comb of offsets; vertical compact
/// labels carry their offset on a second line.
#[test]
fn styles_share_the_rules_and_differ_in_parts() {
    let clock = utc();
    let a = axis(0, 0.18, 1000.0);
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let get = |s| ruler::layout(&a, &input(&clock, s, Some(Tick(BASE)), None, &[]), &fit(o));
        let (ia, vb, cc) = (get(RulerStyle::Instrument), get(RulerStyle::Vernier), get(RulerStyle::Compact));
        let has = |l: &RulerLayout, s| l.ticks.iter().any(|t| t.scale == s);
        assert!(has(&ia, Scale::Wall) && has(&ia, Scale::Offset));
        assert!(has(&vb, Scale::Wall) && has(&vb, Scale::Offset));
        assert!(!has(&cc, Scale::Wall) && has(&cc, Scale::Offset));
        assert_eq!(ia.prefix, cc.prefix, "one prefix rule");
        assert!(vb.spine.is_empty() && cc.spine.is_empty());
    }
    let cv = ruler::layout(&a, &input(&clock, RulerStyle::Compact, Some(Tick(BASE)), None, &[]), &fit(Orientation::Vertical));
    let walls: Vec<f64> = cv.labels.iter().filter(|l| l.scale == Scale::Wall).map(|l| l.along).collect();
    let offs: Vec<f64> = cv.labels.iter().filter(|l| l.scale == Scale::Offset).map(|l| l.along).collect();
    assert_eq!(walls, offs);
}

/// Idle folded: a 22 point band with its length, the comb on one scale either side; in true time a skip pill.
#[test]
fn idle_folds_or_gets_a_skip_pill() {
    let clock = utc();
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), 0.0, 60.0).expect("valid");
    let vp = Viewport::new(1000.0).expect("positive");
    let idle = [span(BASE + 10_000_000_000, BASE + 44_700_000_000)];
    let folded = TimeAxis::new(&clock, w, vp, &idle, IdleMode::Folded).expect("axis");
    assert_eq!(folded.pieces().len(), 2);
    let [f] = folded.folds() else { panic!("one fold") };
    let [p0, p1] = folded.pieces() else { panic!("two pieces") };
    assert_eq!(f.along1 - f.along0, FOLD_ALONG_PX);
    assert!((p1.along1 - 1000.0).abs() < 1e-9);
    assert!(folded.along_at(20.0).is_none(), "inside the fold");
    assert!((folded.along_clamped(20.0) - (f.along0 + f.along1) / 2.0).abs() < 1e-9);
    let scale = |p: &eventfull_view::Piece| (p.along1 - p.along0) / (p.t1_s - p.t0_s);
    assert!((scale(p0) - scale(p1)).abs() < 1e-9);
    let mut inp = input(&clock, RulerStyle::Instrument, None, None, &[]);
    inp.idle = &idle;
    let l = ruler::layout(&folded, &inp, &fit(Orientation::Horizontal));
    assert_eq!(l.folds.iter().map(|f| f.text.as_str()).collect::<Vec<_>>(), ["34.7 s"]);
    assert!(
        l.labels.iter().all(|x| x.along < f.along0 - 1.0 || x.along > f.along1 + 1.0),
        "labels keep off the fold"
    );
    assert!(l.ticks.iter().all(|t| t.along <= f.along0 + 1e-6 || t.along >= f.along1 - 1e-6));
    assert!(l.skips.is_empty());

    let true_time = TimeAxis::new(&clock, w, vp, &idle, IdleMode::TrueTime).expect("axis");
    assert!(true_time.folds().is_empty());
    let l = ruler::layout(&true_time, &inp, &fit(Orientation::Horizontal));
    assert_eq!(l.skips.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["skip 34.7 s idle ›"]);

    // a short idle stretch does not fold
    let short = [span(BASE + 10_000_000_000, BASE + 11_000_000_000)];
    assert!(TimeAxis::new(&clock, w, vp, &short, IdleMode::Folded).expect("axis").folds().is_empty());
}

/// A device clock through its map: ticks at round device times, a segment boundary as a jump.
#[test]
fn a_device_clock_through_its_map() {
    let host = utc();
    let dev =
        Clock::with_tick_resolution(ClockKey(2), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "dev0".to_owned()).expect("valid");
    // device 1234.0037 s at host BASE + 400 ms; at host +462.5 ms the device reads 1.8 ms more
    let d0 = 1_234_003_700_000i64;
    let h0 = BASE + 400_000_000;
    let cut = d0 + 62_500_000;
    let s1 = MapSegment::new(
        Tick(d0 - 1_000_000_000),
        Some(Tick(cut)),
        Tick(h0 - 1_000_000_000),
        Ratio64::new(1, 1).expect("ratio"),
        0,
    )
    .expect("segment");
    let s2 = MapSegment::offset(Tick(cut + 1_800_000), Tick(h0 + 62_500_000));
    let map = ClockMap::new(ClockKey(2), ClockKey(1), vec![s1, s2]).expect("map");
    let a = axis(452_837_400, 0.18, 1000.0);
    let c = ruler::mapped_comb(&a, &host, &dev, &map, &fit(Orientation::Horizontal));
    assert_eq!(c.jumps.iter().map(|j| j.text.as_str()).collect::<Vec<_>>(), ["+1.8 ms jump"]);
    assert!(!c.ticks.is_empty() && !c.labels.is_empty());
    assert!(c.labels.iter().all(|l| l.text.ends_with(" s")), "{:?}", c.labels);
    let own = ruler::own_comb(&a, &host, &fit(Orientation::Horizontal));
    assert!(!own.labels.is_empty());
}

/// Over 100 000 random windows, styles and orientations: every tick and label inside the axis, no two labels of
/// one line overlapping, wall labels clear of the cursor flag.
#[test]
fn no_labels_overlap_over_random_windows() {
    let clock = utc();
    let mut rng = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    for i in 0..100_000 {
        let span_s = 10f64.powf(-7.0 + 13.0 * next());
        let len = 200.0 + 2000.0 * next();
        let centre = (next() * 86_400e9) as i64;
        let a = axis(centre, span_s, len);
        let style = match i % 3 {
            0 => RulerStyle::Instrument,
            1 => RulerStyle::Vernier,
            _ => RulerStyle::Compact,
        };
        let o = if i % 2 == 0 {
            Orientation::Horizontal
        } else {
            Orientation::Vertical
        };
        let off = |k: f64| (k * span_s * 1e9) as i64;
        let cursor = (next() < 0.8).then(|| Tick(BASE + centre + off(next() - 0.55)));
        let (sa, sb) = (BASE + centre + off(next() - 0.6), BASE + centre + off(next() * 0.5 - 0.3));
        let selection = (sb > sa).then(|| span(sa, sb));
        let markers = [
            (Tick(BASE + centre + off(next() - 0.55)), 1),
            (Tick(BASE + centre + off(next() - 0.55)), 2),
        ];
        let f = fit(o);
        let l = ruler::layout(&a, &input(&clock, style, cursor, selection, &markers), &f);
        check(&l, &a, &f, style, o);
    }
}

fn check(l: &RulerLayout, a: &TimeAxis, f: &LabelFit, style: RulerStyle, o: Orientation) {
    let len = a.len_px();
    for t in &l.ticks {
        assert!(t.along >= -1e-6 && t.along <= len + 1e-6, "tick at {} of {len}", t.along);
    }
    let lines = if style == RulerStyle::Compact && o == Orientation::Vertical {
        2.0
    } else {
        1.0
    };
    let half = |text: &str, bold: bool| match o {
        Orientation::Horizontal => f.size(text, bold) / 2.0,
        Orientation::Vertical => lines * 6.0,
    };
    let mut wall: Vec<(f64, f64)> = l
        .labels
        .iter()
        .filter(|x| x.scale == Scale::Wall)
        .map(|x| (x.along - half(&x.text, x.bold), x.along + half(&x.text, x.bold)))
        .collect();
    let mut lower: Vec<(f64, f64)> = Vec::new();
    if !(style == RulerStyle::Compact && o == Orientation::Vertical) {
        lower.extend(
            l.labels
                .iter()
                .filter(|x| x.scale == Scale::Offset)
                .map(|x| (x.along - half(&x.text, false), x.along + half(&x.text, false))),
        );
        lower.extend(l.landmarks.iter().map(|m| {
            let h = f.size(&m.text, m.kind == LandmarkKind::Span) / 2.0;
            (m.along - h, m.along + h)
        }));
    }
    for set in [&mut wall, &mut lower] {
        set.sort_by(|x, y| x.0.total_cmp(&y.0));
        for (a0, a1) in set.iter() {
            assert!(*a0 >= 0.0 && *a1 <= len, "label {a0}..{a1} outside 0..{len}");
        }
        for (x, y) in set.iter().zip(set.iter().skip(1)) {
            assert!(x.1 <= y.0, "labels overlap: {x:?} {y:?} in {l:?}");
        }
    }
    if o == Orientation::Horizontal
        && let Some(c) = &l.cursor
    {
        let h = (f.size(&c.text, true) + 10.0) / 2.0;
        let x = c.along.clamp(h, (len - h).max(h));
        assert!(wall.iter().all(|(a0, a1)| *a1 <= x - h || *a0 >= x + h), "a wall label under the flag");
    }
}

/// Layout under 0.2 ms a frame: a 2000 point ruler with cursor, selection and markers.
#[test]
fn layout_fits_the_frame_budget() {
    let clock = utc();
    let a = axis(452_837_400, 0.18, 2000.0);
    let sel = span(BASE + 437_000_000, BASE + 460_500_000);
    let markers = [(Tick(BASE + 393_000_000), 1), (Tick(BASE + 463_000_000), 2)];
    let inp = input(&clock, RulerStyle::Instrument, Some(Tick(BASE + 452_837_400)), Some(sel), &markers);
    let f = fit(Orientation::Horizontal);
    let mut times: Vec<f64> = (0..200)
        .map(|_| {
            let t = Instant::now();
            std::hint::black_box(ruler::layout(&a, &inp, &f));
            t.elapsed().as_secs_f64()
        })
        .collect();
    times.sort_by(f64::total_cmp);
    let median = times.get(times.len() / 2).copied().expect("timed");
    assert!(median < 0.2e-3, "median layout {:.3} ms", median * 1e3);
}

/// S26: the cursor else the window start by default; always the window start; a pinned reference.
#[test]
fn offsets_reference_is_a_setting() {
    let clock = utc();
    let a = axis(0, 0.18, 1000.0);
    let mut inp = input(&clock, RulerStyle::Instrument, Some(Tick(BASE)), None, &[]);
    let f = fit(Orientation::Horizontal);
    assert_eq!(ruler::layout(&a, &inp, &f).reference, Reference::Cursor);
    inp.reference = OffsetReference::WindowStart;
    let l = ruler::layout(&a, &inp, &f);
    assert_eq!((l.reference, l.reference_along), (Reference::WindowStart, Some(0.0)));
    let pin = Tick(BASE + 50_000_000);
    inp.reference = OffsetReference::Pinned(pin);
    let l = ruler::layout(&a, &inp, &f);
    assert_eq!(l.reference, Reference::Pinned);
    let at = l.reference_along.expect("on the axis");
    assert!((at - (550.0 + 0.05 / 0.18 * 1000.0)).abs() < 1e-6, "{at}");
    assert!(l.labels.iter().any(|x| x.scale == Scale::Offset && x.text == "0" && (x.along - at).abs() < 1e-6));
    let mut v = crate::view(0.0, 1.0);
    assert_eq!(v.offset_reference(), OffsetReference::CursorElseStart);
    v.set_offset_reference(OffsetReference::Pinned(pin));
    assert_eq!(v.offset_reference(), OffsetReference::Pinned(pin));
}
