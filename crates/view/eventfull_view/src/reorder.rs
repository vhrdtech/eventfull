//! Moving lanes by hand (TL-18): where a dragged block of lanes lands among the others, and that move written into the
//! layout.
//!
//! [Block] is the lanes dragged: the ones picked, with what hangs under them. [Block::spot] tells where it lands, told
//! how far across its start is; [move_lanes] writes that [Spot] into the layout. A lane keeps to its lane group: every
//! lane of a block shares one time axis.
//!
//! A gap between lanes can belong to several groups, as the one after a group's last lane. The block keeps the group
//! it came from where that is one of them, else it joins the innermost; dragged well past the last lane, it leaves
//! every group.

use std::collections::BTreeSet;

use eventfull_core::PlaceHint;
use eventfull_store::LaneTrack;

use crate::lanes::{Entry, GraphInfo, TrackInfo, graph_home, merged, ordered};
use crate::layout::{GroupDefOwned, GroupKeyOwned, LanePlaceOwned, LayoutOwned, PathGroupOwned};

/// What a lane sits in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Home {
    /// The pinned area (TRK-20).
    Pinned,
    /// A group a person made, by its name.
    Group(String),
    /// A path group by its segments, outermost first; empty is outside every group.
    Path(Vec<String>),
    /// Among the lanes hanging under this one (TRK-17), whose relation keeps them there.
    Under(LaneTrack),
}

impl Home {
    /// What the lanes of group `key` sit in, its header in `around`.
    fn of(key: &GroupKeyOwned, around: &Self) -> Self {
        match key {
            GroupKeyOwned::User { name, .. } => Self::Group(name.clone()),
            GroupKeyOwned::Path { segments } => Self::Path(segments.clone()),
            // a fold of what the group around it holds
            GroupKeyOwned::MoreFields { .. } => around.clone(),
            GroupKeyOwned::Under { .. } | GroupKeyOwned::Unknown(_) => Self::Path(Vec::new()),
        }
    }

    /// What this one sits in; none for one that is in nothing.
    fn outer(&self) -> Option<Self> {
        match self {
            Self::Group(_) => Some(Self::Path(Vec::new())),
            Self::Path(segments) => segments.split_last().map(|(_, outer)| Self::Path(outer.to_vec())),
            Self::Pinned | Self::Under(_) => None,
        }
    }
}

/// Which lane a moved one goes next to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Beside {
    /// Just before this lane.
    Before(LaneTrack),
    /// Just after this lane.
    After(LaneTrack),
    /// Where the first of the moved lanes was: nothing else is there to go next to.
    Kept,
}

/// Where a block of lanes lands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spot {
    /// What it sits in there.
    pub home: Home,
    /// The lane it goes next to.
    pub beside: Beside,
}

/// The lanes one drag moves: the ones picked and what hangs under them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    /// The lanes picked, in the order shown, none of them hanging under another.
    roots: Vec<LaneTrack>,
    /// Every lane that moves with them.
    lanes: BTreeSet<LaneTrack>,
    /// What the grabbed lane sat in.
    from: Home,
}

/// One thing of a list the block can land before or after: a group's header, or a lane with what hangs under it.
struct Unit {
    /// Its middle across, the block's own room taken out.
    mid: f32,
    end: f32,
    home: Home,
    /// Its first and last lane that stays.
    ends: Option<(LaneTrack, LaneTrack)>,
    /// What the lanes after an open group's header sit in.
    opens: Option<Home>,
}

impl Unit {
    /// Makes it reach `to`, its middle kept.
    fn reach(&mut self, to: f32) {
        self.mid += (to - self.end) / 2.0;
        self.end = to;
    }
}

impl Block {
    /// The block `picked` makes when `grabbed` is dragged, among the pinned and the other entries of their lane group:
    /// the picked lanes listed there, with what hangs under them. None when `grabbed` is not listed.
    pub fn new(pinned: &[Entry], entries: &[Entry], picked: &BTreeSet<LaneTrack>, grabbed: LaneTrack) -> Option<Self> {
        let mut roots = Vec::new();
        let mut lanes = BTreeSet::new();
        let mut from = None;
        for (list, top) in [(pinned, Home::Pinned), (entries, Home::Path(Vec::new()))] {
            let mut homes = Homes::new(top);
            for e in list {
                let home = homes.next(e);
                let Entry::Track { track, under, .. } = e else { continue };
                if under.is_some_and(|u| lanes.contains(&u.track)) {
                    lanes.insert(*track);
                } else if *track == grabbed || picked.contains(track) {
                    lanes.insert(*track);
                    roots.push(*track);
                }
                if *track == grabbed {
                    from = Some(under.map_or(home, |u| Home::Under(u.track)));
                }
            }
        }
        Some(Self { roots, lanes, from: from? })
    }

