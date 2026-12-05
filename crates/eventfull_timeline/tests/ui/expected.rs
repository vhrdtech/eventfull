//! Lanes a host expects before their tracks are in the store (TL-171).

use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_store::TrackShape;
use eventfull_timeline::widget::ExpectedLane;
use eventfull_view::lanes::{Entry, TrackInfo};

use eventfull_timeline::widget::{LaneAction, LaneActionChosen};

use crate::widget::{harness, open_menu, settle};

/// A track no run of the sample store writes.
const WORDS: TrackId = TrackId(0xE071);
/// A series track no run of the sample store writes.
const LOUDNESS: TrackId = TrackId(0xE072);

fn expected(id: TrackId, path: &[&str], shape: TrackShape) -> ExpectedLane {
    let clock = eventfull_samples::ns_clock().expect("clock").key();
    ExpectedLane::new(TrackInfo::new(id, path.iter().map(|s| (*s).to_owned()).collect(), clock), shape)
}

fn events() -> TrackShape {
    TrackShape::Events { spans: true, flags: false }
}

/// How many lanes show `track`.
fn lanes_of(t: &eventfull_timeline::widget::Timeline, track: TrackId) -> usize {
    let entries = t.lanes().groups.iter().flat_map(|g| g.pinned.iter().chain(&g.entries));
    entries.filter(|e| matches!(e, Entry::Track { track: id, .. } if *id == track)).count()
}

/// An expected track with no data shows an empty lane, named on its head and in its tooltip, a series one at a series
/// lane's size; a listed track already in the store shows once, drawn by the catalogue's facts; an empty list shows
/// none.
#[test]
fn an_expected_lane_shows_before_its_track_has_data() {
    let mut h = harness(171);
    settle(&mut h, 8);
    let frames = h.state().sample.tracks[0];
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_expected_lanes(vec![
        expected(WORDS, &["asr", "words"], events()),
        expected(LOUDNESS, &["audio", "loudness"], TrackShape::Series { channels: 1 }),
        expected(frames, &["zz", "renamed"], events()),
    ]);
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(t.awaits_data(WORDS) && t.awaits_data(LOUDNESS), "neither is in the store");
    assert!(!t.awaits_data(frames), "a track in the store has data");
    assert_eq!((lanes_of(t, WORDS), lanes_of(t, frames)), (1, 1), "one lane each");
    let words = t.lane_rect(WORDS).expect("words' body on screen");
    let loudness = t.lane_rect(LOUDNESS).expect("loudness' body on screen");
    assert!(loudness.height() > words.height(), "a series lane is larger: {loudness:?} {words:?}");
    let head = t.head_rect(WORDS).expect("words' head on screen");
    let label = t.tracks().get(frames).expect("frames known").display.clone();
    h.get_by_label("words");
    h.get_by_label(&label);
    assert!(h.query_by_label("renamed").is_none(), "the catalogue's facts name a track in the store");
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
    h.hover_at(head.center());
    h.run_steps(2);
    h.get_by_label("no data yet");
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_expected_lanes(Vec::new());
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert_eq!((lanes_of(t, WORDS), lanes_of(t, LOUDNESS), lanes_of(t, frames)), (0, 0, 1));
    assert!(t.head_rect(WORDS).is_none(), "gone once no longer expected");
}

/// An expected lane's menu carries the host's entries for its track before the track has data (TL-176).
#[test]
fn an_expected_lane_s_menu_carries_the_host_s_entries() {
    let mut h = harness(176);
    settle(&mut h, 8);
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_expected_lanes(vec![expected(WORDS, &["asr", "words"], events())]);
    t.set_lane_actions(Some(Box::new(|track| {
        vec![LaneAction {
            id: "pause".to_owned(),
            label: format!("Pause track {}", track.0),
            hover: "Stops what writes the track".to_owned(),
            off: None,
        }]
    })));
    settle(&mut h, 8);
    open_menu(&mut h, WORDS);
    let label = format!("Pause track {}", WORDS.0);
    h.get_by_label(&label).click();
    h.run_steps(2);
    assert_eq!(h.state().lane_actions, [LaneActionChosen { track: WORDS, id: "pause".to_owned() }]);
}
