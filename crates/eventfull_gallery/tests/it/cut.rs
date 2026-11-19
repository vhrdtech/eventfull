//! Cut texts and the ruler's head: every text a ruler or a row cuts shows its full form on hover, and the style switch
//! in a row page's ruler head picks the style of every ruler on the page.

use egui::Rect;
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};

use crate::gallery;
use crate::panel::{H, click, label};

fn page(name: &str, o: Orientation) -> H {
    let mut h = gallery(Settings { page: name.to_owned(), orientation: o, ..Settings::default() });
    h.run_steps(3);
    h
}

/// Frames of 1/60 s a resting pointer takes to bring up a tooltip: past egui's half second delay.
const TOOLTIP_STEPS: usize = 40;

/// Every text shown cut, by what it shows, and where.
fn cuts(h: &H) -> Vec<(String, Rect)> {
    h.query_all_by_label_contains("\u{2026}")
        .filter_map(|n| Some((n.accesskit_node().value()?, n.rect())))
        .filter(|(l, _)| l.ends_with('\u{2026}'))
        .collect()
}

/// The texts on screen other than `shown` holding `part`.
fn holding(h: &H, part: &str, shown: &str) -> Vec<String> {
    // every node: a label's text is its value
    h.query_all_by_label_contains("")
        .flat_map(|n| [n.accesskit_node().label(), n.accesskit_node().value()])
        .flatten()
        .filter(|t| t != shown && t.contains(part))
        .collect()
}

/// The ruler ladder and the event row, series row and debug overlay lane pages, in both orientations: each text cut
/// with an ellipsis (a clock's name, the prefix the labels leave out) lies clear of the ruler style switch and answers
/// the pointer with its full form, a text that was not there before and holds what it shows.
#[test]
fn every_cut_text_on_the_rulers_shows_its_full_form() {
    for name in ["Ruler", "Event row", "Series row", "Debug overlay"] {
        for o in Orientation::ALL {
            let mut h = page(name, o);
            let found = cuts(&h);
            if name == "Ruler" {
                assert!(!found.is_empty(), "{o:?}: the heads' prefixes end in an ellipsis");
            }
            let cells: Vec<Rect> = h.query_all_by_label_contains("ruler style ").map(|n| n.rect()).collect();
            for (shown, rect) in found {
                // a text's box holds its line spacing: a point of it may touch a cell
                for cell in &cells {
                    assert!(
                        !rect.shrink(1.0).intersects(*cell),
                        "{name} {o:?}: {shown:?} at {rect:?} under a switch cell {cell:?}"
                    );
                }
                let part = shown.trim_end_matches('\u{2026}').trim_end();
                // the pointer off every text first, so no tooltip of the last one stays
                h.hover_at(egui::pos2(2.0, 2.0));
                h.run_steps(3);
                let before = holding(&h, part, &shown);
                h.hover_at(rect.center());
                // a tooltip shows once the pointer has rested past egui's tooltip delay
                h.run_steps(TOOLTIP_STEPS);
                let new: Vec<String> = holding(&h, part, &shown).into_iter().filter(|t| !before.contains(t)).collect();
                assert!(!new.is_empty(), "{name} {o:?}: hovering {shown:?} shows its full form");
            }
        }
    }
}

/// The readout's ruler part: its style letter and thickness, "C 36".
fn ruler_of(readout: &str) -> String {
    readout.rsplit(" · ruler ").next().unwrap_or_default().trim_end_matches(" pt").to_owned()
}

/// On the event row, series row and debug overlay pages, in both orientations, a click on each cell of a ruler head's switch picks that
/// style for every ruler of the page, each style its own thickness.
#[test]
fn a_row_page_switch_picks_the_ruler_style() {
    for (name, readout) in [
        ("Event row", "event row · glyph"),
        ("Series row", "series row · channels"),
        ("Debug overlay", "debug overlay · "),
    ] {
        for o in Orientation::ALL {
            let mut h = page(name, o);
            let mut seen = Vec::new();
            for letter in ["A", "B", "C"] {
                let cell = h
                    .get_all_by_label(&format!("ruler style {letter}"))
                    .next()
                    .map(|n| n.rect())
                    .expect("a switch cell");
                click(&mut h, cell.center());
                let now = ruler_of(&label(&h, readout).expect("the readout"));
                assert!(now.starts_with(&format!("{letter} ")), "{name} {o:?}: {letter} picked: {now}");
                seen.push(now);
            }
            seen.sort();
            seen.dedup();
            assert_eq!(seen.len(), 3, "{name} {o:?}: a thickness each: {seen:?}");
        }
    }
}
