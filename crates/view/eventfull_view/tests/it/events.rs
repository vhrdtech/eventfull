//! The event lane's layout (E3, frame 2): merge rule, errors' pass, diamonds, group glyphs, label fitting and the
//! cost bound, over runs written to the real store.

use eventfull_time::push_fmt;
use std::sync::OnceLock;

use eventfull_samples::can::{CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, frame2_run, write_labels_of};
use eventfull_samples::{EventsRun, Item};
use eventfull_time::{AxisAnchor, Clock, ClockKey, FloatSecs, Tick};
use eventfull_view::events::{
    self, CategoryBits, Checked, CountScale, EDGE_PAD_PX, EventLane, EventLaneInput, FlagMasks, FlagTable, Glyph, GroupGlyph, GroupShape,
    LabelKind, Mark, SEGMENTS_PER_PX_MAX, Severity, count_texts, error_texts, group_digits, group_texts,
};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, Texts, TimeAxis, Viewport, Window};
use exact_units::Magnitude;

/// A label's width: 6.6 points a character, the label font's.
pub(crate) fn width(text: &str) -> f64 {
    text.chars().count() as f64 * 6.6
}

/// A label line's height, points.
pub(crate) const LINE_PX: f64 = 14.0;
/// Frame 2's lane, points thick.
pub(crate) const LANE_PX: f64 = 40.0;
/// Frame 2's panel, points long.
pub(crate) const PANEL_PX: f64 = 1320.0;

/// The CAN samples' flag bits by name.
pub(crate) fn can() -> FlagTable {
    FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
        .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))
        .expect("bits under 32")
}

pub(crate) fn frame2() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| frame2_run(2).expect("frame 2's run"))
}

/// The axis over `len` points of `c` from `start_s` for `span_s` seconds, anchored at tick 0.
pub(crate) fn axis(c: &Clock, start_s: f64, span_s: f64, len: f64) -> TimeAxis {
    let w = Window::new(AxisAnchor::new(c.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s)).expect("a window");
    TimeAxis::new(c, w, Viewport::new(len).expect("positive"), NO_SPANS, IdleMode::TrueTime).expect("an axis")
}

