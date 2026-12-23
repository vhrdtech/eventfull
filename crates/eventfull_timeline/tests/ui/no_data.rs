//! The card over a stretch of a lane without data (TL-325): it names a band not recorded, a gap and a track without
//! events as the lane does, and says of a stretch where nothing happened how far the events beside it are.

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_store::LaneTrack;
use eventfull_time::{Tick, TickSpan, Ticks};
use eventfull_timeline::surface::Body;
use eventfull_timeline::theme::Motion;
use eventfull_timeline::widget::{ComputedOver, LaneAction, LaneActionChosen, Timeline};
use eventfull_view::absence::Absence;
use eventfull_view::holes::HoleKind;

use crate::hover::{at_along, empty_spot, open_at, popup};
use crate::widget::{State, harness_of, over_seconds, settle, state_of, until};

const MS: i64 = 1_000_000;

fn timeline<'a>(h: &'a Harness<'_, State>) -> &'a Timeline {
    h.state().timeline.as_ref().expect("timeline")
}

/// The laid out harness over `sample`, 2 s in the window.
fn shown(sample: SampleStore) -> Harness<'static, State> {
    let mut h = harness_of(over_seconds(state_of(sample), 2.0));
    settle(&mut h, 8);
    h
}

/// Whether a text of the card is `word`, the lane's, its first letter a capital.
fn titled(h: &Harness<'_, State>, word: &str) -> bool {
    let title = word.char_indices().map(|(i, c)| if i == 0 { c.to_ascii_uppercase() } else { c });
    h.query_by_label(&title.collect::<String>()).is_some()
}

/// How many texts on screen hold `text`.
fn says(h: &Harness<'_, State>, text: &str) -> usize {
    h.query_all_by_label_contains(text).count()
}

/// Puts the card away and rests the pointer over `track` at `along` until its card is up.
fn open_along(h: &mut Harness<'_, State>, track: TrackId, along: f64) {
    h.event(egui::Event::PointerGone);
    until(h, "no card", |s| s.timeline.as_ref().and_then(Timeline::hover_popup).is_none());
    let at = at_along(h, track, along);
    open_at(h, at);
}

/// Over a band no run recorded the card says "Not recording", from when to when and why, on a series and on an events
/// track; beside the band the series' card has its values.
#[test]
fn a_band_not_recorded_has_a_card() {
    let sample = SampleStore::short(9).expect("sample store");
    let mut tracks = Vec::new();
    for from in [0, 1_000 * MS] {
        let mut rec = sample.live_recording("rec", from).expect("a recording");
        rec.push(5_000).expect("samples");
        rec.state(Tick(from + 100 * MS), b"idle").expect("a state");
        tracks = vec![rec.series_track, rec.state_track];
        rec.close().expect("stopped");
    }
    let mut h = shown(sample);
    for &track in &tracks {
        let marks = timeline(&h).unrecorded(track);
        let gap = marks.first().expect("the gap between the runs").along;
        open_along(&mut h, track, f64::midpoint(gap.0, gap.1));
        assert!(titled(&h, Absence::NotRecording.word()), "{track:?}: the lane's word");
        assert_eq!(says(&h, "No run recorded this track here."), 1, "{track:?}: why");
        assert_eq!(says(&h, " \u{2026} "), 1, "{track:?}: from when to when");
        open_along(&mut h, track, gap.0 / 2.0);
        assert!(!titled(&h, Absence::NotRecording.word()), "{track:?}: inside a run");
    }
}

/// A lane computed over a span alone says "Not computed" outside it and what it covers; its card stays under the pointer
/// and carries the host's entries, and the one clicked is reported (TL-363).
#[test]
fn a_lane_over_a_span_is_not_computed_outside_it() {
    let mut h = shown(SampleStore::with_more_series(5).expect("sample store"));
    let track = h.state().sample.tracks[1];
    let over = ComputedOver {
        span: TickSpan::new(Tick(500 * MS), Tick(700 * MS)).expect("ordered"),
        text: "0:00:00.500, 200 ms".to_owned(),
    };
    let entry = |id: &str, off: Option<&str>| LaneAction {
        id: id.to_owned(),
        label: format!("Do {id}"),
        off: off.map(str::to_owned),
        on_empty: true,
        ..LaneAction::default()
    };
    let entries = vec![
        entry("whole", None),
        entry("selection", Some("Nothing is selected")),
        LaneAction { on_empty: false, ..entry("menu", None) },
    ];
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_computed_over([(LaneTrack::of(track), over)].into());
    t.set_lane_actions(Some(Box::new(move |_| entries.clone())));
    settle(&mut h, 8);
    let marks = timeline(&h).unrecorded(track);
    assert!(marks.len() >= 2 && marks.iter().all(|m| m.absence == Absence::NotComputed), "{marks:?}");
    assert_eq!((marks[0].span.end(), marks[1].span.start()), (Tick(500 * MS), Tick(700 * MS)));
    open_along(&mut h, track, f64::midpoint(marks[1].along.0, marks[1].along.1));
    assert!(titled(&h, Absence::NotComputed.word()), "the lane's word");
    assert_eq!(says(&h, "This lane covers only 0:00:00.500, 200 ms."), 1);
    assert!(h.query_by_label("Do menu").is_none(), "an entry of the menu alone");
    assert!(h.get_by_label("Do selection").accesskit_node().is_disabled());
    // the first draw only sizes the card
    h.run_steps(2);
    let button = h.get_by_label("Do whole").rect().center();
    h.hover_at(button);
    h.run_steps(30);
    let card = popup(&h);
    assert!(card.is_some_and(|r| r.contains(button)), "the card stays under the pointer: {card:?}, {button:?}");
    h.get_by_label("Do whole").click();
    h.run_steps(2);
    assert_eq!(h.state().lane_actions, [LaneActionChosen { track: LaneTrack::of(track), id: "whole".to_owned() }]);
}

