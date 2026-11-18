//! The event row's layout, timed: what a frame pays to lay out a 2000 point row of a 10 M event track read through
//! the store (E3, budget 2 ms).
//!
//! The track is a busy CAN bus (`eventfull_datagen::can::busy`): bursts every 2 ms of about 12 frames, a CRC error
//! in 20 000. Windows: the whole run, then zooms by 100 down to single frames, each at a random start of a fixed
//! seed, both orientations, each group glyph; the median and the slowest of [FRAMES] layouts, and the segments
//! read. Labels are on and their widths are 6.5 points a character, so no font is involved; the decoder reads each
//! labelled frame's payload, as the widget's does.

use std::time::Instant;

use eventfull_datagen::Rng;
use eventfull_datagen::can::busy;
use eventfull_samples::can::{CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, item, name_of, stream};
use eventfull_time::{AxisAnchor, Tick, TickSpan};
use eventfull_view::events::{CategoryBits, EventRowInput, FlagMasks, FlagTable, GroupGlyph, layout};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Items in the track unless the command line asks for another count.
const EVENTS_DEFAULT: usize = 10_000_000;
/// The row's length, in points.
const ROW_PX: f64 = 2000.0;
/// Layouts timed per case, at most.
const FRAMES: usize = 200;
/// ... and at least this many, once a case has taken [CASE_S_MAX].
const FRAMES_MIN: usize = 5;
/// The time a case takes before it stops at [FRAMES_MIN] layouts, seconds.
const CASE_S_MAX: f64 = 1.0;
/// The frame budget of a layout, in milliseconds.
const BUDGET_MS: f64 = 2.0;
/// Each window is this many times shorter than the one before.
const ZOOM_STEP: f64 = 100.0;
/// Windows timed: the whole run and this many zooms in.
const ZOOMS: i32 = 4;

/// The median and the slowest of [FRAMES] runs of `f`, fewer past [CASE_S_MAX], in milliseconds.
fn time(mut f: impl FnMut()) -> (f64, f64) {
    let case = Instant::now();
    let mut t = Vec::with_capacity(FRAMES);
    while t.len() < FRAMES && (t.len() < FRAMES_MIN || case.elapsed().as_secs_f64() < CASE_S_MAX) {
        let start = Instant::now();
        f();
        t.push(start.elapsed().as_secs_f64() * 1e3);
    }
    t.sort_by(f64::total_cmp);
    (t.get(t.len() / 2).copied().unwrap_or_default(), t.last().copied().unwrap_or_default())
}

fn width(text: &str) -> f64 {
    text.chars().count() as f64 * 6.5
}

/// Writes a track of `events` items, [EVENTS_DEFAULT] when none, then times the layouts and prints a line per case.
pub fn run(events: Option<usize>) -> Res<()> {
    let start = Instant::now();
    let run = stream(busy(10, 0.002, 12.0, 0.000_05).take(events.unwrap_or(EVENTS_DEFAULT)).map(|f| item(&f)))?;
    let reads = run.reads()?;
    let clock = run.clock();
    let last = reads.len().checked_sub(1).ok_or("an empty track")?;
    let end_s = reads.get(last)?.ok_or("the last item")?.start as f64 / 1e9;
    println!(
        "== event row layout, {} events over {end_s:.0} s written in {:.1} s; {ROW_PX} points, median / slowest of up to {FRAMES} (ms), segments read",
        run.len(),
        start.elapsed().as_secs_f64()
    );
    let flags = FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
        .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))?;
    let look = |o: u64, _: u32| name_of(&reads, o).map_or_else(|_| Vec::new(), |n| n.labels);
    let vp = Viewport::new(ROW_PX).ok_or("an empty viewport")?;
    let mut r = Rng::new(7);
    let mut worst: f64 = 0.0;
    for z in 0..=ZOOMS {
        let span_s = end_s / ZOOM_STEP.powi(z);
        let start_s = if z == 0 { 0.0 } else { r.unit() * (end_s - span_s) };
        let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), start_s, span_s)?;
        let axis = TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime)?;
        let mut line = format!("{span_s:>12.6} s");
        // the store's segments at a point's window alone: what the row's reads cost at least
        let t0 = (start_s * 1e9) as i64;
        let range = TickSpan::new(Tick(t0), Tick(t0 + (span_s * 1e9) as i64)).ok_or("an empty window")?;
        let window = (span_s * 1e9 / ROW_PX) as u64;
        let mut n = 0;
        let (median, slowest) = time(|| {
            n = reads.segments(range, window).map_or(0, |s| s.filter_map(Result::ok).count());
        });
        line.push_str(&format!("  store {median:.3}/{slowest:.3} {n} |"));
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            for glyph in [GroupGlyph::Histogram, GroupGlyph::Block, GroupGlyph::Hatched] {
                let input = EventRowInput {
                    axis: &axis,
                    clock,
                    orientation: o,
                    across_px: if o == Orientation::Horizontal { 40.0 } else { 110.0 },
                    flags: &flags,
                    glyph,
                    labels: true,
                    width: &width,
                    line_px: 14.0,
                    look: &look,
                };
                let row = layout(&reads, &input)?;
                let (median, slowest) = time(|| {
                    std::hint::black_box(layout(&reads, &input).ok());
                });
                worst = worst.max(median);
                let cut = if row.truncated_at.is_some() { " cut" } else { "" };
                line.push_str(&format!("  {median:.3}/{slowest:.3} {}{cut}", row.segments_read));
            }
        }
        println!("{line}");
    }
    println!("columns: the store's segments alone, then the row horizontal A B C, vertical A B C");
    println!("worst median {worst:.3} ms against a budget of {BUDGET_MS} ms");
    Ok(())
}
