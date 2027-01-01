//! The event lane's frame, timed: what a frame pays to lay out a 2000 point lane of an event track read through the
//! store, build its body's GPU instances, paint its texts with egui and tessellate them (E3, budget 2 ms), in every
//! regime of items per point; the GPU's upload and drawing are not in it (`gpu-lanes` has them).
//!
//! The track is a busy CAN bus (`eventfull_datagen::can::busy`): bursts every 2 ms of about 12 frames, a CRC error
//! in 20 000; [EVENTS_DEFAULT] of them, so the window of the densest case fits. Windows: [ITEMS_PER_PX] items a
//! point, from single frames to whole summary blocks, each at a random start of a fixed seed, both orientations, each
//! group glyph; the median of up to [FRAMES] layouts alone, of the painter's egui frame and of its tessellation, the
//! median and the slowest of whole frames, and the segments read. Labels are on; the layout takes their widths as 6.5
//! points a character, the painter lays them out in the theme's fonts. The decoder reads each labelled frame's
//! payload, as the widget's does. The cold column is the layout alone, the first on a reader just opened. Warm, a
//! lane is laid out again into the value it keeps, as a widget does; each case counts the allocations of one such
//! layout alone, of the store's read alone and of a whole frame.

use eventfull_time::push_fmt;
use std::time::{Duration, Instant};

use egui::vec2;
use eventfull_datagen::Rng;
use eventfull_datagen::can::busy;
use eventfull_samples::can::{CATEGORY_SHIFT, CATEGORY_WIDTH, FLAG_ERROR, FLAG_NAMES, FLAG_WARNING, item, stream, write_labels_of};
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Theme;
use eventfull_view::events::{CategoryBits, CountScale, EventLane, EventLaneInput, FlagMasks, FlagTable, GroupGlyph, layout, layout_into};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use crate::allocs;
use crate::painting::Painting;
use crate::timing::{FRAMES, frame_text, ms, time};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Items in the track unless the command line asks for another count: the densest case's window and a margin.
const EVENTS_DEFAULT: usize = 120_000_000;
/// The lane's length, in points.
const LANE_PX: f64 = 2000.0;
/// The frame budget of a lane: layout, painting and tessellation.
const BUDGET: Duration = Duration::from_millis(2);
/// Fresh readers a case's cold frame is timed on: the first layout after opening the run, nothing parsed yet.
const COLD_FRAMES: usize = 5;
/// The windows timed, by the items they hold per point of the lane: single items, merged items, a leaf block of 2048
/// items a point and the summaries above it.
const ITEMS_PER_PX: [f64; 7] = [1.0, 10.0, 100.0, 500.0, 2000.0, 5000.0, 50_000.0];

fn width(text: &str) -> f64 {
    text.chars().count() as f64 * 6.5
}

