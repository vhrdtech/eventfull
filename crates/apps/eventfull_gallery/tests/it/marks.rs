//! The marks of the gallery's frame (TL-381).

use eventfull_gallery::Settings;
use logweaver_marks::fakes::Collect;
use logweaver_marks::{Drain, Filter, Level, set_filter};

#[test]
fn a_frame_marks_its_page_and_what_asked_for_it() {
    let mut h = crate::gallery(Settings { continuous: true, ..Settings::default() });
    h.step();
    set_filter(Filter::up_to(Level::Trace));
    h.step();
    h.step();
    let mut sink = Collect::default();
    Drain::new().drain(&mut sink);
    let names: Vec<&str> = sink
        .marks
        .iter()
        .filter_map(|m| logweaver_marks::callsite(m.callsite))
        .map(logweaver_marks::Callsite::name)
        .collect();
    for name in ["gallery.frame", "gallery.page", "timeline.repaint"] {
        assert!(names.contains(&name), "{name} is marked: {names:?}");
    }
}
