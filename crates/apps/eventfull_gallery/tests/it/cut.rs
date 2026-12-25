//! Cut texts and the ruler's head: a ruler head cuts a text only where it does not fit, every text a ruler or a lane
//! cuts shows its full form on hover, and the style switch in a lane page's ruler head picks the style of every ruler
//! on the page.

use egui::{Rect, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Gallery, Orientation, Scale, Settings};
use eventfull_timeline::ruler;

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

/// Ruler pages whose heads hold the most: the wall clock, a cursor and selection, a second clock's comb, the drift's
/// strip and comb.
const RULER_PAGES: [&str; 4] = [
    "Wall time alone",
    "A selection",
    "A second clock through its map",
    "Drifting clocks",
];

/// The pages with rulers: those ruler pages, then a page of each lane.
const PAGES: [&str; 7] = [
    "Wall time alone",
    "A selection",
    "A second clock through its map",
    "Drifting clocks",
    "Bursts as groups",
    "Envelope from summaries",
    "Overlay on the whole run",
];

/// Whether `name` is a ruler page, with its own style and size switches.
fn ruler_page(name: &str) -> bool {
    RULER_PAGES.contains(&name)
}

/// The ruler sizes the ruler page offers, by their switch labels.
const SIZES: [&str; 4] = ["85", "100", "125", "150"];

/// The window sizes the heads are checked at, points: a laptop's, a HiDPI laptop's (the owner's) and a wide screen's.
const WINDOWS: [egui::Vec2; 3] = [vec2(1280.0, 860.0), vec2(1728.0, 1036.0), vec2(2560.0, 1440.0)];

/// The ruler heads on screen.
fn heads(h: &H) -> Vec<Rect> {
    h.query_all_by_label(ruler::HEAD_LABEL).map(|n| n.rect()).collect()
}

/// The page `name` in a window `size` points at HiDPI, zoomed by `scale`.
fn page_at(name: &str, o: Orientation, size: egui::Vec2, scale: Scale) -> H {
    let settings = Settings {
        page: name.to_owned(),
        orientation: o,
        scale,
        ..Settings::default()
    };
    let (builder, render_state) = eventfull_headless::gpu_harness();
    let mut h = builder
        .with_size(size)
        .with_pixels_per_point(2.0)
        .build_ui_state(|ui, g: &mut Gallery| g.ui(ui, None), Gallery::new(settings, Some(render_state)));
    h.run_steps(3);
    h
}

/// Sets ruler style `letter`: the page's switch on the ruler page, a head's switch on a lane page.
fn pick_style(h: &mut H, name: &str, letter: &str) {
    if ruler_page(name) {
        h.get_by_label(letter).click();
        h.run_steps(3);
    } else {
        let cell = h
            .get_all_by_label(&format!("ruler style {letter}"))
            .next()
            .map(|n| n.rect())
            .expect("a switch cell");
        click(h, cell.center());
    }
}

/// The sizes to check on page `name`: the ruler page's switch, or the one size a lane page has.
fn sizes(name: &str) -> &'static [&'static str] {
    if ruler_page(name) { &SIZES } else { &SIZES[1..2] }
}

/// Each text cut in a ruler head fills its cell: its natural width is wider than the cell's inner width, so the cut
/// reaches the inner edge within two characters (the one that did not fit and the ellipsis). A cut where the text
/// would fit, such as an ellipsis put after a prefix that fits, ends well short of it. No cut text is under a switch
/// cell.
fn check_heads(h: &H, case: &str) {
    let heads = heads(h);
    assert!(!heads.is_empty(), "{case}: ruler heads on screen");
    let cells: Vec<Rect> = h.query_all_by_label_contains("ruler style ").map(|n| n.rect()).collect();
    for (shown, rect) in cuts(h) {
        let Some(head) = heads.iter().find(|r| r.contains_rect(rect.shrink(1.0))) else {
            continue;
        };
        #[expect(clippy::cast_precision_loss, reason = "a short text")]
        let char_w = rect.width() / shown.chars().count() as f32;
        let inner_right = head.right() - ruler::HEAD_PAD_PX;
        assert!(
            rect.right() >= inner_right - 2.0 * char_w - 0.5,
            "{case}: {shown:?} cut at {rect:?}, short of the inner edge {inner_right} of the head {head:?}"
        );
        for cell in &cells {
            // a text's box holds its line spacing: a point of it may touch a cell
            assert!(!rect.shrink(1.0).intersects(*cell), "{case}: {shown:?} at {rect:?} under a switch cell {cell:?}");
        }
    }
}

