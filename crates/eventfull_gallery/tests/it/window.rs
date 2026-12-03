//! The Window page: the switch on the overview's row turns the window, the gallery's switch turns it back, and a group's head
//! folds the group.

use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};

use crate::gallery;
use crate::panel::H;

fn page(orientation: Orientation) -> H {
    let mut h = gallery(Settings { page: "Window".to_owned(), orientation, ..Settings::default() });
    h.run_steps(3);
    h
}

/// Whether the switch's cell `label` is the one on.
fn on(h: &H, label: &str) -> bool {
    h.get_by_label(label).accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
}

#[test]
fn the_switch_on_the_overviews_row_turns_the_window() {
    let mut h = page(Orientation::Vertical);
    assert!(on(&h, "time down"), "the page starts as the gallery's switch says");
    h.get_by_label("time across").click();
    h.run_steps(3);
    assert!(on(&h, "time across"));
    assert!(!on(&h, "time down"));
}

#[test]
fn a_group_head_folds_and_unfolds() {
    let mut h = page(Orientation::Horizontal);
    let shown = |h: &H| h.query_all_by_label("group can1").count();
    assert_eq!(shown(&h), 1, "can1 starts folded, its head shown");
    h.get_by_label("group can0").click();
    h.run_steps(3);
    assert_eq!(shown(&h), 0, "folding can0 hides can1 inside it");
    h.get_by_label("group can0").click();
    h.run_steps(3);
    assert_eq!(shown(&h), 1);
}
