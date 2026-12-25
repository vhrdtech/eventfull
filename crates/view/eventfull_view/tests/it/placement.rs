//! Lane placement by relations, hints and the layout (TRK-17): each rule and guard on hand-made tracks.

use eventfull_core::{PlaceHint, RunId, ShownHint, TrackHints, TrackId};
use eventfull_store::{LaneTrack, RelationFact, TrackFacts, TrackShape};
use eventfull_time::ClockKey;
use eventfull_view::lanes::{Entry, Fold, Lanes, Relation, TrackInfo, Under, build};
use eventfull_view::{GroupDefOwned, GroupKeyOwned, LayoutOwned};

pub(crate) fn t(id: u64, path: &str) -> TrackInfo {
    TrackInfo::new(TrackId(id), path.split('.').map(str::to_owned).collect(), ClockKey(1))
}

pub(crate) fn derived(id: u64, path: &str, source: u64) -> TrackInfo {
    TrackInfo { source: Some(TrackId(source)), ..t(id, path) }
}

pub(crate) fn child(id: u64, path: &str, parent: u64) -> TrackInfo {
    TrackInfo { parent: Some(TrackId(parent)), ..t(id, path) }
}

pub(crate) fn hinted(mut info: TrackInfo, place: PlaceHint, shown: ShownHint) -> TrackInfo {
    info.hints = TrackHints { place, shown, ..TrackHints::default() };
    info
}

/// Clock 1 alone has a lane group on the main axis.
pub(crate) fn no_path(_: ClockKey, _: ClockKey) -> bool {
    false
}

pub(crate) fn lanes(tracks: &[TrackInfo], layout: &LayoutOwned) -> Lanes {
    build(tracks, layout, ClockKey(1), no_path)
}

/// Each lane group's lines as `depth:id`, `p`/`s` and the host's id when it hangs under a parent or a source, `[+]` or
/// `[-]` when lanes hang under it, `{a,b}` the tracks drawn over it; groups as `depth+label` (open) or `depth-label`
/// (folded).
pub(crate) fn lines(lanes: &Lanes) -> Vec<Vec<String>> {
    lanes
        .groups
        .iter()
        .map(|g| {
            let pinned = g.pinned.iter().map(|e| format!("pin:{}", line(e)));
            pinned.chain(g.entries.iter().map(line)).collect()
        })
        .collect()
}

fn line(e: &Entry) -> String {
    match e {
        Entry::Group { label, depth, collapsed, .. } => format!("{depth}{}{label}", if *collapsed { '-' } else { '+' }),
        Entry::View { view, depth, .. } => format!("{depth}v{view}"),
        Entry::Track { track, depth, under, fold, over, .. } => {
            let under = match under {
                Some(Under { track, relation: Relation::Parent }) => format!("p{}", track.track.0),
                Some(Under { track, relation: Relation::Source }) => format!("s{}", track.track.0),
                None => String::new(),
            };
            let fold = match fold {
                Some(Fold { collapsed: true, .. }) => "[-]",
                Some(Fold { collapsed: false, .. }) => "[+]",
                None => "",
            };
            let over = if over.is_empty() {
                String::new()
            } else {
                let ids: Vec<String> = over.iter().map(|l| l.track.0.to_string()).collect();
                format!("{{{}}}", ids.join(","))
            };
            format!("{depth}:{}{under}{fold}{over}", track.track.0)
        }
    }
}

pub(crate) fn main_lines(tracks: &[TrackInfo], layout: &LayoutOwned) -> Vec<String> {
    lines(&lanes(tracks, layout)).into_iter().next().unwrap_or_default()
}

pub(crate) fn fold_of(lanes: &Lanes, id: u64) -> Option<Fold> {
    lanes.groups.iter().flat_map(|g| g.pinned.iter().chain(&g.entries)).find_map(|e| match e {
        Entry::Track { track, fold, .. } if *track == LaneTrack::of(TrackId(id)) => fold.clone(),
        _ => None,
    })
}

#[test]
fn a_derived_track_hangs_under_its_source_unfolded() {
    let tracks = [t(1, "link.rx"), t(2, "link.tx"), derived(3, "link.rx.i2c", 1)];
    assert_eq!(main_lines(&tracks, &LayoutOwned::new("x")), ["0+link", "1:1[+]", "2:3s1", "1:2"]);
}

#[test]
fn the_relation_wins_over_the_path() {
    let tracks = [t(10, "asr.segment"), child(11, "asr.word", 10)];
    assert_eq!(main_lines(&tracks, &LayoutOwned::new("x")), ["0+asr", "1:10[+]", "2:11p10"]);
}

#[test]
fn children_come_before_derived_tracks_and_parent_wins_over_source() {
    let both = TrackInfo { parent: Some(TrackId(1)), source: Some(TrackId(2)), ..t(4, "b") };
    let tracks = [t(1, "a"), t(2, "z"), derived(3, "a.dec", 1), child(5, "a.part", 1), both];
    assert_eq!(main_lines(&tracks, &LayoutOwned::new("x")), ["0:1[+]", "1:5p1", "1:4p1", "1:3s1", "0:2"]);
}

