//! One row per track (TL-1): every track of the timeline gets its own row, rows don't overlap and keep their order.

use std::collections::BTreeMap;

use crate::app::*;

fn third() -> Spec {
    Spec { name: "third", flags: 4, start_ns: 20_000, ..Spec::bus() }
}

/// y of each FORMAT track's row, from the event hook.
fn row_ys() -> BTreeMap<String, f32> {
    let mut ys = BTreeMap::new();
    for c in event_calls() {
        ys.insert(c.track, c.pos.y);
    }
    ys
}

#[test]
fn every_track_gets_its_own_row() {
    let h = harness(&[Spec::bus(), Spec::errors(), third()]);
    let ys = row_ys();
    assert_eq!(ys.keys().map(String::as_str).collect::<Vec<_>>(), ["bus", "errors", "third"]);
    let mut sorted: Vec<f32> = ys.values().copied().collect();
    sorted.sort_by(f32::total_cmp);
    for pair in sorted.windows(2) {
        // rect_height is 16: closer rows would paint over each other
        assert!(pair[1] - pair[0] >= h.state().options.rect_height, "rows at {sorted:?}");
    }
}

#[test]
fn rows_are_evenly_spaced() {
    let _h = harness(&[Spec::bus(), Spec::errors(), third()]);
    let mut sorted: Vec<f32> = row_ys().values().copied().collect();
    sorted.sort_by(f32::total_cmp);
    let gaps: Vec<f32> = sorted.windows(2).map(|p| p[1] - p[0]).collect();
    assert!((gaps[0] - gaps[1]).abs() < 0.01, "gaps {gaps:?}");
}

#[test]
fn row_order_does_not_change_between_frames_or_when_zooming() {
    let mut h = harness(&[Spec::bus(), Spec::errors(), third()]);
    let order = |ys: &BTreeMap<String, f32>| {
        let mut v: Vec<_> = ys.iter().collect();
        v.sort_by(|a, b| a.1.total_cmp(b.1));
        v.into_iter().map(|(n, _)| n.clone()).collect::<Vec<_>>()
    };
    let first = order(&row_ys());
    h.hover_at(egui::pos2(400.0, 150.0));
    h.run();
    h.event(egui::Event::Zoom(1.5));
    h.run();
    clear_log();
    h.step();
    assert_eq!(order(&row_ys()), first);
}

#[test]
fn a_track_added_later_shows_up_on_the_next_frame() {
    let mut h = harness(&[Spec::bus()]);
    assert_eq!(row_ys().len(), 1);
    // a second handle onto the same shared timeline, like a producer task would hold
    let mut producer = h.state().timeline.clone();
    producer.insert_blocking(Spec::errors().build());
    clear_log();
    h.run();
    assert_eq!(row_ys().keys().map(String::as_str).collect::<Vec<_>>(), ["bus", "errors"]);
}
