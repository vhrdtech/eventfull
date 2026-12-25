//! Overlay lanes (TRK-18): layers of other tracks in one lane, from hints and the layout, and the checks.

use eventfull_core::{PlaceHint, RunId, ShownHint, TrackId};
use eventfull_store::{LaneTrack, ValueType};
use eventfull_time::ClockKey;
use eventfull_view::lanes::{Entry, LAYERS_MAX, LayerRefused, TrackInfo, add_layer, build, remove_layer};
use eventfull_view::{GroupDefOwned, GroupKeyOwned, LayerRef, LayoutOwned, OverlayDefOwned};
use ww_tape::{Element, ElementDesc};

use crate::placement::{derived, fold_of, hinted, lanes, lines, main_lines, no_path, t};

fn over(info: TrackInfo, host: u64) -> TrackInfo {
    hinted(info, PlaceHint::Over(TrackId(host)), ShownHint::Shown)
}

fn series(id: u64, path: &str, element: Element) -> TrackInfo {
    TrackInfo {
        values: Some(ValueType { element: ElementDesc::of(element), unit: None }),
        ..t(id, path)
    }
}

fn made(host: u64, layers: &[u64]) -> OverlayDefOwned {
    OverlayDefOwned {
        host: TrackId(host),
        layers: layers.iter().map(|l| LayerRef::current(TrackId(*l))).collect(),
        host_project: None,
    }
}

fn add(layout: &mut LayoutOwned, tracks: &[TrackInfo], host: u64, layer: LayerRef) -> Result<(), LayerRefused> {
    add_layer(layout, tracks, ClockKey(1), no_path, TrackId(host), layer)
}

fn current(track: u64) -> LayerRef {
    LayerRef::current(TrackId(track))
}

#[test]
fn a_hinted_layer_draws_over_its_host_with_no_lane_of_its_own() {
    let tracks = [t(1, "sig"), over(t(2, "limits"), 1), t(3, "other")];
    assert_eq!(main_lines(&tracks, &LayoutOwned::new("x")), ["0:3", "0:1{2}"]);
}

#[test]
fn a_hinted_layer_whose_host_is_hidden_or_absent_keeps_its_lane() {
    let mut layout = LayoutOwned::new("x");
    layout.lane_mut(TrackId(1)).hidden = true;
    assert_eq!(main_lines(&[t(1, "sig"), over(t(2, "limits"), 1)], &layout), ["0:2"]);
    assert_eq!(main_lines(&[over(t(2, "limits"), 1)], &LayoutOwned::new("x")), ["0:2"]);
}

#[test]
fn a_hinted_layer_on_another_lane_group_keeps_its_lane() {
    let other = TrackInfo { clock: ClockKey(2), ..over(t(2, "limits"), 1) };
    assert_eq!(lines(&lanes(&[t(1, "sig"), other], &LayoutOwned::new("x"))), [["0:1"], ["0:2"]]);
}

#[test]
fn the_layouts_overlay_replaces_the_hinted_one_whole() {
    let tracks = [t(1, "sig"), over(t(2, "limits"), 1), t(3, "ref")];
    let mut layout = LayoutOwned::new("x");
    layout.overlays.push(made(1, &[3]));
    assert_eq!(main_lines(&tracks, &layout), ["0:1[+]{3}", "1:2s1"], "the refused hint hangs under its host");
    layout.overlays = vec![made(1, &[])];
    assert_eq!(
        main_lines(&tracks, &layout),
        ["0:3", "0:1[+]", "1:2s1"],
        "an empty overlay takes the hinted layers out"
    );
}

#[test]
fn a_pinned_or_detached_track_is_no_hinted_layer() {
    let tracks = [t(1, "sig"), over(t(2, "limits"), 1)];
    let mut layout = LayoutOwned::new("x");
    layout.lane_mut(TrackId(2)).detach = true;
    assert_eq!(main_lines(&tracks, &layout), ["0:2", "0:1"]);
    layout.lane_mut(TrackId(2)).detach = false;
    layout.lane_mut(TrackId(2)).pinned = true;
    assert_eq!(main_lines(&tracks, &layout), ["pin:0:2", "0:1"]);
}