/// Hovers each text cut inside the window: each answers with its full form, a text that was not there before and holds
/// what it shows.
fn check_tooltips(h: &mut H, case: &str) {
    // a text scrolled past the window's edge takes no pointer
    let screen = h.ctx.content_rect();
    for (shown, rect) in cuts(h).into_iter().filter(|(_, r)| screen.contains_rect(*r)) {
        let part = shown.trim_end_matches('\u{2026}').trim_end();
        // the pointer off every text first, so no tooltip of the last one stays
        h.hover_at(egui::pos2(2.0, 2.0));
        h.run_steps(3);
        let before = holding(h, part, &shown);
        h.hover_at(rect.center());
        // a tooltip shows once the pointer has rested past egui's tooltip delay
        h.run_steps(TOOLTIP_STEPS);
        let new: Vec<String> = holding(h, part, &shown).into_iter().filter(|t| !before.contains(t)).collect();
        assert!(!new.is_empty(), "{case}: hovering {shown:?} at {rect:?} shows its full form");
    }
    h.hover_at(egui::pos2(2.0, 2.0));
    h.run_steps(3);
}

/// Every page with a ruler, each style, ruler size and orientation, at each window size and zoom: no ruler head
/// cuts a text that fits its cell; the head grows along the axis to show its texts whole, as far as its limit.
#[test]
fn no_ruler_head_cuts_a_text_that_fits() {
    for size in WINDOWS {
        for scale in [Scale::Z100, Scale::Z125, Scale::Z200] {
            for name in PAGES {
                for o in Orientation::ALL {
                    let mut h = page_at(name, o, size, scale);
                    for letter in ["A", "B", "C"] {
                        pick_style(&mut h, name, letter);
                        for s in sizes(name) {
                            if ruler_page(name) {
                                h.get_by_label(s).click();
                                h.run_steps(3);
                            }
                            check_heads(&h, &format!("{name} {o:?} {letter} {s} % in {size:?} at {scale:?}"));
                        }
                    }
                }
            }
        }
    }
}

/// The ruler pages and the event lane, series lane and debug overlay lane pages, each style, ruler size and
/// orientation, in the owner's window: each text cut with an ellipsis (a clock's name, the prefix the labels leave
/// out, a lane's name) answers the pointer with its full form.
#[test]
fn every_cut_text_on_the_rulers_shows_its_full_form() {
    for name in PAGES {
        for o in Orientation::ALL {
            let mut h = page_at(name, o, WINDOWS[1], Scale::Z100);
            for letter in ["A", "B", "C"] {
                pick_style(&mut h, name, letter);
                for s in sizes(name) {
                    if ruler_page(name) {
                        h.get_by_label(s).click();
                        h.run_steps(3);
                    }
                    check_tooltips(&mut h, &format!("{name} {o:?} {letter} {s} %"));
                }
            }
        }
    }
}

/// The readout's ruler part: its style letter and thickness, "C 36".
fn ruler_of(readout: &str) -> String {
    readout.rsplit(" · ruler ").next().unwrap_or_default().trim_end_matches(" pt").to_owned()
}

/// On the event lane, series lane and debug overlay pages, in both orientations, a click on each cell of a ruler head's switch picks that
/// style for every ruler of the page, each style its own thickness.
#[test]
fn a_lane_page_switch_picks_the_ruler_style() {
    for (name, readout) in [
        ("Bursts as groups", "event lane · glyph"),
        ("Envelope from summaries", "series lane · channels"),
        ("Overlay on the whole run", "debug overlay · "),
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
