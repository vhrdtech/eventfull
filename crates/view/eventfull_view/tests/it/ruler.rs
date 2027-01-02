//! The time ruler's layout (E2, frame 12): ladder, tick life, label fit, folds and a second clock's comb.

use eventfull_time::push_fmt;
use std::cell::Cell;

use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockMap, ClockOrigin, FloatSecs, MapSegment, Rate, Ratio64, Tick, TickSpan};
use eventfull_view::ruler::{
    self, APPROX, DateStyle, Grid, Instant, LABEL_FADE_PX, LabelFit, LandmarkKind, MINUS, OffsetReference, Pointed, RULER_LEN_PX_MAX,
    Reference, RulerInput, RulerLabel, RulerLayout, RulerSize, RulerStyle, Rung, SEL_EDGE_PX, Scale, SpineKind, THIN_SPACE,
    days_from_civil, label_alpha, ladder, levels, nests, tick_len,
};
use eventfull_view::{
    FOLD_ALONG_PX, FOLD_MIN_PX, FOLD_STRETCH_MAX, FoldOptions, IdleMode, NO_SPANS, Orientation, Spans, TimeAxis, ViewState, Viewport,
    Window,
};
use exact_units::Magnitude;

use crate::span;

/// 18 Nov 2026 12:03:14 UTC in ns since the Unix epoch.
const BASE: i64 = 1_795_003_394_000_000_000;

fn clock(origin: ClockOrigin, num: u64, den: u64) -> Clock {
    Clock::with_tick_resolution(ClockKey(1), origin, Rate::new(Magnitude::ratio(num, den)), "host".to_owned()).expect("valid")
}

fn utc() -> Clock {
    clock(ClockOrigin::UnixEpoch, 1_000_000_000, 1)
}

thread_local! {
    /// Calls of [width], to bound the work of a layout.
    static WIDTHS: Cell<u64> = const { Cell::new(0) };
}

/// A width like the tick font's: 6.5 points a character, 7 bold.
fn width(text: &str, bold: bool) -> f64 {
    WIDTHS.with(|w| w.set(w.get() + 1));
    text.chars().count() as f64 * if bold { 7.0 } else { 6.5 }
}

fn fit(o: Orientation) -> LabelFit<'static> {
    LabelFit::new(o, &width)
}

/// The axis of `span_s` seconds of `c` around tick `centre` over `len` points: 55 % before it, 45 % after.
fn axis_on(c: &Clock, centre: i64, span_s: f64, len: f64) -> TimeAxis {
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(centre)), FloatSecs::of(-0.55 * span_s), FloatSecs::of(span_s)).expect("valid");
    TimeAxis::new(c, w, Viewport::new(len).expect("positive"), NO_SPANS, IdleMode::Folded).expect("on the clock")
}

/// The axis of `span_s` seconds around `centre` (ns from BASE) on [utc].
fn axis(centre: i64, span_s: f64, len: f64) -> TimeAxis {
    axis_on(&utc(), BASE + centre, span_s, len)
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
        data: NO_SPANS,
        idle: NO_SPANS,
        reference: OffsetReference::CursorElseStart,
        played_from: None,
        looping: false,
        date: DateStyle::Iso,
        wall_zero: None,
        extent: eventfull_view::HeldExtent::default(),
    }
}

fn plain(c: &Clock) -> RulerInput<'_> {
    input(c, RulerStyle::Instrument, None, None, &[])
}

/// `text` without the spaces that keep its width or part its thousands.
fn said(text: &str) -> String {
    text.replace(['\u{2007}', THIN_SPACE], "")
}

fn walls(l: &RulerLayout) -> Vec<RulerLabel> {
    l.labels.iter().filter(|x| x.scale == Scale::Wall).cloned().collect()
}

fn texts(l: &[RulerLabel]) -> Vec<&str> {
    l.iter().map(|x| x.text.as_str()).collect()
}

/// A wall text read back: "2026-11-18 12:03:14.452 820", or "84:03" on a clock without a calendar.
fn parse_wall(text: &str, g: &Grid, calendar: bool) -> Instant {
    let text = text.trim_start_matches(APPROX).replace([THIN_SPACE, '\u{202F}'], "");
    let (neg, text) = match text.strip_prefix(MINUS) {
        Some(t) => (true, t.to_owned()),
        None => (false, text),
    };
    let (date, time) = if calendar {
        match text.split_once(' ') {
            Some((d, t)) => (Some(d.to_owned()), Some(t.to_owned())),
            None => (Some(text.clone()), None),
        }
    } else {
        (None, Some(text.clone()))
    };
    let mut sec = 0i128;
    if let Some(d) = date {
        let mut p = d.split('-').map(|x| x.parse::<i128>().expect("a number"));
        let y = p.next().expect("a year");
        let y = if neg { -y } else { y };
        let (m, dd) = (p.next().unwrap_or(1), p.next().unwrap_or(1));
        sec = days_from_civil(y, m, dd) * 86_400;
    }
    let mut sub = 0i128;
    if let Some(t) = time {
        let (hms, frac) = t.split_once('.').map_or((t.as_str(), ""), |(a, b)| (a, b));
        let mut p = hms.split(':').map(|x| x.parse::<i128>().expect("a number"));
        let (h, mi, s) = (p.next().expect("hours"), p.next().expect("minutes"), p.next().unwrap_or(0));
        sec += h * 3600 + mi * 60 + s;
        if !frac.is_empty() {
            let f: i128 = frac.parse().expect("digits");
            sub = f * (g.per_s() / 10i128.pow(frac.len() as u32));
        }
    }
    let t = Instant { sec, sub };
    if neg && !calendar {
        g.sub(Instant { sec: 0, sub: 0 }, t)
    } else {
        t
    }
}

#[test]
fn the_ladder_nests() {
    for (num, den, calendar) in [
        (1_000_000_000, 1, true),
        (1_000_000_000, 1, false),
        (32_768, 1, false),
        (1, 3_600, true),
    ] {
        let g = Grid::of_rate(num, den).expect("grid");
        let lad = ladder(&g, calendar);
        for (a, b) in lad.iter().zip(lad.iter().skip(1)) {
            assert!(b.nominal().get() > a.nominal().get(), "{a:?} then {b:?}");
        }
        // every coarser step is a step of every finer one
        let t = Instant { sec: 20_775 * 86_400, sub: 0 };
        for (i, a) in lad.iter().enumerate().take(lad.len().min(40)) {
            for b in lad.iter().skip(i + 1).take(4).filter(|b| nests(*a, **b)) {
                let f = b.floor(t, Instant { sec: 0, sub: 0 }, &g);
                assert!(a.holds(f, Instant { sec: 0, sub: 0 }, &g), "{a:?} does not hold {b:?}'s {f:?}");
            }
        }
    }
    let g = Grid::of_rate(32_768, 1).expect("grid");
    assert_eq!(
        ladder(&g, false).first(),
        Some(&Rung::Sub { n: 1, k: 5 }),
        "10 µs: the finest step under a 30.5 µs tick"
    );
    let g = Grid::of_rate(1_000_000_000_000_000, 1).expect("grid");
    assert_eq!(ladder(&g, false).first(), Some(&Rung::Sub { n: 1, k: 15 }), "a femtosecond clock reaches 1 fs");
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
    let g = Grid::of_rate(1_000_000_000, 1).expect("grid");
    let lv = levels(&ladder(&g, true), 0.18 / 1000.0);
    assert_eq!(lv.first().map(|l| l.rung), Some(Rung::Sub { n: 1, k: 3 }));
    assert!(lv.iter().all(|l| l.spacing_px >= 3.0));
}

/// Labels at the finest level whose label fits: width + 14 horizontally, 20 points vertically, so vertical labels
/// come one level finer; the level two steps coarser is bold; the prefix shows once.
#[test]
fn labels_fit_by_orientation() {
    let clock = utc();
    let a = axis(452_837_400, 0.18, 1000.0);
    let h = ruler::layout(&a, &plain(&clock), &fit(Orientation::Horizontal));
    let v = ruler::layout(&a, &plain(&clock), &fit(Orientation::Vertical));
    let (hw, vw) = (walls(&h), walls(&v));
    // every label keeps five characters past the prefix: "14.360"
    assert_eq!(h.prefix, "2026-11-18 12:03:");
    assert!(hw.iter().all(|l| l.text.starts_with("14.") && l.text.chars().count() == 6), "{hw:?}");
    // 10 ms horizontally (55.6 points against 39 + 14), 5 ms vertically (27.8 points against 20)
    let step = |l: &[RulerLabel]| match l {
        [a, b, ..] => b.along - a.along,
        _ => panic!("fewer than two labels: {l:?}"),
    };
    assert!((step(&hw) - 10e-3 / 0.18 * 1000.0).abs() < 1e-6, "{hw:?}");
    assert!((step(&vw) - 5e-3 / 0.18 * 1000.0).abs() < 1e-6, "{vw:?}");
    assert!(hw.iter().any(|l| l.bold) && hw.iter().any(|l| !l.bold));
    assert!(hw.iter().filter(|l| l.bold).all(|l| l.text.ends_with("00")));
}

/// Ticks of a 34 µs window 12 h into the day land on exact steps of the ladder, and so do those of a 32 768 Hz
/// clock, whose ticks are no whole nanosecond.
#[test]
fn ticks_land_on_exact_steps() {
    for (c, centre, span_s) in [
        (utc(), BASE + 452_837_400, 34e-6),
        (clock(ClockOrigin::Boot, 32_768, 1), 1 << 40, 0.04),
    ] {
        let a = axis_on(&c, centre, span_s, 1000.0);
        let g = *a.grid();
        let l = ruler::layout(&a, &plain(&c), &fit(Orientation::Horizontal));
        let calendar = c.origin() == ClockOrigin::UnixEpoch;
        let fine = levels(&ladder(&g, calendar), a.s_per_px()).first().expect("a level").rung;
        let ticks: Vec<_> = l.ticks.iter().filter(|t| t.scale == Scale::Wall).collect();
        assert!(ticks.len() > 10);
        for t in ticks {
            let at = a.instant_floor(a.offset_at(t.along));
            let zero = Instant { sec: 0, sub: 0 };
            let near = [at, g.add(at, g.from_units(1)), g.sub(at, g.from_units(1))];
            assert!(near.iter().any(|x| fine.holds(*x, zero, &g)), "tick at {at:?} is not on {fine:?}");
        }
        for w in walls(&l) {
            let t = parse_wall(&format!("{}{}", l.prefix, w.text), &g, calendar);
            let x = a.along_at(a.offset_of_instant(t)).expect("on the axis");
            assert!((x - w.along).abs() < 1e-6, "{} reads {x}, drawn at {}", w.text, w.along);
        }
    }
}

/// Above a day the wall scale is a calendar: 40 days read dates, a year every 15 days, a century years (UTC).
#[test]
fn long_windows_read_dates() {
    let clock = utc();
    let f = fit(Orientation::Horizontal);
    let day = 86_400.0;
    for (span_s, prefix, sample) in [
        // every 2 days: a window of 40 days across a new year writes the year, which a day apart cannot hold (TL-64)
        (40.0 * day, "2026-", "11-21"),
        (365.0 * day, "", "2027-02-16"),
        (100.0 * 365.25 * day, "", "2000"),
    ] {
        let ax = axis(0, span_s, 2000.0);
        let l = ruler::layout(&ax, &plain(&clock), &f);
        let w = walls(&l);
        assert_eq!(l.prefix, prefix, "{span_s} s: {:?}", texts(&w));
        assert!(texts(&w).contains(&sample), "{span_s} s: {:?}", texts(&w));
        for (a, b) in w.iter().zip(w.iter().skip(1)) {
            assert_ne!(a.text, b.text);
        }
    }
    // a clock without a calendar counts hours on
    let free = clock_free();
    let l = ruler::layout(&axis_on(&free, 40 * 86_400 * 1_000_000_000, 4.0 * day, 1000.0), &plain(&free), &f);
    assert!(texts(&walls(&l)).iter().any(|t| t.starts_with("96")), "{:?}", texts(&walls(&l)));
}

