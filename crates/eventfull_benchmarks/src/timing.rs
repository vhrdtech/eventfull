//! Timing shared by the lane benchmarks: the median and the slowest of a case's frames.

use std::time::Instant;

/// Layouts timed per case, at most.
pub(crate) const FRAMES: usize = 200;
/// ... and at least this many, once a case has taken [CASE_S_MAX].
const FRAMES_MIN: usize = 5;
/// The time a case takes before it stops at [FRAMES_MIN] layouts, seconds.
const CASE_S_MAX: f64 = 1.0;

/// The median and the slowest of [FRAMES] runs of `f`, fewer past [CASE_S_MAX], in milliseconds.
pub(crate) fn time(mut f: impl FnMut()) -> (f64, f64) {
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

/// The median of `ms`, 0 when there is none.
pub(crate) fn median(ms: impl Iterator<Item = f64>) -> f64 {
    let mut v: Vec<f64> = ms.collect();
    v.sort_by(f64::total_cmp);
    v.get(v.len() / 2).copied().unwrap_or_default()
}

/// A frame's medians: layout, egui's frame with the painter, tessellation; then the whole frame's median and slowest.
pub(crate) fn frame_text(layout_ms: f64, painted: &[crate::painting::Painted], (frame_ms, slowest_ms): (f64, f64)) -> String {
    let paint = median(painted.iter().map(|p| p.paint_ms));
    let tessellate = median(painted.iter().map(|p| p.tessellate_ms));
    format!("{layout_ms:.2}+{paint:.2}+{tessellate:.2}={frame_ms:.2}/{slowest_ms:.2}")
}
