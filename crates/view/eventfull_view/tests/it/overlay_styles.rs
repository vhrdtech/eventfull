//! The debug overlay's layout and memory styles (TL-76) over frame 2's CAN run and frame 4's phase currents in the
//! real store: the chunk, piece and pyramid bands and the memory total, exact against the store's explain, and no read
//! of their own.

use eventfull_samples::EventsRun;
use eventfull_samples::series::{SeriesRun, frame4_phase_run};
use eventfull_store::{JoinedReads, Residency, Rung};
use eventfull_view::events::{self, CountScale, EventLane, EventLaneInput, GroupGlyph};
use eventfull_view::overlay::{self, LaneCost, LaneOverlay, OverlaySettings, OverlayStyle};
use eventfull_view::series::{Channels, SeriesLaneInput, SeriesTrack};
use eventfull_view::{Orientation, TimeAxis};

use crate::events::{axis, can, frame2};

const LEN_PX: f64 = 1320.0;

fn style(s: OverlayStyle) -> OverlaySettings {
    OverlaySettings { on: true, style: s, ..OverlaySettings::default() }
}

fn event_lane(reads: &JoinedReads<'_>, run: &EventsRun, a: &TimeAxis) -> EventLane {
    let none = |_: u64, _: u32, _: &mut eventfull_view::Texts| {};
    let flags = can();
    let input = EventLaneInput {
        axis: a,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 40.0,
        flags: &flags,
        glyph: GroupGlyph::Histogram,
        scale: CountScale::default(),
        labels: false,
        width: &|t: &str| t.len() as f64 * 6.6,
        line_px: 14.0,
        look: &none,
        shown_at: None,
        explain: true,
        rows: None,
    };
    events::layout(reads, &input).expect("a lane")
}

/// A fresh phase run: its reader keeps no summary block yet.
fn phase() -> (SeriesRun, SeriesTrack) {
    let run = frame4_phase_run(4).expect("frame 4's phase run");
    let track = SeriesTrack::open(run.chain(), run.track()).expect("a series track");
    (run, track)
}

/// One series frame over `a` in `settings`: the overlay, with the reader's stamp taken before the layout.
fn series_frame((run, track): &(SeriesRun, SeriesTrack), a: &TimeAxis, settings: OverlaySettings) -> LaneOverlay {
    let stamp = run.chain().series_reads(track.track()).expect("series").stamp();
    let input = SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis: a,
        clock: run.clock(),
        map: None,
        orientation: Orientation::Horizontal,
        across_px: 72.0,
        channels: Channels::Overlay,
        unit: "A".into(),
        names: &[],
        value: &Default::default(),
        cursor: None,
        hover: None,
        wrap: None,
    };
    let lane = eventfull_view::series::layout(run.chain(), track, &input).expect("a lane");
    let cost = LaneCost { stamp: Some(stamp), ..LaneCost::default() };
    overlay::series(run.chain(), track, &lane, (a, run.clock()), settings, cost).expect("an overlay")
}

