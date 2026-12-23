//! A track's inspector (TL-328): a window of its own per track, its rail, its keys and what it reads.

use egui::{Key, Rect};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_view::inspect::section::Section;

use crate::widget::{State, harness_of, settle, state_of, until};

/// The harness over the video sample, its lanes read; two of its tracks.
fn sample() -> (Harness<'static, State>, [TrackId; 2]) {
    let mut h = harness_of(state_of(SampleStore::with_video(5).expect("sample store")));
    settle(&mut h, 8);
    let facts = &h.state().timeline.as_ref().expect("timeline").lanes().groups;
    let mut lanes = facts.iter().flat_map(|g| g.pinned.iter().chain(&g.entries)).filter_map(|e| match e {
        eventfull_view::lanes::Entry::Track { track, .. } => Some(track.track),
        _ => None,
    });
    let two = [lanes.next().expect("a lane"), lanes.next().expect("a second lane")];
    drop(lanes);
    (h, two)
}

fn inspect(h: &mut Harness<'_, State>, track: TrackId, section: Section) {
    h.state_mut().timeline.as_mut().expect("timeline").inspect(LaneTrack::of(track), section);
    until(h, "the window", |s| rect(s, track).is_some());
    h.run_steps(2);
}

fn rect(s: &State, track: TrackId) -> Option<Rect> {
    s.timeline.as_ref()?.inspector_rect(LaneTrack::of(track))
}

fn open(h: &Harness<'_, State>) -> Vec<(TrackId, Section)> {
    let t = h.state().timeline.as_ref().expect("timeline");
    t.inspected().map(|(l, s)| (l.track, s)).collect()
}

/// It opens at the section asked for; asked again it goes to the other section and stays one window.
#[test]
fn it_opens_at_the_section_asked_for() {
    let (mut h, [a, _]) = sample();
    inspect(&mut h, a, Section::Storage);
    assert_eq!(open(&h), [(a, Section::Storage)]);
    assert!(h.query_by_label_contains("the chunks in the file").is_some(), "the page of the section stands");
    inspect(&mut h, a, Section::Time);
    assert_eq!(open(&h), [(a, Section::Time)]);
    assert!(h.query_by_label_contains("the chunks in the file").is_none(), "the page before is gone");
}

/// Two tracks have their windows open side by side, each at its own section; Close closes its own alone.
#[test]
fn two_tracks_have_two_windows() {
    let (mut h, [a, b]) = sample();
    inspect(&mut h, a, Section::Storage);
    inspect(&mut h, b, Section::Time);
    assert_eq!(open(&h), [(a, Section::Storage), (b, Section::Time)]);
    let (ra, rb) = (rect(h.state(), a).expect("open"), rect(h.state(), b).expect("open"));
    assert_ne!(ra.min, rb.min, "the second window leaves the first one's head in sight");
    let close = h
        .get_all_by_label("Close")
        .find(|n| rb.contains(n.rect().center()) && n.rect().right() > ra.right())
        .expect("the front window's Close");
    close.click();
    h.run_steps(2);
    assert_eq!(open(&h), [(a, Section::Storage)]);
}

/// The arrows walk the rail from the section open and stop at its ends; Escape closes the window.
#[test]
fn the_keyboard_walks_the_rail_and_closes() {
    let (mut h, [a, _]) = sample();
    inspect(&mut h, a, Section::Overview);
    let press = |h: &mut Harness<'_, State>, key| {
        h.key_press(key);
        h.run_steps(2);
        open(h).first().map(|(_, s)| *s)
    };
    assert_eq!(press(&mut h, Key::ArrowUp), Some(Section::Overview), "nothing stands above the first");
    for s in Section::ALL.into_iter().skip(1) {
        assert_eq!(press(&mut h, Key::ArrowDown), Some(s));
    }
    assert_eq!(press(&mut h, Key::ArrowDown), Some(Section::Time), "nothing stands below the last");
    assert_eq!(press(&mut h, Key::ArrowUp), Some(Section::MadeFrom));
    assert_eq!(press(&mut h, Key::Escape), None);
}