/// The lane of `run` over `axis`.
pub(crate) fn layout_lane(
    run: &EventsRun,
    axis: &TimeAxis,
    o: Orientation,
    across: f64,
    glyph: GroupGlyph,
    flags: &FlagTable,
) -> EventLane {
    let reads = run.reads().expect("reads");
    // CAN frames by their payload; items without one by their ordinal
    let look = |ordinal: u64, _flags: u32, out: &mut Texts| {
        if reads.with_payload(ordinal, <[u8]>::is_empty).expect("a payload read").unwrap_or(true) {
            out.list_fmt(format_args!("item {ordinal} of the lane"));
            out.list_fmt(format_args!("item {ordinal}"));
            out.list_fmt(format_args!("{ordinal}"));
            return;
        }
        write_labels_of(&reads, ordinal, |a| out.list_fmt(a)).expect("a payload read");
    };
    let input = EventLaneInput {
        axis,
        clock: run.clock(),
        map: None,
        orientation: o,
        across_px: across,
        flags,
        glyph,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: LINE_PX,
        look: &look,
        shown_at: None,
        explain: false,
        rows: None,
    };
    events::layout(&reads, &input).expect("a lane")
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

/// What a lane shows, for a failing assert.
fn show(r: &EventLane) -> String {
    let mut out = String::new();
    for m in &r.marks {
        let g = match &m.glyph {
            Glyph::Instant { .. } => "◆".to_owned(),
            Glyph::Span => "▬".to_owned(),
            Glyph::State { mixed } => format!("state mixed {mixed}"),
            Glyph::Group(g) => format!("{:?}", g.shape),
        };
        push_fmt!(out, "{:?} {g} {:.1}..{:.1} ×{}\n", m.severity, m.along0, m.along1, m.count);
    }
    for l in &r.labels {
        push_fmt!(out, "label {:?} {:.1}..{:.1} {:?}\n", l.kind, l.along0, l.along1, r.text(l));
    }
    out
}

fn texts(r: &EventLane, severity: Severity) -> Vec<&str> {
    r.labels.iter().filter(|l| l.severity == severity).map(|l| r.text(l)).collect()
}

/// The texts `f` lists.
fn listed(f: impl FnOnce(&mut Texts)) -> Vec<String> {
    let mut t = Texts::default();
    let start = t.list_start();
    f(&mut t);
    let l = t.list_since(start);
    t.list(l).map(str::to_owned).collect()
}

/// Counts read: "×23 430", "~23k".
#[test]
fn count_label_texts() {
    assert_eq!(group_digits(7), "7");
    assert_eq!(group_digits(23_430), "23\u{2009}430");
    assert_eq!(group_digits(1_234_567), "1\u{2009}234\u{2009}567");
    assert_eq!(listed(|t| count_texts(12, t)), ["×12", "12"]);
    assert_eq!(listed(|t| count_texts(23_430, t)), ["×23\u{2009}430", "23\u{2009}430", "~23k"]);
    assert_eq!(listed(|t| count_texts(2_340, t)), ["×2\u{2009}340", "2\u{2009}340", "~2.3k"]);
    assert_eq!(listed(|t| count_texts(5_000, t)), ["×5\u{2009}000", "5\u{2009}000", "5.0k"]);
    assert_eq!(listed(|t| count_texts(44_000, t)), ["×44\u{2009}000", "44\u{2009}000", "44k"]);
}

/// Errors by the names of their flag bits, with a count only where their items were read.
#[test]
fn error_label_texts() {
    assert_eq!(
        listed(|t| error_texts(3, true, ["CRC", "form"], t)),
        ["3 errors \u{b7} CRC, form", "3 errors", "3 err", "3"]
    );
    assert_eq!(listed(|t| error_texts(3, true, [] as [&str; 0], t)), ["3 errors", "3 err", "3"]);
    assert_eq!(
        listed(|t| error_texts(30, false, ["CRC", "form"], t)),
        ["CRC, form", "2 kinds", "!"],
        "kinds without a number"
    );
    assert_eq!(listed(|t| error_texts(30, false, ["CRC"], t)), ["CRC", "!"]);
    assert_eq!(listed(|t| error_texts(30, false, [] as [&str; 0], t)), ["errors", "err", "!"], "no bit named");
}

/// A group's count, marked only where it is drawn as unknown: flags unread that change what is drawn.
#[test]
fn group_label_texts() {
    assert_eq!(
        listed(|t| group_texts(23_430, false, t)),
        listed(|t| count_texts(23_430, t)),
        "a whole group's count"
    );
    assert_eq!(
        listed(|t| group_texts(4_096, true, t)),
        [
            "×4\u{2009}096 \u{b7} flags unread",
            "×4\u{2009}096 ?",
            "4\u{2009}096 ?",
            "~4.1k ?",
            "?"
        ],
        "a chunk whose flags were not read"
    );
}

/// Unread flags change what is drawn only where the track's flags mean a severity or a colour category.
#[test]
fn unread_flags_matter_where_flags_are_drawn() {
    assert!(can().draws_flags(), "the CAN samples' errors, warnings and categories");
    assert!(!FlagTable::default().draws_flags(), "a track whose flags mean nothing drawn");
    let named = FlagTable::named(&[(3, "seen")], FlagMasks::default()).expect("a bit");
    assert!(!named.draws_flags(), "a named bit of no severity");
}

/// Frame 2, zoom 1, 2 min visible: the two busy stretches as groups of the cell grid, warnings ORed in, the 35 heartbeats
/// as diamonds, every frame counted in them; the CRC error and the three form errors each marked on their pixel,
/// named by their flag bits, "CRC" and "form", without a count at 90 ms a point.
#[test]
fn frame2_zoom1_whole_run() {
    let run = frame2();
    let a = axis(run.clock(), 0.0, 120.0, PANEL_PX);
    let r = layout_lane(run, &a, Orientation::Horizontal, LANE_PX, GroupGlyph::Histogram, &can());
    let (normal, errors) = r.marks.split_at(r.errors_from);
    let groups: Vec<_> = normal.iter().filter(|m| matches!(m.glyph, Glyph::Group(_))).collect();
    // the two busy stretches, each cut into the aligned blocks of the cell grid ([events::CELL_PX] wide at most)
    let counts: Vec<u64> = groups.iter().map(|g| g.count).collect();
    assert_eq!(counts, [8192, 8192, 8192, 2048, 548, 1465, 4096, 16_384, 16_384, 18_135], "{}", show(&r));
    assert!(groups.iter().all(|g| g.severity == Severity::Warning), "{}", show(&r));
    assert_eq!(normal.iter().filter(|m| matches!(m.glyph, Glyph::Instant { .. })).count(), 35, "{}", show(&r));
    assert_eq!(r.marks.iter().map(|m| m.count).sum::<u64>(), run.len());
    assert_eq!(errors.len(), 2, "{}", show(&r));
    let all: Vec<&str> = r.labels.iter().map(|l| r.text(l)).collect();
    let want = [
        "×8\u{2009}192",
        "×8\u{2009}192",
        "×8\u{2009}192",
        "×16\u{2009}384",
        "×16\u{2009}384",
        "×18\u{2009}135",
        "CRC",
        "form",
    ];
    assert_eq!(all, want, "{}", show(&r));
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
        // the group the left edge cuts has its label at its own start, out of view
        (-0.05, 0.1, &["×5", "10", "8", "×5", "×10", "×12", "×10", "×9", "!"]),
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
        let r = layout_lane(run, &a, Orientation::Horizontal, LANE_PX, GroupGlyph::Histogram, &can());
        let all: Vec<&str> = r.labels.iter().map(|l| r.text(l)).collect();
        assert_eq!(all, want, "{span} s:\n{}", show(&r));
        assert_eq!(r.marks.len() - r.errors_from, 1, "{span} s: the error alone in its pass");
        assert_eq!(r.labels.last().map(|l| l.severity), Some(Severity::Error));
    }
}

/// Bit 0 an error named "fault", bit 1 a warning.
pub(crate) fn plain() -> FlagTable {
    FlagTable::named(&[(0, "fault"), (1, "warning")], FlagMasks { error: 1, warning: 2 }).expect("bits under 32")
}
/// A 1 kHz clock: a tick a millisecond, a point a tick on a 1 s axis of 1000 points.
pub(crate) const KHZ: u64 = 1000;

/// A run of `items` (start, end ticks, flags) on a clock ticking `per_second` times a second.
pub(crate) fn run_of(per_second: Magnitude, items: &[(i64, i64, u32)]) -> EventsRun {
    let c = eventfull_samples::clock(ClockKey(7), per_second, "c").expect("a clock");
    let items = items.iter().map(|&(a, b, f)| Item { start: Tick(a), end: Tick(b), flags: f, payload: vec![] });
    eventfull_samples::events_run(c, "t", items).expect("a run")
}

