//! The series lane page (frame 4, its Zoomed out, Zoomed in, Change of scale and N channels panels, then panels of
//! NaN and of a track grown past its range): the channels switch changes every lane, the range switch the grown
//! track, the pointer pans and zooms one panel alone, and every lane is read whole.

use egui::{Pos2, pos2};
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_gallery::{Orientation, Settings};

use crate::panel::{H, click, drag_back, label, scroll_on, span_s, window};
use crate::{WINDOW, gallery};

/// The panels' names in their status lines, in order.
const PANELS: [&str; 4] = ["out", "in", "scale", "lanes"];

fn readout(h: &H) -> String {
    label(h, "series lane · channels").expect("the readout line")
}

/// Panel `name`'s status: its window, lanes, level and reads.
fn status(h: &H, name: &str) -> String {
    label(h, &format!("{name} · ")).unwrap_or_else(|| panic!("{name}'s status; the page: {:?}", label(h, "No sample data")))
}

fn page(o: Orientation) -> H {
    let mut h = gallery(Settings {
        page: "Series lane".to_owned(),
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
        Orientation::Vertical => pos2(c.left() + 60.0, WINDOW.y * 0.7),
    }
}

#[test]
fn the_channels_switch_applies_to_every_lane() {
    for o in Orientation::ALL {
        let mut h = page(o);
        assert!(
            readout(&h).starts_with("series lane · channels as drawn · range widen · laid out "),
            "{o:?}: {}",
            readout(&h)
        );
        let lanes = |h: &H| PANELS.map(|p| status(h, p).split(" · ").nth(2).map(str::to_owned).expect("lanes"));
        assert_eq!(lanes(&h), ["1 lane", "1 lane", "1 lane", "3 lanes"], "{o:?}: as frame 4 draws them");
        h.get_by_label("lanes").click();
        h.run_steps(2);
        assert!(readout(&h).starts_with("series lane · channels lanes · "), "{o:?}: {}", readout(&h));
        assert_eq!(lanes(&h), ["3 lanes", "3 lanes", "1 lane", "3 lanes"], "{o:?}: the microphone has one channel");
        h.get_by_label("overlay").click();
        h.run_steps(2);
        assert_eq!(lanes(&h), ["1 lane"; 4], "{o:?}");
    }
}

#[test]
fn every_lane_is_read_whole_in_both_orientations() {
    for o in Orientation::ALL {
        let h = page(o);
        for p in PANELS {
            let s = status(&h, p);
            assert!(s.ends_with(" samples read"), "{o:?}: read whole: {s}");
        }
        assert!(status(&h, "out").contains(" · level "), "{o:?}: zoomed out reads summaries");
        assert!(status(&h, "in").contains(" · samples · 0 nodes · "), "{o:?}: zoomed in reads samples");
    }
}

#[test]
fn a_drag_pans_one_panel_alone() {
    for o in Orientation::ALL {
        let mut h = page(o);
        let before = (status(&h, "out"), status(&h, "scale"));
        let at = on_panel(&h, "Change of scale", o);
        drag_back(&mut h, at, o);
        let after = (status(&h, "out"), status(&h, "scale"));
        assert_ne!(window(&after.1), window(&before.1), "{o:?}: the microphone's panel moved");
        assert_eq!(span_s(&after.1), span_s(&before.1), "{o:?}: a pan keeps the span");
        assert_eq!(window(&after.0), window(&before.0), "{o:?}: zoomed out stayed");
    }
}

#[test]
fn ctrl_wheel_zooms_one_panel_alone() {
    for o in Orientation::ALL {
        let mut h = page(o);
        let before = (status(&h, "out"), status(&h, "lanes"));
        let at = on_panel(&h, "Zoomed out: envelope from summaries", o);
        h.hover_at(at);
        h.run();
        h.event(egui::Event::Zoom(2.0));
        h.run_steps(3);
        let after = (status(&h, "out"), status(&h, "lanes"));
        assert!(span_s(&after.0) < span_s(&before.0), "{o:?}: zoomed in: {} to {}", before.0, after.0);
        assert_eq!(window(&after.1), window(&before.1), "{o:?}: the lanes panel stayed");
    }
}

/// The last two panels, scrolled to: NaN and infinities marked, and the grown track widened or marked past its range
/// as the range switch says.
#[test]
fn the_range_switch_decides_the_grown_track() {
    for o in Orientation::ALL {
        let mut h = page(o);
        let over = on_panel(&h, "Zoomed out: envelope from summaries", o);
        scroll_on(&mut h, over, o);
        let nan = status(&h, "nan");
        assert!(nan.contains(" · marked 1 over, 1 under, 2 NaN"), "{o:?}: {nan}");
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

/// A click on a lane puts the cursor there: the lane gives the value of each channel under it, exact or between two
/// samples, and a click elsewhere moves it.
#[test]
fn a_click_puts_the_cursor_and_its_value() {
    for o in Orientation::ALL {
        let mut h = page(o);
        assert!(!status(&h, "in").contains(" · cursor "), "{o:?}: no cursor yet");
        let at = on_panel(&h, "Zoomed in: samples", o);
        click(&mut h, at);
        let s = status(&h, "in");
        let values = s.split(" · cursor ").nth(1).unwrap_or_else(|| panic!("{o:?}: a cursor value: {s}"));
        assert_eq!(values.split(" | ").count(), 3, "{o:?}: one per channel: {values}");
        assert!(values.split(" | ").all(|v| v.ends_with(" A") && !v.contains('~')), "{o:?}: exact: {values}");
        assert!(!status(&h, "out").contains(" · cursor "), "{o:?}: only the clicked panel");
    }
}

/// The autoranging meter's panel, scrolled to: its value axis drawn linear, toggled to log by L over the lane's head,
/// fitted to the window by a double-click, and back to linear and the whole track from the head's menu.
#[test]
fn the_value_axis_toggles_log_and_autoscales_from_the_head() {
    for o in Orientation::ALL {
        let mut h = page(o);
        let over = on_panel(&h, "Zoomed out: envelope from summaries", o);
        scroll_on(&mut h, over, o);
        let axis = |h: &H| status(h, "autorange").split(" · ").nth(3).map(str::to_owned).expect("the axis");
        assert_eq!(axis(&h), "0 to 0.02 A", "{o:?}");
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
        assert_eq!(axis(&h), "0 to 0.02 A", "{o:?}: back on the whole track");
    }
}
