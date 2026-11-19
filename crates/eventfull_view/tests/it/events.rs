//! The event row's layout (E3, frame 2): merge rule, errors' pass, diamonds, group glyphs, label fitting and the
//! cost bound, over runs written to the real store.

use std::sync::OnceLock;

use eventfull_samples::can::{CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, frame2_run, name};
use eventfull_samples::{EventsRun, Item};
use eventfull_time::{AxisAnchor, Clock, ClockKey, Tick};
use eventfull_view::events::{
    self, CategoryBits, Checked, CountScale, EDGE_PAD_PX, EventRow, EventRowInput, FlagMasks, FlagTable, Glyph, GroupGlyph, GroupShape,
    LabelKind, Mark, SEGMENTS_PER_PX_MAX, Severity, count_texts, error_texts, group_digits, group_texts,
};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};
use exact_units::Magnitude;

/// A label's width: 6.6 points a character, the label font's.
fn width(text: &str) -> f64 {
    text.chars().count() as f64 * 6.6
}

/// A label line's height, points.
const LINE_PX: f64 = 14.0;
/// Frame 2's row, points thick.
const ROW_PX: f64 = 40.0;
/// Frame 2's panel, points long.
const PANEL_PX: f64 = 1320.0;

/// The CAN samples' flag bits by name.
fn can() -> FlagTable {
    FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
        .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))
        .expect("bits under 32")
}

fn frame2() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| frame2_run(2).expect("frame 2's run"))
}

/// The axis over `len` points of `c` from `start_s` for `span_s` seconds, anchored at tick 0.
fn axis(c: &Clock, start_s: f64, span_s: f64, len: f64) -> TimeAxis {
    let w = Window::new(AxisAnchor::new(c.key(), Tick(0)), start_s, span_s).expect("a window");
    TimeAxis::new(c, w, Viewport::new(len).expect("positive"), NO_SPANS, IdleMode::TrueTime).expect("an axis")
}

/// The row of `run` over `axis`.
fn row(run: &EventsRun, axis: &TimeAxis, o: Orientation, across: f64, glyph: GroupGlyph, flags: &FlagTable) -> EventRow {
    let reads = run.reads().expect("reads");
    // CAN frames by their payload; items without one by their ordinal
    let look = |ordinal: u64, _flags: u32| {
        let p = reads.payload(ordinal).ok().flatten().unwrap_or_default();
        if p.is_empty() {
            return vec![
                format!("item {ordinal} of the row"),
                format!("item {ordinal}"),
                format!("{ordinal}"),
            ];
        }
        let n = name(&p);
        n.labels
    };
    let input = EventRowInput {
        axis,
        clock: run.clock(),
        orientation: o,
        across_px: across,
        flags,
        glyph,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: LINE_PX,
        look: &look,
    };
    events::layout(&reads, &input).expect("a row")
}

/// Seconds of the CRC error in frame 2's run.
fn crc_s() -> f64 {
    let reads = frame2().reads().expect("reads");
    let all = eventfull_time::TickSpan::new(Tick(0), Tick(130_000_000_000)).expect("a span");
    let s = reads
        .segments(all, 0)
        .expect("segments")
        .map(|s| s.expect("a segment"))
        .find(|s| s.flags().is_some_and(|f| f & FLAG_ERROR != 0));
    s.expect("an error").start() as f64 / 1e9
}

/// What a row shows, for a failing assert.
fn show(r: &EventRow) -> String {
    let mut out = String::new();
    for m in &r.marks {
        let g = match &m.glyph {
            Glyph::Instant { .. } => "◆".to_owned(),
            Glyph::Span => "▬".to_owned(),
            Glyph::Group(g) => format!("{:?}", g.shape),
        };
        out += &format!("{:?} {g} {:.1}..{:.1} ×{}\n", m.severity, m.along0, m.along1, m.count);
    }
    for l in &r.labels {
        out += &format!("label {:?} {:.1}..{:.1} {:?}\n", l.kind, l.along0, l.along1, l.text);
    }
    out
}

fn texts(r: &EventRow, severity: Severity) -> Vec<&str> {
    r.labels.iter().filter(|l| l.severity == severity).map(|l| l.text.as_str()).collect()
}