#[test]
fn a_run_of_the_host_itself_is_a_layer() {
    let run = Some(RunId { record: [3; 16], nonce: 0 });
    let mut layout = LayoutOwned::new("x");
    layout.overlays.push(OverlayDefOwned {
        host: TrackId(1),
        layers: vec![current(1), LayerRef { track: TrackId(1), run, project: None }],
        host_project: None,
    });
    let l = lanes(&[t(1, "sig")], &layout);
    let Some(Entry::Track { over, .. }) = l.groups.first().and_then(|g| g.entries.first()) else {
        panic!("one lane")
    };
    assert_eq!(
        over,
        &[LayerRef { track: TrackId(1), run, project: None }],
        "the host at its own pointer is no layer"
    );
}

#[test]
fn a_layer_pinned_to_a_run_reads_its_own_info() {
    let run = Some(RunId { record: [4; 16], nonce: 0 });
    let tracks = [
        series(1, "v", Element::I32),
        series(2, "i", Element::F32),
        series(3, "t", Element::I16),
    ];
    let mut layout = LayoutOwned::new("x");
    add(&mut layout, &tracks, 1, LayerRef { track: TrackId(2), run, project: None }).expect("a pinned layer reads its own info");
    assert_eq!(
        add(&mut layout, &tracks, 1, current(3)),
        Err(LayerRefused::ThirdScale(TrackId(3))),
        "the pinned layer's value type still counts toward the scale"
    );
}

#[test]
fn a_track_is_a_layer_of_one_lane_and_a_layer_hosts_nothing() {
    let tracks = [t(1, "a"), t(2, "b"), t(3, "c"), t(4, "d")];
    let mut layout = LayoutOwned::new("x");
    layout.overlays = vec![made(1, &[3]), made(2, &[3, 4]), made(4, &[2])];
    assert_eq!(main_lines(&tracks, &layout), ["0:1{3}", "0:2{4}"]);
}

#[test]
fn a_third_value_type_keeps_its_lane() {
    let tracks = [
        series(1, "v", Element::I32),
        over(series(2, "v_avg", Element::I32), 1),
        over(series(3, "i", Element::F32), 1),
        over(series(4, "t", Element::I16), 1),
        over(t(5, "limits"), 1),
    ];
    // hinted layers in lane order (by path): i, limits, t, v_avg; t would be a third value type
    assert_eq!(main_lines(&tracks, &LayoutOwned::new("x")), ["0:1[+]{3,5,2}", "1:4s1"]);
}

#[test]
fn layers_count_in_folds_and_folded_groups() {
    let tracks = [
        t(1, "g.sig"),
        over(t(2, "z"), 1),
        t(3, "g.dec"),
        derived(4, "g.sig.x", 1),
        over(t(5, "y"), 4),
    ];
    let mut layout = LayoutOwned::new("x");
    layout.set_collapsed(&GroupKeyOwned::Under { track: TrackId(1) }, true);
    let l = lanes(&tracks, &layout);
    assert_eq!(fold_of(&l, 1).map(|f| f.hidden), Some(vec![LaneTrack::of(TrackId(4)), LaneTrack::of(TrackId(5))]));
    layout.groups.push(GroupDefOwned {
        name: "mine".into(),
        members: vec![TrackId(1)],
        views: Vec::new(),
    });
    layout.set_collapsed(&GroupKeyOwned::User { name: "mine".into(), clock: None, run: None }, true);
    let l = lanes(&tracks, &layout);
    let members = l.groups.iter().flat_map(|g| &g.entries).find_map(|e| match e {
        Entry::Group { members, collapsed: true, .. } => Some(members.clone()),
        _ => None,
    });
    assert_eq!(
        members,
        Some(vec![
            LaneTrack::of(TrackId(1)),
            LaneTrack::of(TrackId(2)),
            LaneTrack::of(TrackId(4)),
            LaneTrack::of(TrackId(5))
        ])
    );
}

#[test]
fn what_hangs_under_a_layer_is_placed_by_its_path() {
    let tracks = [t(1, "sig"), over(t(2, "limits"), 1), derived(3, "viol", 2)];
    assert_eq!(main_lines(&tracks, &LayoutOwned::new("x")), ["0:1{2}", "0:3"]);
}

