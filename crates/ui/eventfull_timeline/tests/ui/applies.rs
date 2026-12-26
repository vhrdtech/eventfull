//! What a lane's menu offers on each kind of lane (TL-298): a setting its kind does not take is a name in one
//! line, with why on hover, and none of the settings of a spectrogram's lane makes it fail.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_timeline::surface::Body;
use eventfull_view::icons::LaneForm;

use crate::jump::every_kind;
use crate::media::{video, with_frames};
use crate::widget::{COUNT_OVER, State, harness_of, open_menu, settle, state_of, with_gauges};

/// One choice of each setting that only some lanes have.
const CHOICES: [&str; 11] = [
    "Sync lock",
    "Icons",
    "Show all rows",
    "Decoded",
    "Symmetric about zero",
    "Value digits +",
    COUNT_OVER,
    "\u{b7}\u{b7}7.5",
    "Overlaid",
    "Levels shown",
    "Top",
];

/// The names of the settings only some kinds of lane have, as the line of what this one never uses writes them.
const NAMES: [&str; 13] = [
    "Numbers as",
    "Draw as",
    "Row sizes",
    "Channels",
    "Rows",
    "Placed at",
    "Value range",
    "Levels",
    "Low end",
    "Digits",
    "Count over",
    "Width",
    "At cursor",
];

/// Of the menu of `track`'s lane: those of [CHOICES] it lets one take, and those of [NAMES] its kind never uses,
/// named in one line without a row of their own.
fn offered(h: &mut Harness<'_, State>, track: TrackId) -> (Vec<&'static str>, Vec<&'static str>) {
    open_menu(h, track);
    let on = |label: &&str| h.query_by_label(label).is_some_and(|n| !n.accesskit_node().is_disabled());
    let lead = h.get_by_label_contains("Not for ").rect();
    let never = |name: &&str| h.query_all_by_label(name).all(|n| n.rect().top() >= lead.top());
    (CHOICES.into_iter().filter(on).collect(), NAMES.into_iter().filter(never).collect())
}

/// [offered] by the lane of the track `label` of [every_kind]'s store.
fn offered_by(label: &str) -> (Vec<&'static str>, Vec<&'static str>) {
    let (sample, track) = every_kind(label);
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    offered(&mut h, track)
}

#[test]
fn a_lanes_menu_offers_only_what_its_kind_takes() {
    let (on, never) = offered_by("job.steps");
    assert_eq!(on, ["Icons", "Show all rows", "Value digits +"], "events, no packets with a decode order");
    assert_eq!(
        never,
        ["Channels", "Value range", "Levels", "Low end", "Count over", "Width", "At cursor"],
        "events"
    );
    let (on, never) = offered_by("machine.mode");
    assert_eq!(on, ["Icons", "Value digits +"], "states");
    assert_eq!(
        never,
        [
            "Channels",
            "Rows",
            "Placed at",
            "Value range",
            "Levels",
            "Low end",
            "Count over",
            "Width",
            "At cursor"
        ],
        "states"
    );
    let (on, never) = offered_by("tank.level");
    assert_eq!(
        on,
        ["Symmetric about zero", "Value digits +", COUNT_OVER, "\u{b7}\u{b7}7.5"],
        "a series of one channel"
    );
    assert_eq!(never, ["Numbers as", "Rows", "Placed at", "Levels", "Low end"], "a series");
    let (on, never) = offered_by("mic0");
    assert_eq!(on, ["Levels shown", "Top"], "a spectrogram");
    assert_eq!(
        never,
        [
            "Numbers as",
            "Draw as",
            "Row sizes",
            "Channels",
            "Rows",
            "Placed at",
            "Value range",
            "Digits",
            "Count over",
            "Width",
            "At cursor"
        ],
        "a spectrogram"
    );
}

#[test]
fn an_edit_track_offers_its_sync_lock_and_a_picture_lane_no_setting_of_data() {
    let mut h = harness_of(state_of(SampleStore::with_clips(3).expect("sample store")));
    settle(&mut h, 8);
    let [picture, _] = h.state().sample.edit.expect("the edit tracks");
    assert_eq!(offered(&mut h, picture), (vec!["Sync lock"], NAMES.to_vec()), "clips");

    let mut h = harness_of(state_of(SampleStore::with_media_clock(4).expect("sample store")));
    settle(&mut h, 8);
    let frames = with_frames(&mut h, Some(video()));
    assert_eq!(offered(&mut h, frames), (vec![], NAMES.to_vec()), "pictures");
}

/// A setting the kind never uses says why on its name; one only the lane's state rules out keeps its row and says why
/// there.
#[test]
fn a_setting_that_is_off_says_why_on_hover() {
    let says = |label: &str, setting: &str, why: &str| {
        let (sample, track) = every_kind(label);
        let mut h = harness_of(state_of(sample));
        settle(&mut h, 8);
        open_menu(&mut h, track);
        assert!(h.query_by_label_contains(why).is_none(), "{setting}: only on hover");
        h.get_by_label(setting).hover();
        h.run_steps(60);
        assert!(h.query_by_label_contains(why).is_some(), "{setting}: the reason");
    };
    says("mic0", "Draw as", "not one value an icon could show");
    says("tank.level", "Channels", "nothing to overlay or split");
    says("tank.level", "Icons", "no icon says anything of them");
}

/// Plain numbers have no icon of their own (TL-341): a layout saved with icons draws them as lines and its head says so.
/// An icon registered for the track brings the icons and the choice back.
#[test]
fn plain_numbers_set_to_icons_draw_lines_until_an_icon_fits() {
    for form in [LaneForm::Icons, LaneForm::IconsAndData] {
        let (sample, level) = every_kind("tank.level");
        let mut state = state_of(sample);
        state.layout.lane_mut(level).form = form;
        let mut h = harness_of(state);
        settle(&mut h, 8);
        let timeline = h.state().timeline.as_ref().expect("timeline");
        assert!(matches!(timeline.body(level), Some(Body::Series(_))), "{form:?}: its lines");
        assert!(timeline.icon_row(level).is_none(), "{form:?}: no row of icons");
        assert!(h.query_by_label_contains("no icon fits").is_some(), "{form:?}: its head says so");

        with_gauges(&mut h, &["tank.level"]);
        let timeline = h.state().timeline.as_ref().expect("timeline");
        let drawn = matches!(timeline.body(level), Some(Body::Icons(_))) || timeline.icon_row(level).is_some();
        assert!(drawn, "{form:?}: icons once one fits");
        assert!(h.query_by_label_contains("no icon fits").is_none(), "{form:?}: nothing left to say");
        open_menu(&mut h, level);
        assert!(!h.get_by_label("Icons").accesskit_node().is_disabled(), "{form:?}: and the choice");
    }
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