fn clock_free() -> Clock {
    clock(ClockOrigin::Free, 1_000_000_000, 1)
}

/// A day-month-year wall text read back as ISO: the prefix and the label joined, then "18 Nov 2026 12:03" as
/// "2026-11-18 12:03".
fn dmy_to_iso(prefix: &str, label: &str) -> String {
    let joined = match prefix.chars().last() {
        None => label.to_owned(),
        Some(':' | '.' | ' ' | THIN_SPACE) => format!("{prefix}{label}"),
        Some(_) => format!("{prefix} {label}"),
    };
    let lead = if joined.starts_with(APPROX) { "~" } else { "" };
    let (mut y, mut m, mut d, mut time) = (None, None, None, None);
    for tok in joined.trim_start_matches(APPROX).split(' ') {
        let months = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        if let Some(i) = months.iter().position(|x| *x == tok) {
            m = Some(i + 1);
        } else if tok.contains(':') {
            time = Some(tok.to_owned());
        } else if tok.starts_with(MINUS) || tok.chars().count() > 2 {
            y = Some(tok.to_owned());
        } else {
            d = Some(tok.parse::<u32>().expect("a day"));
        }
    }
    let mut out = format!("{lead}{}", y.expect("a year"));
    if let Some(m) = m {
        push_fmt!(out, "-{m:02}");
    }
    if let Some(d) = d {
        push_fmt!(out, "-{d:02}");
    }
    if let Some(t) = time {
        push_fmt!(out, " {t}");
    }
    out
}

/// O1: dates read "18 Nov 2026" by default, in the head and in day, month and year labels; ISO is the setting's
/// other value. Over random windows each label read back names its tick.
#[test]
fn dates_read_day_month_year_by_default() {
    let clock = utc();
    let f = fit(Orientation::Horizontal);
    let mut inp = plain(&clock);
    inp.date = DateStyle::default();
    let day = 86_400.0;
    for (span_s, prefix, sample) in [
        (40.0 * day, "2026", "21 Nov"),
        (0.18, "18 Nov 2026 12:03:", "14.000"),
        // 15-day labels of two-digit days need more than their 82 pt: months (TL-64)
        (365.0 * day, "", "Feb 2027"),
        (100.0 * 365.25 * day, "", "2000"),
    ] {
        let l = ruler::layout(&axis(0, span_s, 2000.0), &inp, &f);
        assert_eq!(l.prefix, prefix, "{span_s} s");
        assert!(texts(&walls(&l)).contains(&sample), "{span_s} s: {:?}", texts(&walls(&l)));
    }
    let mut cur = inp;
    cur.cursor = Some(Tick(BASE + 452_837_400));
    let l = ruler::layout(&axis(0, 40.0 * day, 2000.0), &cur, &f);
    assert_eq!(l.cursor.map(|c| c.text).as_deref(), Some("18 Nov 2026 12:03:14.452\u{2009}837\u{2009}400"));
    let mut rng = 0x2545_f491_u64;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    for i in 0..4000 {
        let span_s = 10f64.powf(-6.0 + 15.0 * next());
        let a = axis((next() * 86_400e9) as i64, span_s, 200.0 + 2000.0 * next());
        let o = if i % 2 == 0 {
            Orientation::Horizontal
        } else {
            Orientation::Vertical
        };
        let l = ruler::layout(&a, &inp, &fit(o));
        let w = walls(&l);
        assert_ne!(w, [] as [eventfull_view::ruler::RulerLabel; 0]);
        for x in w.iter().filter(|x| !x.edge) {
            let t = parse_wall(&dmy_to_iso(&l.prefix, &x.text), a.grid(), true);
            let at = a.along_at(a.offset_of_instant(t)).expect("on the axis");
            assert!((at - x.along).abs() < 1e-3, "{:?} + {:?} reads {at}, drawn at {}", l.prefix, x.text, x.along);
        }
    }
}

/// N3: between a day and a month the calendar steps 2, 5, 10 and 15 days from each month's first; 120 days over
/// 2000 points are labelled every 5 days, each label on a drawn tick.
#[test]
fn day_rungs_fill_the_gap_to_a_month() {
    let g = Grid::of_rate(1_000_000_000, 1).expect("grid");
    let lad = ladder(&g, true);
    let days: Vec<Rung> = lad.iter().copied().filter(|r| matches!(r, Rung::Days(_))).collect();
    assert_eq!(days, [Rung::Days(2), Rung::Days(5), Rung::Days(10), Rung::Days(15)]);
    let zero = Instant { sec: 0, sub: 0 };
    let day = |y, m, d| Instant { sec: days_from_civil(y, m, d) * 86_400, sub: 0 };
    // 15 days: the 1st and the 16th; February's 16th stays (13 days left), January's 31st is no step
    assert_eq!(Rung::Days(15).next(day(2026, 1, 16), &g), day(2026, 2, 1));
    assert_eq!(Rung::Days(15).next(day(2026, 2, 1), &g), day(2026, 2, 16));
    assert_eq!(Rung::Days(15).floor(day(2026, 1, 31), zero, &g), day(2026, 1, 16));
    assert_eq!(Rung::Days(2).next(day(2026, 1, 29), &g), day(2026, 1, 31));
    assert_eq!(Rung::Days(2).next(day(2026, 1, 31), &g), day(2026, 2, 1));
    assert!(nests(Rung::Days(5), Rung::Days(15)) && !nests(Rung::Days(10), Rung::Days(15)));

    let clock = utc();
    let a = axis(0, 120.0 * 86_400.0, 2000.0);
    let l = ruler::layout(&a, &plain(&clock), &fit(Orientation::Horizontal));
    let w = walls(&l);
    assert!(w.len() >= 15, "{:?}", texts(&w));
    for x in &w {
        let t = parse_wall(&format!("{}{}", l.prefix, x.text), &g, true);
        let (_, _, d) = ruler::civil_from_days(t.sec / 86_400);
        assert!([1, 6, 11, 16, 21, 26].contains(&d), "{} is no 5-day step", x.text);
        assert!(
            l.ticks.iter().any(|k| k.scale == Scale::Wall && (k.along - x.along).abs() < 1e-6),
            "{} has no tick",
            x.text
        );
    }
}

/// N1, O2: a window inside one tick of a 32 768 Hz clock: one edge label names that tick, in full; the flag shows
/// the tick's time down to the tick, 30.517 578 125 µs, with no "~"; a 3 Hz clock's tick reads "~".
#[test]
fn a_window_inside_one_tick() {
    let c = clock(ClockOrigin::Free, 32_768, 1);
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(1)), FloatSecs::of(1e-6), FloatSecs::of(3e-9)).expect("valid");
    let a = TimeAxis::new(&c, w, Viewport::new(1000.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
    let mut inp = input(&c, RulerStyle::Instrument, Some(Tick(1)), None, &[]);
    inp.reference = OffsetReference::WindowStart;
    let l = ruler::layout(&a, &inp, &fit(Orientation::Horizontal));
    let w = walls(&l);
    let [one] = w.as_slice() else { panic!("one edge label: {w:?}") };
    assert!(one.edge);
    let tick = "00:00:00.000\u{2009}030\u{2009}517\u{2009}578\u{2009}125";
    assert_eq!(format!("{}{}", l.prefix, one.text), tick);
    assert!(l.cursor.is_none(), "the cursor's tick starts before the window");
    let a = axis_on(&c, 1, 3e-9, 1000.0);
    let l = ruler::layout(&a, &input(&c, RulerStyle::Instrument, Some(Tick(1)), None, &[]), &fit(Orientation::Horizontal));
    assert_eq!(l.cursor.as_ref().map(|c| c.text.clone()).as_deref(), Some(tick));
    let w = walls(&l);
    let [one] = w.as_slice() else { panic!("one edge label: {w:?}") };
    assert_eq!(format!("{}{}", l.prefix, one.text), "00:00:00.000\u{2009}000", "tick 0 holds the window's start");
    // a 3 Hz clock, 1 ms at tick 1: the edge names tick 1, a third of a second, rounded and marked
    let third = clock(ClockOrigin::Free, 3, 1);
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(1)), FloatSecs::of(0.0), FloatSecs::of(1e-3)).expect("valid");
    let a = TimeAxis::new(&third, w, Viewport::new(1000.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
    let l = ruler::layout(&a, &plain(&third), &fit(Orientation::Horizontal));
    let w = walls(&l);
    let [one] = w.as_slice() else { panic!("one edge label: {w:?}") };
    assert!(one.edge);
    assert_eq!(format!("{}{}", l.prefix, one.text), "~00:00:00.333");
    // the nanosecond host at a 3 ns span: labels and the flag to the nanosecond
    let host = utc();
    let a = axis(452_837_400, 3e-9, 1000.0);
    let l = ruler::layout(
        &a,
        &input(&host, RulerStyle::Instrument, Some(Tick(BASE + 452_837_400)), None, &[]),
        &fit(Orientation::Horizontal),
    );
    assert_eq!(l.cursor.as_ref().map(|c| c.text.clone()).as_deref(), Some("12:03:14.452\u{2009}837\u{2009}400"));
    assert!(walls(&l).len() >= 2);
}

/// O2: the flag shows the cursor's tick in full at every zoom, never fewer digits; vertically on two lines where one
/// is too wide.
#[test]
fn the_flag_is_exact_at_every_zoom() {
    let clock = utc();
    let cur = Tick(BASE + 452_837_400);
    for span_s in [540.0, 24.0, 0.18, 0.0026, 34e-6] {
        let a = axis(452_837_400, span_s, 1000.0);
        let inp = input(&clock, RulerStyle::Instrument, Some(cur), None, &[]);
        let h = ruler::layout(&a, &inp, &fit(Orientation::Horizontal));
        let text = h.cursor.expect("on the axis").text;
        assert!(text.ends_with("12:03:14.452\u{2009}837\u{2009}400"), "{span_s} s: {text}");
        for style in RulerStyle::ALL {
            let mut inp = inp;
            inp.style = style;
            let v = ruler::layout(&a, &inp, &fit(Orientation::Vertical));
            let flag = v.cursor.expect("on the axis");
            let lines: Vec<&str> = flag.text.split('\n').collect();
            // the compact style's 76 point column takes three
            let most = if style == RulerStyle::Compact { 3 } else { 2 };
            assert!(lines.len() <= most, "{span_s} s, {style:?}: {lines:?}");
            assert!(
                flag.text.replace('\n', "\u{2009}").ends_with("452\u{2009}837\u{2009}400"),
                "{span_s} s: {:?}",
                flag.text
            );
            assert!(!flag.text.starts_with(APPROX));
        }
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
    assert_eq!(flag.text, "12:03:14.000\u{2009}000\u{2009}000", "the date is in the prefix");
    let l = ruler::layout(&a, &plain(&clock), &fit(Orientation::Horizontal));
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
    let inp = input(&clock, RulerStyle::Instrument, Some(Tick(BASE)), Some(sel), &markers);
    let l = ruler::layout(&a, &inp, &fit(Orientation::Horizontal));
    let texts: Vec<_> = l.landmarks.iter().map(|m| (m.kind, m.text.as_str())).collect();
    assert!(
        texts.iter().any(|(k, t)| *k == LandmarkKind::Span && said(t) == "Δ 23.500 ms · 42.55 Hz"),
        "{texts:?}"
    );
    assert!(texts.contains(&(LandmarkKind::Edge, "\u{2212}15.8 ms")), "{texts:?}");
    assert!(texts.contains(&(LandmarkKind::Marker, "M1 \u{2212}59.4 ms")), "{texts:?}");
    assert!(l.spine.iter().any(|s| s.kind == SpineKind::Selection));
    let v = ruler::layout(&a, &inp, &fit(Orientation::Vertical));
    assert!(
        v.landmarks.iter().any(|m| m.text == "Δ\n23.500 ms\n42.55 Hz"),
        "Δ, extent and rate on lines vertically: {:?}",
        v.landmarks
    );
}

/// Vertically, a landmark too wide for the column shortens or goes: a marker keeps its name alone.
#[test]
fn vertical_landmarks_fit_across() {
    let clock = utc();
    let a = axis(0, 600.0, 600.0);
    let markers = [(Tick(BASE - 178_000_000_000), 1)];
    let sel = span(BASE - 100_000_000_000, BASE + 100_000_000_000);
    let inp = input(&clock, RulerStyle::Instrument, Some(Tick(BASE)), Some(sel), &markers);
    let v = ruler::layout(&a, &inp, &fit(Orientation::Vertical));
    let room = RulerStyle::Instrument.label_room_v(Scale::Offset);
    for m in &v.landmarks {
        for line in m.text.split('\n') {
            assert!(width(line, m.kind == LandmarkKind::Span) <= room, "{line:?} is wider than {room}");
        }
    }
    let m = v.landmarks.iter().find(|m| m.kind == LandmarkKind::Marker).expect("the marker");
    assert_eq!(m.text, "M1", "\"M1 −2 min 58 s\" does not fit");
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
#[expect(
    clippy::float_cmp_const,
    reason = "the layout takes this value from the constant itself; no arithmetic rounds it"
)]
fn idle_folds_or_gets_a_skip_pill() {
    let clock = utc();
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), FloatSecs::of(0.0), FloatSecs::of(60.0)).expect("valid");
    let vp = Viewport::new(1000.0).expect("positive");
    let idle = Spans::new([span(BASE + 10_000_000_000, BASE + 44_700_000_000)]);
    let folded = TimeAxis::new(&clock, w, vp, &idle, IdleMode::Folded).expect("axis");
    assert_eq!(folded.pieces().len(), 2);
    let [f] = folded.folds() else { panic!("one fold") };
    let [p0, p1] = folded.pieces() else { panic!("two pieces") };
    assert_eq!(f.along1 - f.along0, FOLD_ALONG_PX);
    assert!((p1.along1 - 1000.0).abs() < 1e-9);
    assert!(folded.along_at(FloatSecs::of(20.0)).is_none(), "inside the fold");
    assert!(
        (folded.along_clamped(FloatSecs::of(20.0)) - (f.along0 + 10.0 / 34.7 * FOLD_ALONG_PX)).abs() < 1e-9,
        "in proportion"
    );
    assert_eq!(f.closed, 1.0);
    let scale = |p: &eventfull_view::Piece| (p.along1 - p.along0) / (p.t1 - p.t0).get();
    assert!((scale(p0) - scale(p1)).abs() < 1e-9);
    let mut inp = plain(&clock);
    inp.idle = &idle;
    let l = ruler::layout(&folded, &inp, &fit(Orientation::Horizontal));
    assert_eq!(l.folds.iter().map(|f| f.text.as_str()).collect::<Vec<_>>(), ["34.7 s"]);
    assert!(
        l.labels.iter().all(|x| x.along < f.along0 - 1.0 || x.along > f.along1 + 1.0),
        "labels keep off the fold"
    );
    assert!(l.ticks.iter().all(|t| t.along <= f.along0 + 1e-6 || t.along >= f.along1 - 1e-6));
    assert_eq!(l.skips, [] as [eventfull_view::ruler::SkipPill; 0]);

    let true_time = TimeAxis::new(&clock, w, vp, &idle, IdleMode::TrueTime).expect("axis");
    assert_eq!(true_time.folds(), []);
    let l = ruler::layout(&true_time, &inp, &fit(Orientation::Horizontal));
    assert_eq!(l.skips.iter().map(|s| s.text.as_str()).collect::<Vec<_>>(), ["skip 34.7 s idle ›"]);

    // a short idle stretch does not fold
    let short = Spans::new([span(BASE + 10_000_000_000, BASE + 11_000_000_000)]);
    assert_eq!(TimeAxis::new(&clock, w, vp, &short, IdleMode::Folded).expect("axis").folds(), []);
}