#[test]
fn adding_a_layer_writes_the_overlay_and_checks_it() {
    let other = TrackInfo { clock: ClockKey(2), ..t(9, "adc") };
    let tracks = [
        series(1, "v", Element::I32),
        series(2, "i", Element::F32),
        series(3, "t", Element::I16),
        t(4, "e"),
        other,
    ];
    let mut layout = LayoutOwned::new("x");
    add(&mut layout, &tracks, 1, current(4)).expect("events over a series");
    add(&mut layout, &tracks, 1, current(2)).expect("a second value type");
    assert_eq!(layout.overlays, [made(1, &[4, 2])]);
    assert_eq!(add(&mut layout, &tracks, 1, current(3)), Err(LayerRefused::ThirdScale(TrackId(3))));
    assert_eq!(add(&mut layout, &tracks, 1, current(9)), Err(LayerRefused::OtherAxis(TrackId(9))));
    assert_eq!(add(&mut layout, &tracks, 1, current(7)), Err(LayerRefused::NotShown(TrackId(7))));
    assert_eq!(add(&mut layout, &tracks, 1, current(1)), Err(LayerRefused::Itself));
    assert_eq!(add(&mut layout, &tracks, 1, current(2)), Err(LayerRefused::Twice));
    assert_eq!(add(&mut layout, &tracks, 3, current(2)), Err(LayerRefused::Taken(TrackId(2))));
    assert_eq!(add(&mut layout, &tracks, 3, current(1)), Err(LayerRefused::Taken(TrackId(1))), "a host is no layer");
    assert_eq!(add(&mut layout, &tracks, 2, current(3)), Err(LayerRefused::Host(TrackId(2))), "a layer is no host");
    layout.lane_mut(TrackId(3)).hidden = true;
    assert_eq!(add(&mut layout, &tracks, 3, current(4)), Err(LayerRefused::Host(TrackId(3))));
    assert_eq!(layout.overlays, [made(1, &[4, 2])], "a refused layer changes nothing");
}

#[test]
fn a_lane_draws_at_most_layers_max() {
    let tracks: Vec<TrackInfo> = (1..=LAYERS_MAX as u64 + 2).map(|i| t(i, &format!("t{i:02}"))).collect();
    let mut layout = LayoutOwned::new("x");
    for i in 2..=LAYERS_MAX as u64 + 1 {
        add(&mut layout, &tracks, 1, current(i)).expect("room");
    }
    assert_eq!(add(&mut layout, &tracks, 1, current(LAYERS_MAX as u64 + 2)), Err(LayerRefused::Full));
}

#[test]
fn taking_a_hinted_layer_out_and_back_leaves_the_layout_as_it_was() {
    let tracks = [t(1, "sig"), over(t(2, "limits"), 1)];
    let mut layout = LayoutOwned::new("x");
    assert!(remove_layer(&mut layout, &tracks, TrackId(1), current(2)));
    assert_eq!(layout.overlays, [made(1, &[])]);
    assert_eq!(main_lines(&tracks, &layout), ["0:1[+]", "1:2s1"], "its lane comes back");
    assert!(!remove_layer(&mut layout, &tracks, TrackId(1), current(2)), "nothing left to take out");
    add(&mut layout, &tracks, 1, current(2)).expect("back in");
    assert!(layout.overlays.is_empty(), "what the hints say is not written");
}

#[test]
fn overlays_do_not_depend_on_the_order_tracks_come_in() {
    let mut tracks = vec![
        series(1, "v", Element::I32),
        over(series(2, "a", Element::F32), 1),
        over(series(3, "b", Element::I16), 1),
        over(t(4, "c"), 2),
        t(5, "d"),
    ];
    let mut layout = LayoutOwned::new("x");
    layout.overlays.push(made(5, &[4]));
    let first = lanes(&tracks, &layout);
    for _ in 0..tracks.len() {
        tracks.rotate_left(1);
        assert_eq!(lanes(&tracks, &layout), first);
    }
    assert_eq!(build(&tracks, &layout, ClockKey(1), no_path), first);
}
