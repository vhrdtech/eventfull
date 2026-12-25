//! Where each lane's layers come from, over the sample project with references (TL-204).

use eventfull_samples::store::SampleStore;
use eventfull_store::{Apart, LaneTrack};
use eventfull_view::sources::{LaneSources, NameHook, Open, ProjectNames, Tone};

/// Each lane's badge and rows, the host's names first; the missing project does not open, its looks given.
#[test]
fn each_lane_names_its_sources() {
    let (sample, p) = SampleStore::with_references(3).expect("sample");
    let roles = [(p.bench, "bench"), (p.rig, "rig-a")];
    let hook: NameHook = Box::new(move |id| roles.iter().find(|(r, _)| *r == id).map(|(_, n)| (*n).to_owned()));
    let names = ProjectNames::of(&sample.store, Some(&hook));
    let [frames, errors, phase] = sample.tracks;
    let apart = Apart::new();
    let lane = |t| LaneSources::read(&sample.store, LaneTrack::of(t), &apart, &names);
    let f = lane(frames);
    let b = f.badge.as_ref().expect("a badge");
    assert_eq!(
        (b.tone, b.forms.as_slice()),
        (Tone::Hidden, ["bench · 1 hidden".to_owned(), "bench".to_owned()].as_slice())
    );
    let states: Vec<String> = f.rows.iter().map(|r| r.state()).collect();
    assert_eq!(states, ["shown", "hidden by this project"]);
    let e = lane(errors);
    let b = e.badge.as_ref().expect("a badge");
    assert_eq!(b.tone, Tone::Missing);
    assert_eq!(
        b.forms.first().map(String::as_str),
        Some("rig-b, bench · 1 missing"),
        "the lost one named by its recorded file"
    );
    let lost = e.rows.first().expect("a row");
    let why = "not found; looked at rig-b.wwt, this project's folder";
    assert_eq!(lost.data_in.open, Open::Off(why.to_owned()), "looked at relative to the project's folder");
    let ph = lane(phase);
    assert_eq!(ph.badge.map(|b| b.forms), Some(vec!["rig-a, bench".to_owned(), "2 projects".to_owned()]));
    assert_eq!(ph.rows.first().map(|r| r.data_in.open.clone()), Some(Open::Alone(p.rig)));
    assert!(ph.rows.first().is_some_and(|r| r.range.is_some()), "the rig's put has a span");
}