/// Frame 2's whole run, cold, in the layout style: a box per chunk with its bytes and state, one piece, the sums and
/// the item tree's levels with their blocks, the sums marked read; the memory style's running total; the facts style
/// lays out no band.
#[test]
fn the_layout_and_memory_styles_of_the_whole_run() {
    let run = frame2();
    let reads = run.reads().expect("reads");
    let a = axis(run.clock(), 0.0, 120.0, LEN_PX);
    let r = event_lane(&reads, run, &a);
    let o = overlay::events(reads.own(), &r, (&a, run.clock()), style(OverlayStyle::Layout), LaneCost::default());
    let all = eventfull_time::TickSpan::new(eventfull_time::Tick(0), eventfull_time::Tick(120_000_000_000)).expect("a span");
    let e = reads.own().explain(all, LEN_PX as usize);
    whole_run_chunk_band(&o, e.bytes);
    whole_run_pyramid(&o);
    assert!(o.lane.memory.is_none(), "the layout style draws no memory total");
    assert!(o.lines.is_empty() && o.bands.is_empty() && !o.texts.is_empty(), "the facts go to the readout only");

    let m = overlay::events(reads.own(), &r, (&a, run.clock()), style(OverlayStyle::Memory), LaneCost::default());
    let mem = m.lane.memory.as_ref().expect("the memory total");
    // each byte once: the chunks the reader's cache keeps, the sums kept apart, the item tree's 85 blocks of 48 bytes
    let k = reads.own().counters();
    assert_eq!(mem.total, (k.kept_bytes + k.sums_bytes) as u64 + 85 * 48, "counted apart from the explain");
    assert_eq!((mem.total, mem.track, mem.scale), (e.held_bytes, e.held_bytes, 2_000_000));
    assert_eq!(mem.steps.last().map(|s| s.1), Some(mem.total));
    let rising = mem.steps.iter().zip(mem.steps.iter().skip(1)).all(|(a, b)| a.0 < b.0 && a.1 < b.1);
    assert!(rising, "a running total, stepping up");
    assert_eq!(mem.at(-1.0), 0);
    assert!(m.lane.chunks.is_some() && m.lane.pieces.is_empty() && m.lane.pyramid.is_empty());

    let f = overlay::events(reads.own(), &r, (&a, run.clock()), style(OverlayStyle::Facts), LaneCost::default());
    assert!(f.lane.is_empty() && !f.lines.is_empty());
    // each part switches alone
    let no_pyramid = OverlaySettings { pyramid: false, ..style(OverlayStyle::Layout) };
    let n = overlay::events(reads.own(), &r, (&a, run.clock()), no_pyramid, LaneCost::default());
    assert!(n.lane.pyramid.is_empty() && n.lane.chunks.is_some() && !n.lane.pieces.is_empty());
    let no_chunks = OverlaySettings { chunks: false, ..style(OverlayStyle::Memory) };
    let n = overlay::events(reads.own(), &r, (&a, run.clock()), no_chunks, LaneCost::default());
    assert!(n.lane.chunks.is_none() && n.lane.memory.is_some());
}

/// Frame 2's whole run in the layout style, its chunk band and piece: a box per chunk on whole points, apart, with
/// its bytes and state, filled against the largest chunk; `bytes` the explain's.
fn whole_run_chunk_band(o: &LaneOverlay, bytes: u64) {
    let c = o.lane.chunks.as_ref().expect("the chunk band");
    assert_eq!((c.total, c.boxes.len(), c.scale), (21, 21, 51_796));
    assert!(
        c.boxes.iter().all(|b| b.chunks == 1 && b.state() == Residency::Ram),
        "the cold whole run parses every chunk (TL-65)"
    );
    assert_eq!(c.boxes.iter().map(|b| b.items).sum::<u64>(), 83_671);
    assert_eq!(c.boxes.iter().map(|b| b.bytes).sum::<u64>(), bytes);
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
    assert_eq!((p.along0, p.along1, p.sources, p.chunks), (0.0, 1320.0, (0, 0), 21));
}

