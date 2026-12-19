//! The ruler pages (frame 12): a page per rung of the ladder, rung 11 a page per extreme, under the page's switches.
//! The switches change every ruler of a page, the pointer pans and zooms one ruler or all, sets a cursor and selects,
//! and a page shows only the knobs its rulers take.

use egui::{Modifiers, Pos2, pos2};
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};

use crate::panel::click;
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

fn page(name: &str, o: Orientation) -> H {
    let mut h = gallery(Settings { page: name.to_owned(), orientation: o, ..Settings::default() });
    h.run_steps(3);
    h
}

/// A point on rung `n`'s ruler `row`, the rows above it `above_pt` thick together: under its caption on the body
/// (horizontal), or in its column below the head.
fn on_row(h: &H, n: usize, o: Orientation, above_pt: f32) -> Pos2 {
    let c = caption(h, n);
    match o {
        Orientation::Horizontal => pos2(WINDOW.x * 0.6, c.bottom() + above_pt + 30.0),
        Orientation::Vertical => pos2(c.left() + above_pt + 40.0, WINDOW.y * 0.85),
    }
}

/// A point on rung `n`'s first ruler.
fn on_rung(h: &H, n: usize, o: Orientation) -> Pos2 {
    on_row(h, n, o, 0.0)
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

/// "window -1 s + 62 s" of a status.
fn window(s: &str) -> &str {
    s.split(" · cursor").next().unwrap_or_default()
}

/// The ruler pages, and the rung each shows.
const PAGES: [(&str, usize); 17] = [
    ("Wall time alone", 1),
    ("Offsets from the window start", 2),
    ("A cursor", 3),
    ("A selection", 4),
    ("Markers and data", 5),
    ("Three ruler styles", 6),
    ("A second clock through its map", 7),
    ("A clock with its own origin", 8),
    ("Idle stretch folded", 9),
    ("Idle stretch in true time", 10),
    ("20 ns across", 11),
    ("Inside one 1 ms tick", 11),
    ("30 years across", 11),
    ("A 32 768 Hz clock", 11),
    ("A 1/3 Hz clock", 11),
    ("A session clock across midnight", 11),
    ("Drifting clocks", 12),
];

#[test]
fn every_page_shows_its_rung_alone() {
    for o in Orientation::ALL {
        for (name, n) in PAGES {
            let h = page(name, o);
            assert!(status(&h, n).is_some(), "{name} {o:?}: rung {n}");
            let others = (1..=12).filter(|m| *m != n && status(&h, *m).is_some()).collect::<Vec<_>>();
            assert!(others.is_empty(), "{name} {o:?}: rungs {others:?} too");
            assert!(readout(&h).ends_with("laid out 1 of 1"), "{name} {o:?}: {}", readout(&h));
        }
    }
}

/// Rung 11's pages: each extreme alone, over its own span.
#[test]
fn each_extreme_has_its_page() {
    for (name, span) in [
        ("20 ns across", "0.00000002"),
        ("Inside one 1 ms tick", "0.0004"),
        ("30 years across", "946708560"),
        ("A 32 768 Hz clock", "0.005"),
        ("A 1/3 Hz clock", "120"),
        ("A session clock across midnight", "360"),
    ] {
        let h = page(name, Orientation::Horizontal);
        let s = status(&h, 11).expect("r11");
        assert!(s.contains(&format!(" s + {span} s · ")), "{name}: {s}");
    }
}

/// TL-262: the session clock counts from its start, and the head reads the UTC of its first label from the UTC the view
/// holds for the clock's tick 0.
#[test]
fn a_session_clock_reads_its_utc() {
    let h = page("A session clock across midnight", Orientation::Horizontal);
    let s = status(&h, 11).expect("r11");
    assert!(s.contains(" · head 18 Nov 2026 23:59:00"), "{s}");
}

/// The knobs a page shows are the ones its rulers take: pan and zoom linked only with several rulers, the folds on the
/// idle rungs, the drift on rung 12.
#[test]
fn a_page_shows_only_its_knobs() {
    for (name, linked, folds, drift) in [
        ("Wall time alone", false, false, false),
        ("Three ruler styles", true, false, false),
        ("Idle stretch folded", false, true, false),
        ("Idle stretch in true time", false, true, false),
        ("Drifting clocks", false, false, true),
    ] {
        let h = page(name, Orientation::Horizontal);
        let has = |l: &str| h.query_all_by_label(l).next().is_some();
        assert_eq!((has("each alone"), has("folding"), has("jump")), (linked, folds, drift), "{name}");
        assert!(has("Style") && has("pt fade"), "{name}: the switches every ruler takes");
    }
}

#[test]
fn the_switches_apply_to_every_ruler() {
    let mut h = page("Three ruler styles", Orientation::Horizontal);
    let r = readout(&h);
    assert!(
        r.starts_with("ruler · style A · dates day month year · size 100 % · offsets from cursor · linked · fade 24 pt"),
        "{r}"
    );
    for name in ["C", "2026-11-18", "150", "window start", "each alone"] {
        h.get_by_label(name).click();
        h.run_steps(2);
    }
    let r = readout(&h);
    assert!(r.starts_with("ruler · style C · dates ISO · size 150 % · offsets from start · each alone"), "{r}");
}

/// Rung 6's second ruler sits under (beside) its first, style B's thickness further on.
fn on_second(h: &H, o: Orientation) -> Pos2 {
    let first = match o {
        Orientation::Horizontal => eventfull_timeline::theme::Sizes::DEFAULT.ruler_across.vernier_px,
        Orientation::Vertical => eventfull_timeline::theme::Sizes::DEFAULT.ruler_down.vernier_px,
    };
    on_row(h, 6, o, first + 6.0)
}

#[test]
fn a_drag_pans_both_rulers_when_linked_and_one_alone() {
    for o in Orientation::ALL {
        let mut h = page("Three ruler styles", o);
        let before = status(&h, 6).expect("r6");
        let at = on_second(&h, o);
        drag(&mut h, at, back(at, o), Modifiers::NONE);
        let linked = status(&h, 6).expect("r6");
        assert_ne!(window(&linked), window(&before), "{o:?}: the first ruler moved with the second");

        h.get_by_label("each alone").click();
        h.run_steps(2);
        drag(&mut h, at, back(at, o), Modifiers::NONE);
        assert_eq!(window(&status(&h, 6).expect("r6")), window(&linked), "{o:?}: the first ruler stayed");
        let first = on_rung(&h, 6, o);
        drag(&mut h, first, back(first, o), Modifiers::NONE);
        assert_ne!(window(&status(&h, 6).expect("r6")), window(&linked), "{o:?}: the first ruler moves alone");
    }
}

#[test]
fn a_click_sets_the_cursor_and_shift_drag_selects() {
    for o in Orientation::ALL {
        let mut h = page("A cursor", o);
        let r3 = status(&h, 3).expect("r3");
        assert!(r3.ends_with("selection none"), "{r3}");
        let at = on_rung(&h, 3, o);
        click(&mut h, at);
        let clicked = status(&h, 3).expect("r3");
        assert_ne!(clicked.split(" · cursor ").nth(1), r3.split(" · cursor ").nth(1), "{o:?}: a new cursor");
        assert!(clicked.ends_with("selection none"), "{o:?}: rung 3 shows no selection: {clicked}");

        let mut h = page("A selection", o);
        let r4 = status(&h, 4).expect("r4");
        assert_eq!(
            r4.split(" · cursor ").nth(1),
            Some("5.452837400 · selection 0.250000000 s"),
            "{o:?}: rung 4's cursor and selection"
        );
        let at = on_rung(&h, 4, o);
        drag(&mut h, at, back(at, o), Modifiers::SHIFT);
        let selected = status(&h, 4).expect("r4");
        assert_ne!(
            selected.split(" · selection ").nth(1),
            r4.split(" · selection ").nth(1),
            "{o:?}: Shift+drag selects: {selected}"
        );
    }
}

#[test]
fn the_fold_knobs_change_the_idle_rungs() {
    let mut h = page("Idle stretch folded", Orientation::Horizontal);
    assert!(status(&h, 9).is_some_and(|s| s.ends_with("folds 1 · skips 0")), "{:?}", status(&h, 9));
    h.get_by_label("folding").click();
    h.run_steps(2);
    assert!(readout(&h).contains("folds off"), "{}", readout(&h));
    assert!(status(&h, 9).is_some_and(|s| s.ends_with("folds 0 · skips 0")), "{:?}", status(&h, 9));
    let h = page("Idle stretch in true time", Orientation::Horizontal);
    assert!(status(&h, 10).is_some_and(|s| s.ends_with("folds 0 · skips 1")), "{:?}", status(&h, 10));
}

#[test]
fn rung_12_reads_the_drift_on_both_clocks() {
    let mut h = page("Drifting clocks", Orientation::Horizontal);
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

/// Columns of rung `n`'s ruler body, from 40 % to 95 % of the window across, with ink in the band under the labels
/// where every style draws its comb.
fn comb_columns(h: &mut H, n: usize) -> usize {
    let c = caption(h, n);
    let image = h.render().expect("render with wgpu (llvmpipe)");
    let ppp = h.ctx.pixels_per_point();
    let px = |pt: f32| (pt * ppp).round() as u32;
    let (y0, y1) = (px(c.bottom() + COMB_PT.0), px(c.bottom() + COMB_PT.1));
    (px(WINDOW.x * 0.4)..px(WINDOW.x * 0.95))
        .filter(|&x| (y0..y1).any(|y| image.get_pixel(x, y).0[..3].iter().all(|&v| v < DARK)))
        .count()
}

/// The comb's band under a rung's caption at ruler size 100 %, points: below the labels, above the offsets.
const COMB_PT: (f32, f32) = (20.0, 34.0);
/// A channel below this is ink, not the ruler's background.
const DARK: u8 = 200;

#[test]
fn the_wall_alone_draws_its_comb_in_every_style() {
    let mut h = page("Wall time alone", Orientation::Horizontal);
    for style in ["A", "B", "C"] {
        h.get_by_label(style).click();
        h.run_steps(3);
        let n = comb_columns(&mut h, 1);
        assert!(n > 20, "style {style}: {n} columns of comb");
    }
}
