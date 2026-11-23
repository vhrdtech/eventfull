//! The event lane page (frame 2, its Zoom 1 to Zoom 5 and Group glyph panels): the switches change every lane, the
//! pointer pans and zooms one panel alone, only the panels in view are laid out, and every lane is read whole.

use egui::{Pos2, pos2};
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};

use crate::panel::{H, drag_back, label, scroll_on, span_s, window};
use crate::{WINDOW, gallery};

/// The panels' names in their status lines, in order.
const PANELS: [&str; 8] = ["z1", "z2", "z3", "z4", "z5", "board A", "board B", "board C"];

fn readout(h: &H) -> String {
    label(h, "event lane · glyph").expect("the readout line")
}

/// Panel `name`'s status: its window, marks, labels and reads.
fn status(h: &H, name: &str) -> Option<String> {
    label(h, &format!("{name} · "))
}

/// Zoom `n`'s caption.
fn caption(h: &H, n: usize) -> egui::Rect {
    let start = format!("Zoom {n} · ");
    h.query_all_by_label_contains(&start)
        .find(|node| node.accesskit_node().value().is_some_and(|l| l.starts_with(&start)))
        .map(|node| node.rect())
        .expect("the caption")
}

fn page(o: Orientation) -> H {
    let mut h = gallery(Settings {
        page: "Event lane".to_owned(),
        orientation: o,
        ..Settings::default()
    });
    h.run_steps(3);
    h
}

/// A point on zoom `n`'s lane: under its caption (horizontal), or in its column below the head.
fn on_zoom(h: &H, n: usize, o: Orientation) -> Pos2 {
    let c = caption(h, n);
    match o {
        Orientation::Horizontal => pos2(WINDOW.x * 0.6, c.bottom() + 50.0),
        Orientation::Vertical => pos2(c.left() + 60.0, WINDOW.y * 0.7),
    }
}

/// The panels laid out now, by name.
fn laid_out(h: &H) -> Vec<&'static str> {
    PANELS.into_iter().filter(|p| status(h, p).is_some_and(|s| !s.ends_with("not laid out"))).collect()
}

#[test]
fn the_switches_apply_to_every_lane() {
    let mut h = page(Orientation::Horizontal);
    let r = readout(&h);
    assert!(r.starts_with("event lane · glyph A · full at 10^6 · labels on · lane 40 pt · laid out "), "{r}");
    let z1 = status(&h, "z1").expect("z1");
    assert!(!z1.contains(" 0 labels"), "frame 2's whole run has labels: {z1}");
    for name in ["B", "labels", "64 pt"] {
        h.get_by_label(name).click();
        h.run_steps(2);
    }
    let r = readout(&h);
    assert!(r.starts_with("event lane · glyph B · full at 10^6 · labels off · lane 64 pt · "), "{r}");
    for p in laid_out(&h) {
        let s = status(&h, p).expect("a status");
        assert!(s.contains(" · 0 labels · "), "labels off on every lane: {s}");
    }
}

#[test]
fn every_lane_in_view_is_read_whole_in_both_orientations() {
    for o in Orientation::ALL {
        let mut h = page(o);
        let first = laid_out(&h);
        assert!(first.first() == Some(&"z1") && first.len() < PANELS.len(), "{o:?}: {first:?}");
        read_whole(&h, &first, o);
        let over = caption(&h, 1).center();
        scroll_on(&mut h, over, o);
        let last = laid_out(&h);
        assert!(last.last() == Some(&"board C") && !last.contains(&"z1"), "{o:?}: {last:?}");
        assert!(readout(&h).contains(&format!("laid out {} of 8", last.len())), "{o:?}: {}", readout(&h));
        read_whole(&h, &last, o);
    }
}

/// Each of `panels` read its lane to the end.
fn read_whole(h: &H, panels: &[&str], o: Orientation) {
    for p in panels {
        let s = status(h, p).expect("a status");
        assert!(s.contains(" segments read"), "{o:?}: {s}");
        assert!(!s.contains("stopped at") && !s.contains("refused"), "{o:?}: read whole: {s}");
    }
}

#[test]
fn a_drag_pans_one_panel_alone() {
    for o in Orientation::ALL {
        let mut h = page(o);
        let before = (status(&h, "z1").expect("z1"), status(&h, "z2").expect("z2"));
        let at = on_zoom(&h, 2, o);
        drag_back(&mut h, at, o);
        let after = (status(&h, "z1").expect("z1"), status(&h, "z2").expect("z2"));
        assert_ne!(window(&after.1), window(&before.1), "{o:?}: zoom 2 moved");
        assert_eq!(span_s(&after.1), span_s(&before.1), "{o:?}: a pan keeps the span");
        assert_eq!(window(&after.0), window(&before.0), "{o:?}: zoom 1 stayed");
    }
}

#[test]
fn ctrl_wheel_zooms_one_panel_alone() {
    for o in Orientation::ALL {
        let mut h = page(o);
        let before = (status(&h, "z1").expect("z1"), status(&h, "z2").expect("z2"));
        let at = on_zoom(&h, 2, o);
        h.hover_at(at);
        h.run();
        h.event(egui::Event::Zoom(2.0));
        h.run_steps(3);
        let after = (status(&h, "z1").expect("z1"), status(&h, "z2").expect("z2"));
        assert!(span_s(&after.1) < span_s(&before.1), "{o:?}: zoom 2 zoomed in: {} to {}", before.1, after.1);
        assert_eq!(window(&after.0), window(&before.0), "{o:?}: zoom 1 stayed");
    }
}
