//! The ruler page (frame 12, the Ruler panel of the gallery): a ladder of twelve rungs under the page's switches. The
//! switches change every ruler, the pointer pans and zooms one ruler or all, sets a cursor and selects, and only the
//! rungs in view are laid out.

use egui::{Modifiers, Pos2, pos2, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};

use crate::{WINDOW, gallery};

type H = egui_kittest::Harness<'static, eventfull_gallery::Gallery>;

/// The first label whose text starts with `start`.
fn label(h: &H, start: &str) -> Option<String> {
    h.query_all_by_label_contains(start)
        .filter_map(|n| n.accesskit_node().value())
        .find(|l| l.starts_with(start))
}

fn readout(h: &H) -> String {
    label(h, "ruler · style").expect("the readout line")
}

/// Rung `n`'s status: its first ruler's window, cursor and selection.
fn status(h: &H, n: usize) -> Option<String> {
    label(h, &format!("r{n} · "))
}

/// Rung `n`'s caption.
fn caption(h: &H, n: usize) -> egui::Rect {
    let start = format!("{n} · ");
    h.query_all_by_label_contains(&start)
        .find(|node| node.accesskit_node().value().is_some_and(|l| l.starts_with(&start)))
        .map(|node| node.rect())
        .expect("the caption")
}

fn page(o: Orientation) -> H {
    let mut h = gallery(Settings { page: "Ruler".to_owned(), orientation: o, ..Settings::default() });
    h.run_steps(3);
    h
}

/// A point on rung `n`'s first ruler: under its caption on the body (horizontal), or in its column below the head.
fn on_rung(h: &H, n: usize, o: Orientation) -> Pos2 {
    let c = caption(h, n);
    match o {
        Orientation::Horizontal => pos2(WINDOW.x * 0.6, c.bottom() + 30.0),
        Orientation::Vertical => pos2(c.left() + 40.0, WINDOW.y * 0.8),
    }
}

/// 150 points further back along the axis.
fn back(at: Pos2, o: Orientation) -> Pos2 {
    match o {
        Orientation::Horizontal => pos2(at.x - 150.0, at.y),
        Orientation::Vertical => pos2(at.x, at.y - 150.0),
    }
}

fn button(h: &H, pos: Pos2, pressed: bool, modifiers: Modifiers) {
    let e = egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers };
    h.event_modifiers(e, modifiers);
}

/// A drag from `from` to `to` with `modifiers` held.
fn drag(h: &mut H, from: Pos2, to: Pos2, modifiers: Modifiers) {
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

fn click(h: &mut H, at: Pos2) {
    h.hover_at(at);
    h.run();
    h.drag_at(at);
    h.run();
    h.drop_at(at);
    h.run_steps(3);
}

/// The wheel over `at`, scrolling the ladder towards its end.
fn scroll_on(h: &mut H, at: Pos2, o: Orientation) {
    let delta = match o {
        Orientation::Horizontal => vec2(0.0, -4000.0),
        Orientation::Vertical => vec2(-6000.0, 0.0),
    };
    h.hover_at(at);
    h.run();
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta,
        phase: egui::TouchPhase::Move,
        modifiers: Modifiers::NONE,
    });
    h.run_steps(6);
}

/// "window -1 s + 62 s" of a status.
fn window(s: &str) -> &str {
    s.split(" · cursor").next().unwrap_or_default()
}

#[test]
fn the_switches_apply_to_every_ruler() {
    let mut h = page(Orientation::Horizontal);
    let r = readout(&h);
    assert!(
        r.starts_with("ruler · style A · dates day month year · size 100 % · offsets from cursor · linked · fade 24 pt"),
        "{r}"
    );
    let pitch = |h: &H| caption(h, 3).top() - caption(h, 2).top();
    let small = pitch(&h);
    for name in ["C", "2026-11-18", "150", "window start", "each alone"] {
        h.get_by_label(name).click();
        h.run_steps(2);
    }
    let r = readout(&h);
    assert!(r.starts_with("ruler · style C · dates ISO · size 150 % · offsets from start · each alone"), "{r}");
    assert!(pitch(&h) > small, "every ruler grows with the size: {small} to {}", pitch(&h));
}