/// A fold names its whole idle stretch, also past the window; a stretch covering the window does not fold.
#[test]
fn folds_keep_their_length_and_never_take_the_window() {
    let clock = utc();
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), FloatSecs::of(0.0), FloatSecs::of(1.0)).expect("valid");
    let vp = Viewport::new(978.0).expect("positive");
    // 99.5 s of idle from 500 ms into the window
    let past = Spans::new([span(BASE + 500_000_000, BASE + 100_000_000_000)]);
    let a = TimeAxis::new(&clock, w, vp, &past, IdleMode::Folded).expect("axis");
    let mut inp = plain(&clock);
    inp.idle = &past;
    let l = ruler::layout(&a, &inp, &fit(Orientation::Horizontal));
    assert_eq!(l.folds.iter().map(|f| f.text.as_str()).collect::<Vec<_>>(), ["~1 min 40 s"]);
    let all = Spans::new([span(BASE - 1_000_000_000, BASE + 2_000_000_000)]);
    let a = TimeAxis::new(&clock, w, vp, &all, IdleMode::Folded).expect("axis");
    assert_eq!(a.folds(), []);
    assert_eq!(a.pieces().len(), 1);
    assert!((a.s_per_px() - 1.0 / 978.0).abs() < 1e-12);
}

/// N4: a fold never draws the true time left more than [FOLD_STRETCH_MAX] times as wide as the unfolded window, so
/// idle covering all but 1 ms of a 2 s window stays mostly open; 70 % idle closes.
#[test]
fn a_fold_never_blows_up_a_sliver() {
    let clock = utc();
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), FloatSecs::of(0.0), FloatSecs::of(2.0)).expect("valid");
    let vp = Viewport::new(1000.0).expect("positive");
    let sliver = Spans::new([span(BASE - 10_000_000_000, BASE + 1_999_000_000)]);
    let a = TimeAxis::new(&clock, w, vp, &sliver, IdleMode::Folded).expect("axis");
    let k = (1.0 / a.s_per_px()) / (1000.0 / 2.0);
    assert!((k - FOLD_STRETCH_MAX).abs() < 1e-6, "held at the limit: {k}");
    assert!(a.folds().iter().all(|f| f.closed < 0.01), "{:?}", a.folds());
    let most = Spans::new([span(BASE + 300_000_000, BASE + 1_700_000_000)]);
    let a = TimeAxis::new(&clock, w, vp, &most, IdleMode::Folded).expect("axis");
    let [f] = a.folds() else { panic!("one fold") };
    assert_eq!(f.closed, 1.0);
    // over random idle stretches, the scale of true time stays within the factor
    let mut rng = 0x9e37_79b9_u64;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng % 2_000_000_000).cast_signed()
    };
    for _ in 0..2000 {
        let idle: Spans = (0..4)
            .map(|_| {
                let (x, y) = (next(), next());
                span(BASE + x.min(y), BASE + x.max(y))
            })
            .collect();
        let a = TimeAxis::new(&clock, w, vp, &idle, IdleMode::Folded).expect("axis");
        let k = (1.0 / a.s_per_px()) / (1000.0 / 2.0);
        assert!(k <= FOLD_STRETCH_MAX + 1e-9, "true time {k} times as wide: {:?}", a.pieces());
    }
}

/// N5: a million idle stretches in the window are found by bisection and sampling; the one long enough folds.
#[test]
fn many_idle_stretches_fold_the_long_one() {
    let clock = utc();
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), FloatSecs::of(0.0), FloatSecs::of(2.0)).expect("valid");
    let vp = Viewport::new(2000.0).expect("positive");
    let mut v: Vec<TickSpan> = (0..1_000_000i64).map(|k| span(BASE + k * 1_000, BASE + k * 1_000 + 500)).collect();
    v.push(span(BASE + 1_200_000_000, BASE + 1_500_000_000));
    let idle = Spans::new(v);
    let a = TimeAxis::new(&clock, w, vp, &idle, IdleMode::Folded).expect("axis");
    let [f] = a.folds() else { panic!("one fold: {:?}", a.folds()) };
    assert_eq!(f.span, span(BASE + 1_200_000_000, BASE + 1_500_000_000));
}

/// A device clock through its map: ticks at round device times, a segment boundary as a jump.
#[test]
fn a_device_clock_through_its_map() {
    let host = utc();
    let dev =
        Clock::with_tick_resolution(ClockKey(2), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "dev0".to_owned()).expect("valid");
    let a = axis(452_837_400, 0.18, 1000.0);
    // device 1234.0037 s at host BASE + 400 ms; at host +462.5 ms the device reads 1.8 ms more
    for (d0, jump, text) in [(1_234_003_700_000i64, 1_800_000, "+1.8 ms jump"), (1 << 60, 1, "+1 ns jump")] {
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
        let s2 = MapSegment::offset(Tick(cut + jump), Tick(h0 + 62_500_000));
        let map = ClockMap::new(ClockKey(2), ClockKey(1), vec![s1, s2]).expect("map");
        let c = ruler::mapped_comb(&a, &host, &dev, &map, &fit(Orientation::Horizontal));
        assert_eq!(c.jumps.iter().map(|j| j.text.as_str()).collect::<Vec<_>>(), [text]);
        assert!(!c.ticks.is_empty() && !c.labels.is_empty());
        assert!(c.labels.iter().all(|l| l.text.ends_with(" s")), "{:?}", c.labels);
    }
    let own = ruler::own_comb(&a, &host, &fit(Orientation::Horizontal));
    assert_ne!(own.labels, [] as [eventfull_view::ruler::RulerLabel; 0]);
}

/// Over 100 000 random windows from 1 ns to a century, styles and orientations: every tick and label inside the
/// axis, no two labels of one line overlapping, labels clear of the cursor flag and the selection's edges, within
/// the column vertically; wall labels read back to their tick, neighbours differ, and a ruler with room has one.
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
        let span_s = 10f64.powf(-9.0 + 18.5 * next());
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
        // S30: every ruler size, the font measured at it
        let k = RulerSize::ALL.iter().cycle().nth(i / 6).map_or(1.0, |s| s.factor());
        let w = move |t: &str, b: bool| width(t, b) * k;
        let f = LabelFit { scale: k, ..LabelFit::new(o, &w) };
        let l = ruler::layout(&a, &input(&clock, style, cursor, selection, &markers), &f);
        check(&l, &a, &f, style, o);
        if i % 4 < 2 {
            let bare = ruler::layout(&a, &input(&clock, style, None, None, &[]), &f);
            check(&bare, &a, &f, style, o);
            assert!(!walls(&bare).is_empty(), "no wall label at {span_s} s over {len}: {bare:?}");
        }
    }
}