/// Writes a track of `events` items, [EVENTS_DEFAULT] when none, then times the layouts and prints a line per case.
pub fn run(events: Option<usize>) -> Res<()> {
    let start = Instant::now();
    let run = stream(
        busy(10, FloatSecs::of(0.002), 12.0, 0.000_05)
            .take(events.unwrap_or(EVENTS_DEFAULT))
            .map(|f| item(&f)),
    )?;
    let reads = run.reads()?;
    let painting = Painting::new(&Theme::LIGHT)?;
    let clock = run.clock();
    let last = reads.len().checked_sub(1).ok_or("an empty track")?;
    let end_s = reads.get(last)?.ok_or("the last item")?.start as f64 / 1e9;
    println!(
        "== event lane frame, {} events over {end_s:.0} s written in {:.1} s; {LANE_PX} points, medians of layout+paint+tessellate=frame/slowest frame of up to {FRAMES} (ms), segments read",
        run.len(),
        start.elapsed().as_secs_f64()
    );
    let flags = FlagTable::named(&FLAG_NAMES, FlagMasks { error: FLAG_ERROR, warning: FLAG_WARNING })
        .and_then(|t| t.with_category(CategoryBits { shift: CATEGORY_SHIFT, width: CATEGORY_WIDTH }))?;
    let look = |o: u64, _: u32, out: &mut eventfull_view::Texts| {
        // an item whose payload does not read has no label
        write_labels_of(&reads, o, |t| out.list_fmt(t)).unwrap_or(());
    };
    let vp = Viewport::new(LANE_PX).ok_or("an empty viewport")?;
    let mut r = Rng::new(7);
    let (mut worst, mut worst_cold): (f64, f64) = (0.0, 0.0);
    println!("items/pt      window      items  store | horizontal A B C | vertical A B C | cold horizontal A");
    for per_px in ITEMS_PER_PX {
        let want = per_px * LANE_PX;
        if want > run.len() as f64 {
            println!("{per_px:>9.0}  skipped: needs {want:.0} items, the track holds {}", run.len());
            continue;
        }
        let span_s = end_s * want / run.len() as f64;
        let start_s = r.unit() * (end_s - span_s);
        let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s))?;
        let axis = TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime)?;
        // the store's segments at a point's window alone: what the lane's reads cost at least
        let t0 = (start_s * 1e9) as i64;
        let range = TickSpan::new(Tick(t0), Tick(t0 + (span_s * 1e9) as i64)).ok_or("an empty window")?;
        let items = reads.lower_bound(range.end().0)? - reads.lower_bound(t0)?;
        let mut line = format!("{per_px:>9.0}  {span_s:>10.4} s  {items:>9}");
        let (mut warm_allocs, mut layout_allocs) = (Vec::new(), Vec::new());
        let window = (span_s * 1e9 / LANE_PX) as u64;
        let mut n = 0;
        let (median, slowest) = time(|| {
            n = reads.segments(range, window).map_or(0, |s| s.filter_map(Result::ok).count());
        });
        let (median, slowest) = (ms(median), ms(slowest));
        let store_allocs = allocs::count(|| {
            n = reads.segments(range, window).map_or(0, |s| s.filter_map(Result::ok).count());
        });
        push_fmt!(line, "  store {median:.3}/{slowest:.3} {n} |");
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            for glyph in [GroupGlyph::Histogram, GroupGlyph::Block, GroupGlyph::Hatched] {
                let input = EventLaneInput {
                    axis: &axis,
                    clock,
                    map: None,
                    orientation: o,
                    across_px: if o == Orientation::Horizontal { 40.0 } else { 110.0 },
                    flags: &flags,
                    glyph,
                    scale: CountScale::default(),
                    labels: true,
                    width: &width,
                    line_px: 14.0,
                    look: &look,
                    shown_at: None,
                    explain: false,
                    rows: None,
                };
                // a lane kept across frames, as a widget keeps it: laid out again into the same value
                let mut lane = layout(&reads, &input)?;
                let (layout, _) = time(|| {
                    std::hint::black_box(layout_into(&reads, &input, None, &mut lane).ok());
                });
                // one more warm layout alone, counted: the layout and the store reads it makes
                layout_allocs.push(allocs::count(|| {
                    std::hint::black_box(layout_into(&reads, &input, None, &mut lane).ok());
                }));
                let size = match o {
                    Orientation::Horizontal => vec2(LANE_PX as f32, input.across_px as f32),
                    Orientation::Vertical => vec2(input.across_px as f32, LANE_PX as f32),
                };
                let mut painted = Vec::new();
                let mut kept = EventLane::default();
                let mut draw = || {
                    layout_into(&reads, &input, None, &mut kept)
                        .ok()
                        .map(|()| painting.lane(size, o, Body::Events(&kept)))
                };
                let frame = time(|| painted.extend(draw()));
                // one more warm frame, counted: layout, painting and tessellation together
                warm_allocs.push(allocs::count(|| {
                    draw();
                }));
                worst = worst.max(ms(frame.0));
                let cut = if lane.truncated_at.is_some() { " cut" } else { "" };
                push_fmt!(line, "  {} {}{cut}", frame_text(layout, &painted, frame), lane.segments_read);
            }
        }
        // cold: the first frame on a reader just opened, the histogram glyph across
        let mut cold = Vec::with_capacity(COLD_FRAMES);
        let mut cold_allocs = Vec::with_capacity(COLD_FRAMES);
        for _ in 0..COLD_FRAMES {
            let reader = run.reopen()?;
            let fresh = eventfull_store::JoinedReads::new(run.run(), reader.event_reads(run.track())?, None);
            // the decoder reads through the new reader too, as a frame after opening the run does
            let look = |o: u64, _: u32, out: &mut eventfull_view::Texts| {
                // an item whose payload does not read has no label
                write_labels_of(&fresh, o, |t| out.list_fmt(t)).unwrap_or(());
            };
            let input = EventLaneInput {
                axis: &axis,
                clock,
                map: None,
                orientation: Orientation::Horizontal,
                across_px: 40.0,
                flags: &flags,
                glyph: GroupGlyph::Histogram,
                scale: CountScale::default(),
                labels: true,
                width: &width,
                line_px: 14.0,
                look: &look,
                shown_at: None,
                explain: false,
                rows: None,
            };
            let t = Instant::now();
            cold_allocs.push(allocs::count(|| {
                std::hint::black_box(layout(&fresh, &input).ok());
            }));
            cold.push(t.elapsed().as_secs_f64() * 1e3);
        }
        cold.sort_by(f64::total_cmp);
        let cold_allocs = allocs::median(cold_allocs);
        let (median, slowest) = (cold.get(cold.len() / 2).copied().unwrap_or_default(), cold.last().copied().unwrap_or_default());
        worst_cold = worst_cold.max(median);
        push_fmt!(line, " | {median:.3}/{slowest:.3}");
        println!("{line}");
        let warm: Vec<String> = warm_allocs.iter().map(ToString::to_string).collect();
        let laid: Vec<String> = layout_allocs.iter().map(|a| a.count.to_string()).collect();
        println!(
            "{:>34}  allocs warm (A B C, horizontal then vertical): layout alone {} | store read {store_allocs}",
            "",
            laid.join(" ")
        );
        println!("{:>34}  allocs a frame, warm: {} | cold horizontal A layout: {cold_allocs}", "", warm.join(", "));
    }
    println!(
        "worst median frame {worst:.3} ms warm against a budget of {} ms; cold, the first layout on a new reader, worst median {worst_cold:.3} ms",
        ms(BUDGET)
    );
    Ok(())
}
