//! The numbers in a track's items as graphs (TRK-9): a struct opens into a lane per number, a lane's menu goes back to the
//! items, the store keeps one track and a selection on a graph is of that track.

use egui::{Modifiers, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_samples::streams::{
    READING_NUMBERS, READINGS_LABEL, SAMPLED_LABEL, VOLTAGE_LABEL, reading, write_readings, write_sampled, write_voltages,
};
use eventfull_store::{LaneTrack, Store};
use eventfull_time::{AxisAnchor, FloatSecs, Tick};
use eventfull_timeline::surface::Body;
use eventfull_timeline::widget::{LaneAction, LaneActionChosen};
use eventfull_view::lanes::Entry;
use eventfull_view::numbers::LaneNumbers;
use eventfull_view::{ViewState, Window};

use crate::selection::{drag, lane_rect};
use crate::widget::{State, harness_of, menu_click, open_menu, settle, state_of};

/// The first 160 ns of a store with the track `write` writes, its layout asking for graphs.
fn over(write: impl FnOnce(&Store) -> TrackId) -> (Harness<'static, State>, TrackId) {
    let sample = SampleStore::new(2).expect("sample store");
    let track = write(&sample.store);
    let mut state = state_of(sample);
    let clock = eventfull_samples::ns_clock().expect("clock");
    let window = Window::new(AxisAnchor::new(clock.key(), Tick(0)), FloatSecs::of(0.0), FloatSecs::of(160e-9)).expect("window");
    state.view = ViewState::new(clock, window).expect("view");
    state.layout.numbers = LaneNumbers::Graphs;
    // the samples' own tracks leave the window to the one looked at
    for t in state.sample.tracks {
        state.layout.lane_mut(t).hidden = true;
    }
    let mut h = harness_of(state);
    settle(&mut h, 8);
    (h, track)
}

fn meter() -> (Harness<'static, State>, TrackId) {
    let readings = [reading(Some(5.0), 0.5), reading(None, 0.25), reading(Some(4.5), -0.5)];
    over(|store| write_readings(store, &readings).expect("the run").1)
}

/// The lanes on screen from the top: each track's name and its lane's track.
fn lanes(h: &Harness<'_, State>) -> Vec<(String, TrackId)> {
    let t = h.state().timeline.as_ref().expect("timeline");
    let entries = t.lanes().groups.iter().flat_map(|g| g.pinned.iter().chain(&g.entries));
    entries
        .filter_map(|e| match e {
            Entry::Track { track, .. } => Some((t.tracks().get(*track)?.label.clone(), track.track)),
            Entry::Group { .. } | Entry::View { .. } => None,
        })
        .collect()
}

fn names(h: &Harness<'_, State>) -> Vec<String> {
    lanes(h).into_iter().map(|(name, _)| name).collect()
}

/// The lane of the number `path` of the meter's readings.
fn number(h: &Harness<'_, State>, path: &str) -> TrackId {
    let name = format!("{READINGS_LABEL}.{path}");
    lanes(h).into_iter().find(|(n, _)| *n == name).expect("the number's lane").1
}

/// The names of the lanes with a graph per number, `items` the items' own before them.
fn split(items: bool) -> Vec<String> {
    let numbers = READING_NUMBERS.iter().map(|p| format!("{READINGS_LABEL}.{p}"));
    items.then(|| READINGS_LABEL.to_owned()).into_iter().chain(numbers).collect()
}

#[test]
fn a_struct_opens_into_a_graph_per_number_beside_its_items() {
    let (h, track) = meter();
    assert_eq!(names(&h), split(true), "the items keep a lane: a flag is in no graph");
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(matches!(t.body(track), Some(Body::Events(_))), "the items as they are");
    for path in READING_NUMBERS {
        let lane = number(&h, path);
        assert!(matches!(t.body(lane), Some(Body::Series(_))), "{path}: {:?}", t.lane_error(lane));
    }
    let stored = t.tracks().stored_tracks().filter(|f| f.label.starts_with(READINGS_LABEL)).count();
    assert_eq!(stored, 1, "the store keeps one track");
}

#[test]
fn a_layout_that_says_nothing_keeps_one_lane() {
    let (mut h, track) = meter();
    h.state_mut().layout.numbers = LaneNumbers::Items;
    settle(&mut h, 8);
    assert_eq!(lanes(&h), [(READINGS_LABEL.to_owned(), track)]);
}

#[test]
fn the_menu_of_a_graph_goes_back_to_the_items() {
    let (mut h, track) = meter();
    let vbus = number(&h, "vbus");
    open_menu(&mut h, vbus);
    menu_click(&mut h, "Graphs");
    settle(&mut h, 8);
    assert_eq!(names(&h), split(false), "the graphs alone");
    menu_click(&mut h, "Items");
    settle(&mut h, 8);
    assert_eq!(names(&h), [READINGS_LABEL], "one lane again");
    assert_eq!(
        h.state().layout.lane(track).map(|d| d.numbers),
        Some(LaneNumbers::Items),
        "kept in the layout, by the track"
    );
}

/// The lowest value of the scale of `track`'s lane.
fn lowest(h: &Harness<'_, State>, track: TrackId) -> f64 {
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Series(lane)) = t.body(track) else {
        panic!("a graph: {:?}", t.lane_error(track))
    };
    lane.axis.expect("a scale").range.lo.value()
}