/// Counts read: "×23 430", "~23k"; errors by the names of their flag bits, with a count only where their items were
/// read.
#[test]
fn count_label_texts() {
    assert_eq!(group_digits(7), "7");
    assert_eq!(group_digits(23_430), "23\u{202F}430");
    assert_eq!(group_digits(1_234_567), "1\u{202F}234\u{202F}567");
    assert_eq!(count_texts(12), ["×12", "12"]);
    assert_eq!(count_texts(23_430), ["×23\u{202F}430", "23\u{202F}430", "~23k"]);
    assert_eq!(count_texts(2_340), ["×2\u{202F}340", "2\u{202F}340", "~2.3k"]);
    assert_eq!(count_texts(5_000), ["×5\u{202F}000", "5\u{202F}000", "5.0k"]);
    assert_eq!(count_texts(44_000), ["×44\u{202F}000", "44\u{202F}000", "44k"]);
    assert_eq!(error_texts(3, true, &["CRC", "form"]), ["3 errors \u{b7} CRC, form", "3 errors", "3 err", "3"]);
    assert_eq!(error_texts(3, true, &[]), ["3 errors", "3 err", "3"]);
    assert_eq!(error_texts(30, false, &["CRC", "form"]), ["CRC, form", "2 kinds", "!"], "kinds without a number");
    assert_eq!(error_texts(30, false, &["CRC"]), ["CRC", "!"]);
    assert_eq!(error_texts(30, false, &[]), ["errors", "err", "!"], "no bit named");
    assert_eq!(group_texts(23_430, false, Checked::Read), count_texts(23_430), "a count of the window");
    assert_eq!(
        group_texts(290_857, true, Checked::Read),
        ["~×290\u{202F}857", "~290\u{202F}857", "~291k"],
        "a whole block reaching past the window"
    );
    assert_eq!(
        group_texts(4_096, false, Checked::FlagsUnread),
        [
            "×4\u{202F}096 \u{b7} flags unread",
            "×4\u{202F}096 ?",
            "4\u{202F}096 ?",
            "~4.1k ?",
            "?"
        ],
        "a chunk whose flags were not read"
    );
    assert_eq!(
        group_texts(4_096, false, Checked::Unchecked),
        [
            "×4\u{202F}096 \u{b7} unchecked",
            "×4\u{202F}096 ?",
            "4\u{202F}096 ?",
            "~4.1k ?",
            "?"
        ],
        "a count from chunks no read has checked"
    );
}

/// Frame 2, zoom 1, 2 min visible: the two busy stretches as two groups with warnings ORed in, the 35 heartbeats
/// as diamonds, every frame counted in them; the CRC error and the three form errors each marked on their pixel,
/// named by their flag bits, "CRC" and "form", without a count at 90 ms a point.
#[test]
fn frame2_zoom1_whole_run() {
    let run = frame2();
    let a = axis(run.clock(), 0.0, 120.0, PANEL_PX);
    let r = row(run, &a, Orientation::Horizontal, ROW_PX, GroupGlyph::Histogram, &can());
    let (normal, errors) = r.marks.split_at(r.errors_from);
    let groups: Vec<_> = normal.iter().filter(|m| matches!(m.glyph, Glyph::Group(_))).collect();
    assert_eq!(groups.len(), 2, "{}", show(&r));
    assert!(groups.iter().all(|g| g.severity == Severity::Warning), "{}", show(&r));
    assert_eq!(normal.iter().filter(|m| matches!(m.glyph, Glyph::Instant { .. })).count(), 35, "{}", show(&r));
    assert_eq!(r.marks.iter().map(|m| m.count).sum::<u64>(), run.len());
    assert_eq!(errors.len(), 2, "{}", show(&r));
    let all: Vec<&str> = r.labels.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(all, ["×27\u{202F}172", "×56\u{202F}464", "CRC", "form"], "{}", show(&r));
    assert!(r.truncated_at.is_none());
}

/// Frame 2, zooms 2 to 5 around the CRC error: bursts as groups with counts, then frames 3 to 4 px wide merging,
/// then frames with their ids, then full labels; the error always labelled, last.
#[test]
fn frame2_zooms_around_the_error() {
    let run = frame2();
    let te = crc_s();
    let zooms: [(f64, f64, &[&str]); 4] = [
        (-1.0, 2.0, &["3", "4", "×15", "×7", "×9", "9", "4", "×9", "×6", "7", "×7", "5", "11", "!"]),
        (-0.05, 0.1, &["~×9", "×5", "10", "8", "×5", "×10", "×12", "×10", "×9", "!"]),
        (-0.0025, 0.006, &["7DF", "0C4", "7DF", "301", "CRC"]),
        (
            -0.0006,
            0.0014,
            &[
                "0x0C4 [2] 2C 27",
                "0x7DF [7] 40 9F ..",
                "0x301 [4] 31 35 ..",
                "0x2A0 CRC error, stuff bit 41",
            ],
        ),
    ];
    for (from, span, want) in zooms {
        let a = axis(run.clock(), te + from, span, PANEL_PX);
        let r = row(run, &a, Orientation::Horizontal, ROW_PX, GroupGlyph::Histogram, &can());
        let all: Vec<&str> = r.labels.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(all, want, "{span} s:\n{}", show(&r));
        assert_eq!(r.marks.len() - r.errors_from, 1, "{span} s: the error alone in its pass");
        assert_eq!(r.labels.last().map(|l| l.severity), Some(Severity::Error));
    }
}

/// Bit 0 an error named "fault", bit 1 a warning.
fn plain() -> FlagTable {
    FlagTable::named(&[(0, "fault"), (1, "warning")], FlagMasks { error: 1, warning: 2 }).expect("bits under 32")
}
/// A 1 kHz clock: a tick a millisecond, a point a tick on a 1 s axis of 1000 points.
const KHZ: u64 = 1000;