#[test]
fn a_track_falls_back_to_its_source_when_its_parent_is_not_shown() {
    let both = TrackInfo { parent: Some(TrackId(99)), source: Some(TrackId(2)), ..t(4, "b") };
    assert_eq!(main_lines(&[t(2, "z"), both], &LayoutOwned::new("x")), ["0:2[+]", "1:4s2"]);
}

#[test]
fn a_derived_track_moves_under_its_source_once_the_source_shows() {
    let layout = LayoutOwned::new("x");
    assert_eq!(main_lines(&[t(1, "b"), derived(3, "a", 2)], &layout), ["0:3", "0:1"]);
    assert_eq!(main_lines(&[t(1, "b"), derived(3, "a", 2), t(2, "c")], &layout), ["0:1", "0:2[+]", "1:3s2"]);
}

#[test]
fn hiding_a_source_leaves_its_derived_tracks_placed_by_their_path() {
    let mut layout = LayoutOwned::new("x");
    layout.lane_mut(TrackId(1)).hidden = true;
    let l = lanes(&[t(1, "a"), derived(2, "b", 1)], &layout);
    assert_eq!(lines(&l), [["0:2"]]);
    assert_eq!(l.hidden, [LaneTrack::of(TrackId(1))]);
}

#[test]
fn a_target_on_another_lane_group_does_not_attach() {
    let other = TrackInfo { clock: ClockKey(2), ..t(1, "adc") };
    assert_eq!(lines(&lanes(&[other, derived(2, "dec", 1)], &LayoutOwned::new("x"))), [["0:2"], ["0:1"]]);
}

#[test]
fn a_cycle_breaks_at_its_lowest_track() {
    let tracks = [derived(5, "a", 7), derived(7, "b", 9), derived(9, "c", 5), derived(3, "d", 9)];
    assert_eq!(main_lines(&tracks, &LayoutOwned::new("x")), ["0:5[+]", "1:9s5[+]", "2:7s9", "2:3s9"]);
    assert_eq!(main_lines(&[derived(4, "x", 4)], &LayoutOwned::new("x")), ["0:4"], "a track naming itself");
}

#[test]
fn detach_and_by_path_place_by_the_path() {
    let tracks = || {
        [
            t(1, "a"),
            derived(2, "b", 1),
            hinted(derived(3, "c", 1), PlaceHint::ByPath, ShownHint::Shown),
        ]
    };
    let mut layout = LayoutOwned::new("x");
    assert_eq!(main_lines(&tracks(), &layout), ["0:1[+]", "1:2s1", "0:3"]);
    layout.lane_mut(TrackId(2)).detach = true;
    assert_eq!(main_lines(&tracks(), &layout), ["0:1", "0:2", "0:3"], "a detached lane takes its place by its path");
}

#[test]
fn beside_hangs_under_another_track_than_the_relation_target() {
    let tracks = [
        t(1, "a"),
        t(2, "b"),
        hinted(derived(3, "c", 1), PlaceHint::Beside(TrackId(2)), ShownHint::Shown),
    ];
    assert_eq!(main_lines(&tracks, &LayoutOwned::new("x")), ["0:1", "0:2[+]", "1:3s2"]);
}

#[test]
fn a_hidden_hint_starts_hidden_until_the_layout_says_otherwise() {
    let tracks = [t(1, "a"), hinted(t(2, "b"), PlaceHint::Auto, ShownHint::Hidden)];
    let mut layout = LayoutOwned::new("x");
    let l = lanes(&tracks, &layout);
    assert_eq!((lines(&l), l.hidden), (vec![vec!["0:1".to_owned()]], vec![LaneTrack::of(TrackId(2))]));
    layout.lane_mut(TrackId(2)).hidden = false;
    assert_eq!(main_lines(&tracks, &layout), ["0:1", "0:2"], "shown in its place by path");
}

#[test]
fn a_pinned_lane_brings_its_subtree_and_a_pinned_derived_lane_leaves_its_source() {
    let tracks = [t(1, "a"), derived(2, "b", 1), t(3, "c"), derived(4, "d", 3)];
    let mut layout = LayoutOwned::new("x");
    layout.lane_mut(TrackId(1)).pinned = true;
    layout.lane_mut(TrackId(4)).pinned = true;
    assert_eq!(main_lines(&tracks, &layout), ["pin:0:1[+]", "pin:1:2s1", "pin:0:4", "0:3"]);
}

#[test]
fn user_groups_keep_their_members_and_take_what_hangs_under_them() {
    let tracks = [t(1, "a"), child(2, "a.x", 1), t(3, "b"), child(4, "b.y", 3), child(5, "b.z", 3)];
    let mut layout = LayoutOwned::new("x");
    layout.groups.push(GroupDefOwned {
        name: "mine".into(),
        members: vec![TrackId(1), TrackId(5)],
        views: Vec::new(),
    });
    let l = lanes(&tracks, &layout);
    assert_eq!(lines(&l), [["0+mine", "1:1[+]", "2:2p1", "1:5", "0:3[+]", "1:4p3"]]);
    let members = l.groups.first().and_then(|g| g.entries.first()).and_then(|e| match e {
        Entry::Group { members, .. } => Some(members.clone()),
        Entry::Track { .. } | Entry::View { .. } => None,
    });
    assert_eq!(
        members,
        Some(vec![LaneTrack::of(TrackId(1)), LaneTrack::of(TrackId(2)), LaneTrack::of(TrackId(5))]),
        "a group lists what hangs inside"
    );
}

