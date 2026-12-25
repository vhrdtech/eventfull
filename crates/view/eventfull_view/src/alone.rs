//! One lane by itself, for a picture of it (TL-61).

use eventfull_core::PlaceHint;
use eventfull_store::LaneTrack;

use crate::lanes::TrackInfo;
use crate::layout::LayoutOwned;

/// The tracks and layout that build `lane` alone.
///
/// [lanes::build](crate::lanes::build) takes them: the lane's track and those drawn over it, of `tracks`, and `layout`
/// without what puts the lane elsewhere or leaves it out. The lane stands without a group, also where it is hidden, and
/// where another lane draws it as a layer.
pub fn alone(lane: LaneTrack, tracks: &[TrackInfo], layout: &LayoutOwned) -> (Vec<TrackInfo>, LayoutOwned) {
    let mut own = layout.clone();
    own.groups.clear();
    own.collapsed.clear();
    own.order.clear();
    own.depth_max = 0;
    if tracks.iter().any(|t| t.lane() == lane && own.hides(lane, &t.hints)) || own.lane(lane).is_some() {
        let def = own.lane_mut(lane);
        (def.hidden, def.pinned) = (false, false);
    }
    own.overlays.retain(|o| o.host_lane() == lane);
    let layers = own.overlay_of(lane).map(|o| o.layers.clone());
    let is_layer = |t: &TrackInfo| match &layers {
        Some(layers) => layers.iter().any(|l| LaneTrack { run: None, ..l.lane() } == t.lane()),
        None => t.hints.place == PlaceHint::Over(lane.track) && t.project == lane.project,
    };
    let kept = tracks.iter().filter(|t| t.lane() == lane || is_layer(t));
    (kept.cloned().collect(), own)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lanes::{Entry, build};
    use crate::layout::GroupDefOwned;
    use eventfull_core::TrackId;
    use eventfull_time::ClockKey;

    /// The lanes and the layers over each, of `tracks` by `layout`.
    fn built(tracks: &[TrackInfo], layout: &LayoutOwned) -> Vec<(u64, Vec<u64>)> {
        let lanes = build(tracks, layout, ClockKey(1), |_, _| false);
        let entries = lanes.groups.iter().flat_map(|g| g.pinned.iter().chain(&g.entries));
        entries
            .map(|e| match e {
                Entry::Track { track, over, .. } => (track.track.0, over.iter().map(|l| l.track.0).collect()),
                Entry::Group { .. } | Entry::View { .. } => (0, Vec::new()),
            })
            .collect()
    }

    #[test]
    fn a_hidden_lane_in_a_group_stands_alone_with_its_layers() {
        let info = |id: u64, name: &str| TrackInfo::new(TrackId(id), vec!["pw0".to_owned(), name.to_owned()], ClockKey(1));
        let mut limits = info(3, "limits");
        limits.hints.place = PlaceHint::Over(TrackId(2));
        let tracks = [info(1, "current"), info(2, "voltage"), limits];
        let mut layout = LayoutOwned::new("bench");
        layout.groups.push(GroupDefOwned {
            name: "power".to_owned(),
            members: vec![TrackId(1), TrackId(2)],
            views: Vec::new(),
        });
        layout.lane_mut(TrackId(2)).hidden = true;
        assert!(built(&tracks, &layout).iter().all(|(id, _)| *id != 2), "left out of the timeline");

        let (kept, own) = alone(TrackId(2).into(), &tracks, &layout);
        assert_eq!(built(&kept, &own), [(2, vec![3])], "the lane with its layer, and no group's head");
        let (kept, own) = alone(TrackId(3).into(), &tracks, &layout);
        assert_eq!(built(&kept, &own), [(3, Vec::new())], "a layer has a lane of its own when it is alone");
    }
}
