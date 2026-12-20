//! A lane's own group glyph and count scale (TL-30): the layout's lane definition says how its merged groups draw.

use eventfull_core::TrackId;
use eventfull_samples::store::SampleStore;
use eventfull_timeline::surface::Body;
use eventfull_view::events::{CountScale, Glyph, GroupGlyph, GroupShape, level};

use crate::widget::{State, harness_of, settle, state_of, until};

/// The groups of `track`'s lane wide enough for the lane's glyph: each one's shape, count and level.
fn groups(s: &State, track: TrackId) -> Vec<(GroupShape, u64, f64)> {
    let Some(Body::Events(lane)) = s.timeline.as_ref().and_then(|t| t.body(track)) else {
        return Vec::new();
    };
    let wide = |m: &eventfull_view::events::Mark| match &m.glyph {
        Glyph::Group(g) if g.shape != GroupShape::Solid => Some((g.shape, m.count, g.level)),
        _ => None,
    };
    lane.marks.iter().filter_map(wide).collect()
}

/// The first event track of the sample whose lane draws wide groups.
fn grouped(s: &State) -> Option<TrackId> {
    s.sample.tracks.iter().chain(&s.sample.more).copied().find(|t| !groups(s, *t).is_empty())
}

/// A lane whose definition asks for blocks on the 10 000 scale draws each wide group as a block, its level the log of
/// its count on that scale.
#[test]
fn a_lane_draws_its_groups_with_its_own_glyph_and_scale() {
    let mut h = harness_of(state_of(SampleStore::with_bursts(5).expect("sample store")));
    until(&mut h, "a lane of wide groups", |s| grouped(s).is_some());
    let track = grouped(h.state()).expect("a lane of wide groups");
    let lane = h.state_mut().layout.lane_mut(track);
    lane.glyph = GroupGlyph::Block;
    lane.scale = CountScale::To10k;
    settle(&mut h, 12);
    let drawn = groups(h.state(), track);
    assert!(!drawn.is_empty(), "the lane still groups");
    for (shape, count, at) in drawn {
        assert_eq!(shape, GroupShape::Block, "the lane's glyph: {count} items");
        let want = level(count, CountScale::To10k);
        assert!((at - want).abs() < 1e-9, "{count} items on the lane's scale: {at} against {want}");
    }
}