/// The lane of `items` on a 1 kHz clock over 1000 s and 1000 points: a point a second, a tick a millisecond.
fn khz_lane(items: &[(i64, i64, u32)], glyph: GroupGlyph) -> EventLane {
    let run = run_of(Magnitude::ratio(KHZ, 1), items);
    let a = axis(run.clock(), 0.0, 1000.0, 1000.0);
    layout_lane(&run, &a, Orientation::Horizontal, LANE_PX, glyph, &plain())
}

/// Points as ticks of [khz_lane].
pub(crate) fn px(p: f64) -> i64 {
    (p * 1e3).round() as i64
}

/// Neighbours merge under a 3 px gap when one is under 4 px wide; two wide spans never do.
#[test]
fn the_merge_rule() {
    let r = khz_lane(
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
            Glyph::State { .. } => ("state", m.count),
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
    let r = khz_lane(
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
    assert_eq!(texts(&r, Severity::Error), ["item 1 of the lane", "2 errors \u{b7} fault"], "{}", show(&r));
}

/// A lone instant keeps its diamond at any zoom (TL-44), its label beside it.
#[test]
fn a_lone_instant_never_disappears() {
    let run = run_of(Magnitude::pow10(9), &[(500_000_000_000, 500_000_000_000, 0)]);
    for span_s in [1e-6, 1.0, 1e3, 3e7] {
        let a = axis(run.clock(), 500.0 - span_s / 2.0, span_s, 800.0);
        let r = layout_lane(&run, &a, Orientation::Horizontal, LANE_PX, GroupGlyph::Histogram, &plain());
        assert_eq!(r.marks.len(), 1, "{span_s} s");
        let m = r.marks.first().expect("a mark");
        assert_eq!(m.glyph, Glyph::Instant { half_px: events::INSTANT_HALF_PX });
        assert!((m.along0 + m.along1 - 800.0).abs() < 1e-3, "{span_s} s: centred, {m:?}");
        assert_eq!(texts(&r, Severity::Normal), ["item 0 of the lane"]);
    }
}

/// An error among 100 000 items within one pixel is marked on that pixel from the store group's flags, its count
/// unknown, over the normal group that counts all 100 000; one read of a segment, none again.
#[test]
fn an_error_in_a_dense_pixel_is_marked_on_it() {
    let items: Vec<(i64, i64, u32)> = (0..100_000).map(|i| (px(500.0) + i / 200, px(500.0) + i / 200, u32::from(i == 61_234))).collect();
    let r = khz_lane(&items, GroupGlyph::Histogram);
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

/// Zoomed in on a sparse track, an item every two seconds, the lane reads about the items it shows: a cell is cut
/// below a leaf block where its halves stand apart, so a window of 15 s reads a few segments, not the 2048 items of
/// the leaf block it lies in.
#[test]
fn a_sparse_track_zoomed_in_reads_about_what_it_shows() {
    let items: Vec<(i64, i64, u32)> = (0..8192).map(|i| (i * 2000, i * 2000, 0)).collect();
    let run = run_of(Magnitude::ratio(KHZ, 1), &items);
    let a = axis(run.clock(), 7000.5, 15.0, PANEL_PX);
    let r = layout_lane(&run, &a, Orientation::Horizontal, LANE_PX, GroupGlyph::Histogram, &plain());
    let shown: Vec<u64> = r.marks.iter().flat_map(|m| m.ordinals.clone()).collect();
    assert_eq!(shown, (3501..3508).collect::<Vec<_>>(), "each item in view alone: {}", show(&r));
    assert!(r.segments_read <= 16, "{} segments read: {}", r.segments_read, show(&r));
}

/// The group glyph setting: a histogram (default) with bars of 2 to 4 px, a block or a hatched block; a group under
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
        let r = khz_lane(&items, glyph);
        let groups: Vec<_> = r
            .marks
            .iter()
            .filter_map(|m| if let Glyph::Group(g) = &m.glyph { Some((m, g)) } else { None })
            .collect();
        assert_eq!(groups.len(), 2, "{}", show(&r));
        let (wide, g) = groups.first().copied().expect("the wide group");
        assert_eq!((wide.count, g.shape), (200, shape));
        if shape == GroupShape::Histogram {
            assert_eq!(g.bin_px, 2.048, "2048 ticks of 1000 a point");
            let inside = bars_in(&r, wide, (wide.along0, wide.along1));
            assert_eq!(inside.len(), 11, "20 px wide, its ends within a bar");
            assert!(inside.iter().all(|b| (3000..=10_000).contains(b)), "{inside:?}");
        } else {
            assert_eq!(r.bins(g), [] as [f64; 0]);
        }
        let (narrow, g) = groups.get(1).copied().expect("the narrow group");
        assert_eq!((narrow.count, g.shape), (5, GroupShape::Solid));
        assert_eq!(texts(&r, Severity::Normal), ["×200", "×5"], "{}", show(&r));
    }
}

/// 10 000 items each 0.66 points long over 260 points keep their histogram: its read groups items by the bar's
/// 2 points, where a quarter-point read would leave every item alone and run out of the lane's budget.
#[test]
fn a_dense_group_of_short_spans_keeps_its_histogram() {
    let items: Vec<(i64, i64, u32)> = (0..10_000).map(|i| (px(500.0) + i * i / 3846, px(500.0) + i * i / 3846 + 660, 0)).collect();
    let r = khz_lane(&items, GroupGlyph::Histogram);
    let g = r
        .marks
        .iter()
        .find_map(|m| if let Glyph::Group(g) = &m.glyph { Some(g) } else { None })
        .expect("a group");
    assert_eq!(g.shape, GroupShape::Histogram, "{}", show(&r));
    let (lo, hi) = r.bins(g).iter().fold((f64::MAX, 0.0f64), |(lo, hi), b| (lo.min(*b), hi.max(*b)));
    assert!(hi > lo, "denser at its start: {:?}", r.bins(g));
}

/// A lane reads at most SEGMENTS_PER_PX_MAX segments per point however dense its track: 200 000 overlapping spans,
/// each too long to group, stop the lane with a mark where; 1 M instants read whole within the bound.
#[test]
fn the_cost_follows_the_pixels() {
    let spans: Vec<(i64, i64, u32)> = (0..200_000).map(|i| (i * 5, i * 5 + px(20.0), 0)).collect();
    let r = khz_lane(&spans, GroupGlyph::Histogram);
    let bound = 8000 + 2 * events::EDGE_SEGMENTS_MAX;
    assert!(r.segments_read <= bound, "{}", r.segments_read);
    assert!(r.truncated_at.is_some_and(|a| a < 1000.0), "{:?}", r.truncated_at);
    let dense: Vec<(i64, i64, u32)> = (0..1_000_000).map(|i| (i, i, u32::from(i % 50_000 == 7) * 2)).collect();
    let r = khz_lane(&dense, GroupGlyph::Histogram);
    assert!(r.segments_read <= bound, "{}", r.segments_read);
    assert_eq!(r.truncated_at, None);
    assert_eq!(r.marks.iter().map(|m| m.count).sum::<u64>(), 1_000_000);
}

/// Every item of `reads` starting in ticks `window` (both ends in) is in a glyph of `r` and none is counted twice: the normal
/// glyphs' ordinals never overlap, and the counts add up to at most the items the glyphs hold.
fn counted_once(r: &EventLane, reads: &eventfull_store::JoinedReads<'_>, window: std::ops::Range<i64>, at: &str) {
    let normal = r.marks.get(..r.errors_from).unwrap_or_default();
    for w in normal.windows(2) {
        if let [p, q] = w {
            assert!(p.ordinals.end <= q.ordinals.start, "{at}: glyphs overlap: {p:?} {q:?}");
        }
    }
    // the items in some glyph, each counted once: by its normal glyph, or by its error's own mark where the error
    // was read alone
    let mut spans: Vec<std::ops::Range<u64>> = r.marks.iter().map(|m| m.ordinals.clone()).collect();
    spans.sort_by_key(|o| o.start);
    let mut union = 0;
    let mut reach = 0;
    for o in spans {
        let from = o.start.max(reach);
        union += o.end.saturating_sub(from);
        reach = reach.max(o.end);
    }
    // an error alone in the part of a group past the edge is not drawn, its mark outside the lane
    let counted: u64 = r.marks.iter().map(|m| m.count).sum();
    assert!(counted <= union, "{at}: no item counted twice: {counted} of {union}");
    let (o_lo, o_hi) = (
        reads.lower_bound(window.start).expect("a bound"),
        reads.lower_bound(window.end.saturating_add(1)).expect("a bound"),
    );
    for o in o_lo..o_hi {
        let held = |m: &&Mark| m.ordinals.contains(&o);
        assert!(r.marks.iter().any(|m| held(&m)), "{at}: item {o} in no glyph");
    }
}

/// Over random windows on four clocks, both orientations and several lane sizes: every item counted once, errors
/// only in their pass, labels clear of the edges and of each other, fitted across, the read within its bound.
#[test]
fn lanes_hold_their_rules_over_random_windows() {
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
            let r = layout_lane(&run, &a, o, across, glyph, &plain());
            let at = format!("{per_s} Hz, {start} s + {span} s over {len:.0} x {across:.0} {o:?}");
            let bound = (len * SEGMENTS_PER_PX_MAX).ceil() as usize + 2 * events::EDGE_SEGMENTS_MAX;
            assert!(r.segments_read <= bound, "{at}");
            if r.truncated_at.is_none() {
                let anchor = a.anchor();
                let lo = anchor.tick_at(run.clock(), a.start(), eventfull_time::Rounding::Ceil).expect("a tick");
                let hi = anchor.tick_at(run.clock(), a.end(), eventfull_time::Rounding::Floor).expect("a tick");
                counted_once(&r, &reads, lo.0..hi.0, &at);
            }
            marks_and_labels_hold(&r, len, across, &at);
        }
    }
}

