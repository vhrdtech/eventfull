//! Lane order, default and user groups, pinned and hidden lanes, and clock lane groups.

use eventfull_core::TrackId;
use eventfull_store::LaneTrack;
use eventfull_time::ClockKey;
use eventfull_view::lanes::{Entry, Lanes, TrackInfo, ViewInfo, build};
use eventfull_view::{GroupDefOwned, GroupKeyOwned, LayoutOwned};

fn t(id: u64, path: &str, clock: u64) -> TrackInfo {
    TrackInfo::new(TrackId(id), path.split('.').map(str::to_owned).collect(), ClockKey(clock))
}

fn tracks() -> Vec<TrackInfo> {
    vec![
        t(50, "link[1].tx.frames", 1),
        t(10, "link[1].rx.frames", 1),
        t(11, "link[1].rx.errors", 1),
        t(20, "power.vbus", 2),
        t(30, "adc.ch0", 3),
        t(40, "cpu", 1),
    ]
}

/// Clock 2 maps to clock 1; clock 3 has no path.
fn has_path(from: ClockKey, to: ClockKey) -> bool {
    from == ClockKey(2) && to == ClockKey(1)
}

/// Each lane group's lines as `depth:label`, groups marked `+` (open) or `-` (folded).
fn lines(lanes: &Lanes) -> Vec<Vec<String>> {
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
        Entry::Track { track, depth, .. } => format!("{depth}:{}", track.track.0),
        Entry::View { view, depth, .. } => format!("{depth}v{view}"),
    }
}

#[test]
fn identity_order_and_default_groups() {
    let lanes = build(&tracks(), &LayoutOwned::new("x"), ClockKey(1), has_path);
    assert_eq!(
        lines(&lanes),
        [
            vec!["0:40", "0+link[1]", "1+rx", "2:11", "2:10", "1+tx", "2:50", "0+power", "1:20"],
            vec!["0+adc", "1:30"],
        ]
    );
    assert!(lanes.groups.first().is_some_and(|g| g.main && g.clock == ClockKey(1)));
    assert!(
        lanes.groups.get(1).is_some_and(|g| !g.main && g.clock == ClockKey(3)),
        "an unmapped clock gets its own lane group"
    );
}

#[test]
fn input_order_never_changes_lanes() {
    let mut shuffled = tracks();
    let layout = LayoutOwned::new("x");
    let first = build(&shuffled, &layout, ClockKey(1), has_path);
    for _ in 0..shuffled.len() {
        shuffled.rotate_left(1);
        shuffled.swap(0, 2);
        assert_eq!(build(&shuffled, &layout, ClockKey(1), has_path), first);
    }
    shuffled.extend(tracks());
    assert_eq!(build(&shuffled, &layout, ClockKey(1), has_path), first, "a track listed twice counts once");
}

/// The layout pins, hides, folds and groups lanes; a lane's size leaves it in its place (`tx` after `rx`).
#[test]
fn layout_sizes_pins_hides_folds_and_groups() {
    let mut layout = LayoutOwned::new("x");
    layout.lane_mut(TrackId(50)).across_px = Some(40);
    layout.lane_mut(TrackId(40)).pinned = true;
    layout.lane_mut(TrackId(11)).hidden = true;
    layout.groups.push(GroupDefOwned {
        name: "mine".into(),
        members: vec![TrackId(20), TrackId(30)],
        views: Vec::new(),
    });
    layout.set_collapsed(&GroupKeyOwned::Path { segments: vec!["link[1]".into(), "rx".into()] }, true);
    let lanes = build(&tracks(), &layout, ClockKey(1), has_path);
    assert_eq!(
        lines(&lanes),
        [
            vec!["pin:0:40", "0+mine", "1:20", "0+link[1]", "1-rx", "1+tx", "2:50"],
            vec!["0+mine", "1:30"]
        ]
    );
    assert_eq!(lanes.hidden, [LaneTrack::of(TrackId(11))]);
    let tx = lanes.groups.first().and_then(|g| {
        g.entries
            .iter()
            .find(|e| matches!(e, Entry::Track { track, .. } if *track == LaneTrack::of(TrackId(50))))
    });
    assert!(matches!(tx, Some(Entry::Track { across_px: Some(40), .. })));
    let rx = lanes
        .groups
        .first()
        .and_then(|g| g.entries.iter().find(|e| matches!(e, Entry::Group { collapsed: true, .. })));
    assert!(
        matches!(rx, Some(Entry::Group { members, .. }) if members == &[LaneTrack::of(TrackId(10))]),
        "a folded group lists its members"
    );
}

#[test]
fn depth_limit_flattens_deep_paths() {
    let mut layout = LayoutOwned::new("x");
    layout.depth_max = 1;
    let lanes = build(&tracks(), &layout, ClockKey(1), has_path);
    let main = lines(&lanes).into_iter().next().expect("main lane group");
    assert_eq!(main, ["0:40", "0+link[1]", "1:11", "1:10", "1:50", "0+power", "1:20"]);
    layout.depth_max = 0;
    let lanes = build(&tracks(), &layout, ClockKey(1), has_path);
    assert!(lanes.groups.iter().flat_map(|g| &g.entries).all(|e| matches!(e, Entry::Track { depth: 0, .. })));
}

