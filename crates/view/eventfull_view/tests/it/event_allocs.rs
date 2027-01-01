//! A warm event lane allocates nothing (TL-87): laid out again into the same lane, the layout and the store reads it
//! makes allocate nothing, at every zoom from items alone to merged groups and histograms, with errors and their
//! labels, past the read bound, with labels on and the overlay's explanation on and off.

use eventfull_samples::EventsRun;
use eventfull_samples::can::{frame2_zooms, write_labels_of};
use eventfull_store::JoinedReads;
use eventfull_view::events::{self, CountScale, EventLane, EventLaneInput, FlagTable, Glyph, GroupShape, LabelKind, Severity};
use eventfull_view::{Orientation, Texts, TimeAxis};
use exact_units::Magnitude;

use crate::events::{KHZ, LANE_PX, LINE_PX, PANEL_PX, axis, busy, busy_errors, can, extent, frame2, plain, px, run_of, width};

/// How a lane is laid out.
#[derive(Clone, Copy)]
struct Look<'a> {
    o: Orientation,
    glyph: events::GroupGlyph,
    flags: &'a FlagTable,
    explain: bool,
}

/// The lane of `run` over `a` into `lane` from `reads`, its decoder naming CAN frames as the gallery's does; the
/// allocations of the layout, the store reads and the decoder's together.
fn lay_out(reads: &JoinedReads<'_>, run: &EventsRun, a: &TimeAxis, look: Look<'_>, lane: &mut EventLane) -> u64 {
    let decoder = |ordinal: u64, _: u32, out: &mut Texts| {
        write_labels_of(reads, ordinal, |t| out.list_fmt(t)).expect("a payload read");
    };
    let input = EventLaneInput {
        axis: a,
        clock: run.clock(),
        map: None,
        orientation: look.o,
        across_px: if look.o == Orientation::Horizontal { LANE_PX } else { 110.0 },
        flags: look.flags,
        glyph: look.glyph,
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: LINE_PX,
        look: &decoder,
        shown_at: None,
        explain: look.explain,
        rows: None,
    };
    let before = crate::alloc::count();
    events::layout_into(reads, &input, None, lane).expect("a lane");
    crate::alloc::count() - before
}

/// What the cases laid out showed between them, so each kind of glyph and label is known to have been laid out warm.
#[derive(Debug, Default)]
struct Seen {
    instants: usize,
    spans: usize,
    histograms: usize,
    solids: usize,
    errors: usize,
    item_labels: usize,
    count_labels: usize,
    error_labels: usize,
    truncated: usize,
}

impl Seen {
    fn add(&mut self, r: &EventLane) {
        for m in &r.marks {
            match &m.glyph {
                Glyph::Instant { .. } => self.instants += 1,
                Glyph::Span | Glyph::State { .. } => self.spans += 1,
                Glyph::Group(g) if g.shape == GroupShape::Histogram => self.histograms += 1,
                Glyph::Group(_) => self.solids += 1,
            }
        }
        self.errors += r.marks.len() - r.errors_from;
        for l in &r.labels {
            match (l.kind, l.severity) {
                (_, Severity::Error) => self.error_labels += 1,
                (LabelKind::Item, _) => self.item_labels += 1,
                (LabelKind::Count, _) => self.count_labels += 1,
            }
        }
        self.truncated += usize::from(r.truncated_at.is_some());
    }
}

/// Lays `run` out over `a` into one lane until it stays the same, then once more: that layout is the same lane and
/// allocates nothing. A lane changes once where its first read checks chunks it counted unchecked before.
fn warm_twice(run: &EventsRun, a: &TimeAxis, look: Look<'_>, at: &str, seen: &mut Seen) {
    let reads = run.reads().expect("reads");
    let mut lane = EventLane::default();
    lay_out(&reads, run, a, look, &mut lane);
    let mut first = lane.clone();
    lay_out(&reads, run, a, look, &mut lane);
    if lane != first {
        first = lane.clone();
        lay_out(&reads, run, a, look, &mut lane);
        assert_eq!(lane, first, "{at}: the lane settles once its chunks are checked");
    }
    let allocs = lay_out(&reads, run, a, look, &mut lane);
    assert_eq!(lane, first, "{at}: the same lane again");
    assert_eq!(allocs, 0, "{at}: the second layout into the lane allocates nothing");
    seen.add(&lane);
}

/// Frame 2's five zooms, from the whole run to full frame labels, both orientations, the overlay's explanation on and
/// off: each laid out again into its lane allocates nothing.
#[test]
fn a_warm_lane_of_frame2_allocates_nothing() {
    let run = frame2();
    let flags = can();
    let mut seen = Seen::default();
    for (k, z) in frame2_zooms(2).into_iter().enumerate() {
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            for explain in [false, true] {
                let a = axis(run.clock(), z.start.get(), z.span.get(), PANEL_PX);
                let look = Look { o, glyph: events::GroupGlyph::Histogram, flags: &flags, explain };
                warm_twice(run, &a, look, &format!("zoom {} {o:?} explain {explain}", k + 1), &mut seen);
            }
        }
    }
    assert!(seen.instants > 0 && seen.spans > 0 && seen.histograms > 0, "{seen:?}");
    assert!(
        seen.errors > 0 && seen.item_labels > 0 && seen.count_labels > 0 && seen.error_labels > 0,
        "{seen:?}"
    );
}