/// Asserts the rules of lane `r`'s marks and labels: errors in their own pass, labels held to the lane and clear of
/// each other.
fn marks_and_labels_hold(r: &EventLane, len: f64, across: f64, at: &str) {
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
        // along, a label is anchored to its glyph and cut by the lane's ends as the glyph is
        assert!(l.along0 >= 0.0 && l.along1 <= len && l.along0 < l.along1, "{at}: held to the lane: {l:?}");
        assert!(l.reach.0 <= l.along0 && l.reach.1 >= l.along1, "{at}: {l:?}");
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

/// What a mark shows, by its first tick: glyph, count and bars in thousandths.
type Shown = (i64, String, u64, Vec<u64>);

fn shown(r: &EventLane, len: f64, edge: f64) -> Vec<Shown> {
    r.marks
        .iter()
        .filter(|m| m.along0 > edge && m.along1 < len - edge)
        .map(|m| {
            let (glyph, bins) = match &m.glyph {
                Glyph::Group(g) => (format!("{:?}", g.shape), r.bins(g).iter().map(|b| (b * 1000.0).round() as u64).collect()),
                g => (format!("{g:?}"), Vec::new()),
            };
            (m.start.0, glyph, m.count, bins)
        })
        .collect()
}

/// A pan at a fixed scale changes nothing a mark away from the edges shows: its glyph, count and bars are those of
/// its own items, whatever else enters or leaves the lane.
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
            let cur = shown(
                &layout_lane(run, &a, Orientation::Horizontal, LANE_PX, GroupGlyph::Histogram, &flags),
                PANEL_PX,
                edge,
            );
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
        let look = |ordinal: u64, _: u32, out: &mut Texts| {
            calls.set(calls.get() + 1);
            write_labels_of(&reads, ordinal, |a| out.list_fmt(a)).expect("a payload read");
        };
        let a = axis(run.clock(), start_s, span_s, PANEL_PX);
        let input = EventLaneInput {
            axis: &a,
            clock: run.clock(),
            map: None,
            orientation: Orientation::Horizontal,
            across_px: LANE_PX,
            flags: &flags,
            glyph: GroupGlyph::Histogram,
            scale: CountScale::default(),
            labels,
            width: &width,
            line_px: LINE_PX,
            look: &look,
            shown_at: None,
            explain: false,
            rows: None,
        };
        let r = events::layout(&reads, &input).expect("a lane");
        let items = r.labels.iter().filter(|l| l.kind == LabelKind::Item).count();
        (calls.get(), items)
    };
    assert_eq!(asks(0.0, 120.0, true), (0, 0), "zoom 1: diamonds only");
    let te = crc_s();
    assert_eq!(asks(te - 0.0006, 0.0014, false).0, 0, "labels off");
    let (calls, items) = asks(te - 0.0006, 0.0014, true);
    assert!(calls >= items && calls <= items + 2, "zoom 5: {calls} asks for {items} item labels");
}