/// Frame 2's whole run in the layout style, its pyramid: coarsest level on top, the sums answered, no tree block.
fn whole_run_pyramid(o: &LaneOverlay) {
    let lanes: Vec<(Rung, usize, usize, usize)> = o
        .lane
        .pyramid
        .iter()
        .map(|l| (l.rung, l.total, l.held, l.boxes.iter().filter(|b| b.read).count()))
        .collect();
    assert_eq!(
        lanes,
        [
            (Rung::Tree(6), 1, 1, 0),
            (Rung::Tree(5), 2, 2, 0),
            (Rung::Tree(4), 3, 3, 0),
            (Rung::Tree(3), 6, 6, 0),
            (Rung::Tree(2), 11, 11, 0),
            (Rung::Tree(1), 21, 21, 0),
            (Rung::Tree(0), 41, 41, 0),
            (Rung::Sums128, 21, 21, 14),
            (Rung::Sums16, 21, 21, 21),
        ],
        "coarsest on top; the cold whole run answers from sums, no tree block"
    );
    let s16 = o.lane.pyramid.last().expect("sums of 16");
    assert_eq!(s16.answered.first(), Some(&(0.0, 264.0)), "sums of 16 answered the run's start");
    assert!(o.lane.pyramid.iter().take(7).all(|l| l.answered.is_empty()));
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
        assert_eq!((l0.total, l0.held), (56, 56), "{frame}");
        assert_eq!(l0.boxes.iter().map(|b| b.blocks).sum::<usize>(), 56, "{frame}: merged, never dropped");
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
                let r = event_lane(&reads, run, &a);
                let before = reads.own().counters();
                let o = overlay::events(reads.own(), &r, (&a, run.clock()), style(st), LaneCost::default());
                assert_eq!(reads.own().counters(), before, "{st:?} {start}: the overlay read");
                assert_eq!(o.lane.is_empty(), st == OverlayStyle::Facts);
            }
        }
        for (start, span) in [(0.0, 20.0), (14.0, 1.0), (14.45, 0.003)] {
            let a = axis(p.0.clock(), start, span, LEN_PX);
            let series = p.0.chain().series_reads(p.1.track()).expect("series");
            let input = SeriesLaneInput {
                budget: Default::default(),
                digits: eventfull_view::series::Digits::DEFAULT,
                digits_from: eventfull_view::series::DigitsFrom::Span,
                width: eventfull_view::series::NumberWidth::Natural,
                readout: eventfull_view::series::CursorReadout::Held,
                end: None,
                axis: &a,
                clock: p.0.clock(),
                map: None,
                orientation: Orientation::Horizontal,
                across_px: 72.0,
                channels: Channels::Overlay,
                unit: "A".into(),
                names: &[],
                value: &Default::default(),
                cursor: None,
                hover: None,
                wrap: None,
            };
            let lane = eventfull_view::series::layout(p.0.chain(), &p.1, &input).expect("a lane");
            let stamp = series.stamp();
            let cost = LaneCost { stamp: Some(stamp), ..LaneCost::default() };
            overlay::series(p.0.chain(), &p.1, &lane, (&a, p.0.clock()), style(st), cost).expect("an overlay");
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
    let boxes = |o: &LaneOverlay, shift: f64| -> Vec<(i64, i64)> {
        let inside = |x: f64| x + shift > 4.0 && x + shift < LEN_PX - 4.0;
        let c = o.lane.chunks.iter().flat_map(|c| c.boxes.iter().map(|b| (b.along0, b.along1)));
        let p = o.lane.pyramid.iter().flat_map(|l| l.boxes.iter().map(|b| (b.along0, b.along1)));
        c.chain(p)
            .filter(|(a, b)| inside(*a) && inside(*b))
            .map(|(a, b)| ((a + shift) as i64, (b + shift) as i64))
            .collect()
    };
    let mut prev: Option<LaneOverlay> = None;
    let mut compared = 0;
    for k in 0..20 {
        let a = axis(run.clock(), 75.0 + f64::from(k) * span / LEN_PX, span, LEN_PX);
        let r = event_lane(&reads, run, &a);
        let o = overlay::events(reads.own(), &r, (&a, run.clock()), style(OverlayStyle::Layout), LaneCost::default());
        if let Some(p) = &prev {
            let (then, now) = (boxes(p, -1.0), boxes(&o, 0.0));
            assert_eq!(then, now, "step {k}");
            compared += now.len();
        }
        prev = Some(o);
    }
    assert!(compared > 50, "{compared} boxes compared");
}

/// A busy bus of 1 200 000 frames in more chunks than the first version's 256 listed.
fn long() -> &'static EventsRun {
    static RUN: std::sync::OnceLock<EventsRun> = std::sync::OnceLock::new();
    RUN.get_or_init(|| eventfull_samples::can::busy_run(10, (0.002, 12.0, 0.0), 1_200_000).expect("the long run"))
}

/// The whole of [long] on a lane `len` points long.
fn whole(reads: &JoinedReads<'_>, run: &EventsRun, len: f64) -> (TimeAxis, EventLane) {
    let (_, last) = reads.extent().expect("items");
    let a = axis(run.clock(), 0.0, (last + 1) as f64 / 1e9, len);
    let r = event_lane(reads, run, &a);
    (a, r)
}

