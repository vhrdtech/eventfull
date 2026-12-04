//! The series lane pages (frame 4's Zoomed out, Zoomed in, Change of scale and N channels panels, then panels of NaN,
//! of a track grown past its range, of an autoranging meter and of a heading that wraps, a page each): the channels switch changes the lane,
//! the range switch the grown track, the pointer pans and zooms it, and every lane is read whole.

use egui::{Pos2, pos2};
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};

use crate::panel::{H, click, drag_back, label, span_s, window};
use crate::{WINDOW, gallery};

/// The pages, and the panel's name in its status line.
const PAGES: [(&str, &str); 8] = [
    ("Samples up close", "in"),
    ("Envelope from summaries", "out"),
    ("One lane per channel", "lanes"),
    ("A change of scale", "scale"),
    ("NaN and infinities", "nan"),
    ("Grown past its range", "grown"),
    ("Autoranging meter", "autorange"),
    ("A heading that wraps", "heading"),
];

/// The page of panel `panel`.
fn page_of(panel: &str) -> &'static str {
    PAGES.iter().find(|p| p.1 == panel).map(|p| p.0).expect("a page")
}

fn readout(h: &H) -> String {
    label(h, "series lane · channels").expect("the readout line")
}

/// Panel `name`'s status: its window, lanes, level and reads.
fn status(h: &H, name: &str) -> String {
    label(h, &format!("{name} · ")).unwrap_or_else(|| panic!("{name}'s status; the page: {:?}", label(h, "No sample data")))
}

fn page(panel: &str, o: Orientation) -> H {
    let mut h = gallery(Settings {
        page: page_of(panel).to_owned(),
        orientation: o,
        ..Settings::default()
    });
    h.run_steps(3);
    h
}

/// A point on the lane of the panel captioned `caption`: under it (horizontal), or in its column below the head.
fn on_panel(h: &H, caption: &str, o: Orientation) -> Pos2 {
    let c = h
        .query_all_by_label_contains(caption)
        .find(|node| node.accesskit_node().value().is_some_and(|l| l == caption))
        .map(|node| node.rect())
        .expect("the caption");
    match o {
        Orientation::Horizontal => pos2(WINDOW.x * 0.6, c.bottom() + 60.0),
        Orientation::Vertical => pos2(c.left() + 60.0, WINDOW.y * 0.8),
    }
}

/// The lanes a panel's status counts.
fn lanes(h: &H, panel: &str) -> String {
    status(h, panel).split(" · ").nth(2).map(str::to_owned).expect("lanes")
}

#[test]
fn the_channels_switch_applies_to_the_lane() {
    for o in Orientation::ALL {
        for (panel, drawn, as_lanes) in [
            ("out", "1 lane", "3 lanes"),
            ("in", "1 lane", "3 lanes"),
            ("scale", "1 lane", "1 lane"),
            ("lanes", "3 lanes", "3 lanes"),
        ] {
            let mut h = page(panel, o);
            assert!(
                readout(&h).starts_with("series lane · channels as drawn · range widen · laid out "),
                "{o:?}: {}",
                readout(&h)
            );
            assert_eq!(lanes(&h, panel), drawn, "{o:?} {panel}: as frame 4 draws it");
            h.get_by_label("lanes").click();
            h.run_steps(2);
            assert!(readout(&h).starts_with("series lane · channels lanes · "), "{o:?}: {}", readout(&h));
            assert_eq!(lanes(&h, panel), as_lanes, "{o:?} {panel}: the microphone has one channel");
            h.get_by_label("overlay").click();
            h.run_steps(2);
            assert_eq!(lanes(&h, panel), "1 lane", "{o:?} {panel}");
        }
    }
}

#[test]
fn every_lane_is_read_whole_in_both_orientations() {
    for o in Orientation::ALL {
        for (_, panel) in PAGES {
            let h = page(panel, o);
            let s = status(&h, panel);
            assert!(s.contains(" samples read"), "{o:?}: read whole: {s}");
            assert!(!s.contains("stopped at") && !s.contains("refused"), "{o:?}: read whole: {s}");
        }
        assert!(status(&page("out", o), "out").contains(" · level "), "{o:?}: zoomed out reads summaries");
        assert!(status(&page("in", o), "in").contains(" · samples · 0 nodes · "), "{o:?}: zoomed in reads samples");
    }
}