/// Past the read bound the lane keeps its errors: a coarse read of the rest marks each error there, its kinds named.
#[test]
fn an_error_past_the_read_bound_is_marked() {
    let errors_at = [120_000, 160_000, 199_000];
    let spans: Vec<(i64, i64, u32)> = (0..200_000).map(|i| (i * 5, i * 5 + px(20.0), u32::from(errors_at.contains(&i)))).collect();
    let r = khz_lane(&spans, GroupGlyph::Histogram);
    let cut = r.truncated_at.expect("the bound stops the lane");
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
    assert!(
        r.labels.iter().any(|l| l.severity == Severity::Error && r.text(l).contains("fault")),
        "{}",
        show(&r)
    );
}

/// Every glyph is held to the lane in the layout itself, a group's least width and an instant's diamond included,
/// while its reach is the whole glyph; over random pans and zooms of a busy bus of [BUSY_ITEMS] frames, from items
/// alone to a few hundred items a point, each item starting in view is counted once in a whole group.
#[test]
fn every_glyph_is_held_to_the_lane() {
    let run = busy();
    let reads = run.reads().expect("reads");
    let (t0, t1) = extent(run);
    let flags = can();
    let mut rng = eventfull_datagen::Rng::new(8);
    for k in 0..60 {
        let span = (t1 - t0) * 10f64.powf(-5.0 * rng.unit());
        let start = t0 + rng.unit() * (t1 - t0 - span);
        let len = 150.0 + 1000.0 * rng.unit();
        let o = if k % 2 == 0 {
            Orientation::Horizontal
        } else {
            Orientation::Vertical
        };
        let a = axis(run.clock(), start, span, len);
        let r = layout_lane(run, &a, o, LANE_PX, GroupGlyph::Histogram, &flags);
        let at = format!("{start} s + {span} s over {len:.0} {o:?}");
        for m in &r.marks {
            assert!(m.along0 >= 0.0 && m.along1 <= len, "{at}: held to the lane: {m:?}");
            assert!(m.reach.0 <= m.along0 && m.reach.1 >= m.along1, "{at}: the reach holds the glyph: {m:?}");
            assert!(m.reach.1 >= 0.0 && m.reach.0 <= len, "{at}: in the lane: {m:?}");
        }
        let anchor = a.anchor();
        let lo = anchor.tick_at(run.clock(), a.start(), eventfull_time::Rounding::Ceil).expect("a tick");
        let hi = anchor.tick_at(run.clock(), a.end(), eventfull_time::Rounding::Floor).expect("a tick");
        if r.truncated_at.is_none() {
            counted_once(&r, &reads, lo.0..hi.0, &at);
        }
    }
}

/// Frames of the busy bus [busy] writes.
const BUSY_ITEMS: usize = 1_000_000;

/// A busy CAN bus of [BUSY_ITEMS] frames, as the event-lane bench writes it but without errors, whose labels would win
/// the room of the counts.
pub(crate) fn busy() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| eventfull_samples::can::busy_run(10, (0.002, 12.0, 0.0), BUSY_ITEMS).expect("the busy run"))
}