    /// The lanes picked, in the order shown.
    pub fn roots(&self) -> &[LaneTrack] {
        &self.roots
    }

    /// Whether `lane` moves with the block.
    pub fn holds(&self, lane: LaneTrack) -> bool {
        self.lanes.contains(&lane)
    }

    /// Whether each of `entries` moves with the block: its lanes, and the headers and view lanes among them.
    pub fn marks(&self, entries: &[Entry]) -> Vec<bool> {
        let mut root: Option<u8> = None;
        entries
            .iter()
            .map(|e| {
                let (depth, lane) = match e {
                    Entry::Track { track, depth, .. } => (*depth, Some(*track)),
                    Entry::Group { depth, .. } | Entry::View { depth, .. } => (*depth, None),
                };
                match lane {
                    Some(t) if self.lanes.contains(&t) => {
                        root = Some(root.map_or(depth, |r| r.min(depth)));
                        true
                    }
                    Some(_) => {
                        root = None;
                        false
                    }
                    None => {
                        let within = root.is_some_and(|r| depth > r);
                        if !within {
                            root = None;
                        }
                        within
                    }
                }
            })
            .collect()
    }

    /// Where the block lands in `entries`, the pinned lanes of its lane group when `pinned`, else the others: `size`
    /// gives an entry's points across, `at` the block's start across from the list's own with the block taken out of
    /// it, `height` its points across.
    pub fn spot(&self, (entries, pinned): (&[Entry], bool), size: impl Fn(&Entry) -> f32, (at, height): (f32, f32)) -> Spot {
        let marks = self.marks(entries);
        let stay: Vec<(&Entry, f32)> = entries.iter().zip(marks).filter(|(_, m)| !m).map(|(e, _)| (e, size(e))).collect();
        if !pinned
            && let Home::Under(host) = self.from
            && let Some(spot) = Self::among(&stay, host, (at, height))
        {
            return spot;
        }
        let top = if pinned { Home::Pinned } else { Home::Path(Vec::new()) };
        let units = self.units(&stay, top.clone());
        let k = units.iter().take_while(|u| self.enters(u, height) < at).count();
        let prev = k.checked_sub(1).and_then(|i| units.get(i));
        let next = units.get(k);
        let Some(prev) = prev else {
            return match next {
                Some(n) => Spot {
                    home: n.home.clone(),
                    beside: n.ends.map_or(Beside::Kept, |(first, _)| Beside::Before(first)),
                },
                None => Spot { home: top, beside: Beside::Kept },
            };
        };
        // the groups this gap is in, innermost first
        let last = next.map_or(&top, |n| &n.home);
        let mut homes = vec![prev.opens.as_ref().unwrap_or(&prev.home).clone()];
        while let Some(h) = homes.last().filter(|h| *h != last).and_then(Home::outer) {
            homes.push(h);
        }
        let past = next.is_none() && at > prev.end + height / 2.0;
        let home = if past {
            homes.pop()
        } else {
            let own = homes.iter().position(|h| *h == self.from).unwrap_or(0);
            Some(homes.swap_remove(own))
        };
        let home = home.unwrap_or(top);
        let before = next.filter(|n| n.home == home).and_then(|n| n.ends).map(|(first, _)| Beside::Before(first));
        let after = prev.ends.map(|(_, last)| Beside::After(last));
        let beside = before.or(after).unwrap_or(Beside::Kept);
        Spot { home, beside }
    }

    /// How far across the block has to be to land past `u`: its middle. A group's head without a size of its own, as
    /// with time down, leaves the end of the group before and its own start at one place: a quarter of the block tells
    /// them apart, on the side the block did not come from.
    fn enters(&self, u: &Unit, height: f32) -> f32 {
        let Some(opens) = u.opens.as_ref().filter(|_| u.end - u.mid <= 0.0) else {
            return u.mid;
        };
        let mut from = Some(self.from.clone());
        while let Some(h) = from {
            if h == *opens {
                return u.mid - height / 4.0;
            }
            from = h.outer();
        }
        u.mid + height / 4.0
    }

