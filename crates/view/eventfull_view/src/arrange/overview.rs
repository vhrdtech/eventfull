//! The overview strip's scale (TL-21): where the run and the window lie on it. The strip spans the run, and as much
//! more as the window needs to lie on it whole, so its box always shows how the two lie to each other.

use eventfull_time::{FloatSecs, TickSpan};

use crate::ViewState;

/// The shortest the run and the window draw on the strip, in points.
const PART_MIN_PX: f64 = 3.0;

/// The scale of an overview strip, and its two parts along it.
#[derive(Debug, Clone, Copy)]
pub struct OverviewScale {
    /// The time at the strip's start, from the window's anchor.
    start: FloatSecs,
    /// The time a point of the strip covers.
    per_px: FloatSecs,
    /// Whether the strip spans the run alone, the window inside it.
    run_fills: bool,
    /// The run's ends, in points from the strip's start.
    run: (f32, f32),
    /// The window's ends, in points from the strip's start.
    window: (f32, f32),
}

impl OverviewScale {
    /// The scale of a strip `len_px` points long over `run` and the window of `view`; none for a strip without a
    /// length, or a run past what the window's anchor reaches.
    pub fn new(view: &ViewState, run: TickSpan, len_px: f32) -> Option<Self> {
        let w = view.window();
        let run0 = w.offset_of(view.clock(), run.start()).ok()?.get();
        let run1 = w.offset_of(view.clock(), run.end()).ok()?.get();
        let (win0, win1) = (w.start().get(), w.end().get());
        let (start, end) = (run0.min(win0), run1.max(win1));
        let len = f64::from(len_px);
        if len <= 0.0 || end <= start {
            return None;
        }
        let part = |from: f64, to: f64| {
            let at = |s: f64| (s - start) / (end - start) * len;
            let size = (at(to) - at(from)).max(PART_MIN_PX).min(len);
            // a short part at the strip's end keeps its size inside it
            let at = at(from).min(len - size);
            #[expect(clippy::cast_possible_truncation, reason = "points along a strip")]
            let ends = (at as f32, (at + size) as f32);
            ends
        };
        Some(Self {
            start: FloatSecs::of(start),
            per_px: FloatSecs::of((end - start) / len),
            run_fills: run0 <= win0 && win1 <= run1,
            run: part(run0, run1),
            window: part(win0, win1),
        })
    }

    /// Whether the strip spans the run alone: the window lies inside it.
    pub fn run_fills(&self) -> bool {
        self.run_fills
    }

    /// The run's ends, in points from the strip's start; at least 3 points apart where the strip has them.
    pub fn run(&self) -> (f32, f32) {
        self.run
    }

    /// The window's ends, in points from the strip's start; at least 3 points apart where the strip has them.
    pub fn window(&self) -> (f32, f32) {
        self.window
    }

    /// The time a point of the strip covers.
    pub fn per_px(&self) -> FloatSecs {
        self.per_px
    }

    /// The time from the window's anchor at `px` points from the strip's start.
    pub fn offset_at(&self, px: f32) -> FloatSecs {
        self.start + self.per_px * f64::from(px)
    }
}
