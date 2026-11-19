//! The debug overlay (TL-68) over frame 2's CAN run in the real store: built from the row and the store's explain, it
//! changes no read count of the row, says the levels that answered and the chunks of the window, and is empty off.

use eventfull_samples::EventsRun;
use eventfull_store::{Answered, EventReads, ReadCounters};
use eventfull_time::{Rounding, TickSpan};
use eventfull_view::events::{self, CountScale, EventRow, EventRowInput, FlagTable, GroupGlyph};
use eventfull_view::overlay::{self, BandKind, LineKind, OverlayInput, OverlaySettings, RowCost, RowFacts, RowOverlay};
use eventfull_view::{Orientation, TimeAxis};

use crate::events::{axis, can, frame2};

const LEN_PX: f64 = 1320.0;

fn row(reads: &EventReads<'_>, run: &EventsRun, a: &TimeAxis, flags: &FlagTable, explain: bool) -> EventRow {
    let none = |_: u64, _: u32| Vec::new();
    let input = EventRowInput {
        axis: a,
        clock: run.clock(),
        orientation: Orientation::Horizontal,
        across_px: 40.0,
        flags,
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: false,
        width: &|t: &str| t.len() as f64 * 6.6,
        line_px: 14.0,
        look: &none,
        explain,
    };
    events::layout(reads, &input).expect("a row")
}

/// The ticks of `a`.
fn ticks(run: &EventsRun, a: &TimeAxis) -> TickSpan {
    let lo = a.anchor().tick_at(run.clock(), a.start_s(), Rounding::Floor).expect("a tick");
    let hi = a.anchor().tick_at(run.clock(), a.end_s(), Rounding::Ceil).expect("a tick");
    TickSpan::new(lo, hi).expect("ordered")
}

/// One frame: the row, and with the overlay on its explain and overlay; what the reads counted over it.
fn frame(reads: &EventReads<'_>, run: &EventsRun, a: &TimeAxis, settings: OverlaySettings) -> (EventRow, RowOverlay, ReadCounters) {
    let before = reads.counters();
    let r = row(reads, run, a, &can(), settings.on);
    let cost = RowCost { layout_us: None, reads: Some(reads.counters().since(&before)) };
    let o = match settings.on {
        true => {
            let explain = reads.explain(ticks(run, a));
            overlay::layout(&OverlayInput {
                axis: a,
                clock: run.clock(),
                settings,
                explain: &explain,
                row: RowFacts::Events(&r),
                cost,
            })
        }
        false => RowOverlay::default(),
    };
    (r, o, reads.counters().since(&before))
}

/// Cold and warm, at three zooms, a frame with the overlay on reads exactly what the same frame off reads, and
/// draws the same row; off, the row lays out no cells or levels for it.
#[test]
fn the_overlay_changes_no_read_count_of_the_row() {
    let run = frame2();
    let on = OverlaySettings { on: true, ..OverlaySettings::default() };
    for (start, span) in [(0.0, 120.0), (30.0, 2.0), (31.0, 0.01)] {
        let a = axis(run.clock(), start, span, LEN_PX);
        let (off_reads, with_reads) = (run.reads().expect("reads"), run.reads().expect("reads"));
        let (r0, _, cold_off) = frame(&off_reads, run, &a, OverlaySettings::default());
        let (r1, o1, cold_on) = frame(&with_reads, run, &a, on);
        // off, the row builds nothing for the overlay; on, its cells and levels, and nothing else differs
        assert!(r0.cells.is_empty() && r0.answered.is_empty(), "{start}: off builds no cells");
        assert!(!r1.cells.is_empty() && !r1.answered.is_empty(), "{start}: on builds cells");
        let bare = EventRow { cells: Vec::new(), answered: Vec::new(), ..r1.clone() };
        assert_eq!(r0, bare, "the overlay changes nothing drawn");
        assert_eq!(cold_off.pieces, cold_on.pieces, "{start}: {cold_off:?} {cold_on:?}");
        assert_eq!((cold_off.parses, cold_off.bytes_read), (cold_on.parses, cold_on.bytes_read), "{start}");
        assert!(!o1.texts.is_empty());
        let (_, _, warm_off) = frame(&off_reads, run, &a, OverlaySettings::default());
        let (_, _, warm_on) = frame(&with_reads, run, &a, on);
        assert_eq!(warm_off, warm_on, "{start}: warm");
    }
}

/// The whole run: cells and their levels from the item tree, chunk lines or their count, the store's chunk count;
/// zoomed in, finer levels; off, nothing.
#[test]
fn the_overlay_says_what_answered_the_row() {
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
    let explain = reads.explain(ticks(run, &a));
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
    };
    let (_, t, _) = frame(&reads, run, &a, only);
    assert_eq!((t.lines.len(), t.bands.len(), t.texts.len()), (0, 0, 1), "{t:?}");
    assert!(t.texts.first().is_some_and(|l| l.contains("parses")), "{t:?}");
    // off
    let (_, none, _) = frame(&reads, run, &a, OverlaySettings::default());
    assert_eq!(none, RowOverlay::default());
}