    /// Where the block lands among the lanes hanging under `host` in `stay`; none when it is dragged clear of them, or
    /// not all of it hangs there.
    fn among(stay: &[(&Entry, f32)], host: LaneTrack, (at, height): (f32, f32)) -> Option<Spot> {
        let mut pos = 0.0;
        let mut within: Option<(f32, u8)> = None;
        // each lane under the host with its start and end across
        let mut kids: Vec<(LaneTrack, f32, f32)> = Vec::new();
        for (e, size) in stay {
            let end = pos + size;
            match (e, within) {
                (Entry::Track { track, depth, .. }, None) if *track == host => within = Some((pos, *depth)),
                (Entry::Track { depth, .. } | Entry::Group { depth, .. } | Entry::View { depth, .. }, Some((_, d))) => {
                    if *depth <= d {
                        break;
                    }
                    match e {
                        Entry::Track { track, under: Some(u), .. } if u.track == host => kids.push((*track, pos, end)),
                        _ => {
                            if let Some(k) = kids.last_mut() {
                                k.2 = end;
                            }
                        }
                    }
                }
                _ => {}
            }
            pos = end;
        }
        let (start, _) = within?;
        if at < start || at > pos + height / 2.0 {
            return None;
        }
        let k = kids.iter().take_while(|(_, a, b)| f32::midpoint(*a, *b) < at).count();
        let before = kids.get(k).map(|(t, ..)| Beside::Before(*t));
        let after = k.checked_sub(1).and_then(|i| kids.get(i)).map(|(t, ..)| Beside::After(*t));
        Some(Spot {
            home: Home::Under(host),
            beside: before.or(after).unwrap_or(Beside::Kept),
        })
    }

    /// The units of the entries that stay, in a list whose outermost lanes sit in `top`.
    fn units(&self, stay: &[(&Entry, f32)], top: Home) -> Vec<Unit> {
        let mut units: Vec<Unit> = Vec::new();
        let mut homes = Homes::new(top);
        let mut pos = 0.0;
        // the depth of the lane last seen that hangs under none: a header deeper than it is under that lane
        let mut root: Option<u8> = None;
        for (e, size) in stay {
            let home = homes.next(e);
            let end = pos + size;
            let mid = f32::midpoint(pos, end);
            pos = end;
            match e {
                Entry::Track { track, depth, under: None, .. } => {
                    root = Some(*depth);
                    units.push(Unit { mid, end, home, ends: Some((*track, *track)), opens: None });
                }
                Entry::Group { key, depth, collapsed, members, .. } if root.is_none_or(|r| *depth <= r) => {
                    root = None;
                    let mut left = members.iter().copied().filter(|m| !self.lanes.contains(m));
                    let ends = left.next().map(|first| (first, left.next_back().unwrap_or(first)));
                    let opens = (!collapsed).then(|| Home::of(key, &home));
                    units.push(Unit { mid, end, home, ends, opens });
                }
                Entry::Track { .. } | Entry::Group { .. } | Entry::View { .. } => {
                    if let Some(u) = units.last_mut() {
                        u.reach(end);
                    }
                }
            }
        }
        units
    }
}

/// What each entry of a list sits in, told in order.
struct Homes {
    top: Home,
    /// The open groups around the next entry with their depths
    open: Vec<(u8, Home)>,
}

impl Homes {
    fn new(top: Home) -> Self {
        Self { top, open: Vec::new() }
    }

    /// What `e` sits in, the next entry of the list.
    fn next(&mut self, e: &Entry) -> Home {
        let depth = match e {
            Entry::Track { depth, .. } | Entry::Group { depth, .. } | Entry::View { depth, .. } => *depth,
        };
        while self.open.last().is_some_and(|(d, _)| *d >= depth) {
            self.open.pop();
        }
        let home = self.open.last().map_or(&self.top, |(_, h)| h).clone();
        if let Entry::Group { key, collapsed: false, .. } = e {
            self.open.push((depth, Home::of(key, &home)));
        }
        home
    }
}

