//! The debug overlay pages (TL-68, a page per lane and zoom): on, the lane has its overlay; its parts switch alone; off,
//! it has none. Its styles (TL-76) switch on the page, and the bands under a lane follow its pans and zooms.

use egui::{Pos2, pos2};
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};

use crate::panel::{H, drag_back, label};
use crate::{WINDOW, gallery};

/// The pages, and the panel's name in its status line.
const PAGES: [(&str, &str); 5] = [
    ("Overlay on single frames", "events z5"),
    ("Overlay where frames merge", "events z3"),
    ("Overlay on the whole run", "events z1"),
    ("Overlay on series samples", "series in"),
    ("Overlay on series summaries", "series out"),
];

fn page(name: &str, o: Orientation) -> H {
    let mut h = gallery(Settings { page: name.to_owned(), orientation: o, ..Settings::default() });
    h.run_steps(3);
    h
}

fn readout(h: &H) -> String {
    label(h, "debug overlay · ").expect("the readout line")
}

fn status(h: &H, name: &str) -> Option<String> {
    label(h, &format!("{name} · "))
}

#[test]
fn the_lane_has_its_overlay_until_switched_off() {
    for o in Orientation::ALL {
        let mut h = page("Overlay on the whole run", o);
        let all = readout(&h);
        let switches = all.split(" · ruler ").next().unwrap_or_default();
        assert_eq!(
            switches,
            "debug overlay · on · style facts · boundaries on · levels on · timings on · damage on · chunks on · pieces on · pyramid on · memory on",
            "{all}"
        );
        let z1 = status(&h, "events z1").expect("the first panel");
        assert!(z1.ends_with(" facts") && !z1.ends_with(" 0 facts"), "{o:?}: {z1}");
        h.get_by_label("timings").click();
        h.run_steps(2);
        assert!(readout(&h).contains("timings off"));
        let fewer = status(&h, "events z1").expect("the first panel");
        assert!(fewer.ends_with(" 3 facts"), "timings off: one line fewer: {fewer}");
        h.get_by_label("overlay").click();
        h.run_steps(2);
        let off = status(&h, "events z1").expect("the first panel");
        assert!(off.ends_with("overlay off"), "{o:?}: {off}");
    }
}

/// A point on the lane of the panel captioned `start`, near the middle of the time axis.
fn on_panel(h: &H, start: &str, o: Orientation) -> Pos2 {
    let c = h
        .query_all_by_label_contains(start)
        .find(|n| n.accesskit_node().value().is_some_and(|l| l.starts_with(start)))
        .map(|n| n.rect())
        .expect("the caption");
    match o {
        Orientation::Horizontal => pos2(WINDOW.x * 0.6, c.bottom() + 50.0),
        Orientation::Vertical => pos2(c.left() + 60.0, WINDOW.y * 0.6),
    }
}

/// The chunk boxes' starts a panel's status names.
fn starts(h: &H, name: &str) -> Vec<f64> {
    let s = status(h, name).expect("the panel");
    let list = s
        .split(" chunk boxes at ")
        .nth(1)
        .and_then(|r| r.split(" · ").next())
        .unwrap_or_else(|| panic!("no chunk boxes: {s}"));
    list.split(' ').map(|x| x.parse().expect("a point")).collect()
}

/// The style switches on the page; in the layout and memory styles every page's lane has its chunk boxes, and they
/// follow a pan by the points dragged and widen with a zoom in.
#[test]
fn the_styles_switch_and_the_bands_follow_pans_and_zooms() {
    for (name, panel) in PAGES {
        let mut h = page(name, Orientation::Horizontal);
        for st in ["layout", "memory"] {
            h.get_by_label(st).click();
            h.run_steps(3);
            let s = status(&h, panel).unwrap_or_else(|| panic!("{name}: {panel}'s status"));
            assert!(s.contains(" chunk boxes at "), "{name} {st}: {s}");
        }
    }
    for o in Orientation::ALL {
        let mut h = page("Overlay on the whole run", o);
        let z1 = status(&h, "events z1").expect("the first panel");
        assert!(!z1.contains("chunk boxes"), "{o:?}: facts style: {z1}");
        h.get_by_label("memory total").click();
        h.run_steps(2);
        assert!(readout(&h).contains("memory off"), "the part switch, not the style");
        h.get_by_label("memory total").click();
        h.run_steps(2);
        for st in ["layout", "memory"] {
            h.get_by_label(st).click();
            h.run_steps(3);
            assert!(readout(&h).contains(&format!("style {st}")), "{o:?}: {}", readout(&h));
        }
        h.get_by_label("layout").click();
        h.run_steps(3);
        let before = starts(&h, "events z1");
        assert!(before.len() >= 3, "{o:?}: {before:?}");
        let at = on_panel(&h, "Event lane, zoom 1", o);
        drag_back(&mut h, at, o);
        let after = starts(&h, "events z1");
        // every box that stays in view moved back by the 150 points dragged, to the point
        let moved: Vec<f64> = before.iter().filter(|b| **b >= 151.0).map(|b| b - 150.0).collect();
        let found = moved.iter().filter(|m| after.iter().any(|a| (a - **m).abs() <= 1.0)).count();
        assert!(
            found >= 1 && found == moved.iter().filter(|m| **m <= after.last().copied().unwrap_or(0.0)).count(),
            "{o:?}: {before:?} panned to {after:?}"
        );
        // the median spacing of the boxes listed: a box across the run's long pause does not decide it
        let gap = |v: &[f64]| {
            let mut d: Vec<f64> = v.iter().zip(v.iter().skip(1)).map(|(a, b)| b - a).collect();
            d.sort_by(f64::total_cmp);
            d.get(d.len() / 2).copied().unwrap_or(0.0)
        };
        h.hover_at(at);
        h.run();
        h.event(egui::Event::Zoom(2.0));
        h.run_steps(3);
        let zoomed = starts(&h, "events z1");
        assert!(gap(&zoomed) > gap(&after), "{o:?}: a zoom in widens the boxes: {after:?} to {zoomed:?}");
    }
}
