//! Lanes that slide in when they appear and slide out when they go (TL-269), so a change of the lanes reads as one.
//!
//! [LaneMotion] compares each list of lanes [build](crate::lanes::build) makes with the one before. A row new in it, a
//! track's lane, a view lane or a group's, slides out from under the row before it; one gone from it stays after the row
//! it stood after and slides back under that. The share of its size a row shows, 0 to 1, eases in and out over
//! [LaneMotion]'s length; a length of 0 moves nothing. [arrange](crate::arrange::arrange) places the rows at their full
//! size, cut to what shows.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use eventfull_store::LaneTrack;

use crate::GroupKeyOwned;
use crate::lanes::{Entry, Lanes};

/// Lanes sliding in and out.
#[derive(Debug, Clone, Default)]
pub struct LaneMotion {
    /// How long a row takes to slide in or out.
    length: Duration,
    /// The rows of the last list seen; none before the first, whose rows appear at once.
    seen: Option<BTreeSet<Key>>,
    /// Rows sliding in: how far each got.
    entering: BTreeMap<Key, Duration>,
    /// Rows sliding out, in the order they went.
    leaving: Vec<Leaving>,
}

/// Which row of the lanes: the same one from list to list.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Key {
    Track(LaneTrack),
    Group(GroupKeyOwned),
    View(String),
}

impl Key {
    /// The row of `entry`.
    fn of(entry: &Entry) -> Self {
        match entry {
            Entry::Track { track, .. } => Self::Track(*track),
            Entry::Group { key, .. } => Self::Group(key.clone()),
            Entry::View { view, .. } => Self::View(view.clone()),
        }
    }
}

/// A row that went: where it stood and how far it slid.
#[derive(Debug, Clone)]
struct Leaving {
    key: Key,
    /// Its entry as it stood, with nothing hanging under it.
    entry: Entry,
    /// Its lane group's index.
    group: usize,
    /// Whether it stood among the pinned lanes.
    pinned: bool,
    /// The row before it in its list; none when it stood first.
    after: Option<Key>,
    /// Its index in its list, where it goes back when the row before it is gone too.
    index: usize,
    gone: Duration,
}

impl LaneMotion {
    /// Rows that take `length` to slide in or out; 0 moves nothing.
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

    /// How long a row takes to slide in or out.
    pub fn length(&self) -> Duration {
        self.length
    }

    /// Takes the lanes `new` built in place of `old`: a row new in them slides in, one gone slides out from where it
    /// stood in `old`. The first lanes taken appear at once.
    pub fn rebuilt(&mut self, old: &Lanes, new: &Lanes) {
        let now = keys(new);
        let Some(seen) = self.seen.replace(now.clone()) else { return };
        if self.length.is_zero() {
            return;
        }
        for key in now.difference(&seen) {
            // a row coming back while it slides out goes on from the share it had left
            let gone = self.leaving.iter().position(|l| l.key == *key).map(|at| self.leaving.remove(at).gone);
            let from = gone.map_or(Duration::ZERO, |g| self.length.saturating_sub(g));
            self.entering.insert(key.clone(), from);
        }
        self.leaving.retain(|l| !now.contains(&l.key));
        for (group, g) in old.groups.iter().enumerate() {
            for (pinned, list) in [(true, &g.pinned), (false, &g.entries)] {
                self.left(group, pinned, list, &now);
            }
        }
    }

    /// Records the rows of `list` gone from `now`.
    fn left(&mut self, group: usize, pinned: bool, list: &[Entry], now: &BTreeSet<Key>) {
        let mut after = None;
        for (index, e) in list.iter().enumerate() {
            let key = Key::of(e);
            if !now.contains(&key) && self.leaving.iter().all(|l| l.key != key) {
                // a row going while it slides in goes back from the share it had reached
                let shown = self.entering.remove(&key).unwrap_or(self.length);
                let gone = self.length.saturating_sub(shown);
                let mut entry = e.clone();
                if let Entry::Track { fold, .. } = &mut entry {
                    *fold = None;
                }
                self.leaving.push(Leaving { key: key.clone(), entry, group, pinned, after, index, gone });
            }
            after = Some(key);
        }
    }

