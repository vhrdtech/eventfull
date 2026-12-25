//! The series lane's frame, timed: what a frame pays to lay out a 2000 point lane of a long series track read through
//! the store, build its body's GPU instances, paint its texts with egui and tessellate them (E4, budget 3 ms); the
//! GPU's upload and drawing are not in it (`gpu-lanes` has them).
//!
//! The track is frame 4's phase currents without a restart (`eventfull_samples::series::long_phase_run`): three
//! `i16` channels at 48 kHz for [SPAN_DEFAULT], about 1 GB an hour, written into a folder in the scratch
//! folder and deleted after. Windows: the whole run, then zooms by 100 down to a few samples, each at a random start
//! of a fixed seed; both orientations, channels overlaid and in lanes; the median of up to
//! [FRAMES](crate::timing::FRAMES) layouts alone, of the painter's egui frame and of its tessellation, and the median
//! and the slowest of whole frames. The store's column reads what the lane reads alone: its columns of the summary
//! level it picked, or the samples. A case whose frame is over budget fails the run.

use eventfull_time::push_fmt;
use std::path::Path;
use std::time::{Duration, Instant};

use egui::vec2;
use eventfull_datagen::Rng;
use eventfull_datagen::series::PHASE_RATE_HZ;
use eventfull_samples::series::long_phase_run;
use eventfull_store::SeriesColumns;
use eventfull_time::{AxisAnchor, Clock, FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Theme;
use eventfull_view::series::{Channels, SeriesLane, SeriesLaneInput, SeriesTrack, ValueAxisState, layout, layout_into};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use crate::allocs;
use crate::painting::Painting;
use crate::timing::{frame_text, ms, time};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// The samples' length unless the command line asks for another: 10 hours.
const SPAN_DEFAULT: FloatSecs = FloatSecs::of(10.0 * 3600.0);
/// The lane's length, in points.
const LANE_PX: f64 = 2000.0;
/// The frame budget of a lane: layout, painting and tessellation.
const BUDGET: Duration = Duration::from_millis(3);
/// Each window is this many times shorter than the one before.
const ZOOM_STEP: f64 = 100.0;
/// Windows timed: the whole run and this many zooms in.
const ZOOMS: i32 = 4;
/// Fresh readers a case's cold frame is counted on.
const COLD_FRAMES: usize = 3;
/// The lane's thickness across: frame 4's horizontal lane, and a column of three lanes.
const ACROSS_H_PX: f64 = 72.0;
const ACROSS_V_PX: f64 = 150.0;

/// The input of a lane of `clock`'s phase currents over `axis`, `across` points thick.
pub(crate) fn lane_input<'a>(
    (axis, clock): (&'a TimeAxis, &'a Clock),
    (orientation, across_px): (Orientation, f64),
    channels: Channels,
    value: &'a ValueAxisState,
) -> SeriesLaneInput<'a> {
    SeriesLaneInput {
        budget: Default::default(),
        digits: eventfull_view::series::Digits::DEFAULT,
        digits_from: eventfull_view::series::DigitsFrom::Span,
        width: eventfull_view::series::NumberWidth::Natural,
        readout: eventfull_view::series::CursorReadout::Held,
        end: None,
        axis,
        clock,
        map: None,
        orientation,
        across_px,
        channels,
        unit: "A".into(),
        names: &[],
        value,
        cursor: None,
        hover: None,
        wrap: None,
    }
}