/// A run of `items` (start, end ticks, flags) on a clock ticking `per_second` times a second.
fn run_of(per_second: Magnitude, items: &[(i64, i64, u32)]) -> EventsRun {
    let c = eventfull_samples::clock(ClockKey(7), per_second, "c").expect("a clock");
    let items = items.iter().map(|&(a, b, f)| Item { start: Tick(a), end: Tick(b), flags: f, payload: vec![] });
    eventfull_samples::events_run(c, "t", items).expect("a run")
}

/// The row of `items` on a 1 kHz clock over 1000 s and 1000 points: a point a second, a tick a millisecond.
fn khz_row(items: &[(i64, i64, u32)], glyph: GroupGlyph) -> EventRow {
    let run = run_of(Magnitude::ratio(KHZ, 1), items);
    let a = axis(run.clock(), 0.0, 1000.0, 1000.0);
    row(&run, &a, Orientation::Horizontal, ROW_PX, glyph, &plain())
}

/// Points as ticks of [khz_row].
fn px(p: f64) -> i64 {
    (p * 1e3).round() as i64
}

/// Neighbours merge under a 3 px gap when one is under 4 px wide; two wide spans never do.
#[test]
fn the_merge_rule() {
    let r = khz_row(
        &[
            (px(100.0), px(100.0), 0),
            (px(102.9), px(102.9), 0),
            (px(200.0), px(200.0), 0),
            (px(203.1), px(203.1), 0),
            (px(300.0), px(310.0), 0),
            (px(311.0), px(321.0), 0),
            (px(400.0), px(401.0), 0),
            (px(402.0), px(412.0), 0),
        ],
        GroupGlyph::Histogram,
    );
    let kinds: Vec<(&str, u64)> = r
        .marks
        .iter()
        .map(|m| match m.glyph {
            Glyph::Instant { .. } => ("instant", m.count),
            Glyph::Span => ("span", m.count),
            Glyph::Group(_) => ("group", m.count),
        })
        .collect();
    assert_eq!(
        kinds,
        [("group", 2), ("instant", 1), ("instant", 1), ("span", 1), ("span", 1), ("group", 2)],
        "{}",
        show(&r)
    );
}

/// Errors never merge into normal items: the normal items around an error merge with each other, the error stays
/// a diamond of its own size on top, and errors merge only with errors, as "2 errors · fault".
#[test]
fn errors_never_merge_into_normal_items() {
    let r = khz_row(
        &[
            (px(100.0), px(100.0), 0),
            (px(101.0), px(101.0), 1),
            (px(102.0), px(102.0), 0),
            (px(500.0), px(500.0), 1),
            (px(501.0), px(501.0), 1),
        ],
        GroupGlyph::Histogram,
    );
    let (normal, errors) = r.marks.split_at(r.errors_from);
    assert_eq!(normal.len(), 1, "{}", show(&r));
    assert_eq!(normal.first().map(|m| (m.count, m.flags)), Some((2, 0)));
    assert_eq!(errors.len(), 2, "{}", show(&r));
    assert_eq!(errors.first().map(|m| &m.glyph), Some(&Glyph::Instant { half_px: events::INSTANT_ERROR_HALF_PX }));
    assert!(errors.iter().all(|m| m.severity == Severity::Error && m.flags & 1 != 0));
    assert_eq!(texts(&r, Severity::Error), ["item 1 of the row", "2 errors \u{b7} fault"], "{}", show(&r));
}

/// A lone instant keeps its diamond at any zoom (TL-44), its label beside it.
#[test]
fn a_lone_instant_never_disappears() {
    let run = run_of(Magnitude::pow10(9), &[(500_000_000_000, 500_000_000_000, 0)]);
    for span_s in [1e-6, 1.0, 1e3, 3e7] {
        let a = axis(run.clock(), 500.0 - span_s / 2.0, span_s, 800.0);
        let r = row(&run, &a, Orientation::Horizontal, ROW_PX, GroupGlyph::Histogram, &plain());
        assert_eq!(r.marks.len(), 1, "{span_s} s");
        let m = r.marks.first().expect("a mark");
        assert_eq!(m.glyph, Glyph::Instant { half_px: events::INSTANT_HALF_PX });
        assert!((m.along0 + m.along1 - 800.0).abs() < 1e-3, "{span_s} s: centred, {m:?}");
        assert_eq!(texts(&r, Severity::Normal), ["item 0 of the row"]);
    }
}

/// An error among 100 000 items within one pixel is marked on that pixel from the store group's flags, its count
/// unknown, over the normal group that counts all 100 000; one read of a segment, none again.
#[test]
fn an_error_in_a_dense_pixel_is_marked_on_it() {
    let items: Vec<(i64, i64, u32)> = (0..100_000).map(|i| (px(500.0) + i / 200, px(500.0) + i / 200, u32::from(i == 61_234))).collect();
    let r = khz_row(&items, GroupGlyph::Histogram);
    let (normal, errors) = r.marks.split_at(r.errors_from);
    let inexact = |m: &Mark| matches!(&m.glyph, Glyph::Group(g) if !g.exact);
    assert_eq!(errors.len(), 1, "{}", show(&r));
    assert!(errors.iter().all(|m| m.count == 0 && inexact(m) && m.ordinals.contains(&61_234)), "{}", show(&r));
    assert!(errors.iter().all(|m| m.along0 >= 499.0 && m.along1 <= 503.0), "on its pixel: {}", show(&r));
    assert_eq!(normal.iter().map(|m| m.count).sum::<u64>(), 100_000, "{}", show(&r));
    assert!(normal.iter().all(|m| m.severity == Severity::Normal), "{}", show(&r));
    assert_eq!(texts(&r, Severity::Error), ["fault"], "{}", show(&r));
    assert_eq!(r.segments_read, 1, "{}", show(&r));
}

