//! The view model page: a drag in one view moves the linked view too.

use egui::pos2;
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};

use crate::{WINDOW, gallery};

/// The text of every plain label starting with `prefix`.
fn labels(h: &egui_kittest::Harness<'_, eventfull_gallery::Gallery>, prefix: &str) -> Vec<String> {
    h.query_all_by_label_contains(prefix)
        // a plain label's text is its value
        .filter_map(|n| n.accesskit_node().value())
        .filter(|l| l.starts_with(prefix))
        .collect()
}

#[test]
fn a_drag_in_view_a_moves_both_views() {
    let mut h = gallery(Settings {
        page: "View model".to_owned(),
        orientation: Orientation::Horizontal,
        ..Settings::default()
    });
    h.run_steps(3);
    let before = labels(&h, "window     ticks");
    assert_eq!(before.len(), 2, "one window line per view: {before:?}");
    assert_eq!(before.first(), before.last(), "linked views show one window");

    // strip A spans the page's width under the help line; drag left from its middle
    let help = h.query_all_by_label_contains("Drag: pan · wheel").next().map(|n| n.rect()).expect("the help line");
    let from = pos2(WINDOW.x * 0.6, help.bottom() + 60.0);
    h.hover_at(from);
    h.run();
    h.drag_at(from);
    h.run();
    for dx in [20.0, 60.0, 120.0] {
        h.hover_at(pos2(from.x - dx, from.y));
        h.run();
    }
    h.drop_at(pos2(from.x - 120.0, from.y));
    h.run_steps(3);

    let after = labels(&h, "window     ticks");
    assert_eq!(after.len(), 2);
    assert_ne!(after.first(), before.first(), "view A panned");
    assert_eq!(after.first(), after.last(), "view B follows through the context");
}
