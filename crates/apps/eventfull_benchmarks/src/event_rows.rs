//! Overlapping items in rows (TL-199), timed: what rows cost a lane's layout, and what walking a track into rows
//! costs.
//!
//! Two tracks. A busy CAN bus (`eventfull_datagen::can::busy`), whose frames never overlap: its lane is laid out
//! without rows and with the row index a widget lends it, which never walks a track without overlaps; then the walk
//! is forced once, to show what it would cost. The pieces of a screen (`eventfull_samples::pieces`), dozens at once:
//! the walk into packed and keyed rows, at the widget's budget a call, and the lane laid out in one row, packed and
//! keyed with its rows folded at [FOLD_ROWS]. Windows by the items they hold per point; medians of up to [FRAMES]
//! layouts, horizontal, labels on.

use std::time::{Duration, Instant};

use eventfull_datagen::Rng;
use eventfull_datagen::can::busy;
use eventfull_sample_decoders::piece_label;
use eventfull_samples::EventsRun;
use eventfull_samples::can::{item, stream, write_labels_of};
use eventfull_samples::pieces;
use eventfull_store::{JoinedReads, StoreError};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_view::events::{
    CountScale, EventLane, EventLaneInput, EventLayers, FlagTable, GroupGlyph, KeyOf, Keyed, LaneRows, ROW_PX, ROWS_WALK_DEFAULT, RowIndex,
    layout, layout_into,
};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, Texts, TimeAxis, Viewport, Window};

use crate::timing::{FRAMES, ms, time};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Frames of the bus unless the command line asks for another count.
const BUS_DEFAULT: usize = 10_000_000;
/// Items of the pieces' track.
const PIECE_ITEMS: usize = 1_000_000;
/// The lane's length, in points.
const LANE_PX: f64 = 2000.0;
/// A lane in one row: the widget's default thickness across.
const LANE_ACROSS_PX: f64 = 40.0;
/// Rows a folded lane shows.
const FOLD_ROWS: u16 = 8;
/// The windows timed, by the items they hold per point of the lane.
const ITEMS_PER_PX: [f64; 4] = [1.0, 100.0, 2000.0, 50_000.0];

fn width(text: &str) -> f64 {
    text.chars().count() as f64 * 6.5
}

/// Writes both tracks, the bus of `events` frames ([BUS_DEFAULT] when none), times them and prints a line per case.
pub fn run(events: Option<usize>) -> Res<()> {
    let start = Instant::now();
    let bus = stream(busy(10, FloatSecs::of(0.002), 12.0, 0.000_05).take(events.unwrap_or(BUS_DEFAULT)).map(|f| item(&f)))?;
    let reads = bus.reads()?;
    println!(
        "== event rows, a bus of {} frames without overlaps written in {:.1} s; {LANE_PX} points, medians of up to {FRAMES} layouts (ms)",
        bus.len(),
        start.elapsed().as_secs_f64()
    );
    let look = |o: u64, _: u32, out: &mut Texts| {
        // an item whose payload does not read has no label
        write_labels_of(&reads, o, |t| out.list_fmt(t)).unwrap_or(());
    };
    let lent = RowIndex::default();
    println!("items/pt      window | one row | rows lent, not walked | change");
    let clock = bus.clock();
    for (per_px, span_s, axis) in windows(&bus, &reads)? {
        let plain = timed(&reads, (&axis, clock), &look, None)?;
        let lent = timed(&reads, (&axis, clock), &look, Some(LaneRows { index: &lent, max: FOLD_ROWS, open: false }))?;
        let change = (lent.0 / plain.0 - 1.0) * 100.0;
        println!(
            "{per_px:>9.0}  {span_s:>8.3} s | {:.3} | {:.3} | {change:+.1} %{}",
            plain.0,
            lent.0,
            overlaps(&plain.1)
        );
    }
    let walk = walk_all(&reads, None)?;
    println!("forced walk of the bus, never made for a lane without overlaps: {walk}");
    pieces_track()
}