/// The group glyph setting: a histogram (default) with a bar per 2 px, a block or a hatched block; a group under
/// 4 px is a solid bar in each.
#[test]
fn group_glyph_settings() {
    let mut items: Vec<(i64, i64, u32)> = (0..200).map(|i| (px(100.0) + i * 100, px(100.0) + i * 100, 0)).collect();
    items.extend((0..5).map(|i| (px(600.0) + i * 300, px(600.0) + i * 300, 0)));
    for (glyph, shape) in [
        (GroupGlyph::Histogram, GroupShape::Histogram),
        (GroupGlyph::Block, GroupShape::Block),
        (GroupGlyph::Hatched, GroupShape::Hatched),
    ] {
        let r = khz_row(&items, glyph);
        let groups: Vec<_> = r
            .marks
            .iter()
            .filter_map(|m| if let Glyph::Group(g) = &m.glyph { Some((m, g)) } else { None })
            .collect();
        assert_eq!(groups.len(), 2, "{}", show(&r));
        let (wide, g) = groups.first().copied().expect("the wide group");
        assert_eq!((wide.count, g.shape), (200, shape));
        if shape == GroupShape::Histogram {
            assert_eq!(g.bins.len(), 10, "20 px wide, a bar per 2 px");
            assert!(g.bins.iter().all(|b| *b >= events::LEVEL_MIN && *b <= 1.0), "{:?}", g.bins);
        } else {
            assert!(g.bins.is_empty());
        }
        let (narrow, g) = groups.get(1).copied().expect("the narrow group");
        assert_eq!((narrow.count, g.shape), (5, GroupShape::Solid));
        assert_eq!(texts(&r, Severity::Normal), ["×200", "×5"], "{}", show(&r));
    }
}

/// 10 000 items each 0.66 points long over 260 points keep their histogram: its read groups items by the bar's
/// 2 points, where a quarter-point read would leave every item alone and run out of the row's budget.
#[test]
fn a_dense_group_of_short_spans_keeps_its_histogram() {
    let items: Vec<(i64, i64, u32)> = (0..10_000).map(|i| (px(500.0) + i * i / 3846, px(500.0) + i * i / 3846 + 660, 0)).collect();
    let r = khz_row(&items, GroupGlyph::Histogram);
    let g = r
        .marks
        .iter()
        .find_map(|m| if let Glyph::Group(g) = &m.glyph { Some(g) } else { None })
        .expect("a group");
    assert_eq!(g.shape, GroupShape::Histogram, "{}", show(&r));
    let (lo, hi) = g.bins.iter().fold((f64::MAX, 0.0f64), |(lo, hi), b| (lo.min(*b), hi.max(*b)));
    assert!(hi > lo, "denser at its start: {:?}", g.bins);
}

/// A row reads at most SEGMENTS_PER_PX_MAX segments per point however dense its track: 200 000 overlapping spans,
/// each too long to group, stop the row with a mark where; 1 M instants read whole within the bound.
#[test]
fn the_cost_follows_the_pixels() {
    let spans: Vec<(i64, i64, u32)> = (0..200_000).map(|i| (i * 5, i * 5 + px(20.0), 0)).collect();
    let r = khz_row(&spans, GroupGlyph::Histogram);
    assert!(r.segments_read <= 8000, "{}", r.segments_read);
    assert!(r.truncated_at.is_some_and(|a| a < 1000.0), "{:?}", r.truncated_at);
    let dense: Vec<(i64, i64, u32)> = (0..1_000_000).map(|i| (i, i, u32::from(i % 50_000 == 7) * 2)).collect();
    let r = khz_row(&dense, GroupGlyph::Histogram);
    assert!(r.segments_read <= 8000, "{}", r.segments_read);
    assert_eq!(r.truncated_at, None);
    assert_eq!(r.marks.iter().map(|m| m.count).sum::<u64>(), 1_000_000);
}

