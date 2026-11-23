//! The lane list of a view, built from track identities and a [LayoutOwned].
//!
//! Order comes from the layout first, then from the readable path and the [TrackId]; never from a hash map, so the
//! same tracks and layout give the same lanes every time (TL-13). Tracks whose clock has a map path to the reference
//! clock share the main axis; every other clock gets a lane group of its own (TL-23).

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::TrackId;
use eventfull_time::ClockKey;

use crate::layout::{GroupKeyOwned, LaneDef, LayoutOwned};

/// What the lanes are made from: one track's identity, readable path and clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInfo {
    /// The track's identity.
    pub id: TrackId,
    /// Readable segments of the track's name path (`link[1]`, `rx`, `frames`); the last names the track.
    pub path: Vec<String>,
    /// The clock the track's items count.
    pub clock: ClockKey,
}

/// One line of a lane group: a group header or a track.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// A group header.
    Group {
        /// Which group, for folding.
        key: GroupKeyOwned,
        /// The name shown.
        label: String,
        /// Groups around this one.
        depth: u8,
        /// Whether it is folded: then its members show as one summary lane.
        collapsed: bool,
        /// Every track inside, at any depth, for a folded group's summary lane (TRK-11).
        members: Vec<TrackId>,
    },
    /// A track's lane.
    Track {
        /// The track it shows.
        track: TrackId,
        /// Groups around this lane.
        depth: u8,
        /// Size across the time axis in points, from the layout; none is the widget's default.
        across_px: Option<u16>,
    },
}

/// A lane group: tracks drawn on one time axis.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaneGroup {
    /// The reference clock for the main lane group, else the clock of the lane group's tracks, with an origin of its
    /// own.
    pub clock: ClockKey,
    /// Whether this is the main lane group, on the view's axis.
    pub main: bool,
    /// Pinned lanes, kept at the start of the lane group.
    pub pinned: Vec<Entry>,
    /// The other lanes and group headers, in order.
    pub entries: Vec<Entry>,
}

/// The lanes of a view.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Lanes {
    /// The main lane group first, then one per unmapped clock in the order of their first track.
    pub groups: Vec<LaneGroup>,
    /// Hidden tracks, in lane order, for a "show hidden" list.
    pub hidden: Vec<TrackId>,
}

/// The lanes for `tracks` under `layout`, on the axis of `reference`; `has_path(from, to)` tells whether clock `from`
/// has a map path to `to`. A track listed twice counts once.
pub fn build(tracks: &[TrackInfo], layout: &LayoutOwned, reference: ClockKey, has_path: impl Fn(ClockKey, ClockKey) -> bool) -> Lanes {
    let mut placed = BTreeMap::new();
    let mut defs = BTreeMap::new();
    for (i, l) in layout.lanes.iter().enumerate() {
        placed.entry(l.track).or_insert(i);
        defs.entry(l.track).or_insert(*l);
    }
    let cx = Cx { layout, defs };
    let mut order: Vec<&TrackInfo> = tracks.iter().collect();
    order.sort_by(|a, b| {
        let pa = placed.get(&a.id).copied().unwrap_or(usize::MAX);
        let pb = placed.get(&b.id).copied().unwrap_or(usize::MAX);
        (pa, &a.path, a.id).cmp(&(pb, &b.path, b.id))
    });
    let mut seen = BTreeSet::new();
    order.retain(|t| seen.insert(t.id));

    let mut lanes = Lanes::default();
    let mut mapped: BTreeMap<ClockKey, bool> = BTreeMap::new();
    let mut groups: Vec<(ClockKey, Vec<&TrackInfo>)> = Vec::new();
    for t in order {
        if cx.def(t.id).is_some_and(|l| l.hidden) {
            lanes.hidden.push(t.id);
            continue;
        }
        let main = t.clock == reference || *mapped.entry(t.clock).or_insert_with(|| has_path(t.clock, reference));
        let clock = if main { reference } else { t.clock };
        match groups.iter_mut().find(|(c, _)| *c == clock) {
            Some((_, l)) => l.push(t),
            None => groups.push((clock, vec![t])),
        }
    }
    groups.sort_by_key(|(c, _)| *c != reference);
    lanes.groups = groups
        .into_iter()
        .map(|(clock, tracks)| lane_group(clock, clock == reference, &tracks, &cx))
        .collect();
    lanes
}

