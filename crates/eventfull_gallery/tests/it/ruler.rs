//! The ruler page: the switches change the ruler, the pointer pans, zooms, sets the cursor and selects.

use egui::{Modifiers, pos2};
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};

use crate::{WINDOW, gallery};

type H = egui_kittest::Harness<'static, eventfull_gallery::Gallery>;

fn readout(h: &H) -> String {
    h.query_all_by_label_contains("ruler · style")
        .filter_map(|n| n.accesskit_node().value())
        .find(|l| l.starts_with("ruler · style"))
        .expect("the readout line")
}

fn page(o: Orientation) -> H {
    let mut h = gallery(Settings { page: "Ruler".to_owned(), orientation: o, ..Settings::default() });
    h.run_steps(3);
    h
}

/// Where the ruler's body is: right of the head cell, under the controls; or under the head, left.
fn on_ruler(o: Orientation) -> egui::Pos2 {
    match o {
        Orientation::Horizontal => pos2(WINDOW.x * 0.6, 150.0),
        Orientation::Vertical => pos2(300.0, 500.0),
    }
}

fn button(h: &H, pos: egui::Pos2, pressed: bool, modifiers: Modifiers) {
    let e = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    h.event_modifiers(e, modifiers);
}

/// A drag from `from` to `to` with `modifiers` held.
fn drag(h: &mut H, from: egui::Pos2, to: egui::Pos2, modifiers: Modifiers) {
    h.hover_at(from);
    h.run();
    button(h, from, true, modifiers);
    h.run();
    for k in 1..=4 {
        // modifiers last one frame in the harness: held keys come again with each move
        h.event_modifiers(egui::Event::PointerMoved(from + (to - from) * (k as f32 / 4.0)), modifiers);
        h.run();
    }
    button(h, to, false, Modifiers::NONE);
    h.run_steps(3);
}

#[test]
fn switches_change_style_idle_reference_and_dates() {
    let mut h = page(Orientation::Horizontal);
    assert!(
        readout(&h).contains("style A · idle folded · offsets from cursor · dates day month year"),
        "{}",
        readout(&h)
    );
    h.get_by_label("C").click();
    h.run_steps(2);
    h.get_by_label("true time").click();
    h.run_steps(2);
    h.get_by_label("pin at cursor").click();
    h.run_steps(2);
    h.get_by_label("2026-11-18").click();
    h.run_steps(2);
    let r = readout(&h);
    assert!(r.contains("style C · idle true time · offsets from pinned 5452837400 · dates ISO"), "{r}");
}

#[test]
fn the_pointer_pans_sets_the_cursor_and_selects() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let mut h = page(o);
        let before = readout(&h);
        let at = on_ruler(o);
        let far = match o {
            Orientation::Horizontal => pos2(at.x - 150.0, at.y),
            Orientation::Vertical => pos2(at.x, at.y - 150.0),
        };
        drag(&mut h, at, far, Modifiers::NONE);
        let panned = readout(&h);
        assert_ne!(before.split(" · cursor").next(), panned.split(" · cursor").next(), "{o:?}: the window moved");

        h.hover_at(at);
        h.run();
        h.drag_at(at);
        h.run();
        h.drop_at(at);
        h.run_steps(3);
        let clicked = readout(&h);
        assert_ne!(clicked.split(" · cursor ").nth(1), panned.split(" · cursor ").nth(1), "{o:?}: a new cursor");

        assert!(clicked.ends_with("selection none"), "{clicked}");
        drag(&mut h, at, far, Modifiers::SHIFT);
        assert!(!readout(&h).ends_with("selection none"), "{o:?}: Shift+drag selects: {}", readout(&h));
    }
}