/// Over random windows on four clocks, both orientations and several row sizes: every item counted once, errors
/// only in their pass, labels clear of the edges and of each other, fitted across, the read within its bound.
#[test]
fn rows_hold_their_rules_over_random_windows() {
    let mut rng = eventfull_datagen::Rng::new(64);
    let seconds: Vec<(f64, f64, u32)> = {
        let w = eventfull_datagen::bursty(20_000, 3);
        w.starts
            .iter()
            .map(|&s| {
                let s = s as f64 / 1e9;
                let len = if rng.unit() < 0.2 {
                    10f64.powf(-6.0 + 6.0 * rng.unit())
                } else {
                    0.0
                };
                let f = if rng.unit() < 0.01 {
                    1
                } else if rng.unit() < 0.02 {
                    2
                } else {
                    0
                };
                (s, s + len, f)
            })
            .collect()
    };
    let end_s = seconds.last().map_or(1.0, |x| x.0);
    for (rate, per_s) in [
        (Magnitude::pow10(9), 1e9),
        (Magnitude::pow10(6), 1e6),
        (Magnitude::ratio(32_768, 1), 32_768.0),
        (Magnitude::ratio(1, 3), 1.0 / 3.0),
    ] {
        let items: Vec<(i64, i64, u32)> = seconds.iter().map(|&(a, b, f)| ((a * per_s) as i64, (b * per_s) as i64, f)).collect();
        let run = run_of(rate, &items);
        let reads = run.reads().expect("reads");
        for k in 0..400 {
            let span = end_s * 10f64.powf(-7.0 * rng.unit());
            let start = rng.unit() * end_s - span / 2.0;
            let len = 150.0 + 1850.0 * rng.unit();
            let across = 20.0 + 60.0 * rng.unit();
            let o = if k % 2 == 0 {
                Orientation::Horizontal
            } else {
                Orientation::Vertical
            };
            let glyph = [GroupGlyph::Histogram, GroupGlyph::Block, GroupGlyph::Hatched]
                .get(k % 3)
                .copied()
                .unwrap_or_default();
            let a = axis(run.clock(), start, span, len);
            let r = row(&run, &a, o, across, glyph, &plain());
            let at = format!("{per_s} Hz, {start} s + {span} s over {len:.0} x {across:.0} {o:?}");
            assert!(r.segments_read as f64 <= (len * SEGMENTS_PER_PX_MAX).ceil(), "{at}");
            if r.truncated_at.is_none() {
                let anchor = a.anchor();
                let lo = anchor.tick_at(run.clock(), a.start_s(), eventfull_time::Rounding::Floor).expect("a tick");
                let hi = anchor.tick_at(run.clock(), a.end_s(), eventfull_time::Rounding::Ceil).expect("a tick");
                let range = eventfull_time::TickSpan::new(lo, hi).expect("a span");
                let mut segs: Vec<std::ops::Range<u64>> =
                    reads.segments(range, 0).expect("segments").map(|s| s.expect("a segment").ordinals()).collect();
                let want: u64 = segs.iter().map(|o| o.end - o.start).sum();
                segs.sort_by_key(|o| o.start);
                // a group the edge cuts counts its items past the edge too: at least the items the window holds of
                // it; the rest add up exactly
                let held = |m: &Mark| -> u64 {
                    let from = segs.partition_point(|o| o.end <= m.ordinals.start);
                    let rest = segs.get(from..).unwrap_or_default();
                    rest.iter()
                        .take_while(|o| o.start < m.ordinals.end)
                        .map(|o| o.end.min(m.ordinals.end) - o.start.max(m.ordinals.start))
                        .sum()
                };
                let (normal, errors) = r.marks.split_at(r.errors_from);
                for m in normal.iter().filter(|m| is_beyond(m)) {
                    // its errors alone are counted by their own marks
                    let inside = |e: &&Mark| e.ordinals.start >= m.ordinals.start && e.ordinals.end <= m.ordinals.end;
                    let errs: u64 = errors.iter().filter(inside).map(|e| e.count).sum();
                    assert!(m.count + errs >= held(m), "{at}: a group past the edge counts its items in the window: {m:?}");
                }
                if !r.marks.iter().any(is_beyond) {
                    let dbg: Vec<_> = r
                        .marks
                        .iter()
                        .filter(|m| m.along0 < 3.0 || m.along1 > len - 3.0)
                        .map(|m| (m.ordinals.clone(), m.count, m.along0, m.along1, m.start.0, m.end.0))
                        .collect();
                    assert_eq!(
                        r.marks.iter().map(|m| m.count).sum::<u64>(),
                        want,
                        "{at}: {dbg:?} {:?} {:?} {range:?}",
                        segs.first(),
                        segs.last()
                    );
                }
            }
            let (normal, errors) = r.marks.split_at(r.errors_from);
            assert!(normal.iter().all(|m| m.severity != Severity::Error), "{at}: errors are drawn in their own pass");
            assert!(errors.iter().all(|m| m.flags & 1 != 0), "{at}");
            for m in &r.marks {
                if let Glyph::Instant { half_px } = m.glyph {
                    assert!(half_px >= events::INSTANT_HALF_PX, "{at}");
                }
            }
            let mut boxes: Vec<_> = r.labels.iter().collect();
            for l in &boxes {
                assert!(l.along0 >= EDGE_PAD_PX && l.along1 <= len - EDGE_PAD_PX, "{at}: {l:?}");
                assert!(l.across0 >= EDGE_PAD_PX && l.across1 <= across - EDGE_PAD_PX, "{at}: {l:?}");
            }
            boxes.sort_by(|p, q| p.along0.total_cmp(&q.along0));
            for w in boxes.windows(2) {
                if let [p, q] = w {
                    assert!(p.along1 <= q.along0 + 1e-9, "{at}: {p:?} {q:?}");
                }
            }
            assert!(r.labels.iter().all(|l| l.kind == LabelKind::Count || l.kind == LabelKind::Item));
        }
    }
}

