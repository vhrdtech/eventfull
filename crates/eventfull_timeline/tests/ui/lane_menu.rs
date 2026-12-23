//! A lane's menu as one panel (TL-317): what it holds on each kind of lane in a window 700 points high, and a host's
//! entries as the control each asks for.

use std::num::NonZeroU64;
use std::sync::{Arc, Mutex};

use egui::accesskit::Toggled;
use egui::{Key, Modifiers};
use egui_kittest::kittest::{NodeT as _, Queryable};
use egui_kittest::{Harness, SnapshotOptions, SnapshotResults};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_timeline::widget::{LaneAction, LaneActionControl, LaneActionGroup, LaneInput, LanePicture, TimelineOptions};
use eventfull_view::status::{LaneState, Progress};

use crate::jump::every_kind;
use crate::media::{video, with_frames};
use crate::widget::{State, harness_of, harness_themed, open_menu, settle, state_of};

/// The window every menu fits, in points.
const WINDOW: [f32; 2] = [760.0, 700.0];

/// An entry `label` drawn as `control`, in the submenu or row `menu`; its id is its label.
fn entry(label: &str, control: LaneActionControl, menu: &str) -> LaneAction {
    LaneAction {
        id: label.to_owned(),
        label: label.to_owned(),
        hover: format!("About {label}"),
        menu: (!menu.is_empty()).then(|| menu.to_owned()).into_iter().collect(),
        control,
        ..LaneAction::default()
    }
}

/// What a host offers any lane: tiles for samples and for events, one of them a list, one that cannot run now, and a
/// plain entry.
fn analyses() -> Vec<LaneAction> {
    use LaneActionControl::{Text, Tile};
    let tile = |label, input, picture| LaneAction { picture: Some(picture), ..entry(label, Tile(input), "") };
    let with = |label| LaneAction {
        picture: Some(LanePicture::XY),
        ..entry(label, Tile(LaneInput::Samples), "XY with")
    };
    vec![
        tile("Spectrogram", LaneInput::Samples, LanePicture::SPECTROGRAM),
        with("another lane"),
        with("a third lane"),
        LaneAction {
            off: Some("Its samples are no sound".to_owned()),
            ..tile("Transcript", LaneInput::Samples, LanePicture::FLASK)
        },
        tile("Rate", LaneInput::Events, LanePicture::RATE),
        entry("Comment on this lane", Text, ""),
    ]
}

/// The settings of what computed a lane, `size` and `overlap` the values that hold, and its Remove.
fn computed(size: &str, overlap: &str) -> Vec<LaneAction> {
    use LaneActionControl::{Choice, Stops, Text};
    let value = |label: &str, control, menu, held: &str| LaneAction { checked: Some(label == held), ..entry(label, control, menu) };
    let mut all: Vec<LaneAction> = ["512", "1024", "2048", "4096"].map(|n| value(n, Stops, "FFT size", size)).into();
    all.extend(["None", "50 %", "75 %"].map(|n| value(n, Choice, "Overlap", overlap)));
    all.push(entry("Remove", Text, ""));
    for e in &mut all {
        e.group = LaneActionGroup::Computed("Spectrogram".to_owned());
    }
    all
}

/// Gives every lane [analyses], and `own` the settings of a job two thirds done.
fn attach(h: &mut Harness<'_, State>, own: Option<TrackId>) {
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    let own = own.map(LaneTrack::of);
    t.set_lane_actions(Some(Box::new(move |track| {
        let mut all = analyses();
        if Some(track) == own {
            all.extend(computed("2048", "50 %"));
        }
        all
    })));
    if let Some(track) = own {
        let progress = NonZeroU64::new(3).map(|of| Progress::Steps { done: 2, of });
        t.set_lane_status(track, Some(LaneState::Computing { progress }));
    }
    h.run_steps(2);
}

/// The harness over `sample` in a window of [WINDOW], in `theme`.
fn small(sample: SampleStore, theme: egui::Theme) -> Harness<'static, State> {
    let mut h = harness_themed(state_of(sample), (TimelineOptions::default(), WINDOW), Some(theme));
    settle(&mut h, 8);
    h
}

