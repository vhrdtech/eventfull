//! A lane outside the timeline (TL-377).

use std::sync::Arc;

use egui::vec2;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::Tick;
use eventfull_timeline::lane::LaneReader;
use eventfull_timeline::small::{LaneSource, LaneState, SmallLane};
use eventfull_timeline::theme::Theme;

/// Draws no bodies: a test here reads what a lane answers.
struct Nobody;

impl eventfull_timeline::surface::SurfaceProvider for Nobody {
    fn begin(&mut self) {}
    fn surface(&mut self, _theme: &Theme, _surface: &eventfull_timeline::surface::Surface<'_>) {}
    fn finish(&mut self) -> Option<egui::Shape> {
        None
    }
    fn moved(&mut self, _offset: egui::Vec2) -> Option<egui::Shape> {
        None
    }
}

/// The state a lane of `field` answers over a store without its track, the host refusing it for `why`.
fn state(field: Option<&str>, why: Option<&'static str>) -> LaneState {
    let sample = SampleStore::short(1).expect("a store");
    let source = LaneSource {
        track: LaneTrack::of(TrackId(u64::MAX)),
        field: field.map(str::to_owned),
    };
    let mut reader = LaneReader::new(Arc::clone(&sample.store), eventfull_samples::ns_clock().expect("a clock"));
    let mut h = Harness::builder().with_size(vec2(400.0, 80.0)).build_ui_state(
        move |ui, state: &mut Option<LaneState>| {
            reader.follow(ui.ctx(), Tick(0));
            let theme = Theme::for_egui(egui::Theme::Light);
            let lane = SmallLane::new(&source, "Current").size(vec2(236.0, 40.0)).refused(why);
            *state = Some(lane.show(ui, &mut reader, &mut Nobody, &theme).state);
        },
        None,
    );
    h.run_steps(2);
    let size = h.get_by_label("Current").rect().size();
    assert_eq!(size, vec2(236.0, 40.0), "the lane takes the room its host gives it");
    h.state().clone().expect("the lane was shown")
}

#[test]
fn a_lane_without_values_waits_and_says_what_its_host_refuses() {
    assert_eq!(state(Some("current"), None), LaneState::Waiting);
    let refused = "256 values are followed already. Close a panel.";
    assert_eq!(state(None, Some(refused)), LaneState::Refused(refused.to_owned()));
}