/// A busy bus of a million frames from an item a point to a thousand, each group glyph, and a bus with an error in
/// 500 frames: each laid out again into its lane allocates nothing.
#[test]
fn a_warm_lane_of_a_busy_bus_allocates_nothing() {
    let flags = can();
    let mut seen = Seen::default();
    for (run, name) in [(busy(), "busy"), (busy_errors(), "errors")] {
        let (t0, t1) = extent(run);
        for per_px in [1.0, 10.0, 100.0, 1000.0] {
            let span = (t1 - t0) * per_px * 1000.0 / run.len() as f64;
            for glyph in [events::GroupGlyph::Histogram, events::GroupGlyph::Block] {
                let a = axis(run.clock(), t0 + (t1 - t0 - span) / 2.0, span, 1000.0);
                let look = Look { o: Orientation::Horizontal, glyph, flags: &flags, explain: false };
                warm_twice(run, &a, look, &format!("{name} {per_px} items a point {glyph:?}"), &mut seen);
            }
        }
    }
    assert!(seen.histograms > 0 && seen.solids > 0 && seen.errors > 0 && seen.count_labels > 0, "{seen:?}");
}

/// A bus of 6 million frames at 2000 and 5000 items a point, read from the stored summaries above the leaf blocks: laid
/// out again into its lane, it allocates nothing.
#[test]
fn a_warm_lane_of_summaries_allocates_nothing() {
    static RUN: std::sync::OnceLock<EventsRun> = std::sync::OnceLock::new();
    let run = RUN.get_or_init(|| eventfull_samples::can::busy_run(10, (0.002, 12.0, 0.000_05), 6_000_000).expect("the busy run"));
    let flags = can();
    let mut seen = Seen::default();
    let (t0, t1) = extent(run);
    for per_px in [2000.0, 5000.0] {
        let span = (t1 - t0) * per_px * 1000.0 / run.len() as f64;
        let a = axis(run.clock(), t0 + (t1 - t0 - span) / 3.0, span, 1000.0);
        let look = Look {
            o: Orientation::Horizontal,
            glyph: events::GroupGlyph::Histogram,
            flags: &flags,
            explain: false,
        };
        warm_twice(run, &a, look, &format!("{per_px} items a point"), &mut seen);
    }
    assert!(seen.histograms > 0, "{seen:?}");
}

/// 200 000 overlapping spans past the lane's read bound, errors among them past it: laid out again, the lane and its
/// coarse read of the errors past the bound allocate nothing.
#[test]
fn a_warm_lane_past_the_read_bound_allocates_nothing() {
    let errors_at = [120_000, 160_000, 199_000];
    let spans: Vec<(i64, i64, u32)> = (0..200_000).map(|i| (i * 5, i * 5 + px(20.0), u32::from(errors_at.contains(&i)))).collect();
    let run = run_of(Magnitude::ratio(KHZ, 1), &spans);
    let a = axis(run.clock(), 0.0, 1000.0, 1000.0);
    let flags = plain();
    let mut seen = Seen::default();
    let look = Look {
        o: Orientation::Horizontal,
        glyph: events::GroupGlyph::Histogram,
        flags: &flags,
        explain: true,
    };
    warm_twice(&run, &a, look, "past the bound", &mut seen);
    assert!(seen.truncated == 1 && seen.errors > 0, "{seen:?}");
}

/// Zooming and panning one lane over frame 2: once every window has been laid out into it, a second round allocates
/// nothing, as a lane kept across frames does.
#[test]
fn a_lane_kept_across_zooms_allocates_nothing() {
    let run = frame2();
    let flags = can();
    let look = Look {
        o: Orientation::Horizontal,
        glyph: events::GroupGlyph::Histogram,
        flags: &flags,
        explain: false,
    };
    let windows: Vec<TimeAxis> = frame2_zooms(2)
        .into_iter()
        .flat_map(|z| [0.0, 0.3].map(|pan| axis(run.clock(), z.start.get() + pan * z.span.get(), z.span.get(), PANEL_PX)))
        .collect();
    let reads = run.reads().expect("reads");
    let mut lane = EventLane::default();
    for a in &windows {
        lay_out(&reads, run, a, look, &mut lane);
    }
    let allocs: Vec<u64> = windows.iter().map(|a| lay_out(&reads, run, a, look, &mut lane)).collect();
    assert!(allocs.iter().all(|n| *n == 0), "a second round allocates nothing: {allocs:?}");
}