/// The pieces' track: the walks into rows, then the lane in one row, packed and keyed.
fn pieces_track() -> Res<()> {
    let start = Instant::now();
    let run = pieces::run(PIECE_ITEMS, 7)?;
    let reads = run.reads()?;
    println!(
        "== the pieces of a screen, {} spans of {} pieces written in {:.1} s",
        run.len(),
        pieces::PIECES,
        start.elapsed().as_secs_f64()
    );
    let key = |o: u64, _: u32, out: &mut String| -> Result<Keyed, StoreError> {
        let has = reads.with_payload(o, |p| pieces::key_of(p).map(|k| out.push_str(k)).is_some())?;
        Ok(Keyed::from(has.unwrap_or(false)))
    };
    let packed = walk_all(&reads, None)?;
    let keyed = walk_all(&reads, Some(&key))?;
    println!("walk, packed: {packed}");
    println!("walk, keyed: {keyed}");
    let look = |o: u64, _: u32, out: &mut Texts| piece_label(&reads, o, out);
    println!("items/pt      window | one row, overlapping | packed, folded at {FOLD_ROWS} | keyed, folded at {FOLD_ROWS}");
    let clock = run.clock();
    for (per_px, span_s, axis) in windows(&run, &reads)? {
        let plain = timed(&reads, (&axis, clock), &look, None)?;
        let p = timed(&reads, (&axis, clock), &look, Some(LaneRows { index: &packed.index, max: FOLD_ROWS, open: false }))?;
        let k = timed(&reads, (&axis, clock), &look, Some(LaneRows { index: &keyed.index, max: FOLD_ROWS, open: false }))?;
        println!(
            "{per_px:>9.0}  {span_s:>8.3} s | {:.3} | {:.3} ({} marks) | {:.3} ({} marks)",
            plain.0,
            p.0,
            p.1.marks.len(),
            k.0,
            k.1.marks.len()
        );
    }
    Ok(())
}

/// The windows of [ITEMS_PER_PX] the track of `reads` holds, each at a random start of a fixed seed.
fn windows(run: &EventsRun, reads: &JoinedReads<'_>) -> Res<Vec<(f64, f64, TimeAxis)>> {
    let clock = run.clock();
    let last = reads.len().checked_sub(1).ok_or("an empty track")?;
    let end_s = reads.get(last)?.ok_or("the last item")?.start as f64 / 1e9;
    let vp = Viewport::new(LANE_PX).ok_or("an empty viewport")?;
    let mut r = Rng::new(7);
    let mut out = Vec::new();
    for per_px in ITEMS_PER_PX {
        let want = per_px * LANE_PX;
        if want > run.len() as f64 {
            println!("{per_px:>9.0}  skipped: needs {want:.0} items, the track holds {}", run.len());
            continue;
        }
        let span_s = end_s * want / run.len() as f64;
        let start_s = r.unit() * (end_s - span_s);
        let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s))?;
        out.push((per_px, span_s, TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime)?));
    }
    Ok(out)
}

/// The median of warm layouts of the lane of `reads` over `axis` on `clock` in `rows`, and the lane.
fn timed(
    reads: &JoinedReads<'_>,
    (axis, clock): (&TimeAxis, &eventfull_time::Clock),
    look: &dyn Fn(u64, u32, &mut Texts),
    rows: Option<LaneRows<'_>>,
) -> Res<(f64, EventLane)> {
    let flags = FlagTable::default();
    let across_px = rows.map_or(LANE_ACROSS_PX, |r| LANE_ACROSS_PX.max(f64::from(r.shown()) * ROW_PX));
    let input = EventLaneInput {
        axis,
        clock,
        map: None,
        orientation: Orientation::Horizontal,
        across_px,
        flags: &flags,
        glyph: GroupGlyph::default(),
        scale: CountScale::default(),
        labels: true,
        width: &width,
        line_px: 14.0,
        look,
        shown_at: None,
        explain: false,
        rows,
    };
    // a lane kept across frames, as a widget keeps it: laid out again into the same value
    let mut lane = layout(reads, &input)?;
    let (median, _) = time(|| {
        std::hint::black_box(layout_into(reads, &input, None, &mut lane).ok());
    });
    Ok((ms(median), lane))
}

/// " (overlaps!)" for a lane that found overlapping items, else nothing.
fn overlaps(lane: &EventLane) -> &'static str {
    if lane.overlaps { " (overlaps!)" } else { "" }
}

/// A walk of a whole track into rows, as a widget walks it: [ROWS_WALK_DEFAULT] items a call.
struct Walk {
    index: RowIndex,
    calls: usize,
    total: Duration,
    slowest: Duration,
}

impl std::fmt::Display for Walk {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} rows, {:.1} ms in {} calls at a budget of {ROWS_WALK_DEFAULT}, the slowest {:.2} ms",
            self.index.rows(),
            ms(self.total),
            self.calls,
            ms(self.slowest)
        )
    }
}

/// Walks the track of `reads` into rows, by `key` where given, else packed.
fn walk_all(reads: &JoinedReads<'_>, key: Option<KeyOf<'_>>) -> Res<Walk> {
    let mut index = RowIndex::default();
    index.want();
    let (mut calls, mut total, mut slowest) = (0, Duration::ZERO, Duration::ZERO);
    loop {
        let t = Instant::now();
        let done = index.walk(EventLayers::One(reads), key)?;
        let took = t.elapsed();
        calls += 1;
        total += took;
        slowest = slowest.max(took);
        if done {
            return Ok(Walk { index, calls, total, slowest });
        }
    }
}