/// N2: every ruler has a wall label, in both orientations, over seven clocks (ns, 32 768 Hz, 48 kHz, ps, 3 Hz, 1/3
/// Hz; on the Unix epoch and free), anchors near both ends of i64 and spans from 0.1 ps to 30 billion years; each
/// label fits across a vertical ruler, and an edge label names the tick the window starts in.
#[test]
fn every_ruler_has_a_wall_label() {
    let clocks = [
        clock(ClockOrigin::UnixEpoch, 1_000_000_000, 1),
        clock(ClockOrigin::Free, 1_000_000_000, 1),
        clock(ClockOrigin::Free, 32_768, 1),
        clock(ClockOrigin::UnixEpoch, 48_000, 1),
        clock(ClockOrigin::UnixEpoch, 1_000_000_000_000, 1),
        clock(ClockOrigin::Free, 3, 1),
        clock(ClockOrigin::UnixEpoch, 1, 3),
    ];
    let mut rng = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    let mut built = 0;
    for i in 0..20_000usize {
        let Some(c) = clocks.get(i % clocks.len()) else { continue };
        let span_s = 10f64.powf(-13.0 + 31.0 * next());
        let len = 200.0 + 2000.0 * next();
        let anchor = match i % 5 {
            0 => i64::MAX - (next() * 1e12) as i64,
            1 => i64::MIN + (next() * 1e12) as i64,
            _ => ((next() - 0.5) * 1.8e19) as i64,
        };
        let Ok(w) = Window::new(AxisAnchor::new(ClockKey(1), Tick(anchor)), FloatSecs::of(-0.5 * span_s), FloatSecs::of(span_s)) else {
            continue;
        };
        let Ok(a) = TimeAxis::new(c, w, Viewport::new(len).expect("positive"), NO_SPANS, IdleMode::Folded) else {
            continue;
        };
        built += 1;
        let o = if i % 2 == 0 {
            Orientation::Horizontal
        } else {
            Orientation::Vertical
        };
        let style = match i % 3 {
            0 => RulerStyle::Instrument,
            1 => RulerStyle::Vernier,
            _ => RulerStyle::Compact,
        };
        let l = ruler::layout(&a, &input(c, style, None, None, &[]), &fit(o));
        let w = walls(&l);
        assert!(
            !w.is_empty(),
            "no wall label: {span_s:e} s over {len:.0}, anchor {anchor}, {:?}, {o:?} {style:?}",
            c.ticks_per_second()
        );
        // the head's prefix stands for a wall label in full, its tooltip: every part of it is there
        assert!(!l.prefix_full.is_empty(), "a label in full");
        for part in l.prefix.trim_start_matches(APPROX).split(' ').map(|p| p.trim_end_matches([':', '.', '-'])) {
            assert!(l.prefix_full.contains(part), "{:?} in {:?}", l.prefix, l.prefix_full);
        }
        for x in &w {
            if o == Orientation::Vertical {
                assert!(width(&x.text, x.bold) <= style.label_room_v(Scale::Wall), "{:?} too wide across", x.text);
            }
            let g = a.grid();
            if x.edge
                && !l.prefix.starts_with(APPROX)
                && !x.text.starts_with(APPROX)
                && let Some(k) = g.tick_at(a.instant_floor(a.start()))
            {
                let start = g.tick(k);
                let full = ruler::fmt_wall_exact(start, g, c.origin() == ClockOrigin::UnixEpoch);
                assert_eq!(format!("{}{}", l.prefix, x.text), full, "the edge label names the start's tick");
            }
        }
    }
    assert!(built > 15_000, "{built} rulers built");
}

fn check(l: &RulerLayout, a: &TimeAxis, f: &LabelFit, style: RulerStyle, o: Orientation) {
    let len = a.len_px();
    for t in &l.ticks {
        assert!(t.along >= -1e-6 && t.along <= len + 1e-6, "tick at {} of {len}", t.along);
    }
    let compact_v = style == RulerStyle::Compact && o == Orientation::Vertical;
    let lines = if compact_v { 2.0 } else { 1.0 };
    let half = |text: &str, bold: bool| half_px(f, o, lines, text, bold);
    check_edge_fade(l, &half);
    let (mut wall, mut lower) = label_extents(l, f, compact_v, &half);
    if let Some(s) = l.selection {
        for x in [s.along0, s.along1] {
            for (a0, a1) in wall.iter().chain(&lower) {
                assert!(*a1 <= x - SEL_EDGE_PX || *a0 >= x + SEL_EDGE_PX, "a label {a0}..{a1} on the selection edge {x}");
            }
        }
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
    check_cursor_flag(l, f, o, len, &wall, &lower);
    if o == Orientation::Vertical {
        check_vertical_room(l, f, style);
    }
    check_walls_read_back(l, a);
}

/// Half of a label's extent along the ruler, in points, for labels of `lines` lines when vertical.
fn half_px(f: &LabelFit, o: Orientation, lines: f64, text: &str, bold: bool) -> f64 {
    match o {
        Orientation::Horizontal => f.size(text, bold) / 2.0,
        Orientation::Vertical => lines * f.px(6.0),
    }
}

/// The edge label cross-fades over a tick label fading out: together never more than opaque.
fn check_edge_fade(l: &RulerLayout, half: &dyn Fn(&str, bool) -> f64) {
    if let Some(e) = l.labels.iter().find(|x| x.edge) {
        let (e0, e1) = (e.along - half(&e.text, false), e.along + half(&e.text, false));
        for x in l.labels.iter().filter(|x| x.scale == Scale::Wall && !x.edge) {
            let (a0, a1) = (x.along - half(&x.text, x.bold), x.along + half(&x.text, x.bold));
            if a1 > e0 && a0 < e1 {
                assert!(e.alpha + x.alpha <= 1.0 + 1e-9, "edge label {} over a label {}", e.alpha, x.alpha);
            }
        }
    }
    for x in &l.labels {
        assert!((0.0..=1.0).contains(&x.alpha), "alpha {}", x.alpha);
    }
}

/// A label's start and end along the ruler, in points.
type Extent = (f64, f64);

/// The extents of the wall labels, and of the offsets and landmarks below them.
fn label_extents(l: &RulerLayout, f: &LabelFit, compact_v: bool, half: &dyn Fn(&str, bool) -> f64) -> (Vec<Extent>, Vec<Extent>) {
    let walls_n = l.labels.iter().filter(|y| y.scale == Scale::Wall).count();
    let wall: Vec<Extent> = l
        .labels
        .iter()
        .filter(|x| x.scale == Scale::Wall && (!x.edge || walls_n == 1))
        .map(|x| (x.along - half(&x.text, x.bold), x.along + half(&x.text, x.bold)))
        .collect();
    let mut lower: Vec<Extent> = Vec::new();
    if !compact_v {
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
    (wall, lower)
}

/// No wall label under the cursor's flag; vertically, no offset or landmark either.
fn check_cursor_flag(l: &RulerLayout, f: &LabelFit, o: Orientation, len: f64, wall: &[Extent], lower: &[Extent]) {
    let Some(c) = &l.cursor else { return };
    let (h, x) = match o {
        Orientation::Horizontal => {
            let h = f64::midpoint(f.size(&c.text, true), f.px(10.0));
            (h, c.along.clamp(h, (len - h).max(h)))
        }
        Orientation::Vertical => (f64::max(f.px(9.0), c.text.split('\n').count() as f64 * f.px(6.0) + f.px(3.0)), c.along),
    };
    assert!(
        wall.iter().all(|(a0, a1)| *a1 <= x - h || *a0 >= x + h),
        "a wall label under the flag {c:?} in {l:?}"
    );
    if o == Orientation::Vertical {
        assert!(
            lower.iter().all(|(a0, a1)| *a1 <= x - h || *a0 >= x + h),
            "a landmark or offset under the vertical flag {c:?} in {l:?}"
        );
    }
}

/// On a vertical ruler, every label and landmark line fits the room across.
fn check_vertical_room(l: &RulerLayout, f: &LabelFit, style: RulerStyle) {
    for x in &l.labels {
        let room = f.px(style.label_room_v(x.scale));
        assert!((f.width)(&x.text, x.bold) <= room, "{:?} wider than {room}", x.text);
    }
    for m in &l.landmarks {
        for line in m.text.split('\n') {
            assert!((f.width)(line, m.kind == LandmarkKind::Span) <= f.px(style.label_room_v(Scale::Offset)), "{line:?}");
        }
    }
}

/// Wall labels read back to their tick, and neighbours differ.
fn check_walls_read_back(l: &RulerLayout, a: &TimeAxis) {
    let g = a.grid();
    let mut w = walls(l);
    w.sort_by(|x, y| x.along.total_cmp(&y.along));
    for x in &w {
        let t = parse_wall(&format!("{}{}", l.prefix, x.text), g, true);
        if x.edge {
            // N1: the tick the window starts in, which on this clock is its unit
            assert_eq!(t, a.instant_floor(a.start()), "edge label {}{} is not the start's tick", l.prefix, x.text);
        } else {
            let at = a.along_at(a.offset_of_instant(t)).expect("on the axis");
            assert!((at - x.along).abs() < 1e-3, "{}{} reads {at}, drawn at {}", l.prefix, x.text, x.along);
        }
    }
    for (x, y) in w.iter().zip(w.iter().skip(1)) {
        assert_ne!(x.text, y.text, "neighbours read the same");
    }
}

/// Nothing grows with the input: a 10⁷ point viewport lays out [RULER_LEN_PX_MAX] points, 100 000 idle stretches
/// in true time cost a bisection and a bounded number of texts.
#[test]
fn work_is_bounded_by_the_ruler_not_the_input() {
    let clock = utc();
    let a = axis(0, 10.0, 1e7);
    let l = ruler::layout(&a, &plain(&clock), &fit(Orientation::Horizontal));
    assert!(l.ticks.len() as f64 <= 2.0 * RULER_LEN_PX_MAX / 3.0 + 2.0, "{} ticks", l.ticks.len());
    assert!(l.ticks.iter().all(|t| t.along <= RULER_LEN_PX_MAX));

    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), FloatSecs::of(0.0), FloatSecs::of(100.0)).expect("valid");
    let idle: Spans = (0..100_000i64).map(|k| span(BASE + k * 1_000_000, BASE + k * 1_000_000 + 500_000)).collect();
    let data: Spans = (0..100_000i64)
        .map(|k| span(BASE + k * 1_000_000 + 500_000, BASE + k * 1_000_000 + 999_000))
        .collect();
    let a = TimeAxis::new(&clock, w, Viewport::new(2000.0).expect("positive"), &idle, IdleMode::TrueTime).expect("axis");
    let mut inp = plain(&clock);
    inp.idle = &idle;
    inp.data = &data;
    WIDTHS.with(|w| w.set(0));
    let l = ruler::layout(&a, &inp, &fit(Orientation::Horizontal));
    let calls = WIDTHS.with(Cell::get);
    assert!(l.skips.is_empty(), "no stretch is wide enough for a pill");
    assert!(l.spine.len() <= 2000, "{} spine runs", l.spine.len());
    assert!(calls < 500, "{calls} widths measured");
}