/// A busy bus with an error in 500 frames, in bursts of 200 every 10 ms.
pub(crate) fn busy_errors() -> &'static EventsRun {
    static RUN: OnceLock<EventsRun> = OnceLock::new();
    RUN.get_or_init(|| eventfull_samples::can::busy_run(3, (0.01, 200.0, 0.002), 400_000).expect("the busy run"))
}

/// The first and last seconds of `run`'s items.
pub(crate) fn extent(run: &EventsRun) -> (f64, f64) {
    let (a, b) = run.reads().expect("reads").extent().expect("items");
    (a as f64 / 1e9, b as f64 / 1e9)
}

/// What a mark shows apart from where it sits and what reads have checked: shape, count, flags, height, over-full
/// mark, width and where its bars start against it, in hundredths of a point and millionths of the band.
type Shows = (String, u64, u32, i64, bool, i64, i64);

fn shows(m: &Mark) -> Shows {
    let px = |x: f64| (x * 100.0).round() as i64;
    let (shape, level, over, from) = match &m.glyph {
        Glyph::Group(g) => (
            format!("{:?} {:?} exact {}", m.severity, g.shape, g.exact),
            (g.level * 1e6).round() as i64,
            g.over,
            px(g.bins_from - m.reach.0),
        ),
        g => (format!("{:?} {g:?}", m.severity), 0, false, 0),
    };
    (shape, m.count, m.flags, level, over, px(m.reach.1 - m.reach.0), from)
}

/// The heights of the bars of `m` that meet `window` of points along lane `r`, in ten-thousandths of the band.
fn bars_in(r: &EventLane, m: &Mark, window: (f64, f64)) -> Vec<i64> {
    let Glyph::Group(g) = &m.glyph else { return Vec::new() };
    let from = |i: usize| g.bins_from + i as f64 * g.bin_px;
    let meets = |i: usize| from(i + 1) > window.0 + 1e-6 && from(i) < window.1 - 1e-6;
    let bars = r.bins(g).iter().enumerate();
    bars.filter(|(i, _)| meets(*i)).map(|(_, b)| (b * 1e4).round() as i64).collect()
}

/// What one pan by `d` points changed from lane `p` to lane `c` over a lane `len` long, one line a change: a mark of the
/// same ordinals and pass that shows otherwise or moved by other than `d`, a mark regrouping ordinals of the other
/// lane, a mark wholly inside both windows that only one lane has, and a label wholly inside both windows whose text,
/// place or kind changed or that only one lane has. A read the pan made may check chunks: the label of a mark whose
/// checked state changed may say so.
fn pan_changes(p: &EventLane, c: &EventLane, d: f64, len: f64) -> Vec<String> {
    let mut out = Vec::new();
    let inside = |r: (f64, f64)| r.0 >= 0.0 && r.1 <= len;
    let pass = |r: &EventLane, i: usize| i >= r.errors_from;
    let mut checked = Vec::new();
    for (i, m) in c.marks.iter().enumerate() {
        let same = p.marks.iter().enumerate().find(|(j, q)| q.ordinals == m.ordinals && pass(p, *j) == pass(c, i));
        if let Some((_, q)) = same {
            if m.checked() != q.checked() {
                checked.push(m.ordinals.clone());
            }
            if shows(m) != shows(q) {
                out.push(format!("{:?} shows {:?}, was {:?}", m.ordinals, shows(m), shows(q)));
            }
            // the bars both windows show: past an edge, a bar's neighbours were not read
            let bars = (bars_in(c, m, (0.0, len - d)), bars_in(p, q, (d, len)));
            if bars.0 != bars.1 {
                out.push(format!("{:?} has bars {:?}, was {:?}", m.ordinals, bars.0, bars.1));
            }
            if ((m.reach.0 + d) - q.reach.0).abs() > 1e-6 {
                out.push(format!("{:?} at {:?}, was {:?}", m.ordinals, m.reach, q.reach));
            }
        } else {
            let overlaps = p
                .marks
                .iter()
                .enumerate()
                .any(|(j, q)| pass(p, j) == pass(c, i) && q.ordinals.start < m.ordinals.end && m.ordinals.start < q.ordinals.end);
            if overlaps {
                out.push(format!("{:?} ×{} regroups", m.ordinals, m.count));
            } else if inside(m.reach) && inside((m.reach.0 + d, m.reach.1 + d)) {
                out.push(format!("{:?} appears at {:?}", m.ordinals, m.reach));
            }
        }
    }
    let key = |l: &events::Label| (l.ordinals.clone(), l.severity, l.kind);
    for l in &c.labels {
        if !(inside(l.reach) && inside((l.reach.0 + d, l.reach.1 + d))) || checked.contains(&l.ordinals) {
            continue;
        }
        match p.labels.iter().find(|q| key(q) == key(l)) {
            Some(q)
                if p.text(q) == c.text(l)
                    && q.inside == l.inside
                    && q.backed == l.backed
                    && q.across0 == l.across0
                    && ((l.reach.0 + d) - q.reach.0).abs() < 1e-6 => {}
            Some(q) => out.push(format!(
                "label {:?} {:?} at {:?}, was {:?} at {:?}",
                l.ordinals,
                c.text(l),
                l.reach,
                p.text(q),
                q.reach
            )),
            None => out.push(format!("label {:?} {:?} appears at {:?}", l.ordinals, c.text(l), l.reach)),
        }
    }
    for q in &p.labels {
        let kept = inside(q.reach) && inside((q.reach.0 - d, q.reach.1 - d)) && !checked.contains(&q.ordinals);
        if kept && !c.labels.iter().any(|l| key(l) == key(q)) {
            out.push(format!("label {:?} {:?} goes from {:?}", q.ordinals, p.text(q), q.reach));
        }
    }
    out
}