/// Writes a run of `span`, [SPAN_DEFAULT] when none, in a folder in `scratch`, then times the layouts and prints a
/// line per window.
pub fn run(scratch: &Path, span: Option<FloatSecs>) -> Res<()> {
    let start = Instant::now();
    let span = span.unwrap_or(SPAN_DEFAULT);
    let run = long_phase_run(scratch, 4, span)?;
    let written_s = start.elapsed().as_secs_f64();
    let track = SeriesTrack::open(run.chain(), run.track())?;
    let clock = run.clock();
    let end_s = span.get();
    let rate = f64::from(PHASE_RATE_HZ);
    let painting = Painting::new(&Theme::LIGHT)?;
    println!(
        "== series lane frame, {} channels at {PHASE_RATE_HZ} Hz over {end_s:.0} s written in {written_s:.1} s; {LANE_PX} points, medians of layout+paint+tessellate=frame/slowest frame (ms), nodes or samples read",
        run.channels()
    );
    let vp = Viewport::new(LANE_PX).ok_or("an empty viewport")?;
    let mut r = Rng::new(7);
    let mut worst: f64 = 0.0;
    let mut over = 0;
    for z in 0..=ZOOMS {
        let span_s = end_s / ZOOM_STEP.powi(z);
        let start_s = if z == 0 { 0.0 } else { r.unit() * (end_s - span_s) };
        let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(start_s), FloatSecs::of(span_s))?;
        let axis = TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime)?;
        let mut line = format!("{span_s:>12.6} s");
        let mut store = None;
        let mut warm_allocs = Vec::new();
        let mut layout_allocs = Vec::new();
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            for channels in [Channels::Overlay, Channels::Lanes] {
                let across = if o == Orientation::Horizontal { ACROSS_H_PX } else { ACROSS_V_PX };
                let value = ValueAxisState::default();
                let input = lane_input((&axis, clock), (o, across), channels, &value);
                // one lane laid out again each frame, as an app keeps it
                let mut kept = SeriesLane::default();
                layout_into(run.chain(), &track, &input, &mut kept)?;
                let lane = kept.clone();
                let (layout, _) = time(|| {
                    std::hint::black_box(layout_into(run.chain(), &track, &input, &mut kept).ok());
                });
                // the layout alone, its store reads in it
                layout_allocs.push(allocs::count(|| {
                    std::hint::black_box(layout_into(run.chain(), &track, &input, &mut kept).ok());
                }));
                let size = match o {
                    Orientation::Horizontal => vec2(LANE_PX as f32, across as f32),
                    Orientation::Vertical => vec2(across as f32, LANE_PX as f32),
                };
                let mut painted = Vec::new();
                let mut draw = || {
                    layout_into(run.chain(), &track, &input, &mut kept)
                        .ok()
                        .map(|()| painting.lane(size, o, Body::Series(&kept)))
                };
                let frame = time(|| painted.extend(draw()));
                // one more warm frame, counted: layout, painting and tessellation together
                warm_allocs.push(allocs::count(|| {
                    draw();
                }));
                let median = frame.0;
                worst = worst.max(ms(median));
                let verdict = if median <= BUDGET {
                    ""
                } else {
                    over += 1;
                    " OVER BUDGET"
                };
                let cut = if lane.truncated_at.is_some() { " cut" } else { "" };
                let read = match lane.level {
                    Some(l) => format!("L{l} {}", lane.nodes_read),
                    None => format!("raw {}", lane.samples_read),
                };
                push_fmt!(line, "  {} {read}{cut}{verdict}", frame_text(layout, &painted, frame));
                store.get_or_insert(lane.level);
            }
        }
        // the first layout on a reader just opened (horizontal overlay), its `SeriesTrack::open` in it
        let mut cold_allocs = Vec::with_capacity(COLD_FRAMES);
        for _ in 0..COLD_FRAMES {
            let fresh = run.reopen()?;
            let input = SeriesLaneInput {
                budget: Default::default(),
                digits: eventfull_view::series::Digits::DEFAULT,
                digits_from: eventfull_view::series::DigitsFrom::Span,
                width: eventfull_view::series::NumberWidth::Natural,
                readout: eventfull_view::series::CursorReadout::Held,
                end: None,
                axis: &axis,
                clock,
                map: None,
                orientation: Orientation::Horizontal,
                across_px: ACROSS_H_PX,
                channels: Channels::Overlay,
                unit: "A".into(),
                names: &[],
                value: &Default::default(),
                cursor: None,
                hover: None,
                wrap: None,
            };
            cold_allocs.push(allocs::count(|| {
                if let Ok(t) = SeriesTrack::open(fresh.chain_of(run.track()), run.track()) {
                    std::hint::black_box(layout(fresh.chain_of(run.track()), &t, &input).ok());
                }
            }));
        }
        let warm: Vec<String> = warm_allocs.iter().map(ToString::to_string).collect();
        let laid: Vec<String> = layout_allocs.iter().map(ToString::to_string).collect();
        let allocs_line = format!(
            "{:>16}  allocs warm (horizontal overlay, lanes, vertical overlay, lanes): layout {} | frame {} | cold horizontal overlay layout: {}",
            "",
            laid.join(", "),
            warm.join(", "),
            allocs::median(cold_allocs)
        );
        // what the lane's reads cost alone: its columns of its level's nodes, or its samples, over the window
        let samples = (start_s * rate).floor() as u64..((start_s + span_s) * rate).ceil() as u64 + 1;
        let (mut columns, mut buf) = (SeriesColumns::default(), Vec::<i16>::new());
        let summaries = store.flatten().is_some();
        let mut read = || {
            if summaries {
                let r = run.chain().series_columns_into(run.track(), samples.clone(), LANE_PX as usize, &mut columns);
                std::hint::black_box(r.ok());
            } else {
                let r = run.chain().visit_samples(run.track(), Some(samples.clone()), &mut buf, |_, s, _| {
                    std::hint::black_box(s);
                });
                std::hint::black_box(r.ok());
            }
        };
        let (median, slowest) = time(&mut read);
        let (median, slowest) = (ms(median), ms(slowest));
        let read_allocs = allocs::count(read);
        push_fmt!(line, "  | store {median:.3}/{slowest:.3} {read_allocs}");
        println!("{line}");
        println!("{allocs_line}");
    }
    println!("columns: the lane horizontal overlay, lanes, vertical overlay, lanes; then the store's read alone");
    let budget = ms(BUDGET);
    println!("worst median frame {worst:.3} ms against a budget of {budget} ms");
    if over > 0 {
        return Err(format!("{over} cases over the {budget} ms budget").into());
    }
    Ok(())
}