/// A frame's work on a 2000 point ruler with cursor, selection and markers: bounded counts of ticks, labels and
/// widths measured (the time it takes is in eventfull_benchmarks, `ruler`).
#[test]
fn layout_work_fits_a_frame() {
    let clock = utc();
    let a = axis(452_837_400, 0.18, 2000.0);
    let sel = span(BASE + 437_000_000, BASE + 460_500_000);
    let markers = [(Tick(BASE + 393_000_000), 1), (Tick(BASE + 463_000_000), 2)];
    let inp = input(&clock, RulerStyle::Instrument, Some(Tick(BASE + 452_837_400)), Some(sel), &markers);
    WIDTHS.with(|w| w.set(0));
    let l = ruler::layout(&a, &inp, &fit(Orientation::Horizontal));
    let calls = WIDTHS.with(Cell::get);
    assert!(l.ticks.len() <= 800, "{} ticks", l.ticks.len());
    assert!(l.labels.len() <= 80, "{} labels", l.labels.len());
    assert!(calls <= 250, "{calls} widths measured");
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

/// TL-141: while the transport plays, offsets that count from the cursor count from where play began, so the offset
/// comb holds still under the moving playhead; a pinned reference and the window start stay as set.
#[test]
fn offsets_count_from_where_play_began_while_playing() {
    let clock = utc();
    let a = axis(0, 0.18, 1000.0);
    let f = fit(Orientation::Horizontal);
    let from = Tick(BASE + 50_000_000);
    let mut inp = input(&clock, RulerStyle::Instrument, Some(Tick(BASE + 90_000_000)), None, &[]);
    inp.played_from = Some(from);
    let l = ruler::layout(&a, &inp, &f);
    assert_eq!(l.reference, Reference::PlayStart);
    let at = l.reference_along.expect("on the axis");
    assert!((at - (550.0 + 0.05 / 0.18 * 1000.0)).abs() < 1e-6, "{at}");
    assert!(l.labels.iter().any(|x| x.scale == Scale::Offset && x.text == "0" && (x.along - at).abs() < 1e-6));
    inp.cursor = Some(Tick(BASE + 120_000_000));
    let moved = ruler::layout(&a, &inp, &f);
    let offsets = |l: &ruler::RulerLayout| -> Vec<(String, u64)> {
        l.labels
            .iter()
            .filter(|x| x.scale == Scale::Offset)
            .map(|x| (x.text.clone(), x.along.to_bits()))
            .collect()
    };
    assert_eq!(offsets(&moved), offsets(&l), "the offset labels hold still as the playhead moves");
    inp.reference = OffsetReference::WindowStart;
    assert_eq!(ruler::layout(&a, &inp, &f).reference, Reference::WindowStart);
    inp.reference = OffsetReference::Pinned(Tick(BASE));
    assert_eq!(ruler::layout(&a, &inp, &f).reference, Reference::Pinned);
}

/// Owner, 18 Nov: labels fade with their position, never pop. A label's alpha is its clearance from the ruler's ends
/// over [LABEL_FADE_PX], and falls monotonically as a pan carries it out; nothing depends on time.
#[test]
fn labels_fade_as_they_slide_out() {
    assert_eq!(label_alpha(30.0, LABEL_FADE_PX), 1.0);
    assert_eq!(label_alpha(12.0, LABEL_FADE_PX), 0.5);
    assert_eq!(label_alpha(-3.0, LABEL_FADE_PX), 0.0);
    assert_eq!(label_alpha(0.0, 0.0), 1.0, "a fade of 0 never fades");
    let c = utc();
    let f = fit(Orientation::Horizontal);
    // a 10 s window panned right in 0.5 point steps: the label of +10 s slides out at the left end
    let mut last: Option<f64> = None;
    for step in 0..400 {
        let w = Window::new(
            AxisAnchor::new(ClockKey(1), Tick(BASE)),
            FloatSecs::of(4.0 + step as f64 * 0.005),
            FloatSecs::of(10.0),
        )
        .expect("valid");
        let a = TimeAxis::new(&c, w, Viewport::new(1000.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
        let l = ruler::layout(&a, &plain(&c), &f);
        for x in &l.labels {
            let h = f.size(&x.text, x.bold) / 2.0;
            let clear = (x.along - h - 1.0).min(1000.0 - 1.0 - x.along - h);
            if !x.edge {
                assert!(x.alpha <= label_alpha(clear, LABEL_FADE_PX) + 1e-9, "{x:?}");
            }
        }
        let first = l.labels.iter().filter(|x| !x.edge).min_by(|x, y| x.along.total_cmp(&y.along));
        let Some(first) = first.filter(|x| x.along < 60.0) else { continue };
        if let Some(prev) = last.filter(|_| first.along < 60.0) {
            assert!(first.alpha <= prev + 1e-9 || first.alpha == 1.0, "alpha rose from {prev} to {}", first.alpha);
        }
        last = Some(first.alpha);
    }
    assert!(last.is_some(), "a label reached the left end");
}

/// On a short ruler with room for one label, the edge label fades in as that label fades out.
#[test]
fn the_edge_label_fades_in_as_the_last_label_fades_out() {
    let c = utc();
    let f = fit(Orientation::Horizontal);
    let mut crossfades = 0;
    for step in 0..2000 {
        let w =
            Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), FloatSecs::of(step as f64 * 0.001), FloatSecs::of(1.0)).expect("valid");
        let a = TimeAxis::new(&c, w, Viewport::new(160.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
        let l = ruler::layout(&a, &plain(&c), &f);
        let shown = l.labels.iter().filter(|x| !x.edge && x.scale == Scale::Wall).map(|x| x.alpha).fold(0.0, f64::max);
        if let Some(edge) = l.labels.iter().find(|x| x.edge) {
            assert!((edge.alpha - (1.0 - shown)).abs() < 1e-9, "edge {} beside {shown}", edge.alpha);
            crossfades += usize::from(edge.alpha > 0.0 && edge.alpha < 1.0);
        }
    }
    assert!(crossfades > 0, "the pan crossed a fade");
}

/// Owner, 18 Nov: the spring beside a fold is the scale of true time widening as an idle stretch comes into view.
/// The fold closes in proportion to how much of its stretch is in view, so the scale moves with the pan and never
/// jumps, and stays put while the view does.
#[test]
fn a_fold_closes_as_its_stretch_slides_in() {
    let c = utc();
    let idle = Spans::new([span(BASE + 30_000_000_000, BASE + 60_000_000_000)]);
    let o = FoldOptions::default();
    let mut prev: Option<(f64, f64)> = None;
    // a 60 s window over 1000 points panned right 10 ms (a sixth of a point) at a time
    for step in 0..3000 {
        let start = step as f64 * 0.01;
        let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), FloatSecs::of(start), FloatSecs::of(60.0)).expect("valid");
        let a = TimeAxis::with_folds(&c, w, Viewport::new(1000.0).expect("positive"), &idle, IdleMode::Folded, &o).expect("axis");
        let closed = a.folds().first().map_or(0.0, |f| f.closed);
        assert!((0.0..=1.0).contains(&closed));
        let in_view_px = ((start + 60.0).min(60.0) - 30.0f64.max(start)) * 1000.0 / 60.0;
        assert!((closed - o.closed(in_view_px)).abs() < 1e-9, "closed {closed} with {in_view_px} pt in view");
        // where 20 s past the window start is drawn moves by little per step
        let x = a.along_clamped(FloatSecs::of(start + 20.0));
        if let Some((pc, px)) = prev {
            assert!(closed >= pc - 1e-12, "the fold opened again while more came into view");
            assert!((x - px).abs() < 2.0, "the scale jumped: {px} to {x} at step {step}");
        }
        prev = Some((closed, x));
        // the bands and pieces tile the axis
        let mut edges: Vec<(f64, f64)> = a.pieces().iter().map(|p| (p.along0, p.along1)).collect();
        edges.extend(a.folds().iter().map(|f| (f.along0, f.along1)));
        edges.sort_by(|x, y| x.0.total_cmp(&y.0));
        let ends: f64 = edges.iter().map(|e| e.1 - e.0).sum();
        assert!((ends - 1000.0).abs() < 1e-6, "tiles {ends} of 1000");
    }
    // with the ramp at 0 the fold snaps, as before the owner's look
    let snap = FoldOptions { ramp_px: 0.0, ..o };
    assert_eq!(snap.closed(FOLD_MIN_PX - 0.1), 0.0);
    assert_eq!(snap.closed(FOLD_MIN_PX), 1.0);
}

/// Device ticks per segment of [drifting]: 100 ms.
const DRIFT_SEG: i64 = 100_000_000;
/// Where [drifting]'s device clock reads on by 5 ms: the start of this segment.
const DRIFT_JUMP_AT: i64 = 300;

/// A 1 GHz device clock from 1234 s on, mapped to [utc] at BASE by 1200 segments of 100 ms whose rates cycle through
/// `devs` (how much faster the device runs, slopes to the ppm), continuous except a 5 ms jump at segment
/// [DRIFT_JUMP_AT].
fn drifting(devs: &[f64]) -> (Clock, ClockMap) {
    let dev =
        Clock::with_tick_resolution(ClockKey(2), ClockOrigin::Boot, Rate::new(Magnitude::pow10(9)), "dev0".to_owned()).expect("valid");
    let (mut a, mut b) = (1_234_000_000_000i64, BASE);
    let mut segs = Vec::new();
    for (i, d) in (0..1200).zip(devs.iter().cycle()) {
        if i == DRIFT_JUMP_AT {
            a += 5_000_000;
        }
        // host ticks per device tick, to the ppm
        let n = (1e6 / (1.0 + d)).round() as u64;
        let slope = Ratio64::new(n, 1_000_000).expect("ratio");
        segs.push(MapSegment::new(Tick(a), Some(Tick(a + DRIFT_SEG)), Tick(b), slope, 0).expect("segment"));
        a += DRIFT_SEG;
        b += DRIFT_SEG / 1_000_000 * n.cast_signed();
    }
    (dev, ClockMap::new(ClockKey(2), ClockKey(1), segs).expect("increasing"))
}

/// Owner, 18 Nov (rung 12): a map whose rate wanders squeezes and stretches the device comb. Over random windows and
/// rates up to 40 % off: ticks keep [APPEAR_PX] apart except across the jump, device times never repeat, labels read
/// in one step and never overlap, and only the real jump is one.
#[test]
fn a_drifting_map_squeezes_the_comb_without_crowding() {
    let host = utc();
    let mut rng = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = || {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng >> 11) as f64 / (1u64 << 53) as f64
    };
    let patterns: [&[f64]; 3] = [&[0.0, 2e-4, -2e-4, 1e-4], &[0.02, -0.02, 0.01], &[0.4, -0.3, 0.1, 0.0]];
    let mut squeezed = 0;
    for i in 0..3000 {
        let devs = patterns.get(i % 3).copied().unwrap_or_default();
        let (dev, map) = drifting(devs);
        let span_s = 10f64.powf(-4.0 + 6.0 * next());
        let len = 300.0 + 1700.0 * next();
        let centre = (next() * 110e9) as i64;
        let o = if i % 2 == 0 {
            Orientation::Horizontal
        } else {
            Orientation::Vertical
        };
        let f = fit(o);
        let c = ruler::mapped_comb(&axis(centre, span_s, len), &host, &dev, &map, &f);
        let ctx = format!("window {span_s} s at {centre} over {len} {o:?}, rates {devs:?}");
        assert!(c.jumps.iter().all(|j| j.text == "+5 ms jump"), "{:?} {ctx}", c.jumps);
        assert_eq!(c.jumps.len(), c.rates.iter().filter(|r| r.jump).count(), "{ctx}");
        assert!(c.rates.windows(2).all(|w| matches!(w, [a, b] if a.along1 <= b.along0 + 1e-6)), "{ctx}");
        let jumps: Vec<f64> = c.jumps.iter().map(|j| j.along).collect();
        for w in c.ticks.windows(2) {
            let [a, b] = w else { continue };
            let across = jumps.iter().any(|j| a.along < *j && *j <= b.along + 1e-9);
            assert!(
                across || b.along - a.along >= ruler::APPEAR_PX - 1e-6,
                "ticks {} and {} crowd: {ctx}",
                a.along,
                b.along
            );
        }
        check_comb_labels(&c, &f, o, &ctx);
        let rates: Vec<f64> = c.rates.iter().map(|r| r.ppm).collect();
        squeezed += usize::from(rates.iter().any(|r| *r > 1e5) && rates.iter().any(|r| *r < -1e5) && c.ticks.len() > 10);
    }
    assert!(squeezed > 10, "windows over fast and slow segments: {squeezed}");
}