/// Opens the menu of `track`'s lane, checks its first and last lines are inside the window, and compares it with the
/// snapshot `name`.
fn fits(mut h: Harness<'_, State>, track: TrackId, name: &str) -> SnapshotResults {
    open_menu(&mut h, track);
    h.run_steps(8);
    let (top, bottom) = (h.get_by_label("Hide lane").rect(), h.get_by_label("Sync lock").rect());
    assert!(top.top() >= 0.0 && bottom.bottom() <= WINDOW[1], "{name}: from {top:?} to {bottom:?}");
    h.snapshot_options(format!("lane_menu_{name}"), &SnapshotOptions::new().threshold(1.0).max_failed_pixels(60));
    h.take_snapshot_results()
}

#[test]
fn the_menu_of_a_lane_of_data_fits_a_small_window() {
    let mut all = SnapshotResults::new();
    for (label, name) in [
        ("tank.level", "series"),
        ("job.steps", "events"),
        ("machine.mode", "states"),
        ("mic0", "heat_map"),
    ] {
        let (sample, track) = every_kind(label);
        let mut h = small(sample, egui::Theme::Light);
        attach(&mut h, (name == "heat_map").then_some(track));
        all.extend(fits(h, track, name));
    }
    let (sample, track) = every_kind("mic0");
    let mut h = small(sample, egui::Theme::Dark);
    attach(&mut h, Some(track));
    all.extend(fits(h, track, "heat_map_dark"));
}

#[test]
fn the_menu_of_packets_clips_and_pictures_fits_a_small_window() {
    let mut all = SnapshotResults::new();
    let h = small(SampleStore::with_video(3).expect("sample store"), egui::Theme::Light);
    let packets = h.state().sample.more[0];
    all.extend(fits(h, packets, "packets"));

    let h = small(SampleStore::with_clips(3).expect("sample store"), egui::Theme::Light);
    let [picture, _] = h.state().sample.edit.expect("the edit tracks");
    all.extend(fits(h, picture, "clips"));

    let mut h = small(SampleStore::with_media_clock(4).expect("sample store"), egui::Theme::Light);
    let frames = with_frames(&mut h, Some(video()));
    all.extend(fits(h, frames, "pictures"));
}

/// The ids of the host's entries chosen so far.
fn chosen<'a>(h: &'a Harness<'_, State>) -> Vec<&'a str> {
    h.state().lane_actions.iter().map(|c| c.id.as_str()).collect()
}

/// Clicks `label` and steps until the menu, which may grow, stands still.
fn click(h: &mut Harness<'_, State>, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(8);
}

/// Tiles for what the lane holds show, those for another input unfold; a tile of several entries lists them; one that
/// cannot run is off and says why. A choice closes the menu.
#[test]
fn tiles_start_what_fits_the_lane_and_unfold_the_rest() {
    let (sample, level) = every_kind("tank.level");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    attach(&mut h, None);
    open_menu(&mut h, level);
    assert!(h.query_by_label("Rate").is_none(), "for events: folded away on a series");
    assert!(h.get_by_label("Transcript").accesskit_node().is_disabled(), "not a sound");
    h.get_by_label("Transcript").hover();
    h.run_steps(60);
    assert!(h.query_by_label_contains("Its samples are no sound").is_some(), "the reason on hover");
    click(&mut h, "for events");
    assert!(h.query_by_label("Rate").is_some(), "unfolded");
    assert!(chosen(&h).is_empty(), "nothing started yet");
    assert!(h.query_by_label("a third lane").is_none(), "the list behind its tile");
    click(&mut h, "XY with");
    click(&mut h, "a third lane");
    assert_eq!(chosen(&h), ["a third lane"], "one of the list");
    assert!(h.query_by_label("XY with").is_none(), "a choice closes the menu");
    open_menu(&mut h, level);
    click(&mut h, "Spectrogram");
    assert_eq!(chosen(&h), ["a third lane", "Spectrogram"]);
    assert!(h.query_by_label("XY with").is_none(), "a tile closes the menu");
}