/// What a mark shows, by its first tick: glyph, count and bars in thousandths.
type Shown = (i64, String, u64, Vec<u64>);

fn shown(r: &EventRow, len: f64, edge: f64) -> Vec<Shown> {
    r.marks
        .iter()
        .filter(|m| m.along0 > edge && m.along1 < len - edge)
        .map(|m| {
            let (glyph, bins) = match &m.glyph {
                Glyph::Group(g) => (format!("{:?}", g.shape), g.bins.iter().map(|b| (b * 1000.0).round() as u64).collect()),
                g => (format!("{g:?}"), Vec::new()),
            };
            (m.start.0, glyph, m.count, bins)
        })
        .collect()
}

/// A pan at a fixed scale changes nothing a mark away from the edges shows: its glyph, count and bars are those of
/// its own items, whatever else enters or leaves the row.
#[test]
fn a_pan_never_changes_a_mark_in_view() {
    let flags = can();
    let run = frame2();
    let c = run.clock().clone();
    // a glyph's merge reaches a few points; marks this far from the edges have all their neighbours in view
    let edge = 60.0;
    for span in [0.005, 0.2, 5.0, 60.0] {
        let px_s = span / PANEL_PX;
        let base = crc_s() - span / 2.0;
        let mut prev: Option<Vec<Shown>> = None;
        for k in 0..120 {
            let a = axis(&c, base + f64::from(k) * px_s, span, PANEL_PX);
            let cur = shown(&row(run, &a, Orientation::Horizontal, ROW_PX, GroupGlyph::Histogram, &flags), PANEL_PX, edge);
            if let Some(p) = &prev {
                for m in cur.iter().filter(|m| p.iter().any(|q| q.0 == m.0)) {
                    let was = p.iter().find(|q| q.0 == m.0);
                    assert_eq!(Some(m), was, "span {span} s, step {k}");
                }
            }
            prev = Some(cur);
        }
    }
}

/// The decoder is asked only for items with room for a label: none on frame 2's whole run, where every item alone is
/// a diamond among others, and none with labels off; zoomed in, about once per label drawn.
#[test]
fn the_decoder_is_asked_only_where_a_label_fits() {
    let run = frame2();
    let reads = run.reads().expect("reads");
    let flags = can();
    let asks = |start_s: f64, span_s: f64, labels: bool| {
        let calls = std::cell::Cell::new(0);
        let look = |ordinal: u64, _: u32| {
            calls.set(calls.get() + 1);
            name(&reads.payload(ordinal).ok().flatten().unwrap_or_default()).labels
        };
        let a = axis(run.clock(), start_s, span_s, PANEL_PX);
        let input = EventRowInput {
            axis: &a,
            clock: run.clock(),
            orientation: Orientation::Horizontal,
            across_px: ROW_PX,
            flags: &flags,
            glyph: GroupGlyph::Histogram,
            scale: CountScale::default(),
            labels,
            width: &width,
            line_px: LINE_PX,
            look: &look,
        };
        let r = events::layout(&reads, &input).expect("a row");
        let items = r.labels.iter().filter(|l| l.kind == LabelKind::Item).count();
        (calls.get(), items)
    };
    assert_eq!(asks(0.0, 120.0, true), (0, 0), "zoom 1: diamonds only");
    let te = crc_s();
    assert_eq!(asks(te - 0.0006, 0.0014, false).0, 0, "labels off");
    let (calls, items) = asks(te - 0.0006, 0.0014, true);
    assert!(calls >= items && calls <= items + 2, "zoom 5: {calls} asks for {items} item labels");
}

/// Past the read bound the row keeps its errors: a coarse read of the rest marks each error there, its kinds named.
#[test]
fn an_error_past_the_read_bound_is_marked() {
    let errors_at = [120_000, 160_000, 199_000];
    let spans: Vec<(i64, i64, u32)> = (0..200_000).map(|i| (i * 5, i * 5 + px(20.0), u32::from(errors_at.contains(&i)))).collect();
    let r = khz_row(&spans, GroupGlyph::Histogram);
    let cut = r.truncated_at.expect("the bound stops the row");
    let a = |i: i64| (i * 5) as f64 / 1000.0;
    let past: Vec<i64> = errors_at.into_iter().filter(|&i| a(i) > cut).collect();
    assert!(!past.is_empty(), "an error past the cut at {cut}");
    assert!(r.errors_past > 0 && r.errors_past <= events::ERROR_COLUMNS_MAX as usize, "{}", r.errors_past);
    let errors = r.marks.get(r.errors_from..).unwrap_or_default();
    for i in past {
        assert!(
            errors.iter().any(|m| m.along0 <= a(i) + 0.5 && m.along1 >= a(i) - 0.5),
            "error {i} at {} past the cut at {cut}:\n{}",
            a(i),
            show(&r)
        );
    }
    assert!(r.labels.iter().any(|l| l.severity == Severity::Error && l.text.contains("fault")), "{}", show(&r));
}