/// Asserts that comb `c`'s device times rise in one step and, horizontally, their labels never overlap.
fn check_comb_labels(c: &ruler::ClockComb, f: &LabelFit, o: Orientation, ctx: &str) {
    let values: Vec<f64> = c
        .labels
        .iter()
        .map(|l| l.text.trim_end_matches(" s").replace(THIN_SPACE, "").parse::<f64>().expect("seconds"))
        .collect();
    assert!(values.windows(2).all(|w| matches!(w, [a, b] if a < b)), "device times repeat: {values:?} {ctx}");
    assert!(c.labels.windows(2).all(|w| matches!(w, [a, b] if a.along < b.along)), "{ctx}");
    if let Some(step) = values.windows(2).map(|w| if let [a, b] = w { b - a } else { 0.0 }).reduce(f64::min) {
        for w in values.windows(2) {
            let [a, b] = w else { continue };
            let q = (b - a) / step;
            assert!((q - q.round()).abs() < 1e-3, "labels in two steps: {values:?} {ctx}");
        }
    }
    if o == Orientation::Horizontal {
        for w in c.labels.windows(2) {
            let [a, b] = w else { continue };
            let ends = (a.along + f.size(&a.text, false) / 2.0, b.along - f.size(&b.text, false) / 2.0);
            assert!(ends.0 <= ends.1, "labels overlap: {} {} {ctx}", a.text, b.text);
        }
    }
}

/// A boundary where the map is continuous is no jump; the jump's segment says so.
#[test]
fn only_a_real_jump_is_one() {
    let (dev, map) = drifting(&[0.0, 1e-4]);
    // 29.9 s to 30.2 s past BASE: segments 299 to 302, the jump at 300 (host 30 s)
    let a = axis(30_050_000_000, 0.3, 1200.0);
    let c = ruler::mapped_comb(&a, &utc(), &dev, &map, &fit(Orientation::Horizontal));
    assert_eq!(c.jumps.iter().map(|j| j.text.as_str()).collect::<Vec<_>>(), ["+5 ms jump"]);
    assert_eq!(c.rates.iter().filter(|r| r.jump).count(), 1);
    assert!(c.rates.len() >= 3, "{:?}", c.rates);
    let ppm: Vec<f64> = c.rates.iter().map(|r| r.ppm).collect();
    assert!(ppm.iter().all(|p| p.abs() < 1e-6 || (p - 100.0).abs() < 0.1), "{ppm:?}");
}

/// TL-64: the labelled level depends on the scale and the room, never on where the window sits. Rulers of 140 to
/// 420 points over spans from a millisecond to 40 days, each panned over 40 spans in 3000 steps: one wall level.
/// A test per style and orientation, so they run at the same time.
fn assert_level_holds_while_panning(o: Orientation, style: RulerStyle) {
    let clock = utc();
    for len in [140.0, 180.0, 230.0, 300.0, 420.0] {
        for span_s in [0.0013, 0.18, 1.3, 2.7, 4.1, 9.0, 21.0, 400.0, 7_200.0, 40.0 * 86_400.0] {
            let mut seen: Vec<(Option<Rung>, f64)> = Vec::new();
            for k in 0..3000 {
                let start = k as f64 * span_s * 0.0137;
                let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(BASE)), FloatSecs::of(start), FloatSecs::of(span_s)).expect("valid");
                let a = TimeAxis::new(&clock, w, Viewport::new(len).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
                let l = ruler::layout(&a, &input(&clock, style, None, None, &[]), &fit(o));
                if !seen.iter().any(|(r, _)| *r == l.wall_level) {
                    seen.push((l.wall_level, start));
                }
            }
            assert!(seen.len() <= 1, "{o:?} {style:?} {len} pt, {span_s} s: levels (level, first at start s) {seen:?}");
        }
    }
}

#[test]
fn the_labelled_level_holds_while_panning_horizontal_instrument() {
    assert_level_holds_while_panning(Orientation::Horizontal, RulerStyle::Instrument);
}

#[test]
fn the_labelled_level_holds_while_panning_horizontal_vernier() {
    assert_level_holds_while_panning(Orientation::Horizontal, RulerStyle::Vernier);
}

#[test]
fn the_labelled_level_holds_while_panning_horizontal_compact() {
    assert_level_holds_while_panning(Orientation::Horizontal, RulerStyle::Compact);
}

#[test]
fn the_labelled_level_holds_while_panning_vertical_instrument() {
    assert_level_holds_while_panning(Orientation::Vertical, RulerStyle::Instrument);
}

#[test]
fn the_labelled_level_holds_while_panning_vertical_vernier() {
    assert_level_holds_while_panning(Orientation::Vertical, RulerStyle::Vernier);
}

#[test]
fn the_labelled_level_holds_while_panning_vertical_compact() {
    assert_level_holds_while_panning(Orientation::Vertical, RulerStyle::Compact);
}

/// The tests above name every style.
#[test]
fn the_panning_tests_cover_every_style() {
    assert_eq!(RulerStyle::ALL, [RulerStyle::Instrument, RulerStyle::Vernier, RulerStyle::Compact]);
}

/// TL-64 over random scales, rooms and clocks (a free origin at 1 GHz and 32 768 Hz, a 48 kHz Unix clock, UTC):
/// each window slid over 30 spans in 97 steps from a random place on the clock keeps one wall level. Hour counts
/// since a free origin gain digits as they grow; the fit measures the widest the clock writes.
#[test]
fn the_labelled_level_holds_anywhere_on_the_clock() {
    let mut rng = eventfull_datagen::Rng::new(0x5555_1234);
    let clocks = [
        utc(),
        clock(ClockOrigin::Free, 1_000_000_000, 1),
        clock(ClockOrigin::UnixEpoch, 48_000, 1),
        clock(ClockOrigin::Free, 32_768, 1),
    ];
    for i in 0..400 {
        let c = clocks.get(i % clocks.len()).expect("a clock");
        let span_s = 10f64.powf(-6.0 + 14.0 * rng.unit());
        let len = 300.0 + 1700.0 * rng.unit();
        let o = if i % 2 == 0 {
            Orientation::Horizontal
        } else {
            Orientation::Vertical
        };
        let start = ((rng.unit() - 0.5) * 3e18) as i64;
        let (num, den) = c.ticks_per_second().expect("a clock of time").parts();
        let ticks_per_s = num as f64 / den as f64;
        let mut seen: Vec<(Option<Rung>, i64)> = Vec::new();
        for k in 0..97 {
            let centre = start.saturating_add((k as f64 * span_s * 30.0 / 97.0 * ticks_per_s) as i64);
            let l = ruler::layout(&axis_on(c, centre, span_s, len), &plain(c), &fit(o));
            if !seen.iter().any(|(r, _)| *r == l.wall_level) {
                seen.push((l.wall_level, centre));
            }
        }
        assert!(
            seen.len() <= 1,
            "{o:?}, {span_s:e} s over {len:.0} pt, {:?} {:?}: {seen:?}",
            c.ticks_per_second().expect("a clock of time").parts(),
            c.origin()
        );
    }
}

/// A boot clock's window sliding across zero as a host follows it, a frame at a time: the wall labels stay at the
/// same instants from one frame to the next, on rulers of every length (TL-234).
#[test]
fn labels_keep_their_instants_while_the_window_slides_across_zero() {
    let c = clock(ClockOrigin::Boot, 1_000_000_000, 1);
    let f = fit(Orientation::Horizontal);
    let margin = 100.0;
    for len in (400..=1800).step_by(20).map(f64::from) {
        let mut last: Option<Vec<Instant>> = None;
        for frame in 0..480 {
            let start = -6.0 + f64::from(frame) / 60.0;
            let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(start), FloatSecs::of(10.0)).expect("valid");
            let a = TimeAxis::new(&c, w, Viewport::new(len).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
            let l = ruler::layout(&a, &plain(&c), &f);
            let g = a.grid();
            let at: Vec<Instant> = walls(&l)
                .iter()
                .filter(|x| !x.edge)
                .map(|x| parse_wall(&format!("{}{}", l.prefix, x.text), g, false))
                .collect();
            for t in last.iter().flatten() {
                let along = a.along_at(a.offset_of_instant(*t)).expect("on the axis");
                if along > margin && along < len - margin {
                    assert!(
                        at.contains(t),
                        "{len} pt, frame {frame} from {start:.3} s: the label at {t:?} ({along:.0} pt) is gone: {:?}",
                        texts(&walls(&l)),
                    );
                }
            }
            last = Some(at);
        }
    }
}

