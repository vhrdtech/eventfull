//! Known bugs as ignored tests: each describes the intended behavior and fails today.
//! When one starts passing, drop the `ignore` and move the item to done in FEATURES.md.

use crate::app::*;

/// TL-7: `grid_spacing_ns * 100` overflows when the window is zoomed out to centuries.
#[test]
#[ignore = "TL-7: grid line spacing overflows (panics in debug builds) at extreme zoom-out"]
fn zooming_far_out_does_not_panic() {
    let mut app = App::new(&[Spec::bus()]);
    app.options.canvas_width_ns = 1e20;
    let _h = harness_app(builder(), app);
}