#[test]
fn only_rungs_in_view_are_laid_out() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let mut h = page(o);
        let r = readout(&h);
        assert!(r.contains("laid out 1–") && !r.ends_with("laid out 1–12 of 12"), "{o:?}: {r}");
        assert!(status(&h, 1).is_some() && status(&h, 12).is_none(), "{o:?}: rung 12 is not laid out");
        let over = caption(&h, 1).center();
        scroll_on(&mut h, over, o);
        let r = readout(&h);
        assert!(r.ends_with("–12 of 12") && !r.contains("laid out 1–"), "{o:?}: {r}");
        assert!(status(&h, 1).is_none() && status(&h, 12).is_some(), "{o:?}: rung 1 left the view");
    }
}

#[test]
fn a_drag_pans_every_ruler_when_linked_and_one_alone() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let mut h = page(o);
        let before = (status(&h, 1).expect("r1"), status(&h, 3).expect("r3"));
        let at = on_rung(&h, 3, o);
        drag(&mut h, at, back(at, o), Modifiers::NONE);
        let linked = (status(&h, 1).expect("r1"), status(&h, 3).expect("r3"));
        assert_ne!(window(&linked.1), window(&before.1), "{o:?}: rung 3 moved");
        assert_eq!(window(&linked.0), window(&linked.1).replace("r3", "r1"), "{o:?}: rung 1 moved with it");

        h.get_by_label("each alone").click();
        h.run_steps(2);
        drag(&mut h, at, back(at, o), Modifiers::NONE);
        let alone = (status(&h, 1).expect("r1"), status(&h, 3).expect("r3"));
        assert_ne!(window(&alone.1), window(&linked.1), "{o:?}: rung 3 moved");
        assert_eq!(window(&alone.0), window(&linked.0), "{o:?}: rung 1 stayed");
    }
}

#[test]
fn a_click_sets_the_cursor_and_shift_drag_selects_on_one_ruler() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let mut h = page(o);
        let r3 = status(&h, 3).expect("r3");
        assert!(r3.ends_with("selection none"), "{r3}");
        let at = on_rung(&h, 3, o);
        click(&mut h, at);
        let clicked = status(&h, 3).expect("r3");
        assert_ne!(clicked.split(" · cursor ").nth(1), r3.split(" · cursor ").nth(1), "{o:?}: a new cursor");
        assert_eq!(
            status(&h, 4).map(|s| s.split(" · cursor ").nth(1).map(str::to_owned)),
            Some(Some("5.452837400 · selection 0.250000000 s".to_owned())),
            "{o:?}: rung 4 kept its own"
        );

        let r4 = status(&h, 4).expect("r4");
        let at = on_rung(&h, 4, o);
        drag(&mut h, at, back(at, o), Modifiers::SHIFT);
        let selected = status(&h, 4).expect("r4");
        assert_ne!(
            selected.split(" · selection ").nth(1),
            r4.split(" · selection ").nth(1),
            "{o:?}: Shift+drag selects: {selected}"
        );
        assert!(status(&h, 3).is_some_and(|s| s.ends_with("selection none")), "{o:?}: rung 3 shows no selection");
    }
}

#[test]
fn the_fold_knobs_change_rungs_9_and_10() {
    let mut h = page(Orientation::Horizontal);
    let over = caption(&h, 1).center();
    scroll_on(&mut h, over, Orientation::Horizontal);
    assert!(status(&h, 9).is_some_and(|s| s.ends_with("folds 1 · skips 0")), "{:?}", status(&h, 9));
    assert!(status(&h, 10).is_some_and(|s| s.ends_with("folds 0 · skips 1")), "{:?}", status(&h, 10));
    h.get_by_label("folding").click();
    h.run_steps(2);
    assert!(readout(&h).contains("folds off"), "{}", readout(&h));
    assert!(status(&h, 9).is_some_and(|s| s.ends_with("folds 0 · skips 0")), "{:?}", status(&h, 9));
}

#[test]
fn rung_12_reads_the_drift_on_both_clocks() {
    let mut h = page(Orientation::Horizontal);
    let over = caption(&h, 1).center();
    scroll_on(&mut h, over, Orientation::Horizontal);
    let s = status(&h, 12).expect("r12");
    assert!(s.contains(" · dev1 − host at cursor "), "{s}");
    assert!(s.contains(" · selection host 250 ms · device "), "{s}");
    h.get_by_label("1x").click();
    h.run_steps(2);
    let one = status(&h, 12).expect("r12");
    assert_ne!(one, s, "a hundred times less drift reads differently");
    assert!(!one.contains("held"), "{one}");
    h.get_by_label("10 000x").click();
    h.run_steps(2);
    assert!(status(&h, 12).is_some_and(|s| s.ends_with(" · rates held to ±50 %")), "{:?}", status(&h, 12));
}
