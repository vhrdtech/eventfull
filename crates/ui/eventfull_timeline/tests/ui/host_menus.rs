//! A host's entries of a lane's menu in submenus it names, and its choices shown ticked where they hold (TL-226).

use egui::accesskit::Toggled;
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_store::LaneTrack;
use eventfull_timeline::widget::{LaneAction, LaneActionChosen};

use crate::widget::{harness, open_menu, settle};

/// An entry of the host in a submenu shows only once the submenu opens, and reports its choice like any other; a
/// choice that holds is ticked, one that does not is not.
#[test]
fn a_host_entry_in_a_submenu_reports_its_choice() {
    let mut h = harness(7);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_lane_actions(Some(Box::new(|_| {
        let entry = |id: &str, menu: &[&str], checked| LaneAction {
            id: id.to_owned(),
            label: id.to_owned(),
            hover: format!("Runs {id}"),
            off: None,
            menu: menu.iter().map(|m| (*m).to_owned()).collect(),
            checked,
            ..LaneAction::default()
        };
        vec![
            entry("Spectrogram", &["Analyse"], None),
            entry("Bursts", &["Analyse"], None),
            entry("1024 points", &["Settings", "FFT size"], Some(false)),
            entry("4096 points", &["Settings", "FFT size"], Some(true)),
        ]
    })));
    open_menu(&mut h, frames);
    assert!(h.query_by_label("Spectrogram").is_none(), "inside its submenu until it opens");
    h.get_by_label("Analyse ⏵").click();
    h.run_steps(2);
    assert!(h.query_by_label("Bursts").is_some(), "both entries of one submenu in it");
    h.get_by_label("Spectrogram").click();
    h.run_steps(2);
    assert_eq!(
        h.state().lane_actions,
        [LaneActionChosen { track: LaneTrack::of(frames), id: "Spectrogram".to_owned() }]
    );
    assert!(h.query_by_label("Analyse ⏵").is_none(), "a choice closes the menu");
    open_menu(&mut h, frames);
    h.get_by_label("Settings ⏵").click();
    h.run_steps(2);
    h.get_by_label("FFT size ⏵").click();
    h.run_steps(2);
    let ticked = |h: &egui_kittest::Harness<'_, _>, label: &str| h.get_by_label(label).accesskit_node().toggled();
    assert_eq!(ticked(&h, "4096 points"), Some(Toggled::True), "the choice that holds");
    assert_eq!(ticked(&h, "1024 points"), Some(Toggled::False), "one that does not");
}