/// A boot clock's window away from zero keeps the level its own labels fit: 150 ms at 14.375 s over 1360 points
/// labels every 10 ms. Fitting labels across zero coarsens only a window that crosses it (TL-234).
#[test]
fn a_window_away_from_zero_keeps_its_fine_labels() {
    let c = clock(ClockOrigin::Boot, 1_000_000_000, 1);
    let f = fit(Orientation::Horizontal);
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(14.375), FloatSecs::of(0.15)).expect("valid");
    let a = TimeAxis::new(&c, w, Viewport::new(1360.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
    let l = ruler::layout(&a, &plain(&c), &f);
    let g = a.grid();
    let mut at: Vec<Instant> = walls(&l)
        .iter()
        .filter(|x| !x.edge)
        .map(|x| parse_wall(&format!("{}{}", l.prefix, x.text), g, false))
        .collect();
    at.sort();
    let steps: Vec<Instant> = at.windows(2).filter_map(|p| p.get(1).zip(p.first()).map(|(b, a)| g.sub(*b, *a))).collect();
    assert!(steps.len() >= 10, "{:?}", texts(&walls(&l)));
    assert!(steps.iter().all(|s| *s == Instant { sec: 0, sub: g.per_s() / 100 }), "{:?}", texts(&walls(&l)));
}

/// Two layouts read the same: labels, ticks, prefixes, the cursor's flag and folds, at the same places.
fn assert_reads_alike(a: &RulerLayout, b: &RulerLayout, what: &str) {
    assert_eq!(texts(&a.labels), texts(&b.labels), "{what}: labels");
    assert_eq!((&a.prefix, &a.prefix_full), (&b.prefix, &b.prefix_full), "{what}: prefixes");
    assert_eq!(a.cursor.as_ref().map(|c| &c.text), b.cursor.as_ref().map(|c| &c.text), "{what}: the flag");
    for (x, y) in a.labels.iter().zip(&b.labels) {
        assert!((x.along - y.along).abs() < 1e-6, "{what}: {} at {} and {}", x.text, x.along, y.along);
        assert_eq!((x.bold, x.scale, x.edge), (y.bold, y.scale, y.edge), "{what}: {}", x.text);
    }
    assert_eq!(a.ticks.len(), b.ticks.len(), "{what}: ticks");
    for (x, y) in a.ticks.iter().zip(&b.ticks) {
        assert!((x.along - y.along).abs() < 1e-6 && x.len == y.len, "{what}: a tick at {} and {}", x.along, y.along);
    }
    let folds = |l: &RulerLayout| l.folds.iter().map(|f| f.text.clone()).collect::<Vec<_>>();
    assert_eq!(folds(a), folds(b), "{what}: folds");
}

/// TL-262: a session clock counting from boot whose tick 0 has a known UTC reads wall time as a calendar, as a UTC
/// clock over the same instants does: dates at the day change, the flag and the prefix shifted by it, offsets unchanged.
#[test]
fn a_boot_clock_with_its_utc_reads_dates() {
    // tick 0 at 2026-11-18 23:57:00 UTC; the window from 23:58 to 00:04, the cursor at 00:00:30.25
    let zero_s = days_from_civil(2026, 11, 18) * 86_400 + 23 * 3_600 + 57 * 60;
    let zero_ns = i64::try_from(zero_s * 1_000_000_000).expect("in i64");
    let boot = clock(ClockOrigin::Boot, 1_000_000_000, 1);
    let host = utc();
    let (centre, cursor) = (258_000_000_000, 210_250_000_000);
    let idle = Spans::new([span(150_000_000_000, 170_000_000_000)]);
    let idle_utc = Spans::new([span(zero_ns + 150_000_000_000, zero_ns + 170_000_000_000)]);
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        for style in RulerStyle::ALL {
            for (span_s, len) in [(360.0, 1000.0), (2.0 * 86_400.0, 1000.0), (40.0 * 86_400.0, 2000.0), (0.004, 800.0)] {
                let what = format!("{o:?} {style:?} {span_s} s");
                let on_boot = axis_on(&boot, centre, span_s, len);
                let on_utc = axis_on(&host, zero_ns + centre, span_s, len);
                let mut b = input(&boot, style, Some(Tick(cursor)), None, &[]);
                b.wall_zero = Some(Tick(zero_ns));
                let u = input(&host, style, Some(Tick(zero_ns + cursor)), None, &[]);
                let (lb, lu) = (ruler::layout(&on_boot, &b, &fit(o)), ruler::layout(&on_utc, &u, &fit(o)));
                assert_reads_alike(&lb, &lu, &what);
                // without it the same clock counts hours from boot
                b.wall_zero = None;
                let plain = ruler::layout(&on_boot, &b, &fit(o));
                assert!(!plain.prefix_full.contains("2026"), "{what}: {}", plain.prefix_full);
            }
        }
    }
    // six minutes across midnight: the day change shows the new date, the flag reads the cursor's time
    let f = fit(Orientation::Horizontal);
    let mut b = input(&boot, RulerStyle::Instrument, Some(Tick(cursor)), None, &[]);
    b.wall_zero = Some(Tick(zero_ns));
    let l = ruler::layout(&axis_on(&boot, centre, 360.0, 1000.0), &b, &f);
    assert_eq!(l.prefix, "2026-11-");
    let w = walls(&l);
    let day = |d: &str| w.iter().any(|t| t.text.starts_with(d));
    assert!(day("18 23:59") && day("19 00:0"), "{:?}", texts(&w));
    assert_eq!(l.cursor.as_ref().map(|c| c.text.as_str()), Some("2026-11-19 00:00:30.250\u{2009}000\u{2009}000"));
    assert!(l.prefix_full.starts_with("2026-11-18 23:58"), "{}", l.prefix_full);
    // folds keep working on the shifted scale
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(centre)), FloatSecs::of(-198.0), FloatSecs::of(360.0)).expect("valid");
    let vp = Viewport::new(1000.0).expect("positive");
    let folded = TimeAxis::new(&boot, w, vp, &idle, IdleMode::Folded).expect("axis");
    let w_utc =
        Window::new(AxisAnchor::new(ClockKey(1), Tick(zero_ns + centre)), FloatSecs::of(-198.0), FloatSecs::of(360.0)).expect("valid");
    let folded_utc = TimeAxis::new(&host, w_utc, vp, &idle_utc, IdleMode::Folded).expect("axis");
    let mut bi = b;
    bi.idle = &idle;
    let mut ui = input(&host, RulerStyle::Instrument, Some(Tick(zero_ns + cursor)), None, &[]);
    ui.idle = &idle_utc;
    let (lb, lu) = (ruler::layout(&folded, &bi, &f), ruler::layout(&folded_utc, &ui, &f));
    assert_eq!(lb.folds.len(), 1);
    assert_reads_alike(&lb, &lu, "folded");
}

/// TL-262 on a clock whose unit is not a whole number of nanoseconds: 32 768 Hz, tick 0 at a whole tick of UTC.
#[test]
fn a_32768_hz_boot_clock_with_its_utc_reads_dates() {
    let rate = 32_768;
    // 128 ticks are 3 906 250 ns: tick 0 at UTC tick k · 128
    let k = 1_795_003_394_i64 * 256;
    let boot = clock(ClockOrigin::Boot, rate, 1);
    let host = clock(ClockOrigin::UnixEpoch, rate, 1);
    let centre = 300 * 32_768;
    for span_s in [3_600.0, 0.005, 5.0 * 86_400.0] {
        let mut b = input(&boot, RulerStyle::Instrument, Some(Tick(centre + 17)), None, &[]);
        b.wall_zero = Some(Tick(k * 3_906_250));
        let u = input(&host, RulerStyle::Instrument, Some(Tick(k * 128 + centre + 17)), None, &[]);
        let f = fit(Orientation::Horizontal);
        let lb = ruler::layout(&axis_on(&boot, centre, span_s, 1000.0), &b, &f);
        let lu = ruler::layout(&axis_on(&host, k * 128 + centre, span_s, 1000.0), &u, &f);
        assert_reads_alike(&lb, &lu, &format!("{span_s} s"));
    }
}

/// A round window following a live edge a frame at a time keeps its label step, on rulers of every length: 20 spans of
/// 3 s are exactly a minute, so a nanosecond of rounding in the span must not change what the fit measures (TL-330).
#[test]
fn a_round_window_following_an_edge_keeps_its_label_step() {
    let c = clock(ClockOrigin::Boot, 1_000_000_000, 1);
    let f = fit(Orientation::Horizontal);
    let mut flips = Vec::new();
    for span_s in [0.5, 1.0, 1.5, 3.0, 5.0, 15.0, 30.0, 180.0] {
        for len in (300..=1800).step_by(30).map(f64::from) {
            let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(span_s)).expect("valid");
            let mut v = ViewState::new(c.clone(), w).expect("a view");
            v.transport_mut().set_follow_place(0.8).expect("a place");
            let mut seen: Vec<(Option<Rung>, i64)> = Vec::new();
            for frame in 0..120 {
                let edge = Tick(203_033_678_000 + frame * 16_671_000);
                v.follow_to(edge).expect("follow");
                let a = TimeAxis::new(&c, v.window(), Viewport::new(len).expect("positive"), NO_SPANS, IdleMode::Folded).expect("axis");
                let l = ruler::layout(&a, &RulerInput { cursor: Some(edge), ..plain(&c) }, &f);
                if !seen.iter().any(|(r, _)| *r == l.wall_level) {
                    seen.push((l.wall_level, frame));
                }
            }
            if seen.len() > 1 {
                flips.push((span_s, len, seen));
            }
        }
    }
    assert!(flips.is_empty(), "{} rulers change their step, first {:?}", flips.len(), flips.first());
}

/// An offset text read back in nanoseconds: "+8.750 s", "\u{2212}94.5 µs", "+1 d 02 h 03 min 00.5 s", "0", "±0".
fn parse_offset(text: &str) -> i128 {
    let bare = text.replace(THIN_SPACE, "");
    let (sign, bare) = match bare.strip_prefix(MINUS) {
        Some(rest) => (-1, rest.to_owned()),
        None => (1, bare.trim_start_matches(['+', '±']).to_owned()),
    };
    if bare == "0" {
        return 0;
    }
    if let Some((m, s)) = bare.split_once(':') {
        assert_eq!(s.len(), 2, "{text:?}: whole seconds");
        return sign * (m.parse::<i128>().expect("minutes") * 60 + s.parse::<i128>().expect("seconds")) * 1_000_000_000;
    }
    let parts: Vec<&str> = bare.split_whitespace().collect();
    assert!(!parts.is_empty() && parts.len().is_multiple_of(2), "{text:?}: numbers with units");
    let ns = |pair: &[&str]| -> i128 {
        let [number, unit] = pair else { panic!("{text:?}: a pair") };
        let one: i128 = match *unit {
            "ns" => 1,
            "µs" => 1_000,
            "ms" => 1_000_000,
            "s" => 1_000_000_000,
            "min" => 60_000_000_000,
            "h" => 3_600_000_000_000,
            "d" => 86_400_000_000_000,
            _ => panic!("{text:?}: a unit"),
        };
        let (whole, decimals) = number.split_once('.').unwrap_or((number, ""));
        let part = if decimals.is_empty() {
            0
        } else {
            let scaled = decimals.parse::<i128>().expect("digits") * one;
            let ten = 10i128.pow(decimals.len() as u32);
            assert_eq!(scaled % ten, 0, "{text:?}: whole nanoseconds");
            scaled / ten
        };
        whole.parse::<i128>().expect("digits") * one + part
    };
    sign * parts.chunks(2).map(ns).sum::<i128>()
}

/// The offsets `l` labels, in nanoseconds with the part they share, and the text of each.
fn offsets_read(l: &RulerLayout) -> Vec<(i128, RulerLabel)> {
    let shared = if l.offset_shared.is_empty() {
        0
    } else {
        parse_offset(&l.offset_shared)
    };
    let labels = l.labels.iter().filter(|x| x.scale == Scale::Offset).cloned();
    labels.map(|x| (shared + parse_offset(&x.text), x)).collect()
}

/// At every step from 1 ns to days, with the cursor in view and up to a day away on either side, no two offset labels
/// read the same, and each with the part they share is exactly its tick's offset (TL-332).
#[test]
fn offset_labels_differ_and_are_exact_at_any_distance() {
    const DAY: i64 = 86_400_000_000_000;
    let c = utc();
    let mut steps = std::collections::BTreeSet::new();
    for (o, style, len) in [
        (Orientation::Horizontal, RulerStyle::Instrument, 1000.0),
        (Orientation::Horizontal, RulerStyle::Compact, 420.0),
        (Orientation::Vertical, RulerStyle::Instrument, 700.0),
    ] {
        for decade in -8..=6 {
            for m in [1.0, 2.3, 5.1] {
                let span_s = m * 10f64.powi(decade);
                for away in [
                    0,
                    700,
                    94_500,
                    1_000_000,
                    8_750_094_500,
                    61_000_000_000,
                    3 * 3_600_000_000_000 + 1,
                    DAY - 1,
                    DAY,
                ] {
                    for centre in [away, -away] {
                        let a = axis(centre, span_s, len);
                        let l = ruler::layout(&a, &input(&c, style, Some(Tick(BASE)), None, &[]), &fit(o));
                        let at = format!("{o:?} {style:?} {span_s} s, {centre} ns away, shared {:?}", l.offset_shared);
                        let read = offsets_read(&l);
                        assert!(!read.is_empty(), "{at}: offsets");
                        let px_per_ns = len / (span_s * 1e9);
                        for (ns, label) in &read {
                            let along = 0.55 * len + (ns - i128::from(centre)) as f64 * px_per_ns;
                            assert!((along - label.along).abs() < 1e-3, "{at}: {:?} at {} for {along}", label.text, label.along);
                        }
                        for w in read.windows(2) {
                            let [(x, a), (y, b)] = w else { continue };
                            assert_ne!(a.text, b.text, "{at}: two labels alike");
                            steps.insert(y - x);
                        }
                    }
                }
            }
        }
    }
    assert!(steps.contains(&1) && steps.contains(&i128::from(DAY)), "steps from 1 ns to days: {steps:?}");
}

/// The compact style writes minutes short, so an offset stands under every wall label of a row of half minutes; the
/// others, with a row of their own, spell them out (TL-332).
#[test]
fn compact_offsets_write_minutes_short() {
    let c = utc();
    let of = |style| {
        let l = ruler::layout(
            &axis(0, 300.0, 700.0),
            &input(&c, style, Some(Tick(BASE)), None, &[]),
            &fit(Orientation::Horizontal),
        );
        offsets_read(&l)
    };
    let compact = of(RulerStyle::Compact);
    let texts: Vec<&str> = compact.iter().map(|(_, l)| l.text.as_str()).collect();
    assert!(texts.contains(&"+1:30") && texts.contains(&"\u{2212}1:30") && texts.contains(&"+30 s"), "{texts:?}");
    assert!(of(RulerStyle::Instrument).iter().all(|(_, l)| !l.text.contains(':')));
}

