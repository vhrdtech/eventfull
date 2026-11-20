//! The debug overlay's layout and memory styles (TL-76) over frame 2's CAN run and frame 4's phase currents in the
//! real store: the chunk, piece and pyramid bands and the memory total, exact against the store's explain, and no read
//! of their own.

use eventfull_samples::EventsRun;
use eventfull_samples::series::{SeriesRun, frame4_phase_run};
use eventfull_store::{EventReads, Residency, Rung};
use eventfull_view::events::{self, CountScale, EventRow, EventRowInput, GroupGlyph};
use eventfull_view::overlay::{self, OverlaySettings, OverlayStyle, RowCost, RowOverlay};
use eventfull_view::series::{Channels, SeriesRowInput, SeriesTrack};
use eventfull_view::{Orientation, TimeAxis};

use crate::events::{axis, can, frame2};

const LEN_PX: f64 = 1320.0;

fn style(s: OverlayStyle) -> OverlaySettings {
    OverlaySettings { on: true, style: s, ..OverlaySettings::default() }
}

fn event_row(reads: &EventReads<'_>, run: &EventsRun, a: &TimeAxis) -> EventRow {
    let none = |_: u64, _: u32| Vec::new();
    let flags = can();
    let input = EventRowInput {
        axis: a,
        clock: run.clock(),
        orientation: Orientation::Horizontal,
        across_px: 40.0,
        flags: &flags,
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: false,
        width: &|t: &str| t.len() as f64 * 6.6,
        line_px: 14.0,
        look: &none,
        explain: true,
    };
    events::layout(reads, &input).expect("a row")
}

/// A fresh phase run: its reader keeps no summary block yet.
fn phase() -> (SeriesRun, SeriesTrack) {
    let run = frame4_phase_run(4).expect("frame 4's phase run");
    let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
    (run, track)
}

/// One series frame over `a` in `settings`: the overlay, with the reader's stamp taken before the layout.
fn series_frame((run, track): &(SeriesRun, SeriesTrack), a: &TimeAxis, settings: OverlaySettings) -> RowOverlay {
    let stamp = run.chain().series_reads(track.track()).expect("series").stamp();
    let input = SeriesRowInput {
        axis: a,
        clock: run.clock(),
        orientation: Orientation::Horizontal,
        across_px: 72.0,
        channels: Channels::Overlay,
        unit: "A",
        cursor: None,
    };
    let row = eventfull_view::series::layout(run.chain(), track, &input).expect("a row");
    let cost = RowCost { stamp: Some(stamp), ..RowCost::default() };
    overlay::series(run.chain(), track, &row, (a, run.clock()), settings, cost).expect("an overlay")
}

