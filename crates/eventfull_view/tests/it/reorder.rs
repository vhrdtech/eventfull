//! Lanes moved by hand (TL-18): the move as the layout keeps it, and the lanes built from it.

use eventfull_core::TrackId;
use eventfull_store::LaneTrack;
use eventfull_time::ClockKey;
use eventfull_view::lanes::{Entry, Lanes, TrackInfo, build};
use eventfull_view::reorder::{Beside, Home, Spot, move_lanes};
use eventfull_view::{GroupDefOwned, LayoutOwned};

fn t(id: u64, path: &str) -> TrackInfo {
    TrackInfo::new(TrackId(id), path.split('.').map(str::to_owned).collect(), ClockKey(1))
}

/// Three lanes in `a`, two in `b`.
fn tracks() -> Vec<TrackInfo> {
    vec![t(1, "a.one"), t(2, "a.three"), t(3, "a.two"), t(4, "b.four"), t(5, "b.six")]
}

fn lane(id: u64) -> LaneTrack {
    LaneTrack::of(TrackId(id))
}

fn path(name: &str) -> Home {
    Home::Path(vec![name.to_owned()])
}

/// The lanes as text: a group's name before its lanes, `pin` before a pinned lane.
fn shown(tracks: &[TrackInfo], layout: &LayoutOwned) -> String {
    let lanes: Lanes = build(tracks, layout, ClockKey(1), |_, _| true);
    let word = |e: &Entry| match e {
        Entry::Group { label, .. } => label.clone(),
        Entry::Track { track, .. } => track.track.0.to_string(),
        Entry::View { view, .. } => view.clone(),
    };
    let words = lanes.groups.iter().flat_map(|g| {
        let pinned = g.pinned.iter().map(|e| format!("pin{}", word(e)));
        pinned.chain(g.entries.iter().map(word)).collect::<Vec<_>>()
    });
    words.collect::<Vec<_>>().join(" ")
}

#[test]
fn lanes_move_in_their_group_and_into_another_and_back() {
    let (tracks, mut layout) = (tracks(), LayoutOwned::new("x"));
    assert_eq!(shown(&tracks, &layout), "a 1 2 3 b 4 5");
    move_lanes(&mut layout, &tracks, &[lane(1)], &Spot { home: path("a"), beside: Beside::After(lane(3)) });
    assert_eq!(shown(&tracks, &layout), "a 2 3 1 b 4 5");
    move_lanes(
        &mut layout,
        &tracks,
        &[lane(2), lane(1)],
        &Spot { home: path("b"), beside: Beside::Before(lane(5)) },
    );
    assert_eq!(shown(&tracks, &layout), "a 3 b 4 2 1 5");
    move_lanes(&mut layout, &tracks, &[lane(2)], &Spot { home: path("a"), beside: Beside::Before(lane(3)) });
    assert_eq!(shown(&tracks, &layout), "a 2 3 b 4 1 5");
    let place = layout.order.iter().find(|p| p.lane() == lane(2)).expect("listed");
    assert_eq!(place.group, None, "a lane back in its own group needs no word on it");
}

/// A track that comes later goes where its name puts it among the moved ones, and moves none of them.
#[test]
fn a_track_that_comes_later_moves_no_lane() {
    let (mut tracks, mut layout) = (tracks(), LayoutOwned::new("x"));
    move_lanes(&mut layout, &tracks, &[lane(3)], &Spot { home: path("a"), beside: Beside::Before(lane(1)) });
    assert_eq!(shown(&tracks, &layout), "a 3 1 2 b 4 5");
    tracks.push(t(6, "a.pair"));
    assert_eq!(shown(&tracks, &layout), "a 3 1 6 2 b 4 5");
}

#[test]
fn a_lane_pins_and_unpins_where_it_is_dropped() {
    let (tracks, mut layout) = (tracks(), LayoutOwned::new("x"));
    move_lanes(&mut layout, &tracks, &[lane(4)], &Spot { home: Home::Pinned, beside: Beside::Kept });
    assert_eq!(shown(&tracks, &layout), "pin4 a 1 2 3 b 5");
    move_lanes(&mut layout, &tracks, &[lane(4)], &Spot { home: path("b"), beside: Beside::After(lane(5)) });
    assert_eq!(shown(&tracks, &layout), "a 1 2 3 b 5 4");
}

/// A group a person made takes the lane in, and goes with its last one.
#[test]
fn a_made_group_goes_with_its_last_lane() {
    let (tracks, mut layout) = (tracks(), LayoutOwned::new("x"));
    layout.groups.push(GroupDefOwned {
        name: "mine".into(),
        members: vec![TrackId(1)],
        views: Vec::new(),
    });
    let mine = Home::Group("mine".into());
    move_lanes(&mut layout, &tracks, &[lane(5)], &Spot { home: mine, beside: Beside::Before(lane(1)) });
    assert_eq!(shown(&tracks, &layout), "mine 5 1 a 2 3 b 4");
    move_lanes(&mut layout, &tracks, &[lane(5), lane(1)], &Spot { home: path("b"), beside: Beside::After(lane(4)) });
    assert_eq!(shown(&tracks, &layout), "a 2 3 b 4 5 1");
    assert_eq!(layout.groups, []);
}

/// A lane that hung under another stays where it is put.
#[test]
fn a_lane_under_another_stays_where_it_is_put() {
    let (mut tracks, mut layout) = (tracks(), LayoutOwned::new("x"));
    if let Some(t) = tracks.get_mut(1) {
        t.parent = Some(TrackId(1));
    }
    move_lanes(&mut layout, &tracks, &[lane(2)], &Spot { home: path("b"), beside: Beside::After(lane(5)) });
    assert_eq!(shown(&tracks, &layout), "a 1 3 b 4 5 2");
}
