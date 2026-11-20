//! The series row's frame, timed: what a frame pays to lay out a 2000 point row of a long series track read through
//! the store, paint it with egui and tessellate it (E4, budget 3 ms); the GPU's upload and drawing are not in it
//! (`gpu-rows` has them).
//!
//! The track is frame 4's phase currents without a restart (`eventfull_samples::series::long_phase_run`): three
//! `i16` channels at 48 kHz for [HOURS_DEFAULT] hours, about 1 GB an hour, written into a folder in the scratch
//! folder and deleted after. Windows: the whole run, then zooms by 100 down to a few samples, each at a random start
//! of a fixed seed; both orientations, channels overlaid and in lanes; the median of up to
//! [FRAMES](crate::timing::FRAMES) layouts alone, of the painter's egui frame and of its tessellation, and the median
//! and the slowest of whole frames. The store's column reads what the row reads alone: its columns of the summary
//! level it picked, or the samples. A case whose frame is over budget fails the run.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Instant;

use egui::vec2;
use eventfull_datagen::Rng;
use eventfull_datagen::series::PHASE_RATE_HZ;
use eventfull_samples::series::long_phase_run;
use eventfull_time::{AxisAnchor, Tick};
use eventfull_timeline::series;
use eventfull_timeline::theme::Theme;
use eventfull_view::series::{Channels, SeriesRowInput, SeriesTrack, layout};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, TimeAxis, Viewport, Window};

use crate::painting::Painting;
use crate::timing::{frame_text, time};

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// Hours of samples unless the command line asks for another length.
const HOURS_DEFAULT: f64 = 10.0;
/// The row's length, in points.
const ROW_PX: f64 = 2000.0;
/// The frame budget of a row: layout, painting and tessellation, in milliseconds.
const BUDGET_MS: f64 = 3.0;
/// Each window is this many times shorter than the one before.
const ZOOM_STEP: f64 = 100.0;
/// Windows timed: the whole run and this many zooms in.
const ZOOMS: i32 = 4;
/// The row's thickness across: frame 4's horizontal row, and a column of three lanes.
const ACROSS_H_PX: f64 = 72.0;
const ACROSS_V_PX: f64 = 150.0;

/// Writes a run of `hours` hours, [HOURS_DEFAULT] when none, in a folder in `scratch`, then times the layouts and
/// prints a line per window.
pub fn run(scratch: &Path, hours: Option<f64>) -> Res<()> {
    let start = Instant::now();
    let hours = hours.unwrap_or(HOURS_DEFAULT);
    let run = long_phase_run(scratch, 4, hours)?;
    let written_s = start.elapsed().as_secs_f64();
    let track = SeriesTrack::open(run.chain(), run.track())?;
    let clock = run.clock();
    let end_s = hours * 3600.0;
    let rate = f64::from(PHASE_RATE_HZ);
    let painting = Painting::new(Theme::LIGHT)?;
    println!(
        "== series row frame, {} channels at {PHASE_RATE_HZ} Hz over {end_s:.0} s written in {written_s:.1} s; {ROW_PX} points, medians of layout+paint+tessellate=frame/slowest frame (ms), nodes or samples read",
        run.channels()
    );
    let vp = Viewport::new(ROW_PX).ok_or("an empty viewport")?;
    let mut r = Rng::new(7);
    let mut worst: f64 = 0.0;
    let mut over = 0;
    for z in 0..=ZOOMS {
        let span_s = end_s / ZOOM_STEP.powi(z);
        let start_s = if z == 0 { 0.0 } else { r.unit() * (end_s - span_s) };
        let w = Window::new(AxisAnchor::new(clock.key(), Tick(0)), start_s, span_s)?;
        let axis = TimeAxis::new(clock, w, vp, NO_SPANS, IdleMode::TrueTime)?;
        let mut line = format!("{span_s:>12.6} s");
        let mut store = None;
        for o in [Orientation::Horizontal, Orientation::Vertical] {
            for channels in [Channels::Overlay, Channels::Lanes] {
                let input = SeriesRowInput {
                    axis: &axis,
                    clock,
                    orientation: o,
                    across_px: if o == Orientation::Horizontal { ACROSS_H_PX } else { ACROSS_V_PX },
                    channels,
                    unit: "A",
                    cursor: None,
                };
                let row = layout(run.chain(), &track, &input)?;
                let (layout_ms, _) = time(|| {
                    std::hint::black_box(layout(run.chain(), &track, &input).ok());
                });
                let across = if o == Orientation::Horizontal { ACROSS_H_PX } else { ACROSS_V_PX };
                let size = match o {
                    Orientation::Horizontal => vec2(ROW_PX as f32, across as f32),
                    Orientation::Vertical => vec2(across as f32, ROW_PX as f32),
                };
                let mut painted = Vec::new();
                let frame = time(|| {
                    if let Ok(row) = layout(run.chain(), &track, &input) {
                        painted.push(painting.frame(size, |p, body, theme| series::paint(p, body, o, theme, &row)));
                    }
                });
                let median = frame.0;
                worst = worst.max(median);
                let verdict = if median <= BUDGET_MS {
                    ""
                } else {
                    over += 1;
                    " OVER BUDGET"
                };
                let cut = if row.truncated_at.is_some() { " cut" } else { "" };
                let read = match row.level {
                    Some(l) => format!("L{l} {}", row.nodes_read),
                    None => format!("raw {}", row.samples_read),
                };
                write!(line, "  {} {read}{cut}{verdict}", frame_text(layout_ms, &painted, frame)).expect("writing to a String cannot fail");
                store.get_or_insert(row.level);
            }
        }
        // what the row's reads cost alone: its columns of its level's nodes, or its samples, over the window
        let samples = (start_s * rate).floor() as u64..((start_s + span_s) * rate).ceil() as u64 + 1;
        let (median, slowest) = match store.flatten() {
            Some(_) => time(|| {
                std::hint::black_box(run.chain().series_columns(run.track(), samples.clone(), ROW_PX as usize).ok());
            }),
            None => time(|| {
                std::hint::black_box(run.chain().samples::<i16>(run.track(), Some(samples.clone())).ok());
            }),
        };
        write!(line, "  | store {median:.3}/{slowest:.3}").expect("writing to a String cannot fail");
        println!("{line}");
    }
    println!("columns: the row horizontal overlay, lanes, vertical overlay, lanes; then the store's read alone");
    println!("worst median frame {worst:.3} ms against a budget of {BUDGET_MS} ms");
    if over > 0 {
        return Err(format!("{over} cases over the {BUDGET_MS} ms budget").into());
    }
    Ok(())
}
