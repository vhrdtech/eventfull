//! The debug overlay (TL-68) over frame 2's CAN run in the real store: built from the lane and the store's explain, it
//! changes no read count of the lane, says the levels that answered and the chunks of the window, and is empty off.

use eventfull_samples::EventsRun;
use eventfull_store::{Answered, JoinedReads, ReadCounters};
use eventfull_time::{Rounding, TickSpan};
use eventfull_view::events::{self, CountScale, EventLane, EventLaneInput, FlagTable, GroupGlyph};
use eventfull_view::overlay::{self, BandKind, LaneCost, LaneFacts, LaneOverlay, LineKind, OverlayInput, OverlaySettings};
use eventfull_view::{Orientation, TimeAxis};

use crate::events::{axis, can, frame2};

const LEN_PX: f64 = 1320.0;

fn layout_lane(reads: &JoinedReads<'_>, run: &EventsRun, a: &TimeAxis, flags: &FlagTable, explain: bool) -> EventLane {
    let none = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
    let input = EventLaneInput {
        axis: a,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 40.0,
        flags,
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: false,
        width: &|t: &str| t.len() as f64 * 6.6,
        line_px: 14.0,
        look: &none,
        shown_at: None,
        explain,
        rows: None,
    };
    events::layout(reads, &input).expect("a lane")
}

/// The ticks of `a`.
fn ticks(run: &EventsRun, a: &TimeAxis) -> TickSpan {
    let lo = a.anchor().tick_at(run.clock(), a.start(), Rounding::Floor).expect("a tick");
    let hi = a.anchor().tick_at(run.clock(), a.end(), Rounding::Ceil).expect("a tick");
    TickSpan::new(lo, hi).expect("ordered")
}

/// One frame: the lane, and with the overlay on its explain and overlay; what the reads counted over it.
fn frame(reads: &JoinedReads<'_>, run: &EventsRun, a: &TimeAxis, settings: OverlaySettings) -> (EventLane, LaneOverlay, ReadCounters) {
    let before = reads.own().counters();
    let r = layout_lane(reads, run, a, &can(), settings.on);
    let cost = LaneCost {
        layout_time: None,
        reads: Some(reads.own().counters().since(&before)),
        stamp: None,
    };
    let o = if settings.on {
        let explain = reads.own().explain(ticks(run, a), LEN_PX as usize);
        overlay::layout(&OverlayInput {
            axis: a,
            clock: run.clock(),
            settings,
            explain: &explain,
            lane: LaneFacts::Events(&r),
            cost,
            sample_tick: None,
        })
    } else {
        LaneOverlay::default()
    };
    (r, o, reads.own().counters().since(&before))
}

/// Cold and warm, at three zooms, a frame with the overlay on reads exactly what the same frame off reads, and
/// draws the same lane; off, the lane lays out no cells or levels for it.
#[test]
fn the_overlay_changes_no_read_count_of_the_lane() {
    let run = frame2();
    let on = OverlaySettings { on: true, ..OverlaySettings::default() };
    for (start, span) in [(0.0, 120.0), (30.0, 2.0), (31.0, 0.01)] {
        let a = axis(run.clock(), start, span, LEN_PX);
        // two readers: reads of one share the chunks its cache keeps
        let (off_reader, with_reader) = (run.reopen().expect("a reader"), run.reopen().expect("a reader"));
        let off_reads = JoinedReads::new(run.run(), off_reader.event_reads(run.track()).expect("reads"), None);
        let with_reads = JoinedReads::new(run.run(), with_reader.event_reads(run.track()).expect("reads"), None);
        let (r0, _, cold_off) = frame(&off_reads, run, &a, OverlaySettings::default());
        let (r1, o1, cold_on) = frame(&with_reads, run, &a, on);
        // off, the lane builds nothing for the overlay; on, its cells and levels, and nothing else differs
        assert!(r0.cells.is_empty() && r0.answered.is_empty(), "{start}: off builds no cells");
        assert!(!r1.cells.is_empty() && !r1.answered.is_empty(), "{start}: on builds cells");
        let mut bare = r1.clone();
        bare.cells.clear();
        bare.answered.clear();
        bare.read.clear();
        assert_eq!(r0, bare, "the overlay changes nothing drawn");
        assert_eq!(cold_off.pieces, cold_on.pieces, "{start}: {cold_off:?} {cold_on:?}");
        assert_eq!((cold_off.parses, cold_off.bytes_read), (cold_on.parses, cold_on.bytes_read), "{start}");
        assert_ne!(o1.texts, [] as [std::string::String; 0]);
        let (_, _, warm_off) = frame(&off_reads, run, &a, OverlaySettings::default());
        let (_, _, warm_on) = frame(&with_reads, run, &a, on);
        assert_eq!(warm_off, warm_on, "{start}: warm");
    }
}

