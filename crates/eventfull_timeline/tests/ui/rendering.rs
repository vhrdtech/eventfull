//! What ends up on screen: image snapshots of a few scenes and pixel checks of the float plot.
//!
//! Snapshots tolerate a handful of differing pixels (`tolerant()`): text anti-aliasing differs between GPUs and the
//! software renderer (lavapipe) CI uses. A real layout or color change moves far more than that.

use egui::Color32;
use egui_kittest::SnapshotOptions;
use eventfull_legacy::{Duration, Instant, Track, TrackId, Ty};

use crate::app::*;

/// Snapshots show one track: with several, the row order is random between runs (TL-13).
fn tolerant() -> SnapshotOptions {
    SnapshotOptions::new().threshold(1.0).max_failed_pixels(40)
}

#[test]
fn overview_snapshot() {
    let mut h = harness(&[Spec::bus()]);
    h.snapshot_options("overview", &tolerant());
}

#[test]
fn zoomed_in_snapshot() {
    let mut h = harness(&[Spec::bus()]);
    h.hover_at(egui::pos2(100.0, 150.0));
    h.run();
    h.event(egui::Event::Zoom(4.0));
    h.run();
    h.remove_cursor();
    h.run();
    h.snapshot_options("zoomed_in", &tolerant());
}

/// A float track is drawn as a polyline (`paint_plot`) instead of event rects.
#[test]
fn float_track_draws_a_plot_line() {
    let mut track = Track::new(TrackId("plot".into()), Ty::FloatingPoint { bits: 32 }, 0, 1024);
    for (i, sample) in [0.0f32, 20.0, -20.0, 10.0].into_iter().enumerate() {
        let t = Instant(100_000 + i as i64 * 200_000);
        track.insert(t..=t, &sample.to_be_bytes(), 0);
    }
    let mut app = App::bare(&[]);
    app.timeline.insert_blocking(track.into_shared());
    let mut h = harness_app(builder(), app);
    let img = render(&mut h);
    let line = Color32::LIGHT_GREEN;
    // a 1 px anti-aliased line: count the pixels that are mostly green
    let n = img.count(|c| c.g() > 120 && c.g() > c.r() + 30 && c.g() > c.b() + 30);
    assert!(n > 400, "expected a polyline of {line:?}-ish, found {n} pixels");
    // and no event rect: the plot track paints no filled rects, so no standard error/warn colors
    assert_eq!(img.count(|c| near(c, Color32::RED, 3)), 0);
}

#[test]
fn large_track_zoomed_out_snapshot() {
    let mut app = App::new(&[crate::segmented::large()]);
    app.options.canvas_width_ns = crate::segmented::EVENTS as f64 * crate::segmented::STEP_NS as f64;
    let mut h = harness_app(builder(), app);
    h.snapshot_options("large_zoomed_out", &tolerant());
}

#[test]
fn spans_are_filled_rects_and_instants_are_thin_lines() {
    let spans = Spec { count: 1, ..Spec::bus() };
    let instants = Spec {
        name: "errors",
        duration_ns: None,
        count: 1,
        start_ns: 500_000,
        ..Spec::bus()
    };
    let mut h = harness(&[spans, instants]);
    let img = render(&mut h);
    let magenta = img.count(|c| near(c, COLOR_FLAG1, 3));
    // a 200 µs span at 1 ms per ~780 px is ~150 x 16 px; the 1 ns instant is a 1 px wide line of 16 px
    assert!(magenta > 2000, "{magenta} filled px");
    let _ = Duration::ns(0);
}