/// A setting of what computed the lane is one row: a pick reports its entry and leaves the menu open, showing the value
/// the host then holds.
#[test]
fn a_computed_lane_s_settings_stay_open() {
    let (sample, mic) = every_kind("mic0");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    let overlap = Arc::new(Mutex::new("50 %".to_owned()));
    let held = Arc::clone(&overlap);
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_lane_actions(Some(Box::new(move |_| computed("2048", &held.lock().expect("not poisoned")))));
    open_menu(&mut h, mic);
    let on = |h: &Harness<'_, State>, label: &str| h.get_by_label(label).accesskit_node().toggled() == Some(Toggled::True);
    assert!(on(&h, "50 %") && !on(&h, "75 %"), "the value that holds");
    click(&mut h, "75 %");
    assert_eq!(chosen(&h), ["75 %"]);
    "75 %".clone_into(&mut overlap.lock().expect("not poisoned"));
    h.run_steps(2);
    assert!(on(&h, "75 %") && !on(&h, "50 %"), "the menu follows the host");
    h.get_by_role_and_label(egui::accesskit::Role::Slider, "FFT size").focus();
    h.run_steps(2);
    h.key_press_modifiers(Modifiers::NONE, Key::ArrowRight);
    h.run_steps(2);
    assert_eq!(chosen(&h), ["75 %", "4096"], "the next stop");
    click(&mut h, "Remove");
    assert_eq!(chosen(&h), ["75 %", "4096", "Remove"]);
    assert!(h.query_by_label("75 %").is_none(), "a command closes the menu");
}

/// Dragging a slider of stops reports the stop it is let go at, none on its way.
#[test]
fn a_slider_of_stops_reports_where_it_is_let_go() {
    let (sample, mic) = every_kind("mic0");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    attach(&mut h, Some(mic));
    open_menu(&mut h, mic);
    let handle = fft_handle(&h);
    let bar = h.get_by_role_and_label(egui::accesskit::Role::Slider, "FFT size").rect();
    let at = |share: f32| egui::pos2(bar.left() + bar.width() * share, bar.center().y);
    h.event(egui::Event::PointerMoved(handle));
    h.event(press(handle, true));
    h.step();
    for share in [0.5, 0.3, 0.1, 0.01] {
        h.event(egui::Event::PointerMoved(at(share)));
        h.step();
        assert!(chosen(&h).is_empty(), "nothing on the way");
    }
    h.event(press(at(0.01), false));
    h.run_steps(3);
    assert_eq!(chosen(&h), ["512"], "where it was let go");
}

fn press(pos: egui::Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

/// The handle of the FFT size's slider: on 2048, the third of four stops, its middle 6 points in at both ends.
fn fft_handle(h: &Harness<'_, State>) -> egui::Pos2 {
    let bar = h.get_by_role_and_label(egui::accesskit::Role::Slider, "FFT size").rect().shrink(6.0);
    egui::pos2(bar.left() + bar.width() * 2.0 / 3.0, bar.center().y)
}

/// The number beside a slider of stops is no part of its rail: a click on it changes nothing and lists the stops, and
/// one click there reports the stop (TL-335).
#[test]
fn the_number_of_a_slider_of_stops_lists_them() {
    let (sample, mic) = every_kind("mic0");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    attach(&mut h, Some(mic));
    open_menu(&mut h, mic);
    assert!(h.query_by_label("4096").is_none(), "closed at first");
    click(&mut h, "FFT size: 2048");
    assert!(chosen(&h).is_empty(), "the click on the number moves nothing");
    for size in ["512", "1024", "2048", "4096"] {
        assert!(h.query_by_label(size).is_some(), "{size} is in the list");
    }
    click(&mut h, "4096");
    assert_eq!(chosen(&h), ["4096"]);
}

/// A press on the rail beside the handle changes nothing (TL-335).
#[test]
fn a_press_beside_the_handle_moves_no_slider_of_stops() {
    let (sample, mic) = every_kind("mic0");
    let mut h = harness_of(state_of(sample));
    settle(&mut h, 8);
    attach(&mut h, Some(mic));
    open_menu(&mut h, mic);
    let bar = h.get_by_role_and_label(egui::accesskit::Role::Slider, "FFT size").rect();
    let at = egui::pos2(bar.left() + 8.0, bar.center().y);
    h.event(egui::Event::PointerMoved(at));
    h.event(press(at, true));
    h.step();
    h.event(press(at, false));
    h.run_steps(3);
    assert_eq!(chosen(&h), [] as [&str; 0]);
}