/// The owner's rule: panning never changes what is shown of the same items. At scales from three times a run's
/// length to a few items, one-point pans over three screens of frame 2 and two busy buses, in both orientations:
/// every mark in both lanes shows the same (shape, count, flags, height, bars) and moves by the pan alone, no mark
/// regroups, and a mark or label wholly inside both windows is in both lanes, the same; a group the edge cuts counts
/// the whole group, the cells at the edges read whole. The busy bus of a million frames is panned horizontally only.
#[test]
fn a_pan_never_changes_a_glyph_or_its_label() {
    let flags = can();
    let len = 400.0;
    let mut rng = eventfull_datagen::Rng::new(19);
    let (mut marks, mut labels) = (0, 0);
    let both = [Orientation::Horizontal, Orientation::Vertical];
    for (name, run, orientations) in [
        ("frame 2", frame2(), &both[..]),
        ("busy", busy(), &both[..1]),
        ("busy with errors", busy_errors(), &both[..]),
    ] {
        let (t0, t1) = extent(run);
        // three times the run, the run, a tenth and a hundredth about 37 % in, then random scales and places
        let fixed = [3.0, 1.0, 0.1, 0.01].map(|f| ((t1 - t0) * f, 0.37));
        let random: Vec<(f64, f64)> = (0..3).map(|_| ((t1 - t0) * 3.0 * 10f64.powf(-6.0 * rng.unit()), rng.unit())).collect();
        for (span, at) in fixed.into_iter().chain(random) {
            for &o in orientations {
                let across = if o == Orientation::Horizontal { LANE_PX } else { 110.0 };
                let base = t0 + at * (t1 - t0) - span / 2.0;
                let mut prev: Option<EventLane> = None;
                for k in 0..(3 * len as usize) {
                    let a = axis(run.clock(), base + k as f64 * span / len, span, len);
                    let cur = layout_lane(run, &a, o, across, GroupGlyph::Histogram, &flags);
                    if let Some(p) = &prev {
                        let changes = pan_changes(p, &cur, 1.0, len);
                        assert!(changes.is_empty(), "{name}, span {span} s, {o:?}, step {k}: {changes:#?}");
                        marks += cur.marks.len();
                        labels += cur.labels.len();
                    }
                    prev = Some(cur);
                }
            }
        }
    }
    assert!(marks > 10_000 && labels > 1000, "compared {marks} marks and {labels} labels");
}

/// A group's height rises at every decade of its count, from one item at [events::LEVEL_MIN] to the scale's full
/// count at 1 (S31): on the default scale 1, 10, ..., 10^6 each draw higher, a tenth of the band apart at least.
#[test]
#[expect(clippy::maybe_infinite_iter, reason = "take_while stops at the scale's full count")]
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

/// A glyph counted from chunks no read has checked is drawn as any count (CORE-151): on a run its store wrote
/// and no read has checked, in both orientations on a store of its own, the overview's groups are counted over unread
/// chunks; each says so through [Mark::checked] for its card, and none is drawn as unknown or labelled other than by
/// its bare count. The mapping of a chunk known from its directory alone, whose flags are unread, is pinned on a mark
/// made by hand.
#[test]
fn a_count_from_unchecked_chunks_is_drawn_as_any() {
    let c = eventfull_samples::clock(ClockKey(7), Magnitude::ratio(KHZ, 1), "c").expect("a clock");
    let item = |i: i64| Item {
        start: Tick(i),
        end: Tick(i),
        flags: u32::from(i % 997 == 0),
        payload: vec![],
    };
    let flags = can();
    let look = |_: u64, _: u32, _: &mut Texts| {};
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let run = eventfull_samples::StoredEvents::new(c.clone(), "t", (0..200_000).map(item)).expect("a run");
        let reads = run.reads().expect("reads");
        // 500 items a point: blocks from the sums the store kept, no chunk read
        let a = axis(&c, 0.0, 400.0, PANEL_PX);
        let input = EventLaneInput {
            axis: &a,
            clock: &c,
            map: None,
            orientation: o,
            across_px: LANE_PX,
            flags: &flags,
            glyph: GroupGlyph::Histogram,
            scale: CountScale::default(),
            labels: true,
            width: &width,
            line_px: LINE_PX,
            look: &look,
            shown_at: None,
            explain: false,
            rows: None,
        };
        let r = events::layout(&reads, &input).expect("a lane");
        let unread = r.marks.iter().filter(|m| m.unread > 0).count();
        assert!(unread > 0, "{o:?}: marks over unread chunks: {}", show(&r));
        let mut labelled = 0;
        for m in r
            .marks
            .iter()
            .filter(|m| m.unread > 0 && matches!(m.glyph, Glyph::Group(_)) && m.severity != Severity::Error)
        {
            assert_eq!(m.checked(), Checked::Unchecked, "{o:?}: {m:?}");
            assert!(!m.unknown, "{o:?}: drawn as any group: {m:?}");
            let bare = listed(|t| count_texts(m.count, t));
            let named = r.labels.iter().filter(|l| l.ordinals == m.ordinals);
            assert!(named.clone().all(|l| bare.iter().any(|b| b == r.text(l))), "{o:?}: {m:?}");
            labelled += named.count();
        }
        assert!(labelled > 0, "{o:?}: labels on marks over unread chunks: {}", show(&r));
    }
    let mark = |unread: u32, flags_known: bool| Mark {
        along0: 0.0,
        along1: 10.0,
        reach: (0.0, 10.0),
        start: Tick(0),
        end: Tick(10),
        ordinals: 0..4096,
        count: 4096,
        flags: 0,
        flags_known,
        unread,
        unknown: !flags_known,
        severity: Severity::Normal,
        category: None,
        glyph: Glyph::Span,
        band: (5.0, 55.0),
        row: 0,
    };
    assert_eq!(mark(0, true).checked(), Checked::Read);
    assert_eq!(mark(3, true).checked(), Checked::Unchecked);
    assert_eq!(mark(3, false).checked(), Checked::FlagsUnread);
}