fn lane_group(clock: ClockKey, main: bool, tracks: &[&TrackInfo], cx: &Cx) -> LaneGroup {
    let layout = cx.layout;
    let mut out = LaneGroup { clock, main, pinned: Vec::new(), entries: Vec::new() };
    let (pinned, rest): (Vec<&TrackInfo>, Vec<&TrackInfo>) = tracks.iter().partition(|t| cx.def(t.id).is_some_and(|l| l.pinned));
    out.pinned = pinned.iter().map(|t| track(t, 0, cx)).collect();

    let mut claimed = BTreeSet::new();
    for g in &layout.groups {
        let members: Vec<&TrackInfo> = rest.iter().copied().filter(|t| g.members.contains(&t.id) && !claimed.contains(&t.id)).collect();
        if members.is_empty() {
            continue;
        }
        claimed.extend(members.iter().map(|t| t.id));
        let key = GroupKeyOwned::User { name: g.name.clone(), clock: (!main).then_some(clock) };
        let collapsed = layout.is_collapsed(&key);
        out.entries.push(Entry::Group {
            label: g.name.clone(),
            depth: 0,
            collapsed,
            members: members.iter().map(|t| t.id).collect(),
            key,
        });
        if !collapsed {
            out.entries.extend(members.iter().map(|t| track(t, 1, cx)));
        }
    }
    let rest: Vec<&TrackInfo> = rest.into_iter().filter(|t| !claimed.contains(&t.id)).collect();
    by_prefix(&rest, 0, &mut Vec::new(), cx, &mut out.entries);
    out
}

/// Entries for `tracks`, which share the first `depth` path segments (`prefix`): a group per next segment while
/// `depth` is under the layout's limit, in the order of each group's first track.
fn by_prefix(tracks: &[&TrackInfo], depth: u8, prefix: &mut Vec<String>, cx: &Cx, out: &mut Vec<Entry>) {
    enum Slot<'a> {
        Track(&'a TrackInfo),
        Group(String, Vec<&'a TrackInfo>),
    }
    let mut slots: Vec<Slot> = Vec::new();
    for &t in tracks {
        let segment = t
            .path
            .get(usize::from(depth))
            .filter(|_| depth < cx.layout.depth_max && t.path.len() > usize::from(depth) + 1);
        let Some(segment) = segment else {
            slots.push(Slot::Track(t));
            continue;
        };
        let found = slots.iter_mut().find_map(|s| match s {
            Slot::Group(name, members) if name == segment => Some(members),
            _ => None,
        });
        match found {
            Some(members) => members.push(t),
            None => slots.push(Slot::Group(segment.clone(), vec![t])),
        }
    }
    for slot in slots {
        match slot {
            Slot::Track(t) => out.push(track(t, depth, cx)),
            Slot::Group(segment, members) => {
                prefix.push(segment.clone());
                let key = GroupKeyOwned::Path { segments: prefix.clone() };
                let collapsed = cx.layout.is_collapsed(&key);
                out.push(Entry::Group {
                    key,
                    label: segment,
                    depth,
                    collapsed,
                    members: members.iter().map(|t| t.id).collect(),
                });
                if !collapsed {
                    by_prefix(&members, depth + 1, prefix, cx, out);
                }
                prefix.pop();
            }
        }
    }
}

/// The layout with its lane settings by track.
struct Cx<'a> {
    layout: &'a LayoutOwned,
    defs: BTreeMap<TrackId, LaneDef>,
}

impl Cx<'_> {
    fn def(&self, track: TrackId) -> Option<&LaneDef> {
        self.defs.get(&track)
    }
}

fn track(t: &TrackInfo, depth: u8, cx: &Cx) -> Entry {
    Entry::Track {
        track: t.id,
        depth,
        across_px: cx.def(t.id).and_then(|l| l.across_px),
    }
}
