//! Known bugs as ignored tests: each describes the intended behavior and fails today.
//! When one starts passing, drop the `ignore` and move the item to done in FEATURES.md.

use eventfull_legacy::Duration;

use crate::app::*;

/// TL-7: `grid_spacing_ns * 100` overflows when the window is zoomed out to centuries.
#[test]
#[ignore = "TL-7: grid line spacing overflows (panics in debug builds) at extreme zoom-out"]
fn zooming_far_out_does_not_panic() {
    let mut app = App::new(&[Spec::bus()]);
    app.options.canvas_width_ns = 1e20;
    let _h = harness_app(builder(), app);
}

/// TL-13: rows appear in the order `Timeline::iter_random` yields the tracks: random from run to run.
#[test]
#[ignore = "TL-13: row order of tracks is random between runs"]
fn row_order_is_the_same_on_every_run() {
    let orders: Vec<Vec<String>> = (0..12)
        .map(|_| {
            let _h = harness(&[Spec::bus(), Spec::errors(), Spec { name: "third", start_ns: 20_000, ..Spec::bus() }]);
            let mut calls = event_calls();
            calls.sort_by(|a, b| a.pos.y.total_cmp(&b.pos.y));
            let mut names: Vec<String> = calls.into_iter().map(|c| c.track).collect();
            names.dedup();
            names
        })
        .collect();
    assert!(orders.windows(2).all(|w| w[0] == w[1]), "orders differ between runs: {orders:?}");
    let _ = Duration::ns(0);
}