/// Frame 2's whole run, cold, in the layout style: a box per chunk with its bytes and state, one piece, the sums and
/// the item tree's levels with their blocks, the sums marked read; the memory style's running total; the facts style
/// lays out no band.
#[test]
fn the_layout_and_memory_styles_of_the_whole_run() {
    let run = frame2();
    let reads = run.reads().expect("reads");
    let a = axis(run.clock(), 0.0, 120.0, LEN_PX);
    let r = event_row(&reads, run, &a);
    let o = overlay::events(&reads, &r, (&a, run.clock()), style(OverlayStyle::Layout), RowCost::default());
    let e = reads.explain(eventfull_time::TickSpan::new(eventfull_time::Tick(0), eventfull_time::Tick(120_000_000_000)).expect("a span"));
    let c = o.lane.chunks.as_ref().expect("the chunk band");
    assert_eq!((c.total, c.listed, c.boxes.len(), c.bytes_max), (21, 21, 21, 51_796));
    assert!(
        c.boxes.iter().all(|b| b.chunks == 1 && b.state() == Residency::Ram),
        "the cold whole run parses every chunk (TL-65)"
    );
    assert_eq!(c.boxes.iter().map(|b| b.items).sum::<u64>(), 83_671);
    assert_eq!(c.boxes.iter().map(|b| b.bytes).sum::<u64>(), e.bytes_listed);
    let nth = |i: usize| c.boxes.get(i).expect("a box");
    assert_eq!((nth(0).along0, nth(0).along1, nth(0).bytes), (0.0, 67.0, 51_428));
    assert_eq!((nth(3).bytes, nth(3).fill), (51_796, 1.0), "the largest chunk fills its box");
    assert!(
        c.boxes.iter().zip(c.boxes.iter().skip(1)).all(|(a, b)| a.along1 <= b.along0),
        "boxes on whole points, apart"
    );
    assert!(c.boxes.iter().all(|b| b.along0.fract() == 0.0 && b.along1.fract() == 0.0));
    assert_eq!(o.lane.pieces.len(), 1);
    let p = o.lane.pieces.first().expect("a piece");
    assert_eq!((p.along0, p.along1, p.source, p.chunks), (0.0, 1320.0, 0, 21));
    let lanes: Vec<(Rung, usize, usize, usize)> = o
        .lane
        .pyramid
        .iter()
        .map(|l| (l.rung, l.total, l.held, l.boxes.iter().filter(|b| b.read).count()))
        .collect();
    assert_eq!(
        lanes,
        [
            (Rung::Sums16, 21, 21, 21),
            (Rung::Sums128, 21, 21, 14),
            (Rung::Tree(0), 41, 41, 0),
            (Rung::Tree(1), 21, 21, 0),
            (Rung::Tree(2), 11, 11, 0),
            (Rung::Tree(3), 6, 6, 0),
            (Rung::Tree(4), 3, 3, 0),
            (Rung::Tree(5), 2, 2, 0),
            (Rung::Tree(6), 1, 1, 0),
        ],
        "the cold whole run answers from sums, no tree block"
    );
    let s16 = o.lane.pyramid.first().expect("sums of 16");
    assert_eq!(s16.answered.first(), Some(&(0.0, 264.0)), "sums of 16 answered the run's start");
    assert!(o.lane.pyramid.iter().skip(2).all(|l| l.answered.is_empty()));
    assert!(o.lane.memory.is_none(), "the layout style draws no memory total");
    assert!(o.lines.is_empty() && o.bands.is_empty() && !o.texts.is_empty(), "the facts go to the readout only");

    let m = overlay::events(&reads, &r, (&a, run.clock()), style(OverlayStyle::Memory), RowCost::default());
    let mem = m.lane.memory.as_ref().expect("the memory total");
    assert_eq!((mem.total, mem.chunks, mem.summaries), (2_183_255, 1_967_943, 215_312));
    let held: u64 = e.chunks.iter().map(|c| c.held_bytes + c.sums_bytes).sum();
    assert_eq!(mem.chunks, held, "the chunks' bytes held, as the store says");
    assert_eq!(mem.steps.last().map(|s| s.1), Some(mem.total));
    let rising = mem.steps.iter().zip(mem.steps.iter().skip(1)).all(|(a, b)| a.0 < b.0 && a.1 < b.1);
    assert!(rising, "a running total, stepping up");
    assert_eq!(mem.at(-1.0), 0);
    assert!(m.lane.chunks.is_some() && m.lane.pieces.is_empty() && m.lane.pyramid.is_empty());

    let f = overlay::events(&reads, &r, (&a, run.clock()), style(OverlayStyle::Facts), RowCost::default());
    assert!(f.lane.is_empty() && !f.lines.is_empty());
    // each part switches alone
    let no_pyramid = OverlaySettings { pyramid: false, ..style(OverlayStyle::Layout) };
    let n = overlay::events(&reads, &r, (&a, run.clock()), no_pyramid, RowCost::default());
    assert!(n.lane.pyramid.is_empty() && n.lane.chunks.is_some() && !n.lane.pieces.is_empty());
    let no_chunks = OverlaySettings { chunks: false, ..style(OverlayStyle::Memory) };
    let n = overlay::events(&reads, &r, (&a, run.clock()), no_chunks, RowCost::default());
    assert!(n.lane.chunks.is_none() && n.lane.memory.is_some());
}