/// A selection of a minute and more keeps the fraction it has under one, while an end is dragged over the minute too.
#[test]
fn a_selection_over_a_minute_keeps_its_fraction() {
    let c = utc();
    let sel = span(BASE - 42_660_000_000, BASE + 20_790_000_000);
    let inp = input(&c, RulerStyle::Instrument, Some(Tick(BASE)), Some(sel), &[]);
    let l = ruler::layout(&axis(0, 540.0, 2000.0), &inp, &fit(Orientation::Horizontal));
    let texts: Vec<&str> = l.landmarks.iter().map(|m| m.text.as_str()).collect();
    assert!(texts.iter().any(|t| said(t) == "Δ 1 min 03.450 s"), "{texts:?}");
}

/// Near the cursor the head shows no shared part and the labels read as offsets by themselves (TL-332).
#[test]
fn offsets_near_the_cursor_share_nothing() {
    let c = utc();
    let far = ruler::layout(
        &axis(8_750_094_500, 4e-6, 1000.0),
        &input(&c, RulerStyle::Instrument, Some(Tick(BASE)), None, &[]),
        &fit(Orientation::Horizontal),
    );
    assert_eq!(said(&far.offset_shared), "+8.750 s");
    let read = offsets_read(&far);
    assert!(
        read.iter().any(|(_, l)| l.text == "+94.5 µs"),
        "{:?}",
        read.iter().map(|r| &r.1.text).collect::<Vec<_>>()
    );
    let near = ruler::layout(
        &axis(0, 8e-6, 1000.0),
        &input(&c, RulerStyle::Instrument, Some(Tick(BASE)), None, &[]),
        &fit(Orientation::Horizontal),
    );
    assert_eq!(near.offset_shared, "");
    assert!(near.labels.iter().any(|l| l.scale == Scale::Offset && l.text == "0"));
}

/// A window panned away from the cursor in small steps, or following an edge, changes the offsets' step and shared part
/// only forward: neither goes back to one it had (TL-332, TL-64).
#[test]
fn offset_labels_never_flip_back_while_panning() {
    let c = utc();
    for (span_s, frame_ns) in [(8e-6, 1_700), (3.0, 16_671_000), (0.18, 40_000_003), (400.0, 7_000_000_001)] {
        let (mut shares, mut steps): (Vec<String>, Vec<i128>) = (Vec::new(), Vec::new());
        for k in 0..2_000 {
            let a = axis(k * frame_ns, span_s, 1000.0);
            let l = ruler::layout(&a, &input(&c, RulerStyle::Instrument, Some(Tick(BASE)), None, &[]), &fit(Orientation::Horizontal));
            let read = offsets_read(&l);
            let step = read.iter().zip(read.iter().skip(1)).map(|(a, b)| b.0 - a.0).min().expect("two labels");
            if shares.last() != Some(&l.offset_shared) {
                assert!(!shares.contains(&l.offset_shared), "{span_s} s, frame {k}: back to {:?}", l.offset_shared);
                shares.push(l.offset_shared.clone());
            }
            if steps.last() != Some(&step) {
                assert!(!steps.contains(&step), "{span_s} s, frame {k}: back to a step of {step} ns after {steps:?}");
                steps.push(step);
            }
        }
    }
}

/// Wall labels that hold no decimal point name the unit of their last digits, and the head's time ends in the same
/// ones; labels with a point need none (TL-332).
#[test]
fn wall_digits_past_the_point_name_their_unit() {
    let c = utc();
    for (span_s, want) in [(0.18, None), (2e-3, Some("µs")), (8e-6, Some("ns"))] {
        let l = ruler::layout(&axis(750_094_500, span_s, 1000.0), &plain(&c), &fit(Orientation::Horizontal));
        assert_eq!(l.wall_unit, want, "{span_s} s: {:?} {:?}", l.prefix, texts(&walls(&l)));
        if want.is_some() {
            let first = walls(&l).into_iter().min_by(|a, b| a.along.total_cmp(&b.along)).expect("a label");
            assert!(l.prefix_full.ends_with(&first.text), "{:?} ends in {:?}", l.prefix_full, first.text);
        }
    }
}

/// The ruler over `a` in `style` with the cursor and the pointer put on it.
fn pointed_at(a: &TimeAxis, c: &Clock, (style, o): (RulerStyle, Orientation), (cursor, along): (Option<Tick>, f64)) -> RulerLayout {
    let mut l = ruler::layout(a, &input(c, style, cursor, None, &[]), &fit(o));
    let p = Pointed {
        along,
        clock: c,
        cursor: cursor.map(eventfull_time::Moment::at),
        skim: None,
        date: DateStyle::Iso,
        wall_zero: None,
        second: None,
    };
    l.point_at(a, &p, &fit(o));
    l
}

/// The pointer's time reads back to its point, with digits that tell it from the next point's (TL-350).
#[test]
fn the_pointer_s_time_has_the_digits_the_zoom_tells_apart() {
    let c = clock(ClockOrigin::RunStart, 1_000_000_000, 1);
    for (span_s, digits) in [(1.0, 3), (0.05, 5)] {
        let a = axis_on(&c, 84_000_000_000, span_s, 1000.0);
        for style in RulerStyle::ALL {
            for along in [120.0, 500.4, 880.0] {
                let at = |along| {
                    let l = pointed_at(&a, &c, (style, Orientation::Horizontal), (None, along));
                    l.pointer.expect("the pointer's tag").text
                };
                let text = at(along);
                assert!(!text.contains(APPROX), "{text}");
                let decimals = text.split_once('.').map_or(0, |(_, d)| d.chars().filter(char::is_ascii_digit).count());
                assert_eq!(decimals, digits, "{text} over {span_s} s");
                let read = a.along_at(a.offset_of_instant(parse_wall(&text, a.grid(), false))).expect("on the axis");
                assert!((read - along).abs() <= 1.0, "{text} reads {read}, the pointer is at {along}");
                assert_ne!(text, at(along + 1.0), "the next point's time");
            }
        }
    }
}

/// No label the pointer's time covers is left under it, and those off it stay (TL-350).
#[test]
fn no_label_lies_under_the_pointer_s_time() {
    let c = clock(ClockOrigin::RunStart, 1_000_000_000, 1);
    let a = axis_on(&c, 84_000_000_000, 1.0, 1000.0);
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        for style in RulerStyle::ALL {
            let before = ruler::layout(&a, &input(&c, style, None, None, &[]), &fit(o));
            let label = walls(&before)
                .into_iter()
                .min_by(|x, y| (x.along - 500.0).abs().total_cmp(&(y.along - 500.0).abs()));
            let along = label.expect("a wall label").along;
            let l = pointed_at(&a, &c, (style, o), (None, along));
            let tag = l.pointer.as_ref().expect("the pointer's tag");
            assert!(tag.along0 < along && along < tag.along1, "{tag:?} over the pointer");
            let beside = |x: &RulerLabel| {
                let half = fit(o).size(&x.text, x.bold) / 2.0;
                x.along + half <= tag.along0 || x.along - half >= tag.along1
            };
            let left: Vec<_> = l.labels.iter().filter(|x| o == Orientation::Vertical || x.scale == Scale::Wall).collect();
            assert!(left.iter().all(|x| beside(x)), "{style:?} {o:?}: {left:?} under {tag:?}");
            assert!(!left.is_empty() && l.labels.len() < before.labels.len(), "{style:?} {o:?}: the others stay");
        }
    }
}

/// The distance from the cursor stands beside the pointer's time with its sign while the cursor is in view, and the tag
/// keeps off the cursor's flag and on the ruler (TL-350).
#[test]
fn the_pointer_s_time_says_how_far_the_cursor_is() {
    let c = clock(ClockOrigin::RunStart, 1_000_000_000, 1);
    let centre = 84_000_000_000;
    // the cursor at 550 points, a millisecond a point
    let a = axis_on(&c, centre, 1.0, 1000.0);
    let at = |cursor, along| pointed_at(&a, &c, (RulerStyle::Instrument, Orientation::Horizontal), (Some(Tick(cursor)), along));
    let beside = |cursor, along| at(cursor, along).pointer.expect("the pointer's tag").beside.map(|b| said(&b));
    let after = beside(centre, 700.0).expect("the cursor in view");
    assert!(after.trim_start().starts_with('+') && after.contains("150"), "{after}");
    let before = beside(centre, 400.0).expect("the cursor in view");
    assert!(before.trim_start().starts_with(MINUS) && before.contains("150"), "{before}");
    assert_eq!(beside(centre + 10_000_000_000, 700.0), None, "the cursor out of view");

    let l = at(centre, 560.0);
    let (tag, flag) = (l.pointer.expect("the pointer's tag"), l.cursor.expect("the cursor's flag"));
    let half = fit(Orientation::Horizontal).size(&flag.text, true) / 2.0;
    assert!(tag.along0 >= flag.along + half || tag.along1 <= flag.along - half, "{tag:?} beside {flag:?}");
    for along in [2.0, 998.0] {
        let tag = at(centre, along).pointer.expect("the pointer's tag");
        assert!(tag.along0 >= 0.0 && tag.along1 <= 1000.0, "{tag:?} on the ruler");
    }
}

/// On a clock with a calendar the pointer's time leaves out the date the head shows.
#[test]
fn the_pointer_s_time_leaves_the_date_to_the_head() {
    let l = pointed_at(&axis(0, 1.0, 1000.0), &utc(), (RulerStyle::Instrument, Orientation::Horizontal), (None, 700.0));
    assert!(l.prefix.contains("2026-11-18"), "{:?}", l.prefix);
    let text = l.pointer.expect("the pointer's tag").text;
    assert!(text.starts_with("12:03:14."), "{text}");
}

/// Over lanes on a clock of their own the time on it stands under the first with the clock's name, and no offset lies
/// under it (TL-350).
#[test]
fn a_second_clock_s_time_stands_under_the_pointer_s() {
    let c = clock(ClockOrigin::RunStart, 1_000_000_000, 1);
    let a = axis_on(&c, 84_000_000_000, 0.05, 1000.0);
    let rate = Rate::new(Magnitude::ratio(1_000_000, 1));
    let device = Clock::with_tick_resolution(ClockKey(2), ClockOrigin::Boot, rate, "device".to_owned()).expect("valid");
    let w = Window::new(AxisAnchor::new(ClockKey(2), Tick(81_224_800)), FloatSecs::of(-0.0275), FloatSecs::of(0.05)).expect("valid");
    let own = TimeAxis::new(&device, w, Viewport::new(1000.0).expect("positive"), NO_SPANS, IdleMode::Folded).expect("on the clock");
    let f = fit(Orientation::Horizontal);
    let mut l = ruler::layout(&a, &plain(&c), &f);
    let p = Pointed {
        along: 550.0,
        clock: &c,
        cursor: None,
        skim: None,
        date: DateStyle::Iso,
        wall_zero: None,
        second: Some((&device, &own)),
    };
    l.point_at(&a, &p, &f);
    let tag = l.pointer.as_ref().and_then(|t| t.second.as_ref()).expect("the second clock's time");
    assert_eq!(said(&tag.text), "device 81.22480 s");
    let under = l.labels.iter().filter(|x| x.scale == Scale::Offset).find(|x| {
        let half = f.size(&x.text, x.bold) / 2.0;
        x.along + half > tag.along0 && x.along - half < tag.along1
    });
    assert_eq!(under, None, "no offset under {tag:?}");
}