/// Over a gap between a series' samples, inside one run, the card says "Gap" and from when to when.
#[test]
fn a_gap_in_a_series_has_a_card() {
    let sample = SampleStore::new(9).expect("sample store");
    let track = sample.gapped_series("gapped", Ticks(MS), &[(0, 500), (1_000 * MS, 500)]).expect("a run with a gap");
    let mut h = shown(sample);
    let Some(Body::Series(lane)) = timeline(&h).body(track) else {
        panic!("the series laid out: {:?}", timeline(&h).lane_error(track))
    };
    let [cut] = lane.cuts[..] else { panic!("one gap: {:?}", lane.cuts) };
    assert_eq!((cut.span.start(), cut.span.end()), (Tick(499 * MS), Tick(1_000 * MS)), "last sample to first");
    open_along(&mut h, track, f64::midpoint(cut.along0, cut.along1));
    assert!(titled(&h, Absence::Hole(HoleKind::Gap).word()), "the lane's word");
    assert_eq!(says(&h, "The run recorded nothing here."), 1, "why");
    assert_eq!(says(&h, " \u{2026} "), 1, "from when to when");
}

/// Between two events the card says that nothing happened there and how far both are, and follows the pointer.
#[test]
fn between_two_events_the_card_says_how_far_they_are() {
    let mut h = harness_of(state_of(SampleStore::with_more_series(5).expect("sample store")));
    settle(&mut h, 8);
    let empty = empty_spot(&h);
    open_at(&mut h, empty);
    assert!(titled(&h, "nothing here"));
    assert_eq!(says(&h, "The track was recording."), 1);
    assert_eq!((says(&h, "after the last"), says(&h, "before the next")), (1, 1));
    // right of the pointer's column, wherever that is on the stretch
    let beside = |at: egui::Pos2| {
        move |s: &State| {
            let card = s.timeline.as_ref().and_then(Timeline::hover_popup);
            card.is_some_and(|r| (0.0..=16.0).contains(&(r.min.x - at.x)))
        }
    };
    until(&mut h, "the card beside the pointer", beside(empty));
    let on = empty + egui::vec2(40.0, 0.0);
    h.hover_at(on);
    until(&mut h, "the card beside the pointer again", beside(on));
    assert!(titled(&h, "nothing here"), "the same stretch");
}

/// A track that holds no event says "No events", as its head does.
#[test]
fn a_track_without_events_says_no_events() {
    let sample = SampleStore::short(9).expect("sample store");
    let live = sample.live_put_over("armed", (0, 1_500 * MS)).expect("a live run");
    live.cover_to(Tick(1_500 * MS));
    let mut h = shown(sample);
    let width = f64::from(timeline(&h).bodies_rect().expect("bodies on screen").width());
    open_along(&mut h, live.track, width / 4.0);
    assert!(titled(&h, Absence::NoEvents.word()), "the head's word");
    assert_eq!(says(&h, "after the last") + says(&h, "before the next"), 0, "no event to measure from");
    live.close().expect("close");
}

/// On the way from one event to the next the card of the first stays: the stretch between them takes it over only
/// where the pointer stays for the grace time.
#[test]
fn a_stretch_passed_leaves_the_card_of_the_event() {
    let mut h = harness_of(state_of(SampleStore::with_more_series(5).expect("sample store")));
    settle(&mut h, 8);
    let (empty, errors) = (empty_spot(&h), h.state().sample.tracks[1]);
    let left = timeline(&h).lane_rect(errors).expect("on screen").min.x;
    let Some(Body::Events(lane)) = timeline(&h).body(errors) else {
        panic!("errors laid out")
    };
    let item = lane
        .marks
        .iter()
        .map(|m| f64::midpoint(m.along0, m.along1))
        .min_by(|a, b| (a - f64::from(empty.x - left)).abs().total_cmp(&(b - f64::from(empty.x - left)).abs()))
        .expect("an event");
    open_along(&mut h, errors, item);
    assert!(!titled(&h, "nothing here"), "the event's card");
    h.hover_at(empty);
    let grace = Motion::DEFAULT.hover_grace.as_secs_f64();
    let after = (0..60)
        .find(|_| {
            h.step();
            assert!(popup(&h).is_some(), "the card stays up");
            titled(&h, "nothing here")
        })
        .expect("the stretch's card at last");
    let waited = f64::from(after) / 60.0;
    assert!((waited - grace).abs() <= 3.0 / 60.0, "after the grace time: {waited} s");
}
