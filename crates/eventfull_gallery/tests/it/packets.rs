//! The packet rows page (frame v02): its panels lay out rows and groups with time down, whatever the gallery's switch,
//! and a click on a row grows its card.

use egui::pos2;
use egui_kittest::kittest::Queryable;
use eventfull_gallery::{Orientation, Settings};

use crate::panel::{H, click, label};
use crate::{WINDOW, gallery};

fn page(o: Orientation) -> H {
    let mut h = gallery(Settings {
        page: "Packet rows".to_owned(),
        orientation: o,
        ..Settings::default()
    });
    h.run_steps(3);
    h
}

/// Panel `name`'s status: its window, rows, groups and card.
fn status(h: &H, name: &str) -> Option<String> {
    label(h, &format!("{name} · "))
}

#[test]
fn panels_lay_out_rows_with_time_down() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let h = page(o);
        let s = status(&h, "z3").expect("z3's status");
        assert!(s.contains(" rows · ") && s.contains(" groups"), "{s}");
        assert!(!s.contains(" 0 rows"), "rows at 100 ms: {s}");
    }
}

/// A click down z3's column hits a row: it grows its card, named in the status; a second click lets go of it.
#[test]
fn a_click_on_a_row_grows_its_card() {
    let mut h = page(Orientation::Vertical);
    let caption = h
        .query_all_by_label_contains("100 ms: rows a line apart")
        .next()
        .map(|n| n.rect())
        .expect("z3's caption");
    let x = caption.left() + 120.0;
    let mut hit = None;
    let mut y = caption.bottom() + 60.0;
    while y < WINDOW.y - 40.0 {
        click(&mut h, pos2(x, y));
        if status(&h, "z3").is_some_and(|s| s.contains("card of #")) {
            hit = Some(y);
            break;
        }
        y += 6.0;
    }
    let y = hit.expect("a row down the column");
    click(&mut h, pos2(x, y));
    let s = status(&h, "z3").expect("z3's status");
    assert!(!s.contains("card of #"), "a second click lets go: {s}");
}