/// Writes into `layout` that the lanes `moved`, in that order, go to `spot`; `tracks` is what
/// [build](crate::lanes::build) takes.
///
/// Every lane's place is written then, so a later change of the identity order moves none of them. A lane taken out of
/// the pinned area is no longer pinned; one put in a group leaves the one it was in, and a group a person made that is
/// left with no lane goes. A graph of a track's numbers goes with its track until it is put somewhere else. A lane with a source or a parent stays where it is put, no longer under it ([detach
/// ](crate::layout::LaneDef::detach)). A group a person made holds tracks: in a comparison, every project's lane of a
/// track goes in with it.
pub fn move_lanes(layout: &mut LayoutOwned, tracks: &[TrackInfo], moved: &[LaneTrack], spot: &Spot) {
    let shown: Vec<LaneTrack> = ordered(tracks, layout).iter().map(|t| t.lane()).collect();
    let listed: Vec<LaneTrack> = layout.order.iter().map(LanePlaceOwned::lane).collect();
    let mut order = merged(&shown, &listed);
    let old = order.iter().position(|l| moved.contains(l)).unwrap_or(order.len());
    order.retain(|l| !moved.contains(l));
    let found = |l: LaneTrack| order.iter().position(|o| *o == l);
    let at = match spot.beside {
        Beside::Before(l) => found(l),
        Beside::After(l) => found(l).map(|i| i + 1),
        Beside::Kept => None,
    };
    let at = at.unwrap_or(old).min(order.len());
    order.splice(at..at, moved.iter().copied());

    let was = core::mem::take(&mut layout.order);
    layout.order = order
        .into_iter()
        .map(|l| {
            let group = was.iter().find(|p| p.lane() == l).and_then(|p| p.group.clone());
            LanePlaceOwned { track: l.track, project: l.project, group }
        })
        .collect();
    for &lane in moved {
        rehome(layout, tracks.iter().find(|t| t.lane() == lane), lane, &spot.home);
    }
    let empty = |g: &GroupDefOwned| g.members.is_empty() && g.views.is_empty();
    let gone: Vec<String> = layout.groups.iter().filter(|g| empty(g)).map(|g| g.name.clone()).collect();
    layout.groups.retain(|g| !empty(g));
    layout.collapsed.retain(|k| !matches!(k, GroupKeyOwned::User { name, .. } if gone.contains(name)));
}

/// Puts `lane`, of the track `info`, in `home`.
fn rehome(layout: &mut LayoutOwned, info: Option<&TrackInfo>, lane: LaneTrack, home: &Home) {
    match home {
        Home::Under(_) => return,
        Home::Pinned => {
            layout.lane_mut(lane).pinned = true;
            return;
        }
        Home::Group(_) | Home::Path(_) => {}
    }
    if layout.lane(lane).is_some_and(|d| d.pinned) {
        layout.lane_mut(lane).pinned = false;
    }
    let number = info.is_some_and(|t| matches!(t.graph, Some(GraphInfo::Number { .. })));
    if let (Some(t), Home::Path(segments)) = (info, home)
        && graph_home(t, layout).as_deref() == Some(segments.as_slice())
    {
        // among the graphs of its own track: a number goes with the track again, wherever that is
        if number {
            layout.lane_mut(lane).detach = false;
            layout.groups.iter_mut().for_each(|g| g.members.retain(|t| *t != lane.track));
            layout.order.iter_mut().filter(|p| p.lane() == lane).for_each(|p| p.group = None);
        }
        return;
    }
    let hangs = info.is_some_and(|t| {
        number || t.parent.is_some() || t.source.is_some() || matches!(t.hints.place, PlaceHint::Beside(_) | PlaceHint::Over(_))
    });
    if hangs {
        layout.lane_mut(lane).detach = true;
    }
    let into = |g: &GroupDefOwned| matches!(home, Home::Group(name) if *name == g.name);
    for g in &mut layout.groups {
        let has = g.members.contains(&lane.track);
        if into(g) && !has {
            g.members.push(lane.track);
        } else if !into(g) && has {
            g.members.retain(|t| *t != lane.track);
        }
    }
    let Home::Path(segments) = home else { return };
    // the group its own path gives it needs no word in the layout
    let own = info.map_or(&[][..], |t| {
        let groups = t.path.len().saturating_sub(1).min(usize::from(layout.depth_max));
        t.path.get(..groups).unwrap_or_default()
    });
    // a number put where its track started stays there when the track moves
    let group = (number || own != segments.as_slice()).then(|| PathGroupOwned { segments: segments.clone() });
    if let Some(p) = layout.order.iter_mut().find(|p| p.lane() == lane) {
        p.group = group;
    }
}
