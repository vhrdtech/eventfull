//! The registry and every page under every switch.

use egui_kittest::kittest::Queryable;
use eventfull_gallery::{Orientation, Scale, Settings, ThemeChoice, entries};

use crate::gallery;

/// The pages there are, by group then name. A new page adds its name here.
const EXPECTED: [(&str, &str); 13] = [
    ("Assembly", "Media"),
    ("Assembly", "Store"),
    ("Assembly", "Transport"),
    ("Assembly", "Video"),
    ("Assembly", "Window"),
    ("Elements", "Debug overlay"),
    ("Elements", "Event lane"),
    ("Elements", "Packet rows"),
    ("Elements", "Ruler"),
    ("Elements", "Series lane"),
    ("Foundations", "Theme"),
    ("Foundations", "View model"),
    ("Live", "Live"),
];

#[test]
fn registry_holds_the_expected_pages() {
    let found: Vec<(&str, &str)> = entries().iter().map(|e| (e.group, e.name)).collect();
    assert_eq!(found, EXPECTED);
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
fn every_scale_applies_on_every_page() {
    for entry in entries() {
        for scale in Scale::ALL {
            let mut h = gallery(Settings { page: entry.name.to_owned(), scale, ..Settings::default() });
            h.run_steps(3);
            assert_eq!(h.ctx.pixels_per_point(), scale.zoom_factor(), "{} {scale:?}", entry.name);
            assert_eq!(h.state().shown(), Some(entry.name), "{scale:?}");
        }
    }
}

#[test]
fn an_unknown_page_shows_the_first() {
    let mut h = gallery(Settings { page: "gone".to_owned(), ..Settings::default() });
    h.run_steps(2);
    assert_eq!(h.state().shown(), entries().first().map(|e| e.name));
}

#[test]
fn clicking_a_page_in_the_list_shows_it() {
    let mut h = gallery(Settings { page: "Theme".to_owned(), ..Settings::default() });
    h.run_steps(2);
    h.get_by_label("View model").click();
    h.run_steps(2);
    assert_eq!(h.state().shown(), Some("View model"));
    assert_eq!(h.state().settings().page, "View model");
}
