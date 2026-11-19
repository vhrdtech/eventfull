//! The debug overlay page (TL-68): on, every row in view has its overlay; its parts switch alone; off, no row has one.

use egui_kittest::kittest::Queryable;
use eventfull_gallery::{Orientation, Settings};

use crate::gallery;
use crate::panel::{H, label};

fn page(o: Orientation) -> H {
    let mut h = gallery(Settings {
        page: "Debug overlay".to_owned(),
        orientation: o,
        ..Settings::default()
    });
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
fn every_row_in_view_has_its_overlay_until_switched_off() {
    for o in Orientation::ALL {
        let mut h = page(o);
        let all = readout(&h);
        let switches = all.split(" · ruler ").next().unwrap_or_default();
        assert_eq!(switches, "debug overlay · on · boundaries on · levels on · timings on · damage on", "{all}");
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
