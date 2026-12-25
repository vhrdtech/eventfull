//! The time ruler's layout, timed: what a frame pays to lay out frame 12's ruler (E2, budget 0.2 ms).
//!
//! - styles: a 2000 point ruler with cursor, selection and two markers, each style, both orientations, at frame 12's
//!   five zooms; the median and the slowest of [FRAMES] layouts.
//! - idle: 100 s in true time with 100 000 idle and 100 000 data stretches: the bisection and the spine's merge;
//!   then the folded axis built over the same idle stretches.
//!
//! Label widths are 6.5 points a character, as the view's tests measure them, so no font is involved.

use eventfull_time::push_fmt;
use std::time::{Duration, Instant};

use eventfull_time::{AxisAnchor, Clock, ClockKey, ClockOrigin, FloatSecs, Rate, Tick, TickSpan};
use eventfull_view::ruler::{self, DateStyle, LabelFit, OffsetReference, RulerInput, RulerStyle};
use eventfull_view::{IdleMode, NO_SPANS, Orientation, Spans, TimeAxis, Viewport, Window};
use exact_units::Magnitude;

use crate::timing::ms;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

/// 18 Nov 2026 12:03:14 UTC in ns since the Unix epoch, plus frame 1's cursor.
const CURSOR: i64 = 1_795_003_394_452_837_400;
/// Frame 12's five spans.
const SPANS: [f64; 5] = [540.0, 24.0, 0.18, 0.0026, 0.000_034];
/// Layouts timed per case.
const FRAMES: usize = 2000;
/// The frame budget of a layout.
const BUDGET: Duration = Duration::from_micros(200);

fn width(text: &str, bold: bool) -> f64 {
    text.chars().count() as f64 * if bold { 7.0 } else { 6.5 }
}

fn span(a: i64, b: i64) -> Res<TickSpan> {
    TickSpan::new(Tick(a), Tick(b)).ok_or_else(|| "an empty span".into())
}

/// The median and the slowest of [FRAMES] layouts, in milliseconds.
fn time(axis: &TimeAxis, input: &RulerInput, fit: &LabelFit) -> (f64, f64) {
    let mut t: Vec<f64> = (0..FRAMES)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(ruler::layout(axis, input, fit));
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    t.sort_by(f64::total_cmp);
    (t[t.len() / 2], t[t.len() - 1])
}

/// Times the ruler's layout and prints a line per case.
pub fn run() -> Res<()> {
    let clock = Clock::with_tick_resolution(ClockKey(1), ClockOrigin::UnixEpoch, Rate::new(Magnitude::pow10(9)), "host".to_owned())?;
    let mut worst: f64 = 0.0;
    println!("== ruler layout, 2000 points, median / slowest of {FRAMES} (ms)");
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let fit = LabelFit::new(o, &width);
        for style in RulerStyle::ALL {
            let mut line = format!("{:<10} {}", format!("{o:?}"), style.letter());
            for span_s in SPANS {
                let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(CURSOR)), FloatSecs::of(-0.55 * span_s), FloatSecs::of(span_s))?;
                let axis = TimeAxis::new(&clock, w, Viewport::new(2000.0).ok_or("an empty viewport")?, NO_SPANS, IdleMode::Folded)?;
                let k = |f: f64| (f * span_s * 1e9) as i64;
                let markers = [(Tick(CURSOR - k(0.33)), 1), (Tick(CURSOR + k(0.06)), 2)];
                let input = RulerInput {
                    style,
                    clock: &clock,
                    cursor: Some(Tick(CURSOR)),
                    selection: Some(span(CURSOR - k(0.079), CURSOR + k(0.0385))?),
                    markers: &markers,
                    data: NO_SPANS,
                    idle: NO_SPANS,
                    reference: OffsetReference::CursorElseStart,
                    played_from: None,
                    looping: false,
                    date: DateStyle::default(),
                    wall_zero: None,
                    extent: eventfull_view::HeldExtent::default(),
                };
                let (median, slowest) = time(&axis, &input, &fit);
                worst = worst.max(median);
                push_fmt!(line, "  {median:.3}/{slowest:.3}");
            }
            println!("{line}");
        }
    }
    let base = CURSOR - 452_837_400;
    let idle: Spans = (0..100_000i64)
        .map(|k| span(base + k * 1_000_000, base + k * 1_000_000 + 500_000))
        .collect::<Res<_>>()?;
    let data: Spans = (0..100_000i64)
        .map(|k| span(base + k * 1_000_000 + 500_000, base + k * 1_000_000 + 999_000))
        .collect::<Res<_>>()?;
    let w = Window::new(AxisAnchor::new(ClockKey(1), Tick(base)), FloatSecs::of(0.0), FloatSecs::of(100.0))?;
    let axis = TimeAxis::new(&clock, w, Viewport::new(2000.0).ok_or("an empty viewport")?, &idle, IdleMode::TrueTime)?;
    let input = RulerInput {
        style: RulerStyle::Instrument,
        clock: &clock,
        cursor: None,
        selection: None,
        markers: &[],
        data: &data,
        idle: &idle,
        reference: OffsetReference::CursorElseStart,
        played_from: None,
        looping: false,
        date: DateStyle::default(),
        wall_zero: None,
        extent: eventfull_view::HeldExtent::default(),
    };
    let (median, slowest) = time(&axis, &input, &LabelFit::new(Orientation::Horizontal, &width));
    println!("true time, 100 000 idle and data stretches: {median:.3}/{slowest:.3}");
    let vp = Viewport::new(2000.0).ok_or("an empty viewport")?;
    let mut t: Vec<f64> = (0..FRAMES)
        .map(|_| {
            let start = Instant::now();
            std::hint::black_box(TimeAxis::new(&clock, w, vp, &idle, IdleMode::Folded).ok());
            start.elapsed().as_secs_f64() * 1e3
        })
        .collect();
    t.sort_by(f64::total_cmp);
    println!("folded axis, 100 000 idle stretches: {:.3}/{:.3}", t[t.len() / 2], t[t.len() - 1]);
    println!("worst median of the styles {worst:.3} ms against a budget of {} ms", ms(BUDGET));
    Ok(())
}