#[test]
fn a_fold_hides_the_lanes_under_a_lane_and_lists_them() {
    let tracks = [t(1, "a"), child(2, "b", 1), derived(3, "c", 2), t(4, "d")];
    let mut layout = LayoutOwned::new("x");
    layout.set_collapsed(&GroupKeyOwned::Under { track: TrackId(1) }, true);
    let l = lanes(&tracks, &layout);
    assert_eq!(lines(&l), [["0:1[-]", "0:4"]]);
    assert_eq!(
        fold_of(&l, 1),
        Some(Fold {
            collapsed: true,
            hidden: vec![LaneTrack::of(TrackId(2)), LaneTrack::of(TrackId(3))]
        })
    );
}

#[test]
fn child_levels_past_nest_max_fold_into_the_deepest_shown() {
    let tracks: Vec<TrackInfo> = (1..=5).map(|i| if i == 1 { t(1, "a") } else { child(i, "a", i - 1) }).collect();
    let mut layout = LayoutOwned::new("x");
    layout.nest_max = 2;
    let l = lanes(&tracks, &layout);
    assert_eq!(lines(&l), [["0:1[+]", "1:2p1[+]", "2:3p2[+]"]]);
    assert_eq!(
        fold_of(&l, 3),
        Some(Fold {
            collapsed: false,
            hidden: vec![LaneTrack::of(TrackId(4)), LaneTrack::of(TrackId(5))]
        })
    );
    layout.nest_max = 0;
    assert_eq!(main_lines(&tracks, &layout), ["0:1[+]"]);
}

#[test]
fn a_derived_chain_has_no_level_limit_but_its_indent_stops() {
    let tracks: Vec<TrackInfo> = (1..=7).map(|i| if i == 1 { t(1, "a") } else { derived(i, "a", i - 1) }).collect();
    let depths: Vec<String> = main_lines(&tracks, &LayoutOwned::new("x")).iter().map(|l| l[..1].to_owned()).collect();
    assert_eq!(depths, ["0", "1", "2", "3", "4", "4", "4"]);
}

#[test]
fn derived_tracks_group_by_the_path_they_do_not_share_with_their_source() {
    let tracks = [
        t(1, "link.rx"),
        derived(2, "link.rx.dec.a", 1),
        derived(3, "link.rx.dec.b", 1),
        derived(4, "link.rx.stat", 1),
    ];
    let l = lanes(&tracks, &LayoutOwned::new("x"));
    assert_eq!(lines(&l), [["0+link", "1:1[+]", "2+dec", "3:2s1", "3:3s1", "2:4s1"]]);
    let key = l.groups.first().and_then(|g| g.entries.get(2)).and_then(|e| match e {
        Entry::Group { key, .. } => Some(key.clone()),
        Entry::Track { .. } | Entry::View { .. } => None,
    });
    assert_eq!(key, Some(GroupKeyOwned::Path { segments: vec!["link".into(), "rx".into(), "dec".into()] }));
}

#[test]
fn input_order_never_changes_placement() {
    let mut tracks = vec![
        t(1, "a"),
        derived(2, "b", 1),
        child(3, "c", 1),
        derived(5, "x", 7),
        derived(7, "y", 5),
        t(8, "q.r"),
        derived(9, "q.s", 8),
    ];
    let layout = LayoutOwned::new("x");
    let first = lanes(&tracks, &layout);
    for _ in 0..tracks.len() {
        tracks.rotate_left(1);
        tracks.swap(0, 3);
        assert_eq!(lanes(&tracks, &layout), first);
    }
}

#[test]
fn info_takes_parent_source_and_hints_from_facts() {
    let rel = |name: &str, target: Option<u64>| RelationFact { name: name.into(), target: target.map(TrackId) };
    let hints = TrackHints { place: PlaceHint::ByPath, ..TrackHints::default() };
    let facts = TrackFacts {
        id: TrackId(4),
        project: None,
        run: RunId { record: [0; 16], nonce: 0 },
        live: false,
        label: "a.b".into(),
        path: vec!["a".into(), "b".into()],
        display: "a.b".into(),
        dimensions: Vec::new(),
        clock: ClockKey(1),
        counts_time: true,
        kind: TrackShape::Events { spans: false, flags: false },
        values: None,
        relations: vec![
            rel("entity.addr", None),
            rel("context", Some(9)),
            rel("source", Some(2)),
            rel("parent", Some(3)),
        ],
        hints,
        origin: Vec::new(),
    };
    let info = TrackInfo::from(&facts);
    assert_eq!(
        info,
        TrackInfo {
            parent: Some(TrackId(3)),
            source: Some(TrackId(2)),
            hints,
            ..t(4, "a.b")
        }
    );
}