/// Zoomed out, the store gives whole blocks of [LEAF_ITEMS] or more, the first and the last reaching past the window:
/// the row clips them to its length and counts each block whole, so the counts never drop an item that starts in view,
/// and a group counting items outside the window says so: "~".
/// Over random pans and zooms of a busy bus of [BUSY_ITEMS] frames, from one leaf block a point to a few hundred
/// items a point.
#[test]
fn zoomed_out_end_blocks_are_clipped_and_counted_whole() {
    let run = busy();
    let reads = run.reads().expect("reads");
    let end_s = reads.get(run.len() - 1).expect("a read").expect("the last item").start as f64 / 1e9;
    let flags = can();
    let mut rng = eventfull_datagen::Rng::new(8);
    let mut marked = 0;
    for k in 0..60 {
        let span = end_s * (0.05 + 0.95 * rng.unit());
        let start = rng.unit() * (end_s - span);
        let len = 150.0 + 1000.0 * rng.unit();
        let o = if k % 2 == 0 {
            Orientation::Horizontal
        } else {
            Orientation::Vertical
        };
        let a = axis(run.clock(), start, span, len);
        let r = row(run, &a, o, ROW_PX, GroupGlyph::Histogram, &flags);
        let at = format!("{start} s + {span} s over {len:.0} {o:?}");
        for m in r.marks.iter().filter(|m| matches!(m.glyph, Glyph::Group(_) | Glyph::Span)) {
            assert!(m.along0 >= 0.0, "{at}: {m:?}");
            assert!(m.along1 <= len.max(m.along0 + events::GROUP_MIN_PX), "{at}: {m:?}");
        }
        let anchor = a.anchor();
        let lo = anchor.tick_at(run.clock(), a.start_s(), eventfull_time::Rounding::Floor).expect("a tick");
        let hi = anchor.tick_at(run.clock(), a.end_s(), eventfull_time::Rounding::Ceil).expect("a tick");
        let range = eventfull_time::TickSpan::new(lo, hi).expect("a span");
        let starting = reads.lower_bound(hi.0 + 1).expect("a bound") - reads.lower_bound(lo.0).expect("a bound");
        let reaching = reads
            .segments(range, 0)
            .expect("segments")
            .map(|s| s.expect("a segment"))
            .filter(|s| s.start() < lo.0)
            .count();
        let counted: u64 = r.marks.iter().map(|m| m.count).sum();
        let (first, past) = (reads.lower_bound(lo.0).expect("a bound"), reads.lower_bound(hi.0 + 1).expect("a bound"));
        for m in &r.marks {
            let Glyph::Group(g) = &m.glyph else { continue };
            // an item alone before the window reaches into it; one starting after the window is outside it
            if m.severity != Severity::Error
                && (m.ordinals.end > past || m.count > m.ordinals.end.min(past) - m.ordinals.start.max(first) + reaching as u64)
            {
                assert!(g.beyond, "{at}: a group past the window: {m:?}");
            }
        }
        // a group counted whole past the window is never labelled with a bare count
        for m in r.marks.iter().filter(|m| matches!(&m.glyph, Glyph::Group(g) if g.beyond)) {
            let bare: Vec<String> = count_texts(m.count).into_iter().filter(|t| !t.starts_with('~')).collect();
            assert!(!r.labels.iter().any(|l| bare.contains(&l.text)), "{at}: {m:?}");
            let texts = group_texts(m.count, true, m.checked());
            marked += r.labels.iter().filter(|l| texts.contains(&l.text)).count();
        }
        assert!(counted >= starting, "{at}: {counted} counted, {starting} start in view");
        if counted > starting + reaching as u64 {
            assert!(
                r.marks.iter().any(|m| matches!(&m.glyph, Glyph::Group(g) if g.beyond)),
                "{at}: {counted} counted, {starting} start in view"
            );
        }
    }
    assert!(marked > 0, "some whole end block labelled");
}

/// Frames of the busy bus [busy] writes.
const BUSY_ITEMS: usize = 1_000_000;

/// A busy CAN bus of [BUSY_ITEMS] frames, as the event-row bench writes it but without errors, whose labels would win
/// the room of the counts.
fn busy() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| eventfull_samples::can::busy_run(10, (0.002, 12.0, 0.0), BUSY_ITEMS).expect("the busy run"))
}

/// Whether `m` is a group counted past the window.
fn is_beyond(m: &Mark) -> bool {
    matches!(&m.glyph, Glyph::Group(g) if g.beyond)
}

/// The first and last seconds of `run`'s items.
fn extent(run: &EventsRun) -> (f64, f64) {
    let (a, b) = run.reads().expect("reads").extent().expect("items");
    (a as f64 / 1e9, b as f64 / 1e9)
}

/// The groups of `r` at the row's edges, where an item past the edge could merge in, but for one holding the track's
/// first or last item (`items`): their side, ordinals, count and whether they are marked as reaching past the window.
fn edge_groups(r: &EventRow, len: f64, items: &std::ops::Range<u64>) -> Vec<(bool, std::ops::Range<u64>, u64, bool)> {
    let normal = r.marks.get(..r.errors_from).unwrap_or_default();
    let at = |left: bool, m: &Mark| match &m.glyph {
        Glyph::Group(g)
            if !(left && m.ordinals.start == items.start && !g.beyond) && !(!left && m.ordinals.end == items.end && !g.beyond) =>
        {
            Some((left, m.ordinals.clone(), m.count, g.beyond))
        }
        _ => None,
    };
    let left = normal.first().filter(|m| m.along0 < events::MERGE_GAP_PX).and_then(|m| at(true, m));
    let right = normal.last().filter(|m| m.along1 > len - events::MERGE_GAP_PX).and_then(|m| at(false, m));
    left.into_iter().chain(right).collect()
}

