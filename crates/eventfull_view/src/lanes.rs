//! The lane list of a view, built from track facts and a [LayoutOwned] (TRK-17).
//!
//! Precedence, highest first: the person's layout, the producer's hints, the relations (`parent`, `source`), the
//! readable path, the [TrackId]. Never from a hash map, so the same tracks and layout give the same lanes every time
//! (TL-13). Tracks whose clock has a map path to the reference clock share the main axis; every other clock gets a
//! lane group of its own (TL-23).
//!
//! Per lane group: pinned lanes first, then the groups a person made, then the rest by path prefix. A track whose
//! `parent` or `source` is a shown track of its lane group hangs under that track's lane, with what hangs under it: a
//! child nests in its parent's lane, a derived track gets a lane of its own under its source. Relations name track
//! identities, so a derived track follows its source whichever run shows it, and moves under it once it shows.
//!
//! Guards: a pinned lane, a lane with `detach`, a hint `ByPath` and a member of a group a person made that does not
//! hold the target are placed by the layout or their path. A relation cycle breaks at its lowest [TrackId]. Child
//! levels past the layout's `nest_max` get no lane; the deepest shown one carries them in its [Fold].

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{PlaceHint, ShownHint, TrackHints, TrackId};
use eventfull_store::TrackFacts;
use eventfull_time::ClockKey;

use crate::layout::{GroupKeyOwned, LaneDef, LayoutOwned};

/// Hang levels that indent a lane; a lane hanging deeper keeps the indent of this level.
pub const INDENT_MAX: u8 = 4;

/// What the lanes are made from: one track's identity, readable path, clock, relations and hints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInfo {
    /// The track's identity.
    pub id: TrackId,
    /// Readable segments of the track's name path (`link[1]`, `rx`, `frames`); the last names the track.
    pub path: Vec<String>,
    /// The clock the track's items count.
    pub clock: ClockKey,
    /// The track its items are parts of (relation `parent`): its lane nests in that track's lane.
    pub parent: Option<TrackId>,
    /// The track its items were made from (relation `source`): its lane goes under that track's lane.
    pub source: Option<TrackId>,
    /// What its producer hints about its lane.
    pub hints: TrackHints,
}

impl TrackInfo {
    /// A track with no relations and no hints.
    pub fn new(id: TrackId, path: Vec<String>, clock: ClockKey) -> Self {
        Self {
            id,
            path,
            clock,
            parent: None,
            source: None,
            hints: TrackHints::default(),
        }
    }
}

impl From<&TrackFacts> for TrackInfo {
    /// The first `parent` and `source` relation with a target; other relations place nothing.
    fn from(f: &TrackFacts) -> Self {
        let target = |name: &str| f.relations.iter().filter(|r| r.name == name).find_map(|r| r.target);
        Self {
            id: f.id,
            path: f.path.clone(),
            clock: f.clock,
            parent: target("parent"),
            source: target("source"),
            hints: f.hints,
        }
    }
}

/// How a lane hangs under another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Relation {
    /// A child, nested in its parent's lane frame (TRK-8).
    Parent,
    /// A derived track, a lane of its own under its source.
    Source,
}

/// The lane a lane hangs under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Under {
    /// The track of that lane.
    pub track: TrackId,
    /// How this lane hangs under it.
    pub relation: Relation,
}

