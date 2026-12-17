//! Lanes per project (TRK-21): two attached projects with the same track, kept apart, show a lane each, badged with its
//! project; one's lane overlays the other's; a project's reruns stay layers of its one lane.

use eventfull_samples::references::AttachedPair;
use eventfull_store::{Catalogue, LaneTrack};
use eventfull_view::lanes::{Entry, Lanes, TrackInfo, add_layer, build};
use eventfull_view::sources::{LaneSources, ProjectNames};
use eventfull_view::{LayerRef, LayoutOwned};

/// The tracks `layout` shows of `pair`'s project, the projects it keeps apart in lanes of their own.
fn tracks(pair: &AttachedPair, layout: &LayoutOwned) -> Vec<TrackInfo> {
    let mut catalogue = Catalogue::new();
    catalogue.set_apart(&layout.apart());
    catalogue.refresh(&pair.store, &[]).expect("refresh");
    catalogue.tracks().facts().map(TrackInfo::from).collect()
}

/// The lanes `layout` gives `pair`'s project, on the frames' clock.
fn lanes(pair: &AttachedPair, layout: &LayoutOwned) -> (Vec<TrackInfo>, Lanes) {
    let infos = tracks(pair, layout);
    let clock = infos.first().expect("a track").clock;
    let lanes = build(&infos, layout, clock, |_, _| false);
    (infos, lanes)
}

/// Each track lane listed, with the lanes drawn over it.
fn listed(lanes: &Lanes) -> Vec<(LaneTrack, Vec<LaneTrack>)> {
    let entries = lanes.groups.iter().flat_map(|g| g.pinned.iter().chain(&g.entries));
    entries
        .filter_map(|e| match e {
            Entry::Track { track, over, .. } => Some((*track, over.iter().map(LayerRef::lane).collect())),
            Entry::Group { .. } | Entry::View { .. } => None,
        })
        .collect()
}

/// A layout of `pair` keeping both attached projects apart.
fn both_apart(pair: &AttachedPair) -> LayoutOwned {
    let mut layout = LayoutOwned::new("compare");
    assert!(layout.set_apart(pair.a, true) && layout.set_apart(pair.b, true));
    layout
}

/// Merged, the frames of both projects are one lane; kept apart, one lane per project, each badged with its project.
#[test]
fn attached_projects_kept_apart_get_a_lane_each_badged() {
    let pair = AttachedPair::new().expect("sample");
    let merged = LayoutOwned::new("merged");
    assert_eq!(listed(&lanes(&pair, &merged).1), [(LaneTrack::of(pair.frames), vec![])], "one lane merged");

    let layout = both_apart(&pair);
    let mut want = [LaneTrack::apart(pair.frames, pair.a), LaneTrack::apart(pair.frames, pair.b)];
    want.sort();
    let (_, shown) = lanes(&pair, &layout);
    let got: Vec<LaneTrack> = listed(&shown).into_iter().map(|(l, _)| l).collect();
    assert_eq!(got, want, "a lane per project kept apart, none merged: the host holds no frames");

    let names = ProjectNames::of(&pair.store, None);
    let apart = layout.apart();
    let badge = |lane| LaneSources::read(&pair.store, lane, &apart, &names).badge.expect("a badge").forms;
    let a = badge(LaneTrack::apart(pair.frames, pair.a));
    assert_eq!(a.first().map(String::as_str), Some("pass-a · 1 hidden"), "a's rerun hides its first run");
    assert_eq!(badge(LaneTrack::apart(pair.frames, pair.b)).first().map(String::as_str), Some("pass-b"));
}

/// A project's rerun stays a layer of its project's lane: the two runs of pass a read as one lane, the newer on top.
#[test]
fn reruns_in_one_project_stay_layers_of_its_lane() {
    let pair = AttachedPair::new().expect("sample");
    let layout = both_apart(&pair);
    let names = ProjectNames::of(&pair.store, None);
    let a = LaneSources::read(&pair.store, LaneTrack::apart(pair.frames, pair.a), &layout.apart(), &names);
    let runs: Vec<_> = a.rows.iter().map(|r| r.run).collect();
    assert_eq!(runs, [pair.a_runs[1], pair.a_runs[0]], "both of a's runs, top first");
    let states: Vec<String> = a.rows.iter().map(|r| r.state()).collect();
    assert_eq!(states.first().map(String::as_str), Some("shown"));
    let b = LaneSources::read(&pair.store, LaneTrack::apart(pair.frames, pair.b), &layout.apart(), &names);
    assert_eq!(b.rows.iter().map(|r| r.run).collect::<Vec<_>>(), [pair.b_run], "b's lane holds b's run alone");
}

/// Pass b's lane drawn over pass a's: one lane, b's a layer of it; the overlay is saved with both projects.
#[test]
fn one_projects_lane_overlays_the_others() {
    let pair = AttachedPair::new().expect("sample");
    let mut layout = both_apart(&pair);
    let (host, layer) = (LaneTrack::apart(pair.frames, pair.a), LaneTrack::apart(pair.frames, pair.b));
    let (infos, _) = lanes(&pair, &layout);
    let clock = infos.first().expect("a track").clock;
    add_layer(&mut layout, &infos, clock, |_, _| false, host, LayerRef::of(layer)).expect("overlaid");
    let saved = layout.overlay_of(host).expect("saved");
    assert_eq!((saved.host, saved.host_project), (pair.frames, Some(pair.a)));
    assert_eq!(saved.layers.iter().map(LayerRef::lane).collect::<Vec<_>>(), [layer]);
    assert_eq!(listed(&lanes(&pair, &layout).1), [(host, vec![layer])], "b's lane drawn in a's, no lane of its own");
}
