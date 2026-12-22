//! What a lane's menu offers on each kind of lane (TL-298): a setting its kind does not take is disabled and says why
//! on hover, and none of the settings of a spectrogram's lane makes it fail.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_timeline::surface::Body;
use eventfull_view::icons::LaneForm;

use crate::jump::every_kind;
use crate::media::{video, with_frames};
use crate::widget::{State, harness_of, open_menu, settle, state_of};

/// One choice of each setting that only some lanes have.
const CHOICES: [&str; 12] = [
    "Sync lock",
    "icons",
    "Show all rows",
    "presentation time",
    "symmetric about zero",
    "+",
    "range span",
    "fixed, spaces",
    "interpolated",
    "overlaid",
    "60 dB below the top",
    "Low end on top",
];

/// Those of [CHOICES] the menu of `track`'s lane lets one take.
fn offered(h: &mut Harness<'_, State>, track: TrackId) -> Vec<&'static str> {
    open_menu(h, track);
    let on = |label: &&str| !h.get_by_label(label).accesskit_node().is_disabled();
    CHOICES.into_iter().filter(on).collect()
}

/// [offered] by the lane of the track `label` of [every_kind]'s store.
fn offered_by(label: &str) -> Vec<&'static str> {
    let (sample, track) = every_kind(label);
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    offered(&mut h, track)
}

#[test]
fn a_lanes_menu_offers_only_what_its_kind_takes() {
    assert_eq!(offered_by("job.steps"), ["icons", "Show all rows", "+"], "events, no packets with a decode order");
    assert_eq!(offered_by("machine.mode"), ["icons", "+"], "states");
    assert_eq!(
        offered_by("tank.level"),
        ["icons", "symmetric about zero", "+", "range span", "fixed, spaces", "interpolated"],
        "a series of one channel"
    );
    assert_eq!(offered_by("mic0"), ["60 dB below the top", "Low end on top"], "a spectrogram");
}

#[test]
fn an_edit_track_offers_its_sync_lock_and_a_picture_lane_no_setting_of_data() {
    let mut h = harness_of(state_of(SampleStore::with_clips(3).expect("sample store")));
    settle(&mut h, 8);
    let [picture, _] = h.state().sample.edit.expect("the edit tracks");
    assert_eq!(offered(&mut h, picture), ["Sync lock"], "clips");

    let mut h = harness_of(state_of(SampleStore::with_media_clock(4).expect("sample store")));
    settle(&mut h, 8);
    let frames = with_frames(&mut h, Some(video()));
    assert!(offered(&mut h, frames).is_empty(), "pictures");
}

#[test]
fn a_disabled_choice_says_why_on_hover() {
    let (sample, mic) = every_kind("mic0");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    open_menu(&mut h, mic);
    assert!(h.query_by_label_contains("not one value an icon could show").is_none(), "only on hover");
    h.get_by_label("icons").hover();
    h.run_steps(60);
    assert!(h.query_by_label_contains("not one value an icon could show").is_some(), "the reason");
}

/// A layout saved before Draw as was disabled there can hold icons for a spectrogram: its lane keeps its heat map.
#[test]
fn a_spectrogram_set_to_icons_draws_its_heat_map() {
    for form in [LaneForm::Icons, LaneForm::IconsAndData] {
        let (sample, mic) = every_kind("mic0");
        let mut state = state_of(sample);
        state.layout.lane_mut(mic).form = form;
        let mut h = harness_of(state);
        settle(&mut h, 8);
        let timeline = h.state().timeline.as_ref().expect("timeline");
        assert_eq!(timeline.lane_error(mic).map(|e| e.to_string()), None, "{form:?}");
        assert!(matches!(timeline.body(mic), Some(Body::Heatmap(_))), "{form:?}: a heat map");
        assert!(timeline.icon_row(mic).is_none(), "{form:?}: no row of icons");
    }
}