/// [long] whole, on lanes of 200 and 1320 points: the chunk band, the piece band and every pyramid lane count each
/// chunk and block of the window once, the boxes that share a point merged and counting theirs.
#[test]
fn a_long_run_is_covered_whole_and_merged_boxes_count_their_chunks() {
    let run = long();
    for len in [200.0, LEN_PX] {
        let reads = run.reads().expect("reads");
        let (a, r) = whole(&reads, run, len);
        let o = overlay::events(reads.own(), &r, (&a, run.clock()), style(OverlayStyle::Layout), LaneCost::default());
        let c = o.lane.chunks.as_ref().expect("the chunk band");
        assert!(c.total > 256, "{}", c.total);
        assert_eq!(c.boxes.iter().map(|b| b.chunks).sum::<usize>(), c.total, "{len}");
        assert_eq!(c.boxes.iter().map(|b| b.items).sum::<u64>(), 1_200_000, "{len}");
        assert_eq!(c.boxes.iter().map(|b| b.bytes).sum::<u64>(), c.bytes, "{len}");
        assert_eq!(c.boxes.iter().map(|b| b.states.chunks() as usize).sum::<usize>(), c.total, "{len}");
        let merged = c.boxes.iter().filter(|b| b.merged()).count();
        assert_eq!(merged > 0, len < 300.0, "{len}: chunks under a point apart merge");
        assert_eq!(o.lane.pieces.iter().map(|p| p.chunks).sum::<usize>(), c.total, "{len}");
        for l in &o.lane.pyramid {
            let drawn: usize = l.boxes.iter().map(|b| b.blocks).sum();
            assert_eq!(drawn + l.unplaced, l.total, "{len} {}", l.name());
        }
    }
}

/// [long] whole on 300 points, cold, 4 000 items a point: the item tree answers, and the lane it marks is the one whose blocks are as
/// wide as the blocks the segments were answered from.
#[test]
fn the_tree_level_that_answered_is_marked_on_its_own_lane() {
    let run = long();
    let reads = run.reads().expect("reads");
    let (a, r) = whole(&reads, run, 300.0);
    let blocks: std::collections::BTreeSet<u64> =
        r.read.iter().filter(|s| s.answered == eventfull_store::Answered::Tree).map(|s| s.block).collect();
    assert!(!blocks.is_empty(), "the tree answered: {:?}", r.answered);
    let o = overlay::events(reads.own(), &r, (&a, run.clock()), style(OverlayStyle::Layout), LaneCost::default());
    let mut checked = 0;
    for l in o.lane.pyramid.iter().filter(|l| matches!(l.rung, Rung::Tree(_)) && l.answers()) {
        // the lane's first box, merged or not, covers whole blocks from ordinal 0: its width over its count is its size
        let first = l.boxes.first().expect("a box");
        let size = (first.ordinals.1 - first.ordinals.0) / first.blocks as u64;
        assert!(blocks.contains(&size), "{}: {first:?} against {blocks:?}", l.name());
        checked += 1;
    }
    assert_eq!(checked, blocks.len(), "a lane marked per block size answered");
}

/// The same chunk has the same fill at every zoom: the fill's scale is the track's largest chunk.
#[test]
fn a_chunks_fill_does_not_move_with_the_zoom() {
    let run = frame2();
    let reads = run.reads().expect("reads");
    let fills = |start: f64, span: f64| -> Vec<((usize, u64), f64)> {
        let a = axis(run.clock(), start, span, LEN_PX);
        let r = event_lane(&reads, run, &a);
        let o = overlay::events(reads.own(), &r, (&a, run.clock()), style(OverlayStyle::Layout), LaneCost::default());
        let c = o.lane.chunks.expect("the chunk band");
        c.boxes.iter().filter_map(|b| Some((b.place?, b.fill))).collect()
    };
    let wide = fills(0.0, 120.0);
    let near = fills(30.0, 4.0);
    assert_ne!(near, [] as [((usize, u64), f64); 0]);
    for (place, fill) in &near {
        let same = wide.iter().find(|(p, _)| p == place).expect("the chunk in the wide window");
        assert_eq!(same.1, *fill, "{place:?}");
    }
}
