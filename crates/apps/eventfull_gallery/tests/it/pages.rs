//! The registry, the nested page list, every page's story, and every page under every switch.

use egui_kittest::kittest::Queryable;
use eventfull_gallery::{Orientation, Scale, Settings, TextSize, ThemeChoice, entries};

use crate::gallery;

/// The pages there are, in list order: group, element, title. A new page adds its line here.
const EXPECTED: [(&str, &str, &str); 97] = [
    ("Foundations", "Theme", "Colour tokens"),
    ("Foundations", "Theme", "Lane palette"),
    ("Foundations", "Theme", "Fonts and text sizes"),
    ("Foundations", "Theme", "Pixel grid"),
    ("Foundations", "View model", "View model"),
    ("Elements", "Lane heads", "Every kind in every state"),
    ("Elements", "Ruler", "Wall time alone"),
    ("Elements", "Ruler", "Offsets from the window start"),
    ("Elements", "Ruler", "A cursor"),
    ("Elements", "Ruler", "A selection"),
    ("Elements", "Ruler", "Markers and data"),
    ("Elements", "Ruler", "Three ruler styles"),
    ("Elements", "Ruler", "A second clock through its map"),
    ("Elements", "Ruler", "A clock with its own origin"),
    ("Elements", "Ruler", "Idle stretch folded"),
    ("Elements", "Ruler", "Idle stretch in true time"),
    ("Elements", "Ruler", "20 ns across"),
    ("Elements", "Ruler", "Inside one 1 ms tick"),
    ("Elements", "Ruler", "30 years across"),
    ("Elements", "Ruler", "A 32 768 Hz clock"),
    ("Elements", "Ruler", "A 1/3 Hz clock"),
    ("Elements", "Ruler", "A session clock across midnight"),
    ("Elements", "Ruler", "Drifting clocks"),
    ("Elements", "Event lane", "Single frames with full labels"),
    ("Elements", "Event lane", "Single frames with short labels"),
    ("Elements", "Event lane", "Frames merging into groups"),
    ("Elements", "Event lane", "Bursts as groups"),
    ("Elements", "Event lane", "The whole run"),
    ("Elements", "Event lane", "Group glyph board"),
    ("Elements", "Event lane", "Groups over unchecked chunks"),
    ("Elements", "Event lane", "States as bands"),
    ("Elements", "Event lane", "Overlapping items in rows"),
    ("Elements", "Event lane", "Pointing at items in rows"),
    ("Elements", "Series lane", "Samples up close"),
    ("Elements", "Series lane", "Envelope from summaries"),
    ("Elements", "Series lane", "One lane per channel"),
    ("Elements", "Series lane", "A change of scale"),
    ("Elements", "Series lane", "NaN and infinities"),
    ("Elements", "Series lane", "Grown past its range"),
    ("Elements", "Series lane", "Autoranging meter"),
    ("Elements", "Series lane", "A heading that wraps"),
    ("Elements", "Series lane", "Bits as a digital lane"),
    ("Elements", "Series lane", "A tumbling body"),
    ("Elements", "Small lane", "Small lane states"),
    ("Elements", "Small lane", "Sixty-four small lanes"),
    ("Elements", "Icon lane", "Icons along a lane"),
    ("Elements", "Packet rows", "Every frame a row"),
    ("Elements", "Packet rows", "One tick and a long frame"),
    ("Elements", "Packet rows", "Rows a line apart"),
    ("Elements", "Packet rows", "Bursts as row groups"),
    ("Elements", "Packet rows", "The whole run as density"),
    ("Elements", "Packet rows", "Text wrapped to the next row"),
    ("Elements", "Debug overlay", "Overlay on single frames"),
    ("Elements", "Debug overlay", "Overlay where frames merge"),
    ("Elements", "Debug overlay", "Overlay on the whole run"),
    ("Elements", "Debug overlay", "Overlay on series samples"),
    ("Elements", "Debug overlay", "Overlay on series summaries"),
    ("Assembly", "Window", "Window"),
    ("Assembly", "Window", "Lanes past both edges"),
    ("Assembly", "Window", "Standard view widths"),
    ("Assembly", "Window", "Following the playhead"),
    ("Assembly", "Window", "Before the first marker"),
    ("Assembly", "Store", "Timeline over a store"),
    ("Assembly", "Store", "Lane sizes per orientation"),
    ("Assembly", "Store", "Series channels"),
    ("Assembly", "Store", "Value range of the window"),
    ("Assembly", "Store", "Lane menu"),
    ("Assembly", "Transport", "Transport"),
    ("Assembly", "Transport", "Loop play"),
    ("Assembly", "Video", "Video"),
    ("Assembly", "Clips", "Clips"),
    ("Assembly", "Packet track", "Packets on one clock"),
    ("Assembly", "Lane info", "Lane info"),
    ("Assembly", "Inspector", "Inspector"),
    ("Assembly", "Lane filter", "Filters on every lane kind"),
    ("Assembly", "Jumps", "Jumps on every lane kind"),
    ("Assembly", "Clock maps", "Two hosts' clocks"),
    ("Assembly", "Commentary lane", "Commentary lane"),
    ("Assembly", "View lane", "View lanes"),
    ("Assembly", "View lane", "View lanes in a group"),
    ("Assembly", "View lane", "Host items lane"),
    ("Assembly", "Shape selection", "A rectangle over two lanes"),
    ("Assembly", "Shape selection", "A lasso"),
    ("Assembly", "Shape selection", "A free stroke"),
    ("Assembly", "Tooltips", "Item tooltips"),
    ("Assembly", "Project colours", "Project colours"),
    ("Assembly", "Layers list", "Layers by project"),
    ("Assembly", "Project ends", "Project ends"),
    ("Assembly", "Signal lane", "Digital signals"),
    ("Assembly", "Signal lane", "Signals an app picked"),
    ("Assembly", "XY view", "Path beside the timeline"),
    ("Assembly", "XY view", "Tubes and grids"),
    ("Assembly", "Histogram", "Distribution of a field"),
    ("Assembly", "Comments", "Comments panel"),
    ("Assembly", "Comments", "Lane and panel"),
    ("Assembly", "Media", "Media"),
    ("Live", "Live", "Live stream"),
];

