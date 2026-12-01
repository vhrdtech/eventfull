//! The event lane pages (frame 2, a page per zoom and the group glyph board): the switches change the lane, the
//! pointer pans and zooms it, and every page reads its lane whole.

use egui::{Pos2, pos2};
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};

use crate::panel::{H, drag_back, label, span_s, window};
use crate::{WINDOW, gallery};

/// The pages, and the panel's name in its status line.
const PAGES: [(&str, &str); 6] = [
    ("Single frames with full labels", "z5"),
    ("Single frames with short labels", "z4"),
    ("Frames merging into groups", "z3"),
    ("Bursts as groups", "z2"),
    ("The whole run", "z1"),
    ("Group glyph board", "board"),
];

fn readout(h: &H) -> String {
    label(h, "event lane · glyph").expect("the readout line")
}

/// Panel `name`'s status: its window, marks, labels and reads.
fn status(h: &H, name: &str) -> String {
    label(h, &format!("{name} · ")).unwrap_or_else(|| panic!("{name}'s status"))
}

fn page(name: &str, o: Orientation) -> H {
    let mut h = gallery(Settings { page: name.to_owned(), orientation: o, ..Settings::default() });
    h.run_steps(3);
    h
}

/// A point on the lane under the caption starting `start`: under it (horizontal), or in its column below the head.
fn on_lane(h: &H, start: &str, o: Orientation) -> Pos2 {
    let c = h
        .query_all_by_label_contains(start)
        .find(|node| node.accesskit_node().value().is_some_and(|l| l.starts_with(start)))
        .map(|node| node.rect())
        .expect("the caption");
    match o {
        Orientation::Horizontal => pos2(WINDOW.x * 0.6, c.bottom() + 50.0),
        Orientation::Vertical => pos2(c.left() + 60.0, WINDOW.y * 0.8),
    }
}

#[test]
fn the_switches_apply_to_the_lane() {
    let mut h = page("The whole run", Orientation::Horizontal);
    let r = readout(&h);
    assert!(
        r.starts_with("event lane · glyph A · full at 10^6 · labels on · lane 40 pt · laid out 1 of 1"),
        "{r}"
    );
    let z1 = status(&h, "z1");
    assert!(!z1.contains(" 0 labels"), "frame 2's whole run has labels: {z1}");
    for name in ["B", "labels", "64 pt"] {
        h.get_by_label(name).click();
        h.run_steps(2);
    }
    let r = readout(&h);
    assert!(r.starts_with("event lane · glyph B · full at 10^6 · labels off · lane 64 pt · "), "{r}");
    assert!(status(&h, "z1").contains(" · 0 labels · "), "labels off: {}", status(&h, "z1"));
}

#[test]
fn every_page_reads_its_lane_whole_in_both_orientations() {
    for (name, panel) in PAGES {
        for o in Orientation::ALL {
            let h = page(name, o);
            let s = status(&h, panel);
            assert!(s.contains(" segments read"), "{name} {o:?}: {s}");
            assert!(!s.contains("stopped at") && !s.contains("refused"), "{name} {o:?}: read whole: {s}");
        }
    }
}

#[test]
fn the_board_follows_the_glyph_switch() {
    let mut h = page("Group glyph board", Orientation::Horizontal);
    let before = status(&h, "board");
    h.get_by_label("C").click();
    h.run_steps(2);
    assert!(readout(&h).starts_with("event lane · glyph C · "), "{}", readout(&h));
    assert_eq!(window(&status(&h, "board")), window(&before), "the board stays in view");
}

#[test]
fn a_drag_pans_and_ctrl_wheel_zooms_the_lane() {
    for o in Orientation::ALL {
        let mut h = page("Bursts as groups", o);
        let before = status(&h, "z2");
        let at = on_lane(&h, "Zoom 2 · ", o);
        drag_back(&mut h, at, o);
        let panned = status(&h, "z2");
        assert_ne!(window(&panned), window(&before), "{o:?}: zoom 2 moved");
        assert_eq!(span_s(&panned), span_s(&before), "{o:?}: a pan keeps the span");
        h.hover_at(at);
        h.run();
        h.event(egui::Event::Zoom(2.0));
        h.run_steps(3);
        let zoomed = status(&h, "z2");
        assert!(span_s(&zoomed) < span_s(&panned), "{o:?}: zoomed in: {panned} to {zoomed}");
    }
}