/// Frame 4's phase currents zoomed out, read cold then warm: level 0 answers the lane, every one of its blocks held
/// and taken by this frame's read; the levels above, read once when the track opened, are not; joined and merged boxes
/// still count every block.
#[test]
fn a_series_lane_marks_the_blocks_this_frame_read() {
    let p = phase();
    let a = axis(p.0.clock(), 0.0, 20.0, LEN_PX);
    for frame in ["cold", "warm"] {
        let o = series_frame(&p, &a, style(OverlayStyle::Layout));
        let c = o.lane.chunks.as_ref().expect("the chunk band");
        assert_eq!((c.total, c.boxes.len()), (6, 6), "{frame}");
        let l0 = o.lane.pyramid.iter().find(|l| l.rung == Rung::Series(0)).expect("level 0");
        assert_eq!((l0.total, l0.held), (1763, 1763), "{frame}");
        assert_eq!(l0.boxes.iter().map(|b| b.blocks as usize).sum::<usize>(), 1763, "{frame}: merged, never dropped");
        assert!(l0.boxes.iter().all(|b| b.read), "{frame}: every level-0 block read this frame");
        assert_eq!(l0.answered, [(0.0, 1320.0)], "{frame}");
        let l1 = o.lane.pyramid.iter().find(|l| l.rung == Rung::Series(1)).expect("level 1");
        assert_eq!((l1.total, l1.held), (111, 2), "{frame}");
        assert!(l1.boxes.iter().all(|b| !b.read) && l1.answered.is_empty(), "{frame}");
    }
}

/// In every style, at three zooms, laying out the overlay reads nothing: the events reads' counters and the series
/// reader's stamp stay as they were, cold and warm.
#[test]
fn no_style_reads_anything() {
    let run = frame2();
    let p = phase();
    for st in OverlayStyle::ALL {
        let reads = run.reads().expect("reads");
        for (start, span) in [(0.0, 120.0), (30.0, 2.0), (31.0, 0.01)] {
            let a = axis(run.clock(), start, span, LEN_PX);
            for _ in 0..2 {
                let r = event_row(&reads, run, &a);
                let before = reads.counters();
                let o = overlay::events(&reads, &r, (&a, run.clock()), style(st), RowCost::default());
                assert_eq!(reads.counters(), before, "{st:?} {start}: the overlay read");
                assert_eq!(o.lane.is_empty(), st == OverlayStyle::Facts);
            }
        }
        for (start, span) in [(0.0, 20.0), (14.0, 1.0), (14.45, 0.003)] {
            let a = axis(p.0.clock(), start, span, LEN_PX);
            let series = p.0.chain().series_reads(p.1.track()).expect("series");
            let input = SeriesRowInput {
                axis: &a,
                clock: p.0.clock(),
                orientation: Orientation::Horizontal,
                across_px: 72.0,
                channels: Channels::Overlay,
                unit: "A",
                cursor: None,
            };
            let row = eventfull_view::series::layout(p.0.chain(), &p.1, &input).expect("a row");
            let stamp = series.stamp();
            let cost = RowCost { stamp: Some(stamp), ..RowCost::default() };
            overlay::series(p.0.chain(), &p.1, &row, (&a, p.0.clock()), style(st), cost).expect("an overlay");
            assert_eq!(series.stamp(), stamp, "{st:?} {start}: the overlay took a summary block");
        }
    }
}

/// Panned by one point, every chunk and block box inside both windows moves by exactly one point.
#[test]
fn a_one_point_pan_moves_the_bands_one_point() {
    let run = frame2();
    let reads = run.reads().expect("reads");
    let span = 20.0;
    let boxes = |o: &RowOverlay, shift: f64| -> Vec<(i64, i64)> {
        let inside = |x: f64| x + shift > 4.0 && x + shift < LEN_PX - 4.0;
        let c = o.lane.chunks.iter().flat_map(|c| c.boxes.iter().map(|b| (b.along0, b.along1)));
        let p = o.lane.pyramid.iter().flat_map(|l| l.boxes.iter().map(|b| (b.along0, b.along1)));
        c.chain(p)
            .filter(|(a, b)| inside(*a) && inside(*b))
            .map(|(a, b)| ((a + shift) as i64, (b + shift) as i64))
            .collect()
    };
    let mut prev: Option<RowOverlay> = None;
    let mut compared = 0;
    for k in 0..20 {
        let a = axis(run.clock(), 75.0 + f64::from(k) * span / LEN_PX, span, LEN_PX);
        let r = event_row(&reads, run, &a);
        let o = overlay::events(&reads, &r, (&a, run.clock()), style(OverlayStyle::Layout), RowCost::default());
        if let Some(p) = &prev {
            let (then, now) = (boxes(p, -1.0), boxes(&o, 0.0));
            assert_eq!(then, now, "step {k}");
            compared += now.len();
        }
        prev = Some(o);
    }
    assert!(compared > 50, "{compared} boxes compared");
}