/// The lanes hanging under a lane, as its fold control shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    /// Folded by the person ([GroupKeyOwned::Under]): no lane under this one is listed.
    pub collapsed: bool,
    /// Tracks under this lane, at any depth, listed nowhere: all of them when folded, else the child levels past the
    /// layout's `nest_max`. Their worst flag shows on this lane (TRK-11).
    pub hidden: Vec<TrackId>,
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
        /// Groups and hang levels around this one.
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
        /// Groups and hang levels around this lane; hang levels count up to [INDENT_MAX].
        depth: u8,
        /// Size across the time axis in points, from the layout; none is the widget's default.
        across_px: Option<u16>,
        /// The lane this one hangs under; none for a lane placed by the layout or its path.
        under: Option<Under>,
        /// Lanes hang under this one: whether they are folded, and which tracks show no lane; none when none do.
        fold: Option<Fold>,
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
    /// Pinned lanes with what hangs under them, kept at the start of the lane group.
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
    let cx = Cx::new(layout);
    let mut order: Vec<&TrackInfo> = tracks.iter().collect();
    order.sort_by(|a, b| (cx.position(a.id), &a.path, a.id).cmp(&(cx.position(b.id), &b.path, b.id)));
    let mut seen = BTreeSet::new();
    order.retain(|t| seen.insert(t.id));

    let mut lanes = Lanes::default();
    let mut mapped: BTreeMap<ClockKey, bool> = BTreeMap::new();
    let mut groups: Vec<(ClockKey, Vec<&TrackInfo>)> = Vec::new();
    for t in order {
        if cx.hidden(t) {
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
    let tree = Tree::new(tracks, cx);
    let emit = Emit { tree: &tree, cx };
    let mut out = LaneGroup { clock, main, pinned: Vec::new(), entries: Vec::new() };
    let roots: Vec<&TrackInfo> = tracks.iter().copied().filter(|t| !tree.host.contains_key(&t.id)).collect();
    for t in roots.iter().filter(|t| cx.pinned(t.id)) {
        emit.lane(t, Hang::ROOT, 0, &mut out.pinned);
    }
    for (i, g) in cx.layout.groups.iter().enumerate() {
        let members: Vec<&TrackInfo> = roots.iter().copied().filter(|t| cx.group(t.id) == Some(i)).collect();
        if members.is_empty() {
            continue;
        }
        let key = GroupKeyOwned::User { name: g.name.clone(), clock: (!main).then_some(clock) };
        let collapsed = cx.layout.is_collapsed(&key);
        out.entries.push(Entry::Group {
            label: g.name.clone(),
            depth: 0,
            collapsed,
            members: emit.all(&members),
            key,
        });
        if !collapsed {
            for t in members {
                emit.lane(t, Hang::ROOT, 1, &mut out.entries);
            }
        }
    }
    let rest: Vec<&TrackInfo> = roots.into_iter().filter(|t| !cx.pinned(t.id) && cx.group(t.id).is_none()).collect();
    emit.by_prefix(&rest, Prefix::root(cx.layout.depth_max), Hang::ROOT, 0, &mut out.entries);
    out
}

/// The relation tree of one lane group: which lane each track hangs under, and what hangs under each.
struct Tree<'t> {
    host: BTreeMap<TrackId, Under>,
    /// In lane order, children before derived tracks
    kids: BTreeMap<TrackId, Vec<(&'t TrackInfo, Relation)>>,
}

impl<'t> Tree<'t> {
    fn new(tracks: &[&'t TrackInfo], cx: &Cx) -> Self {
        let shown: BTreeSet<TrackId> = tracks.iter().map(|t| t.id).collect();
        let mut host = BTreeMap::new();
        for t in tracks {
            let to = wanted(t, cx)
                .into_iter()
                .flatten()
                .find(|u| u.track != t.id && shown.contains(&u.track) && cx.group(t.id).is_none_or(|g| cx.group(u.track) == Some(g)));
            if let Some(u) = to {
                host.insert(t.id, u);
            }
        }
        break_cycles(&mut host);
        let mut kids: BTreeMap<TrackId, Vec<(&TrackInfo, Relation)>> = BTreeMap::new();
        for t in tracks {
            if let Some(u) = host.get(&t.id) {
                kids.entry(u.track).or_default().push((t, u.relation));
            }
        }
        for k in kids.values_mut() {
            k.sort_by_key(|(_, r)| *r);
        }
        Self { host, kids }
    }

    fn kids(&self, track: TrackId) -> &[(&'t TrackInfo, Relation)] {
        self.kids.get(&track).map_or(&[], Vec::as_slice)
    }
}

/// The lanes `t` would hang under, the first shown one wins; none when the layout or a hint places it by its path.
fn wanted(t: &TrackInfo, cx: &Cx) -> [Option<Under>; 2] {
    if cx.pinned(t.id) || cx.def(t.id).is_some_and(|l| l.detach) {
        return [None, None];
    }
    let under = |relation| move |track| Under { track, relation };
    match t.hints.place {
        // a hint this reader doesn't know says nothing
        PlaceHint::Auto | PlaceHint::Unknown(_) => [t.parent.map(under(Relation::Parent)), t.source.map(under(Relation::Source))],
        PlaceHint::ByPath => [None, None],
        // TODO(TRK-10): an Over hint makes the track a layer of its host's lane instead of a lane under it.
        PlaceHint::Beside(track) | PlaceHint::Over(track) => [Some(under(Relation::Source)(track)), None],
    }
}

/// Removes, from each cycle of `host`, the link of its lowest track, which is then placed by its path.
fn break_cycles(host: &mut BTreeMap<TrackId, Under>) {
    let mut clear: BTreeSet<TrackId> = BTreeSet::new();
    let starts: Vec<TrackId> = host.keys().copied().collect();
    let mut path: Vec<TrackId> = Vec::new();
    for start in starts {
        path.clear();
        let mut at = start;
        loop {
            if clear.contains(&at) {
                break;
            }
            if let Some(i) = path.iter().position(|p| *p == at) {
                if let Some(&lowest) = path.get(i..).and_then(|c| c.iter().min()) {
                    host.remove(&lowest);
                }
                break;
            }
            path.push(at);
            match host.get(&at) {
                Some(u) => at = u.track,
                None => break,
            }
        }
        clear.extend(path.iter().copied());
    }
}

/// How the lanes an emit places hang.
#[derive(Debug, Clone, Copy)]
struct Hang {
    /// The lane they hang under
    under: Option<Under>,
    /// Hang levels above them
    level: u8,
    /// Child levels above them, for `nest_max`
    nest: u8,
}

impl Hang {
    const ROOT: Self = Self { under: None, level: 0, nest: 0 };
}

/// Where a path grouping starts: the path segment it looks at, the keys' prefix, the group levels it may still make.
struct Prefix {
    segment: usize,
    keys: Vec<String>,
    left: u8,
}

impl Prefix {
    fn root(depth_max: u8) -> Self {
        Self { segment: 0, keys: Vec::new(), left: depth_max }
    }
}

/// Places lanes of one lane group into entries.
struct Emit<'a, 't> {
    tree: &'a Tree<'t>,
    cx: &'a Cx<'a>,
}

impl Emit<'_, '_> {
    /// `t`'s lane at `depth` and what hangs under it.
    fn lane(&self, t: &TrackInfo, hang: Hang, depth: u8, out: &mut Vec<Entry>) {
        let kids = self.tree.kids(t.id);
        let collapsed = !kids.is_empty() && self.cx.layout.is_collapsed(&GroupKeyOwned::Under { track: t.id });
        let cut = |r: Relation| collapsed || (r == Relation::Parent && hang.nest >= self.cx.layout.nest_max);
        let fold = (!kids.is_empty()).then(|| {
            let mut hidden = Vec::new();
            for (k, _) in kids.iter().filter(|(_, r)| cut(*r)) {
                self.subtree(k.id, &mut hidden);
            }
            Fold { collapsed, hidden }
        });
        out.push(Entry::Track {
            track: t.id,
            depth,
            across_px: self.cx.def(t.id).and_then(|l| l.across_px),
            under: hang.under,
            fold,
        });
        let depth = if hang.level < INDENT_MAX { depth.saturating_add(1) } else { depth };
        let level = hang.level.saturating_add(1);
        for (k, _) in kids.iter().filter(|(_, r)| *r == Relation::Parent && !cut(*r)) {
            let under = Some(Under { track: t.id, relation: Relation::Parent });
            self.lane(k, Hang { under, level, nest: hang.nest.saturating_add(1) }, depth, out);
        }
        let derived: Vec<&TrackInfo> = kids.iter().filter(|(_, r)| *r == Relation::Source && !cut(*r)).map(|(k, _)| *k).collect();
        if derived.is_empty() {
            return;
        }
        let segment = derived.iter().map(|d| shared(&t.path, &d.path)).min().unwrap_or(0);
        let prefix = Prefix {
            segment,
            keys: derived.first().map(|d| d.path.iter().take(segment).cloned().collect()).unwrap_or_default(),
            left: self.cx.layout.depth_max,
        };
        let under = Some(Under { track: t.id, relation: Relation::Source });
        self.by_prefix(&derived, prefix, Hang { under, level, nest: 0 }, depth, out);
    }

    /// Lanes for `tracks`, which share the path segments before `prefix.segment`: a group per next segment while
    /// levels are left, in the order of each group's first track.
    fn by_prefix(&self, tracks: &[&TrackInfo], mut prefix: Prefix, hang: Hang, depth: u8, out: &mut Vec<Entry>) {
        enum Slot<'a> {
            Track(&'a TrackInfo),
            Group(String, Vec<&'a TrackInfo>),
        }
        let mut slots: Vec<Slot> = Vec::new();
        for &t in tracks {
            let segment = t.path.get(prefix.segment).filter(|_| prefix.left > 0 && t.path.len() > prefix.segment + 1);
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
                Slot::Track(t) => self.lane(t, hang, depth, out),
                Slot::Group(segment, members) => {
                    prefix.keys.push(segment.clone());
                    let key = GroupKeyOwned::Path { segments: prefix.keys.clone() };
                    let collapsed = self.cx.layout.is_collapsed(&key);
                    out.push(Entry::Group {
                        key,
                        label: segment,
                        depth,
                        collapsed,
                        members: self.all(&members),
                    });
                    if !collapsed {
                        let inner = Prefix {
                            segment: prefix.segment + 1,
                            keys: prefix.keys.clone(),
                            left: prefix.left.saturating_sub(1),
                        };
                        self.by_prefix(&members, inner, hang, depth.saturating_add(1), out);
                    }
                    prefix.keys.pop();
                }
            }
        }
    }

    /// `tracks` and everything hanging under them.
    fn all(&self, tracks: &[&TrackInfo]) -> Vec<TrackId> {
        let mut out = Vec::new();
        for t in tracks {
            self.subtree(t.id, &mut out);
        }
        out
    }

    fn subtree(&self, track: TrackId, out: &mut Vec<TrackId>) {
        out.push(track);
        for (k, _) in self.tree.kids(track) {
            self.subtree(k.id, out);
        }
    }
}

/// How many leading segments `a` and `b` share.
fn shared(a: &[String], b: &[String]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// The layout with its lane settings and group membership by track.
struct Cx<'a> {
    layout: &'a LayoutOwned,
    /// Each track's first lane setting and its place in the layout's order
    defs: BTreeMap<TrackId, (usize, LaneDef)>,
    /// The first group a person made that names each track
    groups: BTreeMap<TrackId, usize>,
}

impl<'a> Cx<'a> {
    fn new(layout: &'a LayoutOwned) -> Self {
        let mut defs = BTreeMap::new();
        for (i, l) in layout.lanes.iter().enumerate() {
            defs.entry(l.track).or_insert((i, *l));
        }
        let mut groups = BTreeMap::new();
        for (i, g) in layout.groups.iter().enumerate() {
            for t in &g.members {
                groups.entry(*t).or_insert(i);
            }
        }
        Self { layout, defs, groups }
    }

    fn def(&self, track: TrackId) -> Option<&LaneDef> {
        self.defs.get(&track).map(|(_, l)| l)
    }

    fn position(&self, track: TrackId) -> usize {
        self.defs.get(&track).map_or(usize::MAX, |(i, _)| *i)
    }

    /// The person's lane setting wins over the producer's hint.
    fn hidden(&self, t: &TrackInfo) -> bool {
        self.def(t.id).map_or(t.hints.shown == ShownHint::Hidden, |l| l.hidden)
    }

    fn pinned(&self, track: TrackId) -> bool {
        self.def(track).is_some_and(|l| l.pinned)
    }

    /// The group a person made that holds `track`; none for a pinned track.
    fn group(&self, track: TrackId) -> Option<usize> {
        if self.pinned(track) {
            None
        } else {
            self.groups.get(&track).copied()
        }
    }
}
