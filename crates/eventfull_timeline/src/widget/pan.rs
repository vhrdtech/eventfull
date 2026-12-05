//! A list drawn after the window moved (TL-175).
//!
//! The worker lays a list out for the window a frame asked for, and a later frame draws it. Each body is drawn by the
//! map from the window it was laid out over to the window drawn, a scale and an offset along: a pan, a zoom or a
//! resize since keeps its samples and marks on their ticks of the ruler.

use eventfull_time::Clock;
use eventfull_view::Window;

use crate::frame::AlongMap;

/// How far a map may be from [AlongMap::SAME] and still draw as it: what float arithmetic leaves of an unmoved window.
const SAME_WITHIN: f64 = 1e-9;

/// The map from along of a body laid out over `laid` (its window and its length along, in points) to along of
/// `now`, drawn `along_px` long. None for the same window, or when the clocks differ or the map does not compute.
pub(crate) fn along_map((laid, laid_px): (&Window, f64), now: &Window, clock: &Clock, along_px: f64) -> Option<AlongMap> {
    if laid.clock() != now.clock() {
        return None;
    }
    let anchors_s = if laid.anchor() == now.anchor() {
        0.0
    } else {
        now.seconds_of(clock, laid.anchor().tick).ok()?
    };
    // along a of the layout is laid.start + a / laid_px · laid.span seconds, which lie (s - now.start) / now.span · along_px
    let scale = laid.span_s() / laid_px * along_px / now.span_s();
    let offset = (anchors_s + laid.start_s() - now.start_s()) / now.span_s() * along_px;
    let same = (scale - 1.0).abs() <= SAME_WITHIN && offset.abs() <= SAME_WITHIN * along_px;
    (scale.is_finite() && scale > 0.0 && offset.is_finite() && !same).then_some(AlongMap { scale, offset })
}

#[cfg(test)]
mod tests {
    use super::*;
    use eventfull_time::{AxisAnchor, ClockKey, ClockOrigin, Rate, Tick};
    use exact_units::Magnitude;

    fn clock() -> Clock {
        let rate = Rate::new(Magnitude::ratio(1_000_000_000, 1));
        Clock::with_tick_resolution(ClockKey(1), ClockOrigin::Free, rate, "ns".to_owned()).expect("a clock")
    }

    fn window(anchor_ns: i64, start_s: f64, span_s: f64) -> Window {
        let anchor = AxisAnchor::new(clock().key(), Tick(anchor_ns));
        Window::new(anchor, start_s, span_s).expect("a window")
    }

    fn map(laid: (Window, f64), now: Window, along_px: f64) -> Option<AlongMap> {
        along_map((&laid.0, laid.1), &now, &clock(), along_px)
    }

    #[test]
    fn a_pan_offsets_a_body() {
        let m = map((window(0, 1.0, 2.0), 1000.0), window(0, 1.1, 2.0), 1000.0).expect("moved");
        assert!((m.scale - 1.0).abs() < 1e-12, "a pan keeps the scale: {m:?}");
        assert!((m.offset + 50.0).abs() < 1e-9, "0.1 s of a 2 s window 1000 points long is 50 points back: {m:?}");
    }

    #[test]
    fn another_anchor_counts_from_its_tick() {
        let m = map((window(500_000_000, 0.5, 2.0), 1000.0), window(0, 1.1, 2.0), 1000.0).expect("moved");
        assert!((m.offset + 50.0).abs() < 1e-6, "the same windows anchored apart map alike: {m:?}");
    }

    #[test]
    fn a_zoom_scales_about_the_layout_s_ticks() {
        // a zoom in by 2 about 2 s: 1..3 s becomes 1.5..2.5 s
        let m = map((window(0, 1.0, 2.0), 1000.0), window(0, 1.5, 1.0), 1000.0).expect("zoomed");
        assert!((m.to_screen(500.0) - 500.0).abs() < 1e-9, "2 s stays in the middle: {m:?}");
        assert!((m.to_screen(250.0) - 0.0).abs() < 1e-9, "1.5 s goes to the start: {m:?}");
        assert!((m.to_layout(1000.0) - 750.0).abs() < 1e-9, "the end on screen is 2.5 s of the layout: {m:?}");
    }

    #[test]
    fn a_resize_scales_a_body() {
        let m = map((window(0, 1.0, 2.0), 500.0), window(0, 1.0, 2.0), 1000.0).expect("resized");
        assert!((m.scale - 2.0).abs() < 1e-12, "twice the length draws twice as long: {m:?}");
    }

    #[test]
    fn the_same_window_draws_as_laid_out() {
        assert_eq!(map((window(0, 1.0, 2.0), 1000.0), window(0, 1.0, 2.0), 1000.0), None, "nothing moved");
    }
}