/// The whole run: cells and their levels from the item tree, chunk lines or their count, the store's chunk count;
/// zoomed in, finer levels; off, nothing.
#[test]
fn the_overlay_says_what_answered_the_lane() {
    let run = frame2();
    let reads = run.reads().expect("reads");
    let on = OverlaySettings { on: true, ..OverlaySettings::default() };
    let a = axis(run.clock(), 0.0, 120.0, LEN_PX);
    let (r, o, _) = frame(&reads, run, &a, on);
    assert!(!r.cells.is_empty() && r.answered.iter().map(|(_, n)| n).sum::<usize>() == r.segments_read - r.errors_past);
    let levels: Vec<Answered> = o
        .bands
        .iter()
        .filter_map(|b| if let BandKind::Level(l) = b.kind { Some(l) } else { None })
        .collect();
    assert!(!levels.is_empty(), "{o:?}");
    let explain = reads.own().explain(ticks(run, &a), LEN_PX as usize);
    let chunks = o.texts.iter().find(|t| t.starts_with("chunks ")).expect("a line of chunks");
    assert!(chunks.starts_with(&format!("chunks {}", events::group_digits(explain.total as u64))), "{chunks}");
    let lines = o.lines.iter().filter(|l| l.kind != LineKind::Cell).count();
    assert!(lines > 0 || chunks.contains("hidden"), "chunk lines drawn or counted: {o:?}");
    // zoomed in to items: a finer level answers
    let near = axis(run.clock(), 31.0, 0.01, LEN_PX);
    let (rn, _, _) = frame(&reads, run, &near, on);
    assert!(rn.answered.iter().any(|(l, _)| *l < Answered::Tree), "{:?}", rn.answered);
    // each part alone
    let only = OverlaySettings {
        on: true,
        boundaries: false,
        levels: false,
        timings: true,
        damage: false,
        ..OverlaySettings::default()
    };
    let (_, t, _) = frame(&reads, run, &a, only);
    assert_eq!((t.lines.len(), t.bands.len(), t.texts.len()), (0, 0, 1), "{t:?}");
    assert!(t.texts.first().is_some_and(|l| l.contains("parses")), "{t:?}");
    // off
    let (_, none, _) = frame(&reads, run, &a, OverlaySettings::default());
    assert_eq!(none, LaneOverlay::default());
}

/// The overlay's own counters over a zoom ladder and one-point pans at three scales on one reader: building it moves
/// no read counter, and the explain it stands on is the same asked twice.
#[test]
fn over_many_frames_the_overlay_reads_nothing() {
    let run = frame2();
    let reads = run.reads().expect("reads");
    let (t0, t1) = reads.extent().expect("items");
    let (t0, total) = (t0 as f64 / 1e9, (t1 - t0) as f64 / 1e9);
    let centre = t0 + 0.37 * total;
    let mut windows: Vec<(f64, f64)> = Vec::new();
    let mut span = total * 3.0;
    while span > total * 1e-5 {
        windows.push((centre - span / 2.0, span));
        span /= 1.6;
    }
    for frac in [1.0, 0.01, 1e-4] {
        let span = total * frac;
        windows.extend((0..40).map(|k| (centre - span / 2.0 + f64::from(k) * span / LEN_PX, span)));
    }
    let on = OverlaySettings { on: true, ..OverlaySettings::default() };
    for (start, span) in windows {
        let a = axis(run.clock(), start, span, LEN_PX);
        let r = layout_lane(&reads, run, &a, &can(), true);
        let before = reads.own().counters();
        let o = overlay::events(reads.own(), &r, (&a, run.clock()), on, LaneCost::default());
        assert_eq!(reads.own().counters(), before, "{start} {span}: the overlay read");
        assert_eq!(
            reads.own().explain(ticks(run, &a), LEN_PX as usize),
            reads.own().explain(ticks(run, &a), LEN_PX as usize),
            "{start} {span}"
        );
        assert_ne!(o.texts, [] as [std::string::String; 0]);
    }
}

/// What lies inside both windows of a one-point pan: lines and level bands, by kind and place in thousandths of a
/// point.
type Inner = (Vec<(LineKind, i64)>, Vec<(BandKind, i64, i64)>);

fn inner(o: &LaneOverlay, shift: f64) -> Inner {
    let q = |x: f64| ((x + shift) * 1000.0).round() as i64;
    // by the place after the shift: the same stretch of time in both windows
    let inside = |x: f64| x + shift > 6.0 && x + shift < LEN_PX - 6.0;
    let lines = o.lines.iter().filter(|l| inside(l.along)).map(|l| (l.kind, q(l.along))).collect();
    let bands = o
        .bands
        .iter()
        .filter(|b| matches!(b.kind, BandKind::Level(_)) && inside(b.along0) && inside(b.along1))
        .map(|b| (b.kind, q(b.along0), q(b.along1)))
        .collect();
    (lines, bands)
}

/// Panned by one point, the overlay's chunk, piece and cell lines and level bands move by exactly one point, at five
/// scales from the whole run to a ten-thousandth of it: panning never shows other boundaries.
#[test]
fn a_one_point_pan_moves_the_overlay_one_point() {
    let run = frame2();
    let reads = run.reads().expect("reads");
    let (t0, t1) = reads.extent().expect("items");
    let (t0, total) = (t0 as f64 / 1e9, (t1 - t0) as f64 / 1e9);
    let parts = OverlaySettings { on: true, timings: false, ..OverlaySettings::default() };
    let mut compared = 0;
    for frac in [3.0, 1.0, 0.1, 0.01, 1e-4] {
        let span = total * frac;
        let base = t0 + 0.37 * total - span / 2.0;
        let mut prev: Option<LaneOverlay> = None;
        for k in 0..40 {
            let a = axis(run.clock(), base + f64::from(k) * span / LEN_PX, span, LEN_PX);
            let r = layout_lane(&reads, run, &a, &can(), true);
            let o = overlay::events(reads.own(), &r, (&a, run.clock()), parts, LaneCost::default());
            if let Some(p) = &prev {
                let hidden = |x: &LaneOverlay| x.texts.iter().any(|t| t.contains("hidden"));
                if hidden(p) == hidden(&o) {
                    let (then, now) = (inner(p, -1.0), inner(&o, 0.0));
                    assert_eq!(then, now, "{frac} step {k}");
                    compared += now.0.len() + now.1.len();
                }
            }
            prev = Some(o);
        }
    }
    assert!(compared > 100, "{compared} lines and bands compared");
}