/// A group whose count is past its scale's full count draws at full height marked as over it, so 10^7 never reads as
/// 10^6 (S31); one at or under the full count is not.
#[test]
fn a_count_past_the_scale_is_marked() {
    let dense: Vec<(i64, i64, u32)> = (0..200_000).map(|i| (i, i, 0)).collect();
    let run = run_of(Magnitude::ratio(KHZ, 1), &dense);
    let reads = run.reads().expect("reads");
    let a = axis(run.clock(), 0.0, 1000.0, 1000.0);
    let flags = plain();
    let look = |_: u64, _: u32, _: &mut Texts| {};
    for (scale, over) in [(CountScale::To10k, true), (CountScale::To1M, false)] {
        let input = EventLaneInput {
            axis: &a,
            clock: run.clock(),
            map: None,
            orientation: Orientation::Horizontal,
            across_px: LANE_PX,
            flags: &flags,
            glyph: GroupGlyph::Histogram,
            scale,
            labels: false,
            width: &width,
            line_px: LINE_PX,
            look: &look,
            shown_at: None,
            explain: false,
            rows: None,
        };
        let r = events::layout(&reads, &input).expect("a lane");
        let groups: Vec<(u64, f64, bool)> = r
            .marks
            .iter()
            .filter_map(|m| {
                if let Glyph::Group(g) = &m.glyph {
                    Some((m.count, g.level, g.over))
                } else {
                    None
                }
            })
            .collect();
        assert!(groups.iter().any(|g| g.0 > 10_000), "{groups:?}");
        for (count, level, marked) in groups {
            assert_eq!(marked, over && count > scale.full_count(), "{scale:?}: {count}");
            assert!(!marked || level == 1.0, "{scale:?}: full height when over: {count} {level}");
        }
    }
}

/// A lane over a run still written never shows a stale picture: laid out again after more items come, it holds every
/// item now in the window, the burst that grew counted with its new items, in both orientations, each on a run of
/// its own; what was whole before and lies in cells the new items do not reach is unchanged.
#[test]
fn a_growing_run_is_shown_as_it_is_now() {
    let c = eventfull_samples::clock(ClockKey(7), Magnitude::ratio(KHZ, 1), "c").expect("a clock");
    // bursts of 40 items 1 ms apart every 100 ms; the last burst cut short
    let item = |t: i64| Item { start: Tick(t), end: Tick(t), flags: 0, payload: vec![] };
    let burst = |b: i64| (0..40).map(move |k| b * 100 + k);
    let flags = plain();
    let look = |_: u64, _: u32, _: &mut Texts| {};
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let mut live = eventfull_samples::LiveEvents::new(c.clone(), "t").expect("a live run");
        for t in (0..30).flat_map(burst).take(30 * 40 - 25) {
            live.push(&item(t)).expect("a push");
        }
        let a = axis(&c, 0.0, 4.0, 800.0);
        let input = EventLaneInput {
            axis: &a,
            clock: &c,
            map: None,
            orientation: o,
            across_px: LANE_PX,
            flags: &flags,
            glyph: GroupGlyph::Histogram,
            scale: CountScale::default(),
            labels: true,
            width: &width,
            line_px: LINE_PX,
            look: &look,
            shown_at: None,
            explain: false,
            rows: None,
        };
        let before = events::layout(&live.reads().expect("reads"), &input).expect("a lane");
        for t in (0..30).flat_map(burst).skip(30 * 40 - 25).chain((30..35).flat_map(burst)) {
            live.push(&item(t)).expect("a push");
        }
        let reads = live.reads().expect("reads");
        let after = events::layout(&reads, &input).expect("a lane");
        let total: u64 = after.marks.iter().map(|m| m.count).sum();
        assert_eq!(total, 35 * 40, "{o:?}: every item now in the window: {}", show(&after));
        let last = |r: &EventLane| r.marks.iter().find(|m| m.ordinals.contains(&(29 * 40))).map(|m| m.count);
        assert_eq!(last(&after), Some(40), "{o:?}: the cut burst whole now");
        assert_eq!(last(&before), Some(15), "{o:?}: the burst as it was");
        let grown = 29 * 40;
        let kept = |r: &EventLane| -> Vec<(std::ops::Range<u64>, u64)> {
            r.marks
                .iter()
                .filter(|m| m.ordinals.end <= grown.min(16 * 40))
                .map(|m| (m.ordinals.clone(), m.count))
                .collect()
        };
        assert_eq!(kept(&after), kept(&before), "{o:?}: the run's start as it was");
    }
}
