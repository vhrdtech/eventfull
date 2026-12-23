//! Lanes a host expects before their tracks are in the store (TL-171).
//!
//! A track enters the catalogue once a run that writes it opens, so the lane of a producer that waits or never runs
//! would not show at all. A host that knows which tracks will come lists them; each shows as an empty lane with a
//! muted name until its track is in the catalogue, from when the catalogue's facts draw it.

use eventfull_store::LaneTrack;
use eventfull_store::{TrackShape, Tracks};
use eventfull_view::absence::Absence;
use eventfull_view::lanes::TrackInfo;

/// What an expected lane says while its track is not in the store: in its body and as its kind in its tooltip.
pub(super) const NO_DATA: &str = Absence::NotYet.word();

/// A lane a host expects before its track is in the store (TL-171).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpectedLane {
    /// What its lane is placed by: the track's identity, path, clock, relations and hints.
    pub info: TrackInfo,
    /// How its items will be stored: a series lane takes a series lane's size before its first sample.
    pub shape: TrackShape,
}

impl ExpectedLane {
    /// The lane of `info`, whose items will be stored as `shape`.
    pub fn new(info: TrackInfo, shape: TrackShape) -> Self {
        Self { info, shape }
    }

    /// The name on its head: the last segment of its path.
    pub fn name(&self) -> &str {
        self.info.path.last().map_or("", String::as_str)
    }
}

/// The expected lanes, and how often they changed: the lanes are built again when they do.
#[derive(Debug, Default)]
pub(super) struct Expected {
    lanes: Vec<ExpectedLane>,
    revision: u64,
}

impl Expected {
    /// Takes `lanes` in place of the list; the revision moves only when the list changed.
    pub(super) fn set(&mut self, lanes: Vec<ExpectedLane>) {
        if self.lanes != lanes {
            self.lanes = lanes;
            self.revision += 1;
        }
    }

    pub(super) fn lanes(&self) -> &[ExpectedLane] {
        &self.lanes
    }

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    /// The expected lane of `track`, if one is listed.
    pub(super) fn get(&self, track: LaneTrack) -> Option<&ExpectedLane> {
        self.lanes.iter().find(|e| e.info.lane() == track)
    }

    /// The expected lane of `track` while `tracks` does not hold it: its lane has no data yet.
    pub(super) fn waiting(&self, tracks: &Tracks, track: LaneTrack) -> Option<&ExpectedLane> {
        self.get(track).filter(|_| tracks.get(track).is_none())
    }

    /// The listed lanes whose tracks `tracks` does not hold.
    pub(super) fn missing<'a>(&'a self, tracks: &'a Tracks) -> impl Iterator<Item = &'a ExpectedLane> {
        self.lanes.iter().filter(|e| tracks.get(e.info.lane()).is_none())
    }

    /// How `track`'s items are stored: the catalogue's facts, else its expected lane's shape.
    pub(super) fn shape(&self, tracks: &Tracks, track: LaneTrack) -> Option<TrackShape> {
        tracks.get(track).map(|f| f.kind).or_else(|| self.get(track).map(|e| e.shape))
    }
}

#[cfg(test)]
mod tests {
    use eventfull_core::TrackId;
    use eventfull_store::{LaneTrack, TrackShape};
    use eventfull_time::ClockKey;
    use eventfull_view::lanes::TrackInfo;

    use super::{Expected, ExpectedLane};

    fn lane(id: u64) -> ExpectedLane {
        let info = TrackInfo::new(TrackId(id), vec!["pass".to_owned(), format!("t{id}")], ClockKey(1));
        ExpectedLane::new(info, TrackShape::Events { spans: false, flags: false })
    }

    #[test]
    fn the_revision_moves_only_when_the_list_changes() {
        let mut e = Expected::default();
        e.set(vec![lane(1), lane(2)]);
        let first = e.revision();
        e.set(vec![lane(1), lane(2)]);
        assert_eq!(e.revision(), first, "the same list builds no lanes again");
        e.set(vec![lane(1)]);
        assert!(e.revision() > first, "another list does");
        assert_eq!(e.get(LaneTrack::of(TrackId(1))).map(ExpectedLane::name), Some("t1"));
        assert!(e.get(LaneTrack::of(TrackId(2))).is_none());
    }
}