#[test]
fn registry_holds_the_expected_pages_in_list_order() {
    let found: Vec<(&str, &str, &str)> = entries().iter().map(|e| (e.group, e.element, e.name)).collect();
    assert_eq!(found, EXPECTED);
}

#[test]
fn every_page_tells_its_story() {
    let untold: Vec<&str> = entries().iter().filter(|e| !e.story.is_told()).map(|e| e.name).collect();
    assert!(untold.is_empty(), "pages without a whole story: {untold:?}");
}

#[test]
fn titles_and_places_are_unique() {
    let mut names: Vec<&str> = entries().iter().map(|e| e.name).collect();
    let mut orders: Vec<u16> = entries().iter().map(|e| e.order).collect();
    names.sort_unstable();
    orders.sort_unstable();
    let n = names.len();
    names.dedup();
    orders.dedup();
    assert_eq!((names.len(), orders.len()), (n, n), "a title or an order taken twice");
}

#[test]
fn the_story_opens_the_page() {
    let mut h = gallery(Settings { page: "A selection".to_owned(), ..Settings::default() });
    h.run_steps(3);
    let story = entries().into_iter().find(|e| e.name == "A selection").map(|e| e.story).expect("the page");
    for (lead, text) in story.paragraphs() {
        let paragraph = h.query_all_by_label_contains(text).count();
        assert_eq!(paragraph, 1, "{lead}: shown once");
    }
}

#[test]
fn every_page_runs_in_both_themes_and_orientations() {
    for entry in entries() {
        for theme in ThemeChoice::ALL {
            for orientation in Orientation::ALL {
                let settings = Settings {
                    page: entry.name.to_owned(),
                    theme,
                    orientation,
                    ..Settings::default()
                };
                let mut h = gallery(settings);
                h.run_steps(4);
                assert_eq!(h.state().shown(), Some(entry.name), "{theme:?} {orientation:?}");
            }
        }
    }
}

#[test]
fn every_scale_and_text_size_applies_on_every_page() {
    for entry in entries() {
        for scale in Scale::ALL {
            let mut h = gallery(Settings { page: entry.name.to_owned(), scale, ..Settings::default() });
            h.run_steps(3);
            assert_eq!(h.ctx.pixels_per_point(), scale.zoom_factor(), "{} {scale:?}", entry.name);
            assert_eq!(h.state().shown(), Some(entry.name), "{scale:?}");
        }
        for text in TextSize::ALL {
            let mut h = gallery(Settings { page: entry.name.to_owned(), text, ..Settings::default() });
            h.run_steps(3);
            assert_eq!(h.state().shown(), Some(entry.name), "{text:?}");
        }
    }
}

#[test]
fn the_text_size_scales_egui_and_the_theme() {
    let body = |h: &crate::panel::H| h.ctx.global_style().text_styles.get(&egui::TextStyle::Body).map(|f| f.size);
    let design = egui::Style::default()
        .text_styles
        .get(&egui::TextStyle::Body)
        .map(|f| f.size)
        .expect("a body style");
    let mut h = gallery(Settings {
        page: "Fonts and text sizes".to_owned(),
        text: TextSize::T100,
        ..Settings::default()
    });
    h.run_steps(3);
    assert_eq!(body(&h), Some(design));
    let ui_px = eventfull_timeline::theme::Sizes::DEFAULT.text_ui_px;
    assert!(h.query_by_label(&format!("{ui_px:.1} px")).is_some(), "the ui role at the design's size");
    h.get_by_label("1.5×").click();
    h.run_steps(3);
    assert_eq!(h.state().settings().text, TextSize::T150);
    assert_eq!(body(&h), Some(design * 1.5));
    assert!(h.query_by_label(&format!("{:.1} px", ui_px * 1.5)).is_some(), "the ui role grew with it");
}

#[test]
fn an_unknown_page_shows_the_first() {
    let mut h = gallery(Settings { page: "gone".to_owned(), ..Settings::default() });
    h.run_steps(2);
    assert_eq!(h.state().shown(), entries().first().map(|e| e.name));
}

#[test]
fn clicking_a_page_in_the_list_shows_it() {
    let mut h = gallery(Settings { page: "Colour tokens".to_owned(), ..Settings::default() });
    h.run_steps(2);
    h.get_by_label("View model").click();
    h.run_steps(2);
    assert_eq!(h.state().shown(), Some("View model"));
    assert_eq!(h.state().settings().page, "View model");
}

/// An element with several pages folds them under its name, open where the chosen page is; opening another shows its
/// pages, simplest first.
#[test]
fn the_list_nests_an_elements_pages_under_it() {
    let mut h = gallery(Settings { page: "Colour tokens".to_owned(), ..Settings::default() });
    h.run_steps(2);
    assert!(h.query_by_label("Pixel grid").is_some(), "the chosen page's element is open");
    assert!(h.query_by_label("Wall time alone").is_none(), "the ruler's pages are folded");
    h.get_by_label("Ruler").click();
    h.run_steps(2);
    h.get_by_label("Wall time alone").click();
    h.run_steps(2);
    assert_eq!(h.state().shown(), Some("Wall time alone"));
}
