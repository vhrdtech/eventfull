//! Timing shared by the lane benchmarks: the median and the slowest of a case's frames.

use std::time::{Duration, Instant};

/// Layouts timed per case, at most.
pub(crate) const FRAMES: usize = 200;
/// ... and at least this many, once a case has taken [CASE_MAX].
const FRAMES_MIN: usize = 5;
/// The time a case takes before it stops at [FRAMES_MIN] layouts.
const CASE_MAX: Duration = Duration::from_secs(1);

/// The median and the slowest of [FRAMES] runs of `f`, fewer past [CASE_MAX].
pub(crate) fn time(mut f: impl FnMut()) -> (Duration, Duration) {
    let case = Instant::now();
    let mut t = Vec::with_capacity(FRAMES);
    while t.len() < FRAMES && (t.len() < FRAMES_MIN || case.elapsed() < CASE_MAX) {
        let start = Instant::now();
        f();
        t.push(start.elapsed());
    }
    t.sort();
    (t.get(t.len() / 2).copied().unwrap_or_default(), t.last().copied().unwrap_or_default())
}

/// `d` in milliseconds, as the reports print times.
// spirit-level: allow(C0033) a time only formatted into a report line
pub(crate) fn ms(d: Duration) -> f64 {
    d.as_nanos() as f64 / 1e6
}

/// The median of `times`, 0 when there is none.
pub(crate) fn median(times: impl Iterator<Item = Duration>) -> Duration {
    let mut v: Vec<Duration> = times.collect();
    v.sort();
    v.get(v.len() / 2).copied().unwrap_or_default()
}

/// A frame's medians: layout, egui's frame with the painter, tessellation; then the whole frame's median and slowest.
pub(crate) fn frame_text(layout: Duration, painted: &[crate::painting::Painted], (frame, slowest): (Duration, Duration)) -> String {
    let paint = ms(median(painted.iter().map(|p| p.paint)));
    let tessellate = ms(median(painted.iter().map(|p| p.tessellate)));
    let (layout, frame, slowest) = (ms(layout), ms(frame), ms(slowest));
    format!("{layout:.2}+{paint:.2}+{tessellate:.2}={frame:.2}/{slowest:.2}")
}
