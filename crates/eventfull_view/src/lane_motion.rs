//! Lanes that grow in when they appear and shrink out when they go (TL-269), so a change of the lanes reads as one.
//!
//! [LaneMotion] compares each list of lanes [build](crate::lanes::build) makes with the one before. A track's lane new in it
//! grows from nothing to its size; one gone from it stays where it stood and shrinks to nothing. A lane's share of its
//! size, 0 to 1, eases in and out over [LaneMotion]'s length; a length of 0 moves nothing.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use eventfull_store::LaneTrack;

use crate::lanes::{Entry, Lanes};

/// Lanes growing in and shrinking out.
#[derive(Debug, Clone, Default)]
pub struct LaneMotion {
    /// How long a lane takes to grow in or shrink out.
    length: Duration,
    /// The track lanes of the last list seen; none before the first, whose lanes appear at once.
    seen: Option<BTreeSet<LaneTrack>>,
    /// Lanes growing in: how far each got.
    entering: BTreeMap<LaneTrack, Duration>,
    /// Lanes shrinking out, in the order they went.
    leaving: Vec<Leaving>,
}

/// A lane that went: where it stood and how far it shrank.
#[derive(Debug, Clone)]
struct Leaving {
    track: LaneTrack,
    /// Its entry as it stood, with nothing hanging under it.
    entry: Entry,
    /// Its lane group's index.
    group: usize,
    /// Whether it stood among the pinned lanes.
    pinned: bool,
    /// The track lane before it in its list; none when it stood first.
    after: Option<LaneTrack>,
    /// Its index in its list, where it goes back when the lane before it is gone too.
    index: usize,
    gone: Duration,
}

impl LaneMotion {
    /// Lanes that take `length` to grow in or shrink out; 0 moves nothing.
    pub fn new(length: Duration) -> Self {
        Self { length, ..Self::default() }
    }

    /// Takes `length` from now on; 0 ends every move.
    pub fn set_length(&mut self, length: Duration) {
        self.length = length;
        if length.is_zero() {
            self.entering.clear();
            self.leaving.clear();
        }
    }

    /// Takes the lanes `new` built in place of `old`: a track's lane new in them grows in, one gone shrinks out from
    /// where it stood in `old`. The first lanes taken appear at once.
    pub fn rebuilt(&mut self, old: &Lanes, new: &Lanes) {
        let now = tracks(new);
        let Some(seen) = self.seen.replace(now.clone()) else { return };
        if self.length.is_zero() {
            return;
        }
        for track in now.difference(&seen) {
            // a lane coming back while it shrinks grows from the share it had left
            let gone = self.leaving.iter().position(|l| l.track == *track).map(|at| self.leaving.remove(at).gone);
            let from = gone.map_or(Duration::ZERO, |g| self.length.saturating_sub(g));
            self.entering.insert(*track, from);
        }
        self.leaving.retain(|l| !now.contains(&l.track));
        for (group, g) in old.groups.iter().enumerate() {
            for (pinned, list) in [(true, &g.pinned), (false, &g.entries)] {
                self.left(group, pinned, list, &now);
            }
        }
    }

    /// Records the lanes of `list` gone from `now`.
    fn left(&mut self, group: usize, pinned: bool, list: &[Entry], now: &BTreeSet<LaneTrack>) {
        let mut after = None;
        for (index, e) in list.iter().enumerate() {
            let Entry::Track { track, .. } = e else { continue };
            if !now.contains(track) && self.leaving.iter().all(|l| l.track != *track) {
                // a lane going while it grows shrinks from the share it had reached
                let grown = self.entering.remove(track).unwrap_or(self.length);
                let gone = self.length.saturating_sub(grown);
                let entry = match e.clone() {
                    Entry::Track { track, depth, across_px, under, over, .. } => {
                        Entry::Track { track, depth, across_px, under, fold: None, over }
                    }
                    other => other,
                };
                self.leaving.push(Leaving { track: *track, entry, group, pinned, after, index, gone });
            }
            after = Some(*track);
        }
    }

    /// Moves every lane `dt` further; returns whether any still moves.
    pub fn step(&mut self, dt: Duration) -> bool {
        let length = self.length;
        self.entering.retain(|_, grown| {
            *grown = grown.saturating_add(dt);
            *grown < length
        });
        self.leaving.retain_mut(|l| {
            l.gone = l.gone.saturating_add(dt);
            l.gone < length
        });
        self.moving()
    }

    /// Whether any lane grows in or shrinks out.
    pub fn moving(&self) -> bool {
        !self.entering.is_empty() || !self.leaving.is_empty()
    }

    /// The share of its size the lane of `track` takes: 0 to 1, 1 for a lane that does not move.
    pub fn share(&self, track: LaneTrack) -> f32 {
        let part = |d: Duration| (d.as_secs_f64() / self.length.as_secs_f64()).clamp(0.0, 1.0);
        let share = match (self.entering.get(&track), self.leaving.iter().find(|l| l.track == track)) {
            (Some(grown), _) => part(*grown),
            (None, Some(l)) => 1.0 - part(l.gone),
            (None, None) => return 1.0,
        };
        #[expect(clippy::cast_possible_truncation, reason = "a share between 0 and 1")]
        let share = crate::glide::smoothstep(share) as f32;
        share
    }