#[test]
fn each_graph_has_a_scale_of_its_own_that_can_take_zero_in() {
    let (mut h, _) = meter();
    let (vbus, current) = (number(&h, "vbus"), number(&h, "current"));
    assert!(lowest(&h, vbus) > 0.0, "4.5 to 5: {}", lowest(&h, vbus));
    let other = lowest(&h, current);
    open_menu(&mut h, vbus);
    menu_click(&mut h, "Zero in range");
    settle(&mut h, 8);
    assert_eq!(lowest(&h, vbus).abs().to_bits(), 0.0_f64.to_bits());
    assert_eq!(lowest(&h, current).to_bits(), other.to_bits(), "the other's stays");
}

#[test]
fn a_track_of_one_number_draws_as_its_graph_in_its_unit() {
    let (mut h, track) = over(|store| write_voltages(store, crate::inspector::exact_units()).expect("the run").1);
    assert_eq!(lanes(&h), [(VOLTAGE_LABEL.to_owned(), track)], "no lane beside it");
    let t = h.state().timeline.as_ref().expect("timeline");
    let Some(Body::Series(lane)) = t.body(track) else {
        panic!("a graph: {:?}", t.lane_error(track))
    };
    let ticks: Vec<&str> = lane.ticks.iter().map(|k| lane.text(k.text)).collect();
    assert!(ticks.iter().any(|k| k.ends_with(" V")), "volts on the scale: {ticks:?}");
    open_menu(&mut h, track);
    assert!(h.query_by_label("Items and graphs").is_none(), "a number has nothing beside its graph");
    menu_click(&mut h, "Items");
    settle(&mut h, 8);
    let t = h.state().timeline.as_ref().expect("timeline");
    assert!(matches!(t.body(track), Some(Body::Events(_))), "the values as marks again");
}

/// A sequence number has no graph until the menu of the lane asks for it.
#[test]
fn a_number_that_counts_items_has_a_graph_where_the_menu_asks() {
    let (mut h, track) = over(|store| write_sampled(store, crate::inspector::exact_units()).expect("the run").1);
    let named = |parts: &[&str]| parts.iter().map(|p| format!("{SAMPLED_LABEL}{p}")).collect::<Vec<_>>();
    assert_eq!(names(&h), named(&["", ".level"]), "the items beside it tell the number");
    open_menu(&mut h, track);
    menu_click(&mut h, "Counters too");
    settle(&mut h, 8);
    assert_eq!(names(&h), named(&[".level", ".number"]), "nothing is left for a lane of the items");
    assert_eq!(h.state().layout.lane(track).map(|d| d.counters), Some(true), "kept in the layout, by the track");
}

#[test]
fn a_range_selected_on_a_graph_is_of_its_track() {
    let (mut h, track) = meter();
    let rect = lane_rect(&h, number(&h, "current"));
    let at = |share: f32| pos2(rect.left() + rect.width() * share, rect.center().y);
    drag(&mut h, Modifiers::NONE, at(0.2), at(0.6));
    assert_eq!(h.state().view.selection().tracks(), Some([track].as_slice()), "the track the store has");
}

#[test]
fn a_host_is_asked_for_the_track_of_a_graph() {
    let (mut h, track) = meter();
    let vbus = number(&h, "vbus");
    let t = h.state_mut().timeline.as_mut().expect("timeline");
    t.set_lane_actions(Some(Box::new(|of| {
        vec![LaneAction {
            id: "count".to_owned(),
            label: format!("Count {:x}", of.track.0),
            hover: "Counts its items".to_owned(),
            ..LaneAction::default()
        }]
    })));
    open_menu(&mut h, vbus);
    menu_click(&mut h, &format!("Count {:x}", track.0));
    assert_eq!(h.state().lane_actions, [LaneActionChosen { track: LaneTrack::of(track), id: "count".to_owned() }]);
}

#[test]
fn an_area_over_a_graph_tells_the_values_of_its_track() {
    let (h, track) = meter();
    let vbus = number(&h, "vbus");
    // the first reading is a dot on the lane's very start: a stream's number does not hold on to the reading without one
    let area = lane_rect(&h, vbus).shrink2(vec2(0.0, 1.0));
    let t = h.state().timeline.as_ref().expect("timeline");
    let under = t.under_area(area, &|r| r.intersects(area));
    let [one] = under.tracks.as_slice() else {
        panic!("one lane: {under:?}")
    };
    assert_eq!((one.track, one.lane), (LaneTrack::of(track), LaneTrack::of(vbus)));
    assert_eq!(one.values.iter().map(|v| (v.low, v.high)).collect::<Vec<_>>(), [(4.5, 5.0)]);
}