#[test]
fn a_drag_pans_and_ctrl_wheel_zooms_the_lane() {
    for o in Orientation::ALL {
        let mut h = page("scale", o);
        let before = status(&h, "scale");
        let at = on_panel(&h, "Change of scale", o);
        drag_back(&mut h, at, o);
        let after = status(&h, "scale");
        assert_ne!(window(&after), window(&before), "{o:?}: the microphone's panel moved");
        assert_eq!(span_s(&after), span_s(&before), "{o:?}: a pan keeps the span");

        let mut h = page("out", o);
        let before = status(&h, "out");
        let at = on_panel(&h, "Zoomed out: envelope from summaries", o);
        h.hover_at(at);
        h.run();
        h.event(egui::Event::Zoom(2.0));
        h.run_steps(3);
        let after = status(&h, "out");
        assert!(span_s(&after) < span_s(&before), "{o:?}: zoomed in: {before} to {after}");
    }
}

/// NaN and infinities marked, and the grown track widened or marked past its range as the range switch says, which
/// only the grown track's page shows.
#[test]
fn the_range_switch_decides_the_grown_track() {
    for o in Orientation::ALL {
        let h = page("nan", o);
        let nan = status(&h, "nan");
        assert!(nan.contains(" · marked 1 over, 1 under, 2 NaN"), "{o:?}: {nan}");
        assert!(h.query_by_label("fixed").is_none(), "{o:?}: no range switch without the grown track");
        let mut h = page("grown", o);
        let grown = status(&h, "grown");
        assert!(grown.ends_with(" · marked 1 widened"), "{o:?}: {grown}");
        h.get_by_label("fixed").click();
        h.run_steps(2);
        assert!(
            readout(&h).starts_with("series lane · channels as drawn · range fixed · "),
            "{o:?}: {}",
            readout(&h)
        );
        let grown = status(&h, "grown");
        assert!(
            grown.contains(" over, ") && grown.contains(" under") && !grown.contains("widened"),
            "{o:?}: {grown}"
        );
    }
}

/// A click on a lane puts the cursor there: the lane gives the value of each channel under it, on a sample or between two
/// samples, in the lane's prefix and digits, and a click elsewhere moves it.
#[test]
fn a_click_puts_the_cursor_and_its_value() {
    for o in Orientation::ALL {
        let mut h = page("in", o);
        assert!(!status(&h, "in").contains(" · cursor "), "{o:?}: no cursor yet");
        let at = on_panel(&h, "Zoomed in: samples", o);
        click(&mut h, at);
        let s = status(&h, "in");
        let values = s.split(" · cursor ").nth(1).unwrap_or_else(|| panic!("{o:?}: a cursor value: {s}"));
        assert_eq!(values.split(" | ").count(), 3, "{o:?}: one per channel: {values}");
        assert!(
            values.split(" | ").all(|v| v.ends_with(" A") && !v.contains('~')),
            "{o:?}: in the lane's digits: {values}"
        );
    }
}

/// The autoranging meter's page: its value axis drawn linear, toggled to log by L over the lane's head,
/// fitted to the window by a double-click, and back to linear and the whole track from the head's menu.
#[test]
fn the_value_axis_toggles_log_and_autoscales_from_the_head() {
    for o in Orientation::ALL {
        let mut h = page("autorange", o);
        let axis = |h: &H| status(h, "autorange").split(" · ").nth(3).map(str::to_owned).expect("the axis");
        assert_eq!(axis(&h), "0 to 20 mA", "{o:?}");
        let head = h.get_by_label("supply.current value axis").rect().center();
        h.hover_at(head);
        h.run();
        h.key_press(egui::Key::L);
        h.run_steps(3);
        assert_eq!(axis(&h), "log 10 \u{b5}A to 100 mA", "{o:?}: L toggles log");
        // a frame apart, and the harness' frames are 0.25 s each: a double-click may take a second here
        h.ctx.options_mut(|opt| opt.input_options.max_double_click_delay = 1.0);
        h.get_by_label("supply.current value axis").click();
        h.step();
        h.get_by_label("supply.current value axis").click();
        h.run_steps(3);
        let fitted = status(&h, "autorange");
        assert!(
            axis(&h).starts_with("log ") && axis(&h).ends_with(", fitted"),
            "{o:?}: a double-click fits: {fitted}"
        );
        h.get_by_label("supply.current value axis").click_secondary();
        h.run_steps(2);
        h.get_by_label("Linear (L)").click();
        h.run_steps(2);
        assert!(
            !axis(&h).starts_with("log ") && axis(&h).ends_with(", fitted"),
            "{o:?}: linear, still fitted: {}",
            axis(&h)
        );
        h.get_by_label("supply.current value axis").click_secondary();
        h.run_steps(2);
        h.get_by_label("Whole track").click();
        h.run_steps(2);
        assert_eq!(axis(&h), "0 to 20 mA", "{o:?}: back on the whole track");
    }
}