    /// Moves every row `dt` further; returns whether any still moves.
    pub fn step(&mut self, dt: Duration) -> bool {
        let length = self.length;
        self.entering.retain(|_, shown| {
            *shown = shown.saturating_add(dt);
            *shown < length
        });
        self.leaving.retain_mut(|l| {
            l.gone = l.gone.saturating_add(dt);
            l.gone < length
        });
        self.moving()
    }

    /// Whether any row slides in or out.
    pub fn moving(&self) -> bool {
        !self.entering.is_empty() || !self.leaving.is_empty()
    }

    /// The share of its size the row of `entry` shows: 0 to 1, 1 for a row that does not move.
    pub fn share(&self, entry: &Entry) -> f32 {
        if !self.moving() {
            return 1.0;
        }
        let key = Key::of(entry);
        let part = |d: Duration| (d.as_secs_f64() / self.length.as_secs_f64()).clamp(0.0, 1.0);
        let share = match (self.entering.get(&key), self.leaving.iter().find(|l| l.key == key)) {
            (Some(shown), _) => part(*shown),
            (None, Some(l)) => 1.0 - part(l.gone),
            (None, None) => return 1.0,
        };
        #[expect(clippy::cast_possible_truncation, reason = "a share between 0 and 1")]
        let share = crate::glide::smoothstep(share) as f32;
        share
    }

    /// `lanes` with the rows sliding out put back where they stood: after the row that stood before them, or at their
    /// old index when that row is gone too. `lanes` itself while none slides out.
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
            let at = match &l.after {
                None => 0,
                Some(before) => list.iter().position(|e| Key::of(e) == *before).map_or(l.index.min(list.len()), |p| p + 1),
            };
            list.insert(at, l.entry.clone());
        }
        Cow::Owned(out)
    }
}

/// Every row of `lanes`.
fn keys(lanes: &Lanes) -> BTreeSet<Key> {
    lanes.groups.iter().flat_map(|g| g.pinned.iter().chain(&g.entries)).map(Key::of).collect()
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

    /// The share of its size the lane of track `id` shows.
    fn share(motion: &LaneMotion, id: u64) -> f32 {
        lanes(&[id]).groups.iter().flat_map(|g| &g.entries).map(|e| motion.share(e)).sum()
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
        assert_eq!(share(&motion, 1), 1.0);
    }

    #[test]
    fn a_new_lane_grows_in_over_the_length() {
        let mut motion = LaneMotion::new(LENGTH);
        let (old, new) = (lanes(&[1, 3]), lanes(&[1, 2, 3]));
        motion.rebuilt(&Lanes::default(), &old);
        motion.rebuilt(&old, &new);
        assert_eq!((share(&motion, 2), share(&motion, 1)), (0.0, 1.0), "only the new lane moves");
        assert!(motion.step(LENGTH / 2), "half way it still grows");
        assert!((share(&motion, 2) - 0.5).abs() < 1e-6, "eased, half way is half: {}", share(&motion, 2));
        assert!(!motion.step(LENGTH / 2), "grown at the end of the length");
        assert_eq!(share(&motion, 2), 1.0);
    }

    #[test]
    fn a_gone_lane_shrinks_out_where_it_stood() {
        let mut motion = LaneMotion::new(LENGTH);
        let (old, new) = (lanes(&[1, 2, 3]), lanes(&[1, 3]));
        motion.rebuilt(&Lanes::default(), &old);
        motion.rebuilt(&old, &new);
        assert_eq!(order(&motion.with_leaving(&new)), [lane(1), lane(2), lane(3)], "back after the lane before it");
        motion.step(LENGTH / 4);
        let share = share(&motion, 2);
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
        let kept = share(&motion, 2);
        motion.rebuilt(&fewer, &all);
        assert_eq!(share(&motion, 2), kept, "no jump");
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
