//! The menu entries of a module as an app gets them.

use eventfull_module_api::{Effect, Element, EntryOwned, FitsOwned, PlaceOwned, RunsOwned, Shape, ShapeOwned};
use eventfull_module_host::{AppRuns, EntryOff, MenuEntry, menu_entries};
use eventfull_module_trial::shape;
use shrink_wrap::{DeserializeShrinkWrapOwned, SerializeShrinkWrapOwned};

/// A shape with one entry, as a host reads it from its bytes.
fn read(places: Vec<PlaceOwned>, runs: RunsOwned) -> ShapeOwned {
    let entry = EntryOwned {
        id: "one".into(),
        label: "One".into(),
        help: "Does one thing.".into(),
        places,
        group: 0,
        runs,
    };
    let shape = ShapeOwned { entries: vec![entry], ..shape() };
    let bytes = shape.to_ww_bytes_owned().expect("a shape has a wire form");
    Shape::read(&bytes).expect("a kind that is not known is no fault");
    ShapeOwned::from_ww_bytes_owned(&bytes).expect("decodes")
}

fn command() -> RunsOwned {
    RunsOwned::Host { command: "open".into(), arguments: vec![], takes_clicked: false }
}

/// How many places are left, and why the entry is off.
fn shown(places: Vec<PlaceOwned>, runs: RunsOwned) -> (usize, Option<EntryOff>) {
    let shape = read(places, runs);
    let mut entries = menu_entries(&shape, AppRuns::default());
    let MenuEntry { places, off, .. } = entries.next().expect("one entry");
    assert_eq!(entries.next(), None);
    (places.len(), off)
}

/// Each entry of the trial module, and why it is off in an app that has what `app` says.
fn off(app: AppRuns) -> Vec<(String, Option<EntryOff>)> {
    let shape = shape();
    menu_entries(&shape, app).map(|shown| (shown.entry.id.clone(), shown.off)).collect()
}

#[test]
fn a_panel_is_never_available_and_a_call_where_the_app_has_a_host_for_it() {
    let all = |call| {
        let of = |id: &str, off| (id.to_owned(), off);
        [
            of("count", None),
            of("open-table", None),
            of("panel", Some(EntryOff::NoPanels)),
            of("forget", call),
        ]
    };
    assert_eq!(off(AppRuns::default()), all(Some(EntryOff::NoCalls)));
    assert_eq!(off(AppRuns::default().with_calls()), all(None));
}

#[test]
fn a_place_of_a_newer_kind_is_left_out_alone() {
    assert_eq!(shown(vec![PlaceOwned::Newer(77), PlaceOwned::Modules], command()), (1, None));
    assert_eq!(shown(vec![PlaceOwned::Newer(77)], command()), (0, Some(EntryOff::NewerPlaces)));
}

#[test]
fn a_run_of_a_newer_kind_leaves_the_entry_off() {
    assert_eq!(shown(vec![PlaceOwned::Modules], RunsOwned::Newer(77)), (1, Some(EntryOff::NewerRuns)));
}

/// An empty list fits every track, so one that is empty only without its newer kinds must not count as empty.
#[test]
fn tracks_of_newer_kinds_never_become_every_track() {
    let lane = |fits| vec![PlaceOwned::Lane { fits }];
    let series = |elements| FitsOwned::Series { elements };
    assert_eq!(shown(lane(vec![]), command()), (1, None));
    assert_eq!(shown(lane(vec![series(vec![])]), command()), (1, None));
    assert_eq!(shown(lane(vec![FitsOwned::Newer(77)]), command()), (0, Some(EntryOff::NewerPlaces)));
    assert_eq!(shown(lane(vec![series(vec![Element::Newer(77)])]), command()), (0, Some(EntryOff::NewerPlaces)));
    assert_eq!(shown(lane(vec![FitsOwned::Newer(77), series(vec![Element::F32])]), command()), (1, None));
}

#[test]
fn an_effect_of_a_newer_kind_counts_as_the_strictest() {
    let shape = read(vec![PlaceOwned::Modules], RunsOwned::Call { name: "go".into(), effect: Effect::Newer(77) });
    let Some(RunsOwned::Call { effect, .. }) = shape.entries.first().map(|entry| &entry.runs) else {
        panic!("the call is kept: {:?}", shape.entries);
    };
    assert_eq!((*effect, effect.known()), (Effect::Newer(77), Effect::Destructive));
    assert_eq!(Effect::Outbound.known(), Effect::Outbound);
}
