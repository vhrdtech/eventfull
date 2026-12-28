//! A warm frame's lane bodies allocate nothing (TL-87): drawn again into the same batches, frame 2's event lanes at
//! five zooms and frame 4's series lanes allocate nothing in the provider's calls.

use egui::Ui;
use eventfull_timeline::theme::Theme;
use eventfull_view::Orientation;

use crate::{drawn, gpu_harness, with_lanes};

/// The provider's allocations in the last of a few frames of `board`, and the bodies it drew then.
fn warm(size: egui::Vec2, board: impl FnMut(&mut Ui) + 'static) -> (u64, u64) {
    let (builder, render_state) = gpu_harness::<()>();
    let mut h = builder.with_size(size).build_ui(with_lanes(render_state, board));
    for _ in 0..4 {
        h.run();
    }
    drawn();
    h.step();
    drawn()
}

#[test]
fn a_warm_frame_of_event_lanes_allocates_nothing() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let theme = Theme::LIGHT;
        let (bodies, allocations) = warm(crate::events::extent(&theme, o, 5), move |ui| crate::events::zooms(ui, &theme, o));
        assert_eq!(bodies, 5, "{o:?}: the five zooms drawn");
        assert_eq!(allocations, 0, "{o:?}");
    }
}

#[test]
fn a_warm_frame_of_series_lanes_allocates_nothing() {
    for o in [Orientation::Horizontal, Orientation::Vertical] {
        let theme = Theme::DARK;
        let panels = &crate::series::PANELS;
        let (bodies, allocations) = warm(crate::series::extent(&theme, o, panels), move |ui| crate::series::board(ui, &theme, o, panels));
        assert_eq!(bodies, panels.len() as u64, "{o:?}: every panel drawn");
        assert_eq!(allocations, 0, "{o:?}");
    }
}

/// Marks of the bodies filled allocate nothing in a warm frame either (TL-381).
#[test]
fn a_warm_frame_of_event_lanes_allocates_nothing_with_marks_on() {
    use logweaver_marks::{Drain, Filter, Level, set_filter};

    set_filter(Filter::up_to(Level::Trace));
    let (theme, o) = (Theme::LIGHT, Orientation::Horizontal);
    let (bodies, allocations) = warm(crate::events::extent(&theme, o, 5), move |ui| crate::events::zooms(ui, &theme, o));
    assert_eq!((bodies, allocations), (5, 0));
    let mut sink = logweaver_marks::fakes::Collect::default();
    Drain::new().drain(&mut sink);
    let filled = |m: &&logweaver_marks::fakes::Kept| logweaver_marks::callsite(m.callsite).is_some_and(|c| c.name() == "gpu.lane.fill");
    assert!(sink.marks.iter().filter(filled).count() >= 5, "a span for each body");
}