#[test]
fn reference_clock_picks_the_main_lane_group() {
    let lanes = build(&tracks(), &LayoutOwned::new("x"), ClockKey(3), has_path);
    let clocks: Vec<(ClockKey, bool)> = lanes.groups.iter().map(|g| (g.clock, g.main)).collect();
    assert_eq!(clocks, [(ClockKey(3), true), (ClockKey(1), false), (ClockKey(2), false)]);
}

/// One user group with members on two clocks shows a header on each lane group: with keys of their own.
#[test]
fn a_user_group_across_clocks_has_a_key_per_lane_group() {
    let mut layout = LayoutOwned::new("x");
    layout.groups.push(GroupDefOwned {
        name: "mix".into(),
        members: vec![TrackId(10), TrackId(30), TrackId(20)],
        views: Vec::new(),
    });
    let keys = |lanes: &Lanes| -> Vec<(ClockKey, GroupKeyOwned)> {
        lanes
            .groups
            .iter()
            .flat_map(|g| {
                g.entries.iter().filter_map(|e| match e {
                    Entry::Group { key, .. } if matches!(key, GroupKeyOwned::User { .. }) => Some((g.clock, key.clone())),
                    _ => None,
                })
            })
            .collect()
    };
    let lanes = build(&tracks(), &layout, ClockKey(1), has_path);
    let user = |clock| GroupKeyOwned::User { name: "mix".into(), clock, run: None };
    assert_eq!(keys(&lanes), [(ClockKey(1), user(None)), (ClockKey(3), user(Some(ClockKey(3))))]);

    layout.set_collapsed(&user(Some(ClockKey(3))), true);
    let lanes = build(&tracks(), &layout, ClockKey(1), has_path);
    let folded: Vec<bool> = lanes
        .groups
        .iter()
        .flat_map(|g| &g.entries)
        .filter_map(|e| match e {
            Entry::Group { key: GroupKeyOwned::User { .. }, collapsed, .. } => Some(*collapsed),
            _ => None,
        })
        .collect();
    assert_eq!(folded, [false, true], "folding one header leaves the other open");
}

/// View lanes (TL-202): pinned first in their lane group's pinned lanes, the layout's pin over the registration's,
/// another after its lane or at the start of its lane group, a hidden one listed apart, one listed twice once.
#[test]
fn view_lanes_take_their_places_among_the_lanes() {
    let mut layout = LayoutOwned::new("x");
    layout.lane_mut(TrackId(40)).pinned = true;
    layout.view_mut("hidden").hidden = true;
    layout.view_mut("unpinned").pinned = Some(false);
    let view = |id: &str, clock: u64, pinned: bool, after: Option<u64>| ViewInfo {
        id: id.to_owned(),
        clock: ClockKey(clock),
        pinned,
        after: after.map(TrackId),
        ..ViewInfo::new("", ClockKey(clock))
    };
    let views = [
        view("notes", 1, true, None),
        view("frames", 1, false, Some(10)),
        view("adc", 3, false, Some(99)),
        view("hidden", 1, false, None),
        view("unpinned", 1, true, None),
        view("notes", 1, false, None),
        view("free", 7, false, None),
    ];
    let mut lanes = build(&tracks(), &layout, ClockKey(1), has_path);
    let before = lines(&lanes);
    assert_eq!(before.len(), 2, "{before:?}");
    lanes.place_views(&views, &layout, ClockKey(1));
    let after = lines(&lanes);
    let main = after.first().expect("the main lane group");
    assert_eq!(
        main.first().map(String::as_str),
        Some("pin:0vnotes"),
        "a pinned view leads the pinned lanes: {main:?}"
    );
    assert_eq!(main.get(1).map(String::as_str), Some("pin:0:40"));
    assert_eq!(
        main.get(2).map(String::as_str),
        Some("0vfree"),
        "a clock with no lane group: the main one, at its start"
    );
    assert_eq!(main.get(3).map(String::as_str), Some("0vunpinned"), "the layout unpins it");
    let at = |s: &str| main.iter().position(|l| l == s);
    let rx = at("2:10").expect("rx.frames' lane");
    assert_eq!(main.get(rx + 1).map(String::as_str), Some("2vframes"), "after its lane, at its depth: {main:?}");
    assert_eq!(
        after.get(1).and_then(|g| g.first()).map(String::as_str),
        Some("0vadc"),
        "after a lane not listed: the start"
    );
    assert_eq!(lanes.hidden_views, ["hidden"]);
    assert_eq!(main.iter().filter(|l| l.contains("vnotes")).count(), 1, "a view listed twice counts once");
    assert_eq!(main.len() + after.get(1).map_or(0, Vec::len), before.iter().map(Vec::len).sum::<usize>() + 5);
}

