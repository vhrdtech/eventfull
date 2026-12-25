//! The cards over things that are no lane (TL-55): a group's head and strips, the cursor's flag, the playhead, the
//! selection, the markers and the project's ends. Each opens where the pointer rests and is put away by a press.

use egui::{Event, Modifiers, PointerButton, Pos2, Rect, pos2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_time::{AxisAnchor, FloatSecs, Tick, TickSpan};
use eventfull_timeline::surface::Body;
use eventfull_timeline::window::Marker;
use eventfull_view::series::Channels;
use eventfull_view::{Orientation, PlaySource, Selection, Speed, ViewState, Window};

use crate::texts_at;
use crate::widget::{State, harness, harness_of, settle, state, state_of};

/// How far above and below the lanes the ruler and the markers are looked for, in points.
const AROUND_PX: u16 = 140;
const MS: i64 = 1_000_000;

/// The card's texts as last drawn, with its place; none while it is down.
fn card(h: &Harness<'_, State>) -> Option<(Rect, Vec<String>)> {
    let rect = h.state().timeline.as_ref()?.thing_popup()?;
    Some((rect, texts_at(h, rect)))
}

/// Shows cards without a rest of the pointer.
fn at_once(h: &mut Harness<'_, State>) {
    h.ctx.all_styles_mut(|s| s.interaction.tooltip_delay = 0.0);
}

/// Rests the pointer at `at`; the card's texts once it has its size.
fn rest(h: &mut Harness<'_, State>, at: Pos2) -> Option<(Rect, Vec<String>)> {
    h.hover_at(at);
    h.run_steps(4);
    card(h)
}

/// The card titled `title`, found by moving the pointer up from the lanes at `along` of their length.
fn above_lanes(h: &mut Harness<'_, State>, along: f32, title: &str) -> (Pos2, Vec<String>) {
    let lanes = h.state().timeline.as_ref().and_then(|t| t.bodies_rect()).expect("lanes on screen");
    let x = lanes.left() + lanes.width() * along;
    for up in (0..AROUND_PX).step_by(4) {
        let at = pos2(x, lanes.top() - f32::from(up));
        if let Some((_, texts)) = rest(h, at)
            && says(&texts, title)
        {
            return (at, texts);
        }
    }
    panic!("no card \"{title}\" above the lanes at {along}");
}

/// Whether `text` is one of `texts`.
fn says(texts: &[String], text: &str) -> bool {
    texts.iter().any(|t| t == text)
}

/// An open group says how many lanes it has and what a click does; folded, its lanes too, and its strips open it.
#[test]
fn a_groups_head_and_strips_say_what_they_hold() {
    let mut h = harness(3);
    settle(&mut h, 8);
    at_once(&mut h);
    let [frames, errors, _] = h.state().sample.tracks;
    let t = h.state().timeline.as_ref().expect("timeline");
    let name = |track| t.tracks().get(track).expect("known").display.clone();
    let names = [name(frames), name(errors)];
    let head = h.get_by_label("group can0").rect().center();

    let (_, open) = rest(&mut h, head).expect("the open group's card");
    for part in ["can0", "2 lanes", "click", "folds the group"] {
        assert!(says(&open, part), "{part}: {open:?}");
    }
    assert!(names.iter().all(|n| !says(&open, n)), "its lanes stand below it: {open:?}");

    let button = |pressed| Event::PointerButton {
        pos: head,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    h.event(button(true));
    h.step();
    assert!(card(&h).is_none(), "a press puts the card away");
    h.event(button(false));
    settle(&mut h, 8);
    h.event(Event::PointerGone);
    h.run_steps(12);
    let (_, folded) = rest(&mut h, head).expect("the folded group's card");
    assert!(says(&folded, "opens the group"), "{folded:?}");
    assert!(names.iter().all(|n| says(&folded, n)), "each lane by name: {folded:?}");

    let strip = h.query_all_by_label_contains("can0: ").next().expect("a strip").rect();
    let (place, texts) = rest(&mut h, strip.center()).expect("the strip's card");
    assert!(says(&texts, "can0") && says(&texts, "2 lanes"), "{texts:?}");
    assert!(names.iter().any(|n| says(&texts, n)), "the lane it draws: {texts:?}");
    assert!(texts.iter().any(|t| t.starts_with("opens the group and selects ")), "{texts:?}");
    assert!(place.top() >= strip.bottom(), "under the strip: {place:?} {strip:?}");
}

/// The cursor's flag says it can be dragged; while it plays the same flag is the playhead, with its speed.
#[test]
fn the_cursors_flag_is_the_playhead_while_it_plays() {
    let mut h = harness(3);
    settle(&mut h, 8);
    at_once(&mut h);
    h.state_mut().view.set_cursor(Some(Tick(1_000 * MS)));
    h.run_steps(2);
    let (at, texts) = above_lanes(&mut h, 0.5, "Cursor");
    assert!(says(&texts, "drag") && says(&texts, "moves it"), "{texts:?}");

    // the host's player owns time, so the flag stands still under the pointer
    let transport = h.state_mut().view.transport_mut();
    transport.set_source(PlaySource::Host);
    transport.play(Speed::FORWARD);
    h.run_steps(2);
    let (_, texts) = rest(&mut h, at).expect("the playhead's card");
    assert!(says(&texts, "Playhead") && says(&texts, "1\u{d7}"), "{texts:?}");
    assert!(!says(&texts, "Cursor"), "one card: {texts:?}");
}

/// Over a playhead that moves each frame the card's time changes five times a second at most.
#[test]
fn the_playheads_time_changes_five_times_a_second() {
    let mut h = harness(3);
    settle(&mut h, 8);
    at_once(&mut h);
    let at = |frame: i64| Some(Tick(1_000 * MS + frame * 100_000));
    let view = &mut h.state_mut().view;
    view.set_cursor(at(0));
    view.transport_mut().set_source(PlaySource::Host);
    view.transport_mut().play(Speed::FORWARD);
    h.run_steps(2);
    let (_, mut shown) = above_lanes(&mut h, 0.5, "Playhead");
    let mut changes = Vec::new();
    for frame in 1..=60 {
        h.state_mut().view.set_cursor(at(frame));
        h.step();
        let (_, now) = card(&h).expect("the card up");
        if now != shown {
            changes.push(frame);
            shown = now;
        }
    }
    assert!((4..=5).contains(&changes.len()), "at frames {changes:?}");
}

/// The card of the scale left of `track`'s lane, half way across it.
fn scale_card(h: &mut Harness<'_, State>, track: TrackId) -> Vec<String> {
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(track)).expect("the lane");
    let found = (1..60_u8).find_map(|left| {
        let at = pos2(lane.left() - f32::from(left), lane.center().y);
        rest(h, at).filter(|(_, texts)| texts.iter().any(|t| t.starts_with("Scale")))
    });
    found.expect("the scale's card").1
}

/// The scale beside a lane's head says its lower end first, then its upper one with the unit.
#[test]
fn a_scales_card_goes_from_its_lower_end_to_its_upper() {
    let mut h = harness(3);
    settle(&mut h, 8);
    at_once(&mut h);
    let phase = h.state().sample.tracks[2];
    let texts = scale_card(&mut h, phase);
    assert!(says(&texts, "Scale"), "one row needs no name: {texts:?}");
    let after = |name: &str| {
        let at = texts.iter().position(|t| t == name).expect("the row");
        texts.get(at + 1).expect("its value").clone()
    };
    assert!(after("from").starts_with('\u{2212}'), "{texts:?}");
    assert!(!after("to").starts_with('\u{2212}'), "{texts:?}");
}

/// The scale's card of a lane with a row per channel names the row it is about.
#[test]
fn a_scales_card_names_its_row() {
    let sample = SampleStore::with_stereo(5).expect("sample store");
    let stereo = *sample.more.get(1).expect("the stereo track");
    let mut state = state_of(sample);
    let lane = state.layout.lane_mut(stereo);
    (lane.channels, lane.across_px) = (Channels::Lanes, Some(160));
    let mut h = harness_of(state);
    settle(&mut h, 8);
    at_once(&mut h);
    let texts = scale_card(&mut h, stereo);
    let names: Vec<String> = match h.state().timeline.as_ref().and_then(|t| t.body(stereo)) {
        Some(Body::Series(lane)) => lane.lanes.iter().filter_map(|l| lane.name(l)).map(|n| format!("Scale of {n}")).collect(),
        _ => panic!("laid out as a series"),
    };
    assert_eq!(names.len(), 2, "both rows have a name: {names:?}");
    assert!(names.iter().any(|n| says(&texts, n)), "{texts:?} names one of {names:?}");
}

/// The selection's stretch on the ruler says its length; beside it the ruler has no card.
#[test]
fn a_selections_stretch_says_its_length() {
    let mut h = harness(3);
    settle(&mut h, 8);
    at_once(&mut h);
    let span = TickSpan::new(Tick(400 * MS), Tick(800 * MS)).expect("a span");
    h.state_mut().view.select(Selection::range_only(span));
    h.run_steps(2);
    let (at, texts) = above_lanes(&mut h, 0.3, "Selection");
    assert!(texts.iter().any(|t| t.starts_with("400") && t.ends_with("ms")), "0.4 s long: {texts:?}");
    let lanes = h.state().timeline.as_ref().and_then(|t| t.bodies_rect()).expect("lanes");
    h.hover_at(pos2(lanes.left() + lanes.width() * 0.7, at.y));
    h.run_steps(12);
    assert!(card(&h).is_none(), "beside it");
}

/// A marker says its name and number; markers over each other are listed on one card.
#[test]
fn markers_over_each_other_share_a_card() {
    let mut st = state(3);
    st.markers = vec![
        Marker { tick: Tick(500 * MS), number: 1, name: "boot" },
        Marker { tick: Tick(1_500 * MS), number: 2, name: "reset" },
        Marker { tick: Tick(1_500 * MS), number: 3, name: "" },
    ];
    let mut h = harness_of(st);
    settle(&mut h, 8);
    at_once(&mut h);
    // inside the box, which starts at the marker's tick
    let inside = 0.004;
    let (_, texts) = above_lanes(&mut h, 0.25 + inside, "boot");
    assert!(says(&texts, "1") && !says(&texts, "reset"), "{texts:?}");
    let (_, texts) = above_lanes(&mut h, 0.75 + inside, "2 markers");
    assert!(says(&texts, "reset") && says(&texts, "Marker 3"), "each by name, else by number: {texts:?}");
}

/// The time where the project of [SampleStore::short] ends, as a share of the window of [ended].
fn end_share(h: &Harness<'_, State>) -> f32 {
    let end = h.state().timeline.as_ref().and_then(|t| t.tape()).expect("the project holds something").to;
    ((end.0 as f64 / 1e9 + 1.0) / 8.0) as f32
}

/// A short project in a window from 1 s before its start to past its end, time across.
fn ended() -> State {
    let mut st = state_of(SampleStore::short(9).expect("sample store"));
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(-1.0), FloatSecs::of(8.0)).expect("window");
    st.view = ViewState::new(clock, window).expect("view");
    st.layout.arrangement.orientation = Orientation::Horizontal;
    st
}

/// The torn edge where the project ends says so, and how long the project is.
#[test]
fn the_projects_end_says_nothing_follows() {
    let mut h = harness_of(ended());
    settle(&mut h, 12);
    at_once(&mut h);
    let share = end_share(&h);
    let (_, texts) = above_lanes(&mut h, share, "End of the project");
    assert!(says(&texts, "Nothing was recorded after it.") && says(&texts, "project"), "{texts:?}");
}

/// The end says so over a pinned lane too, which lies in an area of its own (TRK-20).
#[test]
fn the_projects_end_has_its_card_over_a_pinned_lane() {
    let mut st = ended();
    let pinned = st.sample.tracks[0];
    st.layout.lane_mut(pinned).pinned = true;
    let mut h = harness_of(st);
    settle(&mut h, 12);
    at_once(&mut h);
    let lane = h.state().timeline.as_ref().and_then(|t| t.lane_rect(pinned)).expect("the pinned lane");
    let at = pos2(lane.left() + lane.width() * end_share(&h), lane.center().y);
    let (_, texts) = rest(&mut h, at).expect("the end's card");
    assert!(says(&texts, "End of the project"), "{texts:?}");
}