    /// `lanes` with the lanes shrinking out put back where they stood: after the lane that stood before them, or at
    /// their old index when that lane is gone too. `lanes` itself while none shrinks.
    pub fn with_leaving<'a>(&self, lanes: &'a Lanes) -> Cow<'a, Lanes> {
        if self.leaving.is_empty() {
            return Cow::Borrowed(lanes);
        }
        let mut out = lanes.clone();
        for l in &self.leaving {
            // a lane group gone since: its last one's
            let group = l.group.min(out.groups.len().saturating_sub(1));
            let Some(g) = out.groups.get_mut(group) else { continue };
            let list = if l.pinned { &mut g.pinned } else { &mut g.entries };
            let at = match l.after {
                None => 0,
                Some(before) => list
                    .iter()
                    .position(|e| matches!(e, Entry::Track { track, .. } if *track == before))
                    .map_or(l.index.min(list.len()), |p| p + 1),
            };
            list.insert(at, l.entry.clone());
        }
        Cow::Owned(out)
    }
}

/// The tracks of every track lane in `lanes`.
fn tracks(lanes: &Lanes) -> BTreeSet<LaneTrack> {
    let entries = lanes.groups.iter().flat_map(|g| g.pinned.iter().chain(&g.entries));
    entries
        .filter_map(|e| match e {
            Entry::Track { track, .. } => Some(*track),
            Entry::Group { .. } | Entry::View { .. } => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lanes::LaneGroup;
    use eventfull_core::TrackId;
    use eventfull_time::ClockKey;

    const LENGTH: Duration = Duration::from_millis(250);

    fn lane(id: u64) -> LaneTrack {
        LaneTrack::of(TrackId(id))
    }

    fn lanes(ids: &[u64]) -> Lanes {
        let entry = |id: &u64| Entry::Track {
            track: lane(*id),
            depth: 0,
            across_px: None,
            under: None,
            fold: None,
            over: Vec::new(),
        };
        let group = LaneGroup {
            clock: ClockKey(1),
            main: true,
            pinned: Vec::new(),
            entries: ids.iter().map(entry).collect(),
        };
        Lanes { groups: vec![group], ..Lanes::default() }
    }

    /// The track lanes of `lanes`, top to bottom.
    fn order(lanes: &Lanes) -> Vec<LaneTrack> {
        let entries = lanes.groups.iter().flat_map(|g| g.pinned.iter().chain(&g.entries));
        entries
            .filter_map(|e| if let Entry::Track { track, .. } = e { Some(*track) } else { None })
            .collect()
    }

    #[test]
    fn the_first_lanes_appear_at_once() {
        let mut motion = LaneMotion::new(LENGTH);
        motion.rebuilt(&Lanes::default(), &lanes(&[1, 2]));
        assert!(!motion.moving(), "nothing grows in at the start");
        assert_eq!(motion.share(lane(1)), 1.0);
    }

    #[test]
    fn a_new_lane_grows_in_over_the_length() {
        let mut motion = LaneMotion::new(LENGTH);
        let (old, new) = (lanes(&[1, 3]), lanes(&[1, 2, 3]));
        motion.rebuilt(&Lanes::default(), &old);
        motion.rebuilt(&old, &new);
        assert_eq!((motion.share(lane(2)), motion.share(lane(1))), (0.0, 1.0), "only the new lane moves");
        assert!(motion.step(LENGTH / 2), "half way it still grows");
        assert!((motion.share(lane(2)) - 0.5).abs() < 1e-6, "eased, half way is half: {}", motion.share(lane(2)));
        assert!(!motion.step(LENGTH / 2), "grown at the end of the length");
        assert_eq!(motion.share(lane(2)), 1.0);
    }

    #[test]
    fn a_gone_lane_shrinks_out_where_it_stood() {
        let mut motion = LaneMotion::new(LENGTH);
        let (old, new) = (lanes(&[1, 2, 3]), lanes(&[1, 3]));
        motion.rebuilt(&Lanes::default(), &old);
        motion.rebuilt(&old, &new);
        assert_eq!(order(&motion.with_leaving(&new)), [lane(1), lane(2), lane(3)], "back after the lane before it");
        motion.step(LENGTH / 4);
        let share = motion.share(lane(2));
        assert!(share > 0.5 && share < 1.0, "a quarter in it has shrunk a little: {share}");
        assert!(!motion.step(LENGTH), "gone at the end of the length");
        assert_eq!(order(&motion.with_leaving(&new)), [lane(1), lane(3)]);
    }

    #[test]
    fn a_lane_back_while_it_shrinks_grows_from_the_share_it_kept() {
        let mut motion = LaneMotion::new(LENGTH);
        let (all, fewer) = (lanes(&[1, 2]), lanes(&[1]));
        motion.rebuilt(&Lanes::default(), &all);
        motion.rebuilt(&all, &fewer);
        motion.step(LENGTH / 4);
        let kept = motion.share(lane(2));
        motion.rebuilt(&fewer, &all);
        assert_eq!(motion.share(lane(2)), kept, "no jump");
        assert_eq!(order(&motion.with_leaving(&all)), [lane(1), lane(2)], "shown once");
    }

    #[test]
    fn a_length_of_0_moves_nothing() {
        let mut motion = LaneMotion::new(Duration::ZERO);
        let (old, new) = (lanes(&[1, 2]), lanes(&[1, 3]));
        motion.rebuilt(&Lanes::default(), &old);
        motion.rebuilt(&old, &new);
        assert!(!motion.moving(), "lanes come and go at once");
        assert_eq!(order(&motion.with_leaving(&new)), [lane(1), lane(3)]);
    }
}