/// View lanes with a path (TL-394): in groups made for it or already there, past what these hold; a folded group shows
/// its head alone.
#[test]
fn view_lanes_stand_in_the_groups_of_their_path() {
    let view = |id: &str, clock: u64, path: &[&str]| ViewInfo {
        path: path.iter().map(|s| (*s).to_owned()).collect(),
        own_group: true,
        ..ViewInfo::new(id, ClockKey(clock))
    };
    let views = [
        view("clk", 1, &["bank"]),
        view("a", 1, &["bank", "cpu"]),
        view("b", 1, &["bank", "cpu"]),
        view("rst", 1, &["bank"]),
        view("c", 1, &["bank", "mem"]),
        view("far", 9, &["bank"]),
    ];
    let placed = |layout: &LayoutOwned| {
        let mut lanes = build(&tracks(), layout, ClockKey(1), has_path);
        let before = lines(&lanes);
        lanes.place_views(&views, layout, ClockKey(1));
        let after = lines(&lanes);
        let main = after.first().expect("the main lane group");
        let own = before.first().map_or(0, Vec::len);
        assert_eq!(main.get(..own), before.first().map(Vec::as_slice), "the tracks' lanes stay");
        (main.get(own..).expect("the views' lanes").to_vec(), after.last().cloned().expect("a lane group"))
    };
    let mut layout = LayoutOwned::new("x");
    let far = vec!["0+bank".to_owned(), "1vfar".to_owned()];
    let all = ["0+bank", "1vclk", "1+cpu", "2va", "2vb", "1vrst", "1+mem", "2vc"];
    assert_eq!(placed(&layout), (all.map(str::to_owned).to_vec(), far.clone()), "a clock without a group gets one");
    let key = |path: &[&str]| GroupKeyOwned::Path { segments: path.iter().map(|s| (*s).to_owned()).collect() };
    layout.set_collapsed(&key(&["bank", "cpu"]), true);
    let folded = ["0+bank", "1vclk", "1-cpu", "1vrst", "1+mem", "2vc"];
    assert_eq!(placed(&layout), (folded.map(str::to_owned).to_vec(), far));
    layout.set_collapsed(&key(&["bank"]), true);
    assert_eq!(placed(&layout), (vec!["0-bank".to_owned()], vec!["0-bank".to_owned()]));
}

/// View lanes a person's group names (TL-202): first among its lanes in the group's order, pinned or not, gone while
/// it is folded; a group of views alone gets its head after the groups before it.
#[test]
fn view_lanes_fold_with_the_group_that_names_them() {
    let mut layout = LayoutOwned::new("x");
    layout.groups.push(GroupDefOwned {
        name: "mine".into(),
        members: vec![TrackId(20), TrackId(30)],
        views: vec!["b".into(), "a".into()],
    });
    layout.groups.push(GroupDefOwned {
        name: "seen".into(),
        members: Vec::new(),
        views: vec!["c".into()],
    });
    let views = [
        ViewInfo { pinned: true, ..ViewInfo::new("a", ClockKey(1)) },
        ViewInfo::new("b", ClockKey(1)),
        ViewInfo::new("c", ClockKey(1)),
    ];
    let placed = |layout: &LayoutOwned| {
        let mut lanes = build(&tracks(), layout, ClockKey(1), has_path);
        lanes.place_views(&views, layout, ClockKey(1));
        lines(&lanes).into_iter().next().expect("the main lane group")
    };
    assert_eq!(
        placed(&layout),
        [
            "0+mine",
            "1vb",
            "1va",
            "1:20",
            "0+seen",
            "1vc",
            "0:40",
            "0+link[1]",
            "1+rx",
            "2:11",
            "2:10",
            "1+tx",
            "2:50"
        ]
    );
    layout.set_collapsed(&GroupKeyOwned::User { name: "mine".into(), clock: None, run: None }, true);
    layout.set_collapsed(&GroupKeyOwned::User { name: "seen".into(), clock: None, run: None }, true);
    assert_eq!(placed(&layout), ["0-mine", "0-seen", "0:40", "0+link[1]", "1+rx", "2:11", "2:10", "1+tx", "2:50"]);
    layout.view_mut("b").hidden = true;
    let mut lanes = build(&tracks(), &layout, ClockKey(1), has_path);
    lanes.place_views(&views, &layout, ClockKey(1));
    assert_eq!(lanes.hidden_views, ["b"], "hidden in the layout, listed apart from its group");
}

/// A group whose tracks are gone stays while it names a view.
#[test]
fn a_group_of_views_outlives_its_tracks() {
    let mut layout = LayoutOwned::new("x");
    layout.groups.push(GroupDefOwned {
        name: "v".into(),
        members: vec![TrackId(1)],
        views: vec!["a".into()],
    });
    layout.groups.push(GroupDefOwned { name: "t".into(), members: vec![TrackId(1)], views: Vec::new() });
    layout.drop_gone(|t| t == TrackId(1));
    assert_eq!(layout.groups.iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["v"]);
}