/// A group the row's edge cuts counts the whole aligned block of ordinals its cut end lies in, marked "~": its count
/// holds while a pan moves items across the edge, changing only where the cut end crosses into the next block
/// (frame 2's whole run, where each one-point step moved about 120 items across; a busy bus at 1.68 s).
#[test]
fn a_group_cut_by_the_edge_keeps_its_count_while_panning() {
    let flags = can();
    let len = PANEL_PX;
    for (name, run, span) in [("frame 2", frame2(), None), ("busy", busy(), Some(1.68))] {
        let (t0, t1) = extent(run);
        let span = span.unwrap_or(t1 - t0);
        let base = t0 + (t1 - t0) * 0.37 - span / 2.0;
        let (mut steps, mut changed, mut seen) = (0, 0, 0);
        let mut prev: Vec<(bool, std::ops::Range<u64>, u64, bool)> = Vec::new();
        for k in 0..100 {
            let a = axis(run.clock(), base + f64::from(k) * span / len, span, len);
            let r = row(run, &a, Orientation::Horizontal, ROW_PX, GroupGlyph::Histogram, &flags);
            let reads = run.reads().expect("reads");
            let items = reads.first_ordinal().unwrap_or(0)..reads.end_ordinal();
            let cur = edge_groups(&r, len, &items);
            for g in &cur {
                seen += 1;
                assert!(!g.3 || g.2 == g.1.end - g.1.start, "{name}, step {k}: one past the edge counts its ordinals: {g:?}");
                if let Some(p) = prev.iter().find(|p| p.0 == g.0) {
                    steps += 1;
                    changed += usize::from(p.2 != g.2);
                }
            }
            prev = cur;
        }
        assert!(seen >= 100, "{name}: edge groups on most steps, {seen}");
        assert!(changed * 8 <= steps, "{name}: an edge count changed on {changed} of {steps} steps");
    }
}

/// A group's height rises at every decade of its count, from one item at [events::LEVEL_MIN] to the scale's full
/// count at 1 (S31): on the default scale 1, 10, ..., 10^6 each draw higher, a tenth of the band apart at least.
#[test]
fn group_heights_rise_at_every_decade() {
    assert_eq!(CountScale::default(), CountScale::To1M, "the default spans 1 to 10^6");
    for scale in [CountScale::To10k, CountScale::To1M, CountScale::To1G] {
        let decades: Vec<u64> = (0..).map(|k| 10u64.pow(k)).take_while(|&c| c <= scale.full_count()).collect();
        let levels: Vec<f64> = decades.iter().map(|&c| events::level(c, scale)).collect();
        assert_eq!(levels.first().copied(), Some(events::LEVEL_MIN), "{scale:?}: one item");
        assert_eq!(levels.last().copied(), Some(1.0), "{scale:?}: the full count");
        for w in levels.windows(2) {
            if let [a, b] = w {
                assert!(b > a, "{scale:?}: rising, {levels:?}");
                assert!(scale != CountScale::To1M || b - a >= 0.1, "a visible step: {levels:?}");
            }
        }
        assert_eq!(events::level(scale.full_count() * 100, scale), 1.0, "{scale:?}: held at the top");
    }
}

/// Zoomed out on a reader that has read nothing, the store counts whole blocks from its item tree without checking
/// their chunks: such a group says so, drawn as unknown and labelled "unchecked" or "?", never as a verified count.
#[test]
fn a_count_from_unchecked_chunks_is_marked() {
    let run = busy();
    let (t0, t1) = extent(run);
    let reader = run.reopen().expect("a new reader");
    let reads = reader.event_reads(run.track()).expect("reads");
    let a = axis(run.clock(), t0, t1 - t0, PANEL_PX);
    let flags = can();
    let look = |_: u64, _: u32| Vec::new();
    let input = EventRowInput {
        axis: &a,
        clock: run.clock(),
        orientation: Orientation::Horizontal,
        across_px: ROW_PX,
        flags: &flags,
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: LINE_PX,
        look: &look,
    };
    let r = events::layout(&reads, &input).expect("a row");
    let unchecked: Vec<&Mark> = r.marks.iter().filter(|m| m.unread > 0).collect();
    assert!(!unchecked.is_empty(), "the whole run on a new reader is counted from its tree:\n{}", show(&r));
    for m in &unchecked {
        assert_eq!(m.checked(), if m.flags_known { Checked::Unchecked } else { Checked::FlagsUnread }, "{m:?}");
    }
    let labelled: Vec<&str> = r.labels.iter().filter(|l| l.kind == LabelKind::Count).map(|l| l.text.as_str()).collect();
    assert!(labelled.iter().any(|t| t.ends_with('?') || t.ends_with("unchecked")), "{labelled:?}");
}
