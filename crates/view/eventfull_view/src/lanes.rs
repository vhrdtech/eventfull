//! The lane list of a view, built from track facts and a [LayoutOwned] (TRK-17).
//!
//! Precedence, highest first: the person's layout, the producer's hints, the relations (`parent`, `source`), the
//! readable path, the [TrackId]. Never from a hash map, so the same tracks and layout give the same lanes every time
//! (TL-13), unless a person dragged them into an order of their own ([crate::layout::Layout::order], TL-18, moved by
//! [crate::reorder]). Tracks whose clock has a map path to the reference clock share the main axis; every other clock gets a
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
//!
//! Overlays (TRK-18): a lane can draw other tracks over its own, its layers. The layout's [OverlayDefOwned] for a host
//! replaces whole the layers the producers' `Over` hints give it. A track drawn as a layer gets no lane; a layer that
//! cannot be drawn (hidden, on another lane group, a third value type, a track already in another overlay) keeps a
//! lane of its own, and a hinted one hangs under its host like a `Beside` hint. [add_layer] refuses such a layer.
//!
//! Lanes per project: a track of a project the layout keeps apart ([LayoutOwned::apart]) has a lane of its own, keyed
//! by its [LaneTrack]; the layers of every other project merge into one lane per track. A relation or hint names a
//! track: it means the lane of the same project, else the merged lane, else the only lane of that track. A group a
//! person made, and a fold under a lane, name tracks: they hold every lane of each.
//!
//! Graphs of the numbers in a track's items (TRK-9): each is a lane, in the order the type declares them, in a group with
//! the track's name, which its items' lane leads where they have one. They go where the track goes: into its group and
//! its place in the order, until a person moves one out. Those past [GRAPHS_SHOWN_MAX] wait under a fold of their own.
//!
//! Rows are no lanes (DATA-2): a track whose clock counts places, a column of a table, gets no lane, no group and no
//! place among the hidden, also where the layout names it. [Lanes::rows] lists those it names, for a view to say
//! [ROWS_NOT_TIME].

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use eventfull_core::{PlaceHint, ProjectId, TrackHints, TrackId};
use eventfull_store::{Apart, LaneTrack, TrackFacts, TrackShape, Tracks, ValueType};
use eventfull_time::ClockKey;

use crate::layout::{GroupKeyOwned, LaneDef, LayerRef, LayoutOwned, OverlayDefOwned};
use crate::numbers::GRAPHS_SHOWN_MAX;

/// What every place says of a track whose clock counts the rows of a table and no time (DATA-2).
pub const ROWS_NOT_TIME: &str = "Rows, not time. Open it on the Data page.";

/// Hang levels that indent a lane; a lane hanging deeper keeps the indent of this level.
pub const INDENT_MAX: u8 = 4;

/// Layers one lane draws over its host.
pub const LAYERS_MAX: usize = 8;

/// Value ranges one lane draws: the host's and a second scale at the lane's far edge.
pub const SCALES_MAX: usize = 2;

/// What the lanes are made from: one track's identity, readable path, clock, relations and hints.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInfo {
    /// The track's identity.
    pub id: TrackId,
    /// The project kept apart whose lane of the track this is; none for the merged lane.
    pub project: Option<ProjectId>,
    /// Readable segments of the track's name path (`link[1]`, `rx`, `frames`); the last names the track.
    pub path: Vec<String>,
    /// The clock the track's items count.
    pub clock: ClockKey,
    /// Whether that clock counts time; one that counts the rows of a table gives the track no lane (DATA-2).
    pub counts_time: bool,
    /// The track its items are parts of (relation `parent`): its lane nests in that track's lane.
    pub parent: Option<TrackId>,
    /// The track its items were made from (relation `source`): its lane goes under that track's lane.
    pub source: Option<TrackId>,
    /// What its producer hints about its lane.
    pub hints: TrackHints,
    /// The type of one value of a series; series of one type share a value range in an overlay.
    pub values: Option<ValueType>,
    /// Its values per sample, each a channel of its lane with a colour of its own (TL-161); 1 for an events track.
    pub channels: usize,
    /// What it is among the graphs of an events track's numbers (TRK-9); none for any other track.
    pub graph: Option<GraphInfo>,
}

/// What a lane is among the graphs of an events track's numbers (TRK-9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphInfo {
    /// The track itself, its numbers in lanes of their own.
    Items {
        /// Whether its items keep a lane.
        shown: bool,
    },
    /// The track itself, whose items are a number each: its lane is the graph.
    Whole,
    /// One of the numbers.
    Number {
        /// The track whose items hold it.
        of: TrackId,
        /// Its place among them, from 0.
        index: usize,
        /// The segments of the track's own path, which the number's follows.
        under: usize,
    },
}

impl TrackInfo {
    /// A track on a clock that counts time, with no relations and no hints.
    pub fn new(id: TrackId, path: Vec<String>, clock: ClockKey) -> Self {
        Self {
            id,
            project: None,
            path,
            clock,
            counts_time: true,
            parent: None,
            source: None,
            hints: TrackHints::default(),
            values: None,
            channels: 1,
            graph: None,
        }
    }

    /// The lane it makes.
    pub fn lane(&self) -> LaneTrack {
        LaneTrack { track: self.id, project: self.project, run: None }
    }

    /// What is known of `facts`, one of `tracks`, with what it is among the graphs of an events track's numbers.
    pub fn of(facts: &TrackFacts, tracks: &Tracks) -> Self {
        let lane = facts.lane();
        let graph = match (tracks.split(lane), tracks.field(lane)) {
            (Some(shown), _) => Some(GraphInfo::Items { shown }),
            (None, Some(f)) if f.path.is_empty() => Some(GraphInfo::Whole),
            (None, Some(f)) => Some(GraphInfo::Number { of: f.of.track, index: f.index, under: f.under }),
            (None, None) => None,
        };
        let info = Self::from(facts);
        // the graphs of a child stand in one group under its parent's lane, not each nested in it
        let (parent, source) = match graph {
            Some(GraphInfo::Number { .. }) => (None, info.parent.or(info.source)),
            _ => (info.parent, info.source),
        };
        Self { parent, source, graph, ..info }
    }

    /// The lane of the track whose number it graphs; none for any other lane.
    fn number_of(&self) -> Option<LaneTrack> {
        match self.graph {
            Some(GraphInfo::Number { of, .. }) => Some(LaneTrack { track: of, project: self.project, run: None }),
            _ => None,
        }
    }

    /// The segments of its path up to and with its track's name: all of them, but for a number of a track's items.
    fn own_segments(&self) -> usize {
        match self.graph {
            Some(GraphInfo::Number { under, .. }) => under.min(self.path.len()),
            _ => self.path.len(),
        }
    }

    /// Its path among the graphs of its track, whose items' lane is in the group of the track's name with them.
    fn grouped_path(&self) -> Vec<String> {
        let items = matches!(self.graph, Some(GraphInfo::Items { .. }));
        self.path.iter().chain(self.path.last().filter(|_| items)).cloned().collect()
    }
}

impl From<&TrackFacts> for TrackInfo {
    /// The first `parent` and `source` relation with a target; other relations place nothing.
    fn from(f: &TrackFacts) -> Self {
        let target = |name: &str| f.relations.iter().filter(|r| r.name == name).find_map(|r| r.target);
        Self {
            id: f.id,
            project: f.project,
            path: f.path.clone(),
            clock: f.clock,
            counts_time: f.counts_time,
            parent: target("parent"),
            source: target("source"),
            hints: f.hints,
            values: f.values.clone(),
            channels: match f.kind {
                TrackShape::Series { channels } => usize::from(channels),
                TrackShape::Events { .. } | TrackShape::Grid { .. } => 1,
            },
            graph: None,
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
    /// That lane.
    pub track: LaneTrack,
    /// How this lane hangs under it.
    pub relation: Relation,
}

/// The lanes hanging under a lane, as its fold control shows them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    /// Folded by the person ([GroupKeyOwned::Under]): no lane under this one is listed.
    pub collapsed: bool,
    /// Lanes under this lane, at any depth, listed nowhere: all of them when folded, else the child levels past the
    /// layout's `nest_max`. Their worst flag shows on this lane (TRK-11).
    pub hidden: Vec<LaneTrack>,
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
        /// Every lane inside, at any depth, for a folded group's summary lane (TRK-11).
        members: Vec<LaneTrack>,
    },
    /// A view lane (TL-202): a host draws its body from tracks of its choosing.
    View {
        /// The id the host registered the view under ([ViewInfo::id]).
        view: String,
        /// Groups and hang levels around this lane: those of the lane it follows.
        depth: u8,
        /// Size across the time axis in points, from the layout for the way its time runs; none is the view's default.
        across_px: Option<u16>,
    },
    /// A track's lane.
    Track {
        /// The track it shows, and the project kept apart whose layers of it it shows.
        track: LaneTrack,
        /// Groups and hang levels around this lane; hang levels count up to [INDENT_MAX].
        depth: u8,
        /// Size across the time axis in points, from the layout for the way its time runs ([LaneDef::size_px]); none
        /// is the widget's default.
        across_px: Option<u16>,
        /// The lane this one hangs under; none for a lane placed by the layout or its path.
        under: Option<Under>,
        /// Lanes hang under this one: whether they are folded, and which tracks show no lane; none when none do.
        fold: Option<Fold>,
        /// Lanes drawn over this lane's own, bottom first (TRK-18); they show no lane of their own.
        over: Vec<LayerRef>,
    },
}

impl Entry {
    /// The groups and hang levels around it.
    pub fn depth(&self) -> u8 {
        match self {
            Self::Group { depth, .. } | Self::View { depth, .. } | Self::Track { depth, .. } => *depth,
        }
    }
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
    /// Hidden lanes, in lane order, for a "show hidden" list.
    pub hidden: Vec<LaneTrack>,
    /// Hidden view lanes by their ids, in the order registered (TL-202).
    pub hidden_views: Vec<String>,
    /// Lanes the layout names, and does not hide, whose tracks count rows and no time, in lane order: none of them is
    /// listed anywhere else. A view says [ROWS_NOT_TIME] of each (DATA-2).
    pub rows: Vec<LaneTrack>,
}

/// A view lane a host registers (TL-202): what places it among the lanes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewInfo {
    /// The id it is saved in the layout under ([crate::layout::ViewDef::view]): stable, dotted, `zyablik.pictures`.
    pub id: String,
    /// The clock its lane group counts; a clock with no lane group of its own puts it in the main one.
    pub clock: ClockKey,
    /// Whether it starts in the pinned area (TRK-20) while the layout says nothing.
    pub pinned: bool,
    /// The track whose first lane, with what hangs under it, it follows; none, or that lane not listed: the start of its
    /// lane group.
    pub after: Option<TrackId>,
    /// The groups it stands in, the outermost first, as the segments of a track's path ([GroupKeyOwned::Path]): past the
    /// lanes of a group that is there, else in one made at the end of its lane group. Empty for none. A group counts
    /// before [Self::after].
    pub path: Vec<String>,
    /// Where no lane group has its clock, one is made for it, past the others; false: it goes to the main one.
    pub own_group: bool,
}

impl ViewInfo {
    /// A view lane `id` on `clock`, not pinned, at the start of its lane group.
    pub fn new(id: impl Into<String>, clock: ClockKey) -> Self {
        Self {
            id: id.into(),
            clock,
            pinned: false,
            after: None,
            path: Vec::new(),
            own_group: false,
        }
    }
}

impl Lanes {
    /// Places the view lanes `views` (TL-202) among lanes built by [build] with `layout` on `reference`'s axis: a hidden
    /// one in [Self::hidden_views]; one a person's group names ([crate::layout::GroupDef::views]) first among that
    /// group's lanes, after the group's views placed before it, and nowhere while the group is folded; a pinned one at
    /// the start of its lane group's pinned lanes in the order given; another after its [ViewInfo::after] lane or at the
    /// start of its lane group's entries. One with a [ViewInfo::path] stands in the groups of it, and nowhere while one of
    /// them is folded; their heads stand all the same. A view listed twice counts once.
    pub fn place_views(&mut self, views: &[ViewInfo], layout: &LayoutOwned, reference: ClockKey) {
        let mut seen = BTreeSet::new();
        let mut pins: Vec<(usize, Entry)> = Vec::new();
        // where the next view of the same path goes: views of a path mostly come one after the other
        let mut next: Option<(usize, &[String], PathEnd)> = None;
        for v in views.iter().filter(|v| seen.insert(v.id.as_str())) {
            let def = layout.view(&v.id);
            if def.is_some_and(|d| d.hidden) {
                self.hidden_views.push(v.id.clone());
                continue;
            }
            let found = self
                .groups
                .iter()
                .position(|g| g.clock == v.clock)
                .or_else(|| self.groups.iter().position(|g| g.main && !v.own_group));
            let g = if let Some(g) = found {
                g
            } else if v.own_group && v.clock != reference {
                self.groups.push(LaneGroup {
                    clock: v.clock,
                    main: false,
                    pinned: Vec::new(),
                    entries: Vec::new(),
                });
                self.groups.len() - 1
            } else {
                next = None;
                let main = LaneGroup {
                    clock: reference,
                    main: true,
                    pinned: Vec::new(),
                    entries: Vec::new(),
                };
                self.groups.insert(0, main);
                0
            };
            let across_px = def.and_then(|d| d.size_px(layout.arrangement.orientation));
            let entry = |depth| Entry::View { view: v.id.clone(), depth, across_px };
            if let Some(member) = layout.groups.iter().position(|d| d.views.contains(&v.id)) {
                if let Some(group) = self.groups.get_mut(g) {
                    group.place_in_group(layout, member, entry(1));
                }
                next = None;
                continue;
            }
            if def.and_then(|d| d.pinned).unwrap_or(v.pinned) {
                pins.push((g, entry(0)));
                continue;
            }
            let Some(group) = self.groups.get_mut(g) else { continue };
            if !v.path.is_empty() {
                let mut end = match next.take() {
                    Some((h, path, end)) if h == g && path == v.path => end,
                    _ => group.path_end(layout, &v.path),
                };
                if let PathEnd::Open { at, depth } = &mut end {
                    group.entries.insert(*at, entry(*depth));
                    *at += 1;
                }
                next = Some((g, &v.path, end));
                continue;
            }
            next = None;
            let (at, depth) = v.after.and_then(|t| after(&group.entries, t)).unwrap_or((0, 0));
            group.entries.insert(at, entry(depth));
        }
        for (g, e) in pins.into_iter().rev() {
            if let Some(group) = self.groups.get_mut(g) {
                group.pinned.insert(0, e);
            }
        }
    }
}

/// Where a view of a path goes.
#[derive(Debug, Clone, Copy)]
enum PathEnd {
    /// At this entry, in a group of open ones.
    Open { at: usize, depth: u8 },
    /// Nowhere: one of the groups is folded.
    Folded,
}

impl LaneGroup {
    /// Finds the groups of `path`, the outermost first, and makes the heads of those that are not there, each past what
    /// the one around it holds: where the next lane of the innermost goes.
    fn path_end(&mut self, layout: &LayoutOwned, path: &[String]) -> PathEnd {
        let (mut from, mut to) = (0, self.entries.len());
        let mut depth = 0;
        for (i, label) in path.iter().enumerate() {
            let segments = path.get(..=i).unwrap_or_default();
            let is_it = |e: &Entry| matches!(e, Entry::Group { key: GroupKeyOwned::Path { segments: s }, .. } if s == segments);
            let found = self.entries.get(from..to).and_then(|inside| inside.iter().position(is_it)).map(|k| from + k);
            let head = found.unwrap_or_else(|| {
                let key = GroupKeyOwned::Path { segments: segments.to_vec() };
                let collapsed = layout.is_collapsed(&key);
                let entry = Entry::Group { key, label: label.clone(), depth, collapsed, members: Vec::new() };
                self.entries.insert(to, entry);
                to += 1;
                to - 1
            });
            let Some(Entry::Group { depth: own, collapsed: false, .. }) = self.entries.get(head) else {
                return PathEnd::Folded;
            };
            let own = *own;
            let inside = self.entries.iter().take(to).skip(head + 1).take_while(|e| e.depth() > own).count();
            (from, to, depth) = (head + 1, head + 1 + inside, own.saturating_add(1));
        }
        PathEnd::Open { at: to, depth }
    }

    /// Puts view lane `entry` among the lanes of `layout`'s group `member`, its views in the group's order. Where
    /// none of the group's tracks made its head here, the head goes after the heads of the groups before it. Nothing
    /// of the view shows while the group is folded.
    fn place_in_group(&mut self, layout: &LayoutOwned, member: usize, entry: Entry) {
        let Some(def) = layout.groups.get(member) else { return };
        let key = GroupKeyOwned::User {
            name: def.name.clone(),
            clock: (!self.main).then_some(self.clock),
            run: None,
        };
        let collapsed = layout.is_collapsed(&key);
        let found = self.entries.iter().position(|e| matches!(e, Entry::Group { key: k, .. } if *k == key));
        let head = found.unwrap_or_else(|| {
            let at = self.after_groups(layout, member);
            let label = def.name.clone();
            self.entries.insert(at, Entry::Group { key, label, depth: 0, collapsed, members: Vec::new() });
            at
        });
        if collapsed {
            return;
        }
        let rank = |e: &Entry| match e {
            Entry::View { view, depth: 1, .. } => def.views.iter().position(|w| w == view),
            Entry::View { .. } | Entry::Group { .. } | Entry::Track { .. } => None,
        };
        let mine = rank(&entry);
        let before = self.entries.iter().skip(head + 1).map_while(rank).take_while(|r| Some(*r) < mine);
        let at = head + 1 + before.count();
        self.entries.insert(at, entry);
    }

    /// Where the head of `layout`'s group `member` goes when it has none: past the lanes of the groups before it, at
    /// the first entry of the outermost level that is not one of theirs.
    fn after_groups(&self, layout: &LayoutOwned, member: usize) -> usize {
        let earlier = |name: &str| layout.groups.iter().take(member).any(|d| d.name == name);
        let outer = |e: &Entry| match e {
            Entry::Group { depth, .. } | Entry::View { depth, .. } | Entry::Track { depth, .. } => *depth == 0,
        };
        self.entries
            .iter()
            .position(|e| match e {
                Entry::Group { key: GroupKeyOwned::User { name, .. }, .. } if earlier(name) => false,
                e => outer(e),
            })
            .unwrap_or(self.entries.len())
    }
}

/// Where a lane after `track`'s goes in `entries`, past what hangs under it, and its depth; none when `track` has no
/// lane there.
fn after(entries: &[Entry], track: TrackId) -> Option<(usize, u8)> {
    let i = entries.iter().position(|e| matches!(e, Entry::Track { track: t, .. } if t.track == track))?;
    let Some(Entry::Track { depth, .. }) = entries.get(i) else {
        return None;
    };
    let past = entries.iter().skip(i + 1).take_while(|e| match e {
        Entry::Track { under, depth: d, .. } => under.is_some() && *d > *depth,
        Entry::View { .. } | Entry::Group { .. } => false,
    });
    Some((i + 1 + past.count(), *depth))
}

/// The lanes for `tracks` under `layout`, on the axis of `reference`.
///
/// `has_path(from, to)` tells whether clock `from` has a map path to `to`. A lane listed twice counts once. A track that counts no time is in no lane group: at most
/// [Lanes::rows] names it.
pub fn build(tracks: &[TrackInfo], layout: &LayoutOwned, reference: ClockKey, has_path: impl Fn(ClockKey, ClockKey) -> bool) -> Lanes {
    let cx = Cx::with_graphs(layout, tracks);
    let regrouped = regrouped(tracks, layout);
    let needed = needed(tracks, &cx);
    let order = ordered(tracks, layout)
        .into_iter()
        .filter(|t| t.graph != Some(GraphInfo::Items { shown: false }) || needed.contains(&t.id))
        .map(|t| regrouped.get(&t.lane()).unwrap_or(t));

    let mut lanes = Lanes { rows: named_rows(tracks, &cx), ..Lanes::default() };
    let mut mapped: BTreeMap<ClockKey, bool> = BTreeMap::new();
    let mut groups: Vec<(ClockKey, Vec<&TrackInfo>)> = Vec::new();
    for t in order {
        if cx.hidden(t) {
            lanes.hidden.push(t.lane());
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

/// The lanes of the `tracks` that count no time which the layout names and does not hide, in lane order, each once.
fn named_rows(tracks: &[TrackInfo], cx: &Cx) -> Vec<LaneTrack> {
    let mut rows: Vec<&TrackInfo> = tracks.iter().filter(|t| !t.counts_time && !cx.hidden(t)).collect();
    if rows.is_empty() {
        return Vec::new();
    }
    let layout = cx.layout;
    let mut named: BTreeSet<LaneTrack> = layout.lanes.iter().map(LaneDef::lane).collect();
    named.extend(layout.order.iter().map(|p| p.lane()));
    for o in &layout.overlays {
        named.insert(o.host_lane());
        named.extend(o.layers.iter().map(|l| LaneTrack { run: None, ..l.lane() }));
    }
    rows.retain(|t| named.contains(&t.lane()) || cx.groups.contains_key(&t.id));
    let apart = layout.apart();
    rows.sort_by(|a, b| lane_order(a, &apart).cmp(&lane_order(b, &apart)));
    let mut seen = BTreeSet::new();
    rows.into_iter().map(TrackInfo::lane).filter(|l| seen.insert(*l)).collect()
}

/// `tracks` that count time in the order their lanes show, each lane once: as `layout` orders them (TL-18), a lane it does not list
/// after the one before it by [lane_order]. A lane's settings in the layout never move it.
pub(crate) fn ordered<'a>(tracks: &'a [TrackInfo], layout: &LayoutOwned) -> Vec<&'a TrackInfo> {
    let apart = layout.apart();
    let mut order: Vec<&TrackInfo> = tracks.iter().filter(|t| t.counts_time).collect();
    order.sort_by(|a, b| lane_order(a, &apart).cmp(&lane_order(b, &apart)));
    let mut seen = BTreeSet::new();
    order.retain(|t| seen.insert(t.lane()));
    if layout.order.is_empty() {
        return order;
    }
    let by_lane: BTreeMap<LaneTrack, &TrackInfo> = order.iter().map(|t| (t.lane(), *t)).collect();
    let mut placed = BTreeSet::new();
    let set: Vec<LaneTrack> = layout
        .order
        .iter()
        .map(|p| p.lane())
        .filter(|l| by_lane.contains_key(l) && placed.insert(*l))
        .collect();
    let natural: Vec<LaneTrack> = order.iter().map(|t| t.lane()).collect();
    merged(&set, &natural).iter().filter_map(|l| by_lane.get(l).copied()).collect()
}

/// `first` with the lanes only `more` has, each after the lane before it in `more`.
pub(crate) fn merged(first: &[LaneTrack], more: &[LaneTrack]) -> Vec<LaneTrack> {
    let known: BTreeSet<LaneTrack> = first.iter().copied().collect();
    let mut lead = Vec::new();
    let mut follow: BTreeMap<LaneTrack, Vec<LaneTrack>> = BTreeMap::new();
    let mut last = None;
    for &l in more {
        if known.contains(&l) {
            last = Some(l);
        } else {
            last.map_or(&mut lead, |k| follow.entry(k).or_default()).push(l);
        }
    }
    let mut out = lead;
    for &l in first {
        out.push(l);
        out.extend(follow.remove(&l).unwrap_or_default());
    }
    out
}

/// The tracks whose items take a lane though only the graphs of their numbers are asked for: a person pinned it, or
/// another track's lane hangs under it.
fn needed(tracks: &[TrackInfo], cx: &Cx) -> BTreeSet<TrackId> {
    let split = |t: &TrackInfo| matches!(t.graph, Some(GraphInfo::Items { shown: false }));
    let mut out: BTreeSet<TrackId> = tracks.iter().filter(|t| split(t) && cx.pinned(t.lane())).map(|t| t.id).collect();
    if tracks.iter().any(split) {
        out.extend(
            tracks
                .iter()
                .filter(|t| !cx.hidden(t))
                .flat_map(|t| wanted(t, cx))
                .flatten()
                .map(|(track, _)| track),
        );
    }
    out
}

/// The tracks `layout` puts in another path group than their own (TL-18), and those with graphs of their numbers, whose
/// group is their own name, each with the path that puts them there. A number goes with its track.
fn regrouped(tracks: &[TrackInfo], layout: &LayoutOwned) -> BTreeMap<LaneTrack, TrackInfo> {
    let groups: BTreeMap<LaneTrack, &[String]> = layout
        .order
        .iter()
        .rev()
        .filter_map(|p| Some((p.lane(), p.group.as_ref()?.segments.as_slice())))
        .collect();
    if groups.is_empty() && tracks.iter().all(|t| t.graph.is_none()) {
        return BTreeMap::new();
    }
    let moved = |t: &TrackInfo| {
        let own = groups.get(&t.lane());
        let with = t.number_of().and_then(|of| groups.get(&of));
        let path: Vec<String> = match (own, with) {
            (Some(group), _) if t.number_of().is_some() => group.iter().chain(t.path.last()).cloned().collect(),
            (Some(group), _) | (None, Some(group)) => {
                let name = t.own_segments().saturating_sub(1);
                let path = t.grouped_path();
                group.iter().chain(path.get(name..).unwrap_or_default()).cloned().collect()
            }
            (None, None) if matches!(t.graph, Some(GraphInfo::Items { .. })) => t.grouped_path(),
            (None, None) => return None,
        };
        let graph = match t.graph {
            // moved out by a person: a lane like any other
            Some(GraphInfo::Number { .. }) if own.is_some() => None,
            Some(GraphInfo::Number { of, index, .. }) => {
                let under = with.map_or(t.own_segments(), |group| group.len() + 1);
                Some(GraphInfo::Number { of, index, under })
            }
            graph => graph,
        };
        Some((t.lane(), TrackInfo { path, graph, ..t.clone() }))
    };
    tracks.iter().filter_map(moved).collect()
}

/// The path group that holds the graphs of `t`'s track and the lane of its items, as `layout` has the track; none for a
/// lane that is not among them.
pub(crate) fn graph_home(t: &TrackInfo, layout: &LayoutOwned) -> Option<Vec<String>> {
    let track = match t.graph {
        Some(GraphInfo::Items { .. }) => t.lane(),
        Some(GraphInfo::Number { .. }) => t.number_of()?,
        Some(GraphInfo::Whole) | None => return None,
    };
    let own = t.own_segments().saturating_sub(1);
    let moved = layout.order.iter().find(|p| p.lane() == track).and_then(|p| p.group.as_ref());
    let around = moved.map_or(t.path.get(..own).unwrap_or_default(), |g| g.segments.as_slice());
    let path = t.grouped_path();
    let within = path.get(own..path.len().saturating_sub(1)).unwrap_or_default();
    Some(around.iter().chain(within).take(usize::from(layout.depth_max)).cloned().collect())
}

/// Where a lane sorts among the others.
type Order<'a> = (&'a [String], TrackId, Option<usize>, Option<ProjectId>, usize);

/// Where `t`'s lane sorts: path, then id, then a kept-apart project by `apart`'s order (never its id's own, random
/// bytes, TRK-21), the merged lane first; a number of a track's items right after the track, in the type's order.
pub(crate) fn lane_order<'a>(t: &'a TrackInfo, apart: &Apart) -> Order<'a> {
    let rank = t.project.map(|p| apart.rank(p).unwrap_or(usize::MAX));
    let (id, place) = match t.graph {
        Some(GraphInfo::Number { of, index, .. }) => (of, index + 1),
        _ => (t.id, 0),
    };
    (t.path.get(..t.own_segments()).unwrap_or(&t.path), id, rank, t.project, place)
}

/// The lane of `track` that a lane of `project` means when it names `track`: the same project's, else the merged one,
/// else the only one `shown`.
fn resolve(track: TrackId, project: Option<ProjectId>, shown: &BTreeSet<LaneTrack>) -> Option<LaneTrack> {
    let same = LaneTrack { track, project, run: None };
    let merged = LaneTrack::of(track);
    if shown.contains(&same) || shown.contains(&merged) {
        return Some(if shown.contains(&same) { same } else { merged });
    }
    let mut of = shown.range(merged..).take_while(|l| l.track == track);
    match (of.next(), of.next()) {
        (Some(only), None) => Some(*only),
        _ => None,
    }
}

fn lane_group(clock: ClockKey, main: bool, tracks: &[&TrackInfo], cx: &Cx) -> LaneGroup {
    let overlays = Overlays::new(tracks, cx);
    let tracks: Vec<&TrackInfo> = tracks.iter().copied().filter(|t| !overlays.taken.contains(&t.lane())).collect();
    let tree = Tree::new(&tracks, cx);
    let emit = Emit { tree: &tree, overlays: &overlays, cx };
    let mut out = LaneGroup { clock, main, pinned: Vec::new(), entries: Vec::new() };
    let roots: Vec<&TrackInfo> = tracks.iter().copied().filter(|t| !tree.host.contains_key(&t.lane())).collect();
    for t in roots.iter().filter(|t| cx.pinned(t.lane())) {
        emit.lane(t, Hang::ROOT, 0, &mut out.pinned);
    }
    for (i, g) in cx.layout.groups.iter().enumerate() {
        let members: Vec<&TrackInfo> = roots.iter().copied().filter(|t| cx.group(t.lane()) == Some(i)).collect();
        if members.is_empty() {
            continue;
        }
        let key = GroupKeyOwned::User { name: g.name.clone(), clock: (!main).then_some(clock), run: None };
        let collapsed = cx.layout.is_collapsed(&key);
        out.entries.push(Entry::Group {
            label: g.name.clone(),
            depth: 0,
            collapsed,
            members: emit.all(&members),
            key,
        });
        if !collapsed {
            emit.members(&members, &mut out.entries);
        }
    }
    let rest: Vec<&TrackInfo> = roots.into_iter().filter(|t| !cx.pinned(t.lane()) && cx.group(t.lane()).is_none()).collect();
    emit.by_prefix(&rest, Prefix::root(cx.layout.depth_max), Hang::ROOT, 0, &mut out.entries);
    out
}

/// The relation tree of one lane group: which lane each track hangs under, and what hangs under each.
struct Tree<'t> {
    host: BTreeMap<LaneTrack, Under>,
    /// In lane order, children before derived tracks
    kids: BTreeMap<LaneTrack, Vec<(&'t TrackInfo, Relation)>>,
}

impl<'t> Tree<'t> {
    fn new(tracks: &[&'t TrackInfo], cx: &Cx) -> Self {
        let shown: BTreeSet<LaneTrack> = tracks.iter().map(|t| t.lane()).collect();
        let mut host = BTreeMap::new();
        for t in tracks {
            let to = wanted(t, cx)
                .into_iter()
                .flatten()
                .filter_map(|(track, relation)| Some(Under { track: resolve(track, t.project, &shown)?, relation }))
                .find(|u| u.track != t.lane() && cx.group(t.lane()).is_none_or(|g| cx.group(u.track) == Some(g)));
            if let Some(u) = to {
                host.insert(t.lane(), u);
            }
        }
        break_cycles(&mut host);
        let mut kids: BTreeMap<LaneTrack, Vec<(&TrackInfo, Relation)>> = BTreeMap::new();
        for t in tracks {
            if let Some(u) = host.get(&t.lane()) {
                kids.entry(u.track).or_default().push((t, u.relation));
            }
        }
        for k in kids.values_mut() {
            k.sort_by_key(|(_, r)| *r);
        }
        Self { host, kids }
    }

    fn kids(&self, lane: LaneTrack) -> &[(&'t TrackInfo, Relation)] {
        self.kids.get(&lane).map_or(&[], Vec::as_slice)
    }
}

/// The tracks whose lanes `t` would hang under, the first shown one wins; none when the layout or a hint places it
/// by its path.
fn wanted(t: &TrackInfo, cx: &Cx) -> [Option<(TrackId, Relation)>; 2] {
    if cx.pinned(t.lane()) || cx.def(t.lane()).is_some_and(|l| l.detach) {
        return [None, None];
    }
    let under = |relation| move |track| (track, relation);
    match t.hints.place {
        // a hint this reader doesn't know says nothing
        PlaceHint::Auto | PlaceHint::Unknown(_) => [t.parent.map(under(Relation::Parent)), t.source.map(under(Relation::Source))],
        PlaceHint::ByPath => [None, None],
        // an Over hint whose layer was refused: a lane under its host
        PlaceHint::Beside(track) | PlaceHint::Over(track) => [Some(under(Relation::Source)(track)), None],
    }
}

/// Removes, from each cycle of `host`, the link of its lowest lane, which is then placed by its path.
fn break_cycles(host: &mut BTreeMap<LaneTrack, Under>) {
    let mut clear: BTreeSet<LaneTrack> = BTreeSet::new();
    let starts: Vec<LaneTrack> = host.keys().copied().collect();
    let mut path: Vec<LaneTrack> = Vec::new();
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
    /// Inside the fold of a track's graphs past the first ones
    more: bool,
}

impl Prefix {
    fn root(depth_max: u8) -> Self {
        Self { segment: 0, keys: Vec::new(), left: depth_max, more: false }
    }
}

/// What stands at one level of a path grouping.
enum Slot<'a> {
    Track(&'a TrackInfo),
    /// The tracks with the same next segment
    Group(String, Vec<&'a TrackInfo>),
    /// The graphs of a track's numbers past the first ones
    More(TrackId, Vec<&'a TrackInfo>),
}

/// `tracks` as they stand under `prefix`, each group at its first track.
fn slots<'a>(tracks: &[&'a TrackInfo], prefix: &Prefix) -> Vec<Slot<'a>> {
    let mut slots: Vec<Slot<'a>> = Vec::new();
    for &t in tracks {
        if let Some(of) = waits(t, prefix) {
            let found = slots.iter_mut().find_map(|s| match s {
                Slot::More(track, members) if *track == of => Some(members),
                _ => None,
            });
            match found {
                Some(members) => members.push(t),
                None => slots.push(Slot::More(of, vec![t])),
            }
            continue;
        }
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
    slots
}

/// The track whose graphs `t` waits under the fold of: a number past the first [GRAPHS_SHOWN_MAX], once the grouping is
/// at its track's name or makes no more levels.
fn waits(t: &TrackInfo, prefix: &Prefix) -> Option<TrackId> {
    match t.graph {
        Some(GraphInfo::Number { of, index, under }) => {
            (index >= GRAPHS_SHOWN_MAX && !prefix.more && (prefix.segment >= under || prefix.left == 0)).then_some(of)
        }
        _ => None,
    }
}

/// Places lanes of one lane group into entries.
struct Emit<'a, 't> {
    tree: &'a Tree<'t>,
    overlays: &'a Overlays,
    cx: &'a Cx<'a>,
}

impl Emit<'_, '_> {
    /// `t`'s lane at `depth` and what hangs under it.
    fn lane(&self, t: &TrackInfo, hang: Hang, depth: u8, out: &mut Vec<Entry>) {
        let kids = self.tree.kids(t.lane());
        let collapsed = !kids.is_empty() && self.cx.layout.is_collapsed(&GroupKeyOwned::Under { track: t.id });
        let cut = |r: Relation| collapsed || (r == Relation::Parent && hang.nest >= self.cx.layout.nest_max);
        let fold = (!kids.is_empty()).then(|| {
            let mut hidden = Vec::new();
            for (k, _) in kids.iter().filter(|(_, r)| cut(*r)) {
                self.subtree(k.lane(), &mut hidden);
            }
            Fold { collapsed, hidden }
        });
        out.push(Entry::Track {
            track: t.lane(),
            depth,
            across_px: self.cx.def(t.lane()).and_then(|l| l.size_px(self.cx.layout.arrangement.orientation)),
            under: hang.under,
            fold,
            over: self.overlays.layers.get(&t.lane()).cloned().unwrap_or_default(),
        });
        let depth = if hang.level < INDENT_MAX { depth.saturating_add(1) } else { depth };
        let level = hang.level.saturating_add(1);
        for (k, _) in kids.iter().filter(|(_, r)| *r == Relation::Parent && !cut(*r)) {
            let under = Some(Under { track: t.lane(), relation: Relation::Parent });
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
            more: false,
        };
        let under = Some(Under { track: t.lane(), relation: Relation::Source });
        self.by_prefix(&derived, prefix, Hang { under, level, nest: 0 }, depth, out);
    }

    /// The lanes of `tracks`, the members of a group a person made: one after the other, a track's graphs in the group of
    /// its name.
    fn members(&self, tracks: &[&TrackInfo], out: &mut Vec<Entry>) {
        // one a person put in the group by itself stands alone in it
        let of = |t: &TrackInfo| match t.graph {
            Some(GraphInfo::Items { .. }) => Some(t.lane()),
            _ => t.number_of().filter(|_| !self.cx.def(t.lane()).is_some_and(|d| d.detach)),
        };
        let mut done = BTreeSet::new();
        for &first in tracks {
            let Some(track) = of(first) else {
                self.lane(first, Hang::ROOT, 1, out);
                continue;
            };
            if !done.insert(track) {
                continue;
            }
            let graphs: Vec<&TrackInfo> = tracks.iter().copied().filter(|t| of(t) == Some(track)).collect();
            // an items' lane has the track's name twice in its path, a number the track's segments before its own
            let named = if first.number_of().is_some() {
                first.own_segments()
            } else {
                first.path.len().saturating_sub(1)
            };
            let segment = named.saturating_sub(1);
            let prefix = Prefix {
                segment,
                keys: first.path.iter().take(segment).cloned().collect(),
                left: self.cx.layout.depth_max.max(1),
                more: false,
            };
            self.by_prefix(&graphs, prefix, Hang::ROOT, 1, out);
        }
    }

    /// Lanes for `tracks`, which share the path segments before `prefix.segment`: a group per next segment while
    /// levels are left, in the order of each group's first track. A track's graphs past the first ones are a group too.
    fn by_prefix(&self, tracks: &[&TrackInfo], mut prefix: Prefix, hang: Hang, depth: u8, out: &mut Vec<Entry>) {
        for slot in slots(tracks, &prefix) {
            match slot {
                Slot::Track(t) => self.lane(t, hang, depth, out),
                Slot::Group(segment, members) => {
                    prefix.keys.push(segment.clone());
                    let key = GroupKeyOwned::Path { segments: prefix.keys.clone() };
                    let inner = Prefix {
                        segment: prefix.segment + 1,
                        keys: prefix.keys.clone(),
                        left: prefix.left.saturating_sub(1),
                        more: prefix.more,
                    };
                    self.group((key, segment), (&members, inner), (hang, depth), out);
                    prefix.keys.pop();
                }
                Slot::More(track, members) => {
                    let label = match members.len() {
                        1 => "1 more field".to_owned(),
                        n => format!("{n} more fields"),
                    };
                    let inner = Prefix {
                        segment: prefix.segment,
                        keys: prefix.keys.clone(),
                        left: prefix.left,
                        more: true,
                    };
                    self.group((GroupKeyOwned::MoreFields { track }, label), (&members, inner), (hang, depth), out);
                }
            }
        }
    }

    /// The header of group `key` and, unless it is folded, the lanes of `members` under it.
    fn group(
        &self,
        (key, label): (GroupKeyOwned, String),
        (members, inner): (&[&TrackInfo], Prefix),
        (hang, depth): (Hang, u8),
        out: &mut Vec<Entry>,
    ) {
        let collapsed = self.cx.layout.is_collapsed(&key);
        out.push(Entry::Group { key, label, depth, collapsed, members: self.all(members) });
        if !collapsed {
            self.by_prefix(members, inner, hang, depth.saturating_add(1), out);
        }
    }

    /// The lanes of `tracks` and everything hanging under them.
    fn all(&self, tracks: &[&TrackInfo]) -> Vec<LaneTrack> {
        let mut out = Vec::new();
        for t in tracks {
            self.subtree(t.lane(), &mut out);
        }
        out
    }

    /// `lane`, the lanes drawn over it and everything hanging under it.
    fn subtree(&self, lane: LaneTrack, out: &mut Vec<LaneTrack>) {
        out.push(lane);
        if let Some(layers) = self.overlays.layers.get(&lane) {
            for l in layers {
                if l.lane() != lane && !out.contains(&l.lane()) {
                    out.push(l.lane());
                }
            }
        }
        for (k, _) in self.tree.kids(lane) {
            self.subtree(k.lane(), out);
        }
    }
}

/// Why a layer can't be drawn over a lane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerRefused {
    /// The host is not a shown track, or is drawn as a layer of another lane.
    Host(TrackId),
    /// The layer's track is not a shown track.
    NotShown(TrackId),
    /// The layer's track is on another lane group's time axis than the host.
    OtherAxis(TrackId),
    /// The host at its own current pointer: its lane draws it already.
    Itself,
    /// The lane draws this layer already.
    Twice,
    /// The layer's track is drawn over another lane, or other tracks are drawn over its own.
    Taken(TrackId),
    /// The lane draws [LAYERS_MAX] layers already.
    Full,
    /// The layer's values are of a third type: a lane draws at most [SCALES_MAX] value ranges.
    ThirdScale(TrackId),
    /// The host or the layer graphs a number of a track's items (TRK-9): such a lane draws alone.
    Graph(TrackId),
    /// The host's or the layer's track counts the rows of a table and no time: it has no lane (DATA-2).
    Rows(TrackId),
}

impl fmt::Display for LayerRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Host(t) => write!(f, "track {:016x} shows no lane to draw over", t.0),
            Self::NotShown(t) => write!(f, "track {:016x} is not shown", t.0),
            Self::OtherAxis(t) => write!(f, "track {:016x} is on another time axis", t.0),
            Self::Itself => write!(f, "a lane draws its own track already"),
            Self::Twice => write!(f, "the lane draws this layer already"),
            Self::Taken(t) => write!(f, "track {:016x} is in another overlay", t.0),
            Self::Full => write!(f, "a lane draws at most {LAYERS_MAX} layers"),
            Self::ThirdScale(t) => write!(f, "track {:016x} would need a third value range", t.0),
            Self::Graph(_) => write!(f, "a graph of a track's numbers draws alone; show the track as items to overlay it"),
            Self::Rows(_) => f.write_str(ROWS_NOT_TIME),
        }
    }
}

impl std::error::Error for LayerRefused {}

/// Draws `layer` over lane `host`, on top of the layers it draws now, and writes the overlay into `layout`.
///
/// A [TrackId] names its merged lane. The layer may be another project's lane of any track: a comparison of two
/// projects. `tracks`, `reference` and `has_path` are what [build] takes. The overlay is written only where it differs from
/// what the producers' hints give the host, so an untouched layout stays empty.
pub fn add_layer(
    layout: &mut LayoutOwned,
    tracks: &[TrackInfo],
    reference: ClockKey,
    has_path: impl Fn(ClockKey, ClockKey) -> bool,
    host: impl Into<LaneTrack>,
    layer: LayerRef,
) -> Result<(), LayerRefused> {
    let host = host.into();
    let is_rows = |lane: LaneTrack| tracks.iter().any(|t| !t.counts_time && t.lane() == lane);
    if let Some(l) = [host, layer.lane()].into_iter().find(|l| is_rows(LaneTrack { run: None, ..*l })) {
        return Err(LayerRefused::Rows(l.track));
    }
    let (layers, hinted) = {
        let cx = Cx::new(layout);
        let axis = |c: ClockKey| if c == reference || has_path(c, reference) { reference } else { c };
        let shown: BTreeMap<LaneTrack, &TrackInfo> =
            ordered(tracks, layout).into_iter().filter(|t| !cx.hidden(t)).map(|t| (t.lane(), t)).collect();
        let h = *shown.get(&host).ok_or(LayerRefused::Host(host.track))?;
        let on_axis = axis(h.clock);
        let group: Vec<&TrackInfo> = ordered(tracks, layout)
            .into_iter()
            .filter(|t| shown.contains_key(&t.lane()) && axis(t.clock) == on_axis)
            .collect();
        let overlays = Overlays::new(&group, &cx);
        if overlays.taken.contains(&host) {
            return Err(LayerRefused::Host(host.track));
        }
        let mut layers = overlays.layers.get(&host).cloned().unwrap_or_default();
        let info = |l: LaneTrack| match shown.get(&LaneTrack { run: None, ..l }) {
            None => Err(LayerRefused::NotShown(l.track)),
            Some(i) if axis(i.clock) != on_axis => Err(LayerRefused::OtherAxis(l.track)),
            Some(i) => Ok(*i),
        };
        overlays.check(h, &layers, layer, info)?;
        layers.push(layer);
        (layers, hinted(&group, &cx, host))
    };
    set_overlay(layout, host, layers, &hinted);
    Ok(())
}

/// Takes `layer` out of lane `host`, whether a person or a hint put it there; its lane comes back. True when that
/// changed the layout.
pub fn remove_layer(layout: &mut LayoutOwned, tracks: &[TrackInfo], host: impl Into<LaneTrack>, layer: LayerRef) -> bool {
    let host = host.into();
    let (layers, hinted) = {
        let cx = Cx::new(layout);
        let order = ordered(tracks, layout);
        let hinted = hinted(&order, &cx, host);
        let mut layers = layout.overlay_of(host).map_or_else(|| hinted.clone(), |o| o.layers.clone());
        let before = layers.len();
        layers.retain(|l| *l != layer);
        if layers.len() == before {
            return false;
        }
        (layers, hinted)
    };
    set_overlay(layout, host, layers, &hinted);
    true
}

/// Writes `layers` as `host`'s overlay in `layout`, in the place of the first one it had; none when they are what
/// the hints give.
fn set_overlay(layout: &mut LayoutOwned, host: LaneTrack, layers: Vec<LayerRef>, hinted: &[LayerRef]) {
    let at = layout.overlays.iter().position(|o| o.host_lane() == host).unwrap_or(layout.overlays.len());
    layout.overlays.retain(|o| o.host_lane() != host);
    if layers != hinted {
        let def = OverlayDefOwned { host: host.track, layers, host_project: host.project };
        layout.overlays.insert(at.min(layout.overlays.len()), def);
    }
}

/// The layers the producers' `Over` hints give lane `host`, in lane order: tracks a person pinned or detached say
/// nothing.
fn hinted(tracks: &[&TrackInfo], cx: &Cx, host: LaneTrack) -> Vec<LayerRef> {
    let shown: BTreeSet<LaneTrack> = tracks.iter().map(|t| t.lane()).collect();
    tracks
        .iter()
        .filter(|t| hint_counts(t, cx) && over(t, &shown) == Some(host))
        .map(|t| LayerRef::of(t.lane()))
        .collect()
}

/// The lane `t`'s `Over` hint names among `shown`; none for another hint.
fn over(t: &TrackInfo, shown: &BTreeSet<LaneTrack>) -> Option<LaneTrack> {
    match t.hints.place {
        PlaceHint::Over(host) => resolve(host, t.project, shown),
        PlaceHint::Auto | PlaceHint::ByPath | PlaceHint::Beside(_) | PlaceHint::Unknown(_) => None,
    }
}

/// Whether `t`'s `Over` hint counts: not on its own lane, not pinned or detached by a person.
fn hint_counts(t: &TrackInfo, cx: &Cx) -> bool {
    t.hints.place != PlaceHint::Over(t.id) && !cx.pinned(t.lane()) && !cx.def(t.lane()).is_some_and(|l| l.detach)
}

/// The overlays of one lane group: the layers each host draws, and the lanes drawn as layers.
#[derive(Default)]
struct Overlays {
    layers: BTreeMap<LaneTrack, Vec<LayerRef>>,
    /// Lanes drawn over another lane, with no lane of their own
    taken: BTreeSet<LaneTrack>,
}

impl Overlays {
    /// The layout's overlays first, in its order, then the hinted ones by host; a layer that can't be drawn is left
    /// out.
    fn new(tracks: &[&TrackInfo], cx: &Cx) -> Self {
        let mut out = Self::default();
        let by_lane: BTreeMap<LaneTrack, &TrackInfo> = tracks.iter().map(|t| (t.lane(), *t)).collect();
        let shown: BTreeSet<LaneTrack> = by_lane.keys().copied().collect();
        let mut hints: BTreeMap<LaneTrack, Vec<LayerRef>> = BTreeMap::new();
        for t in tracks {
            if let Some(host) = over(t, &shown)
                && hint_counts(t, cx)
                && cx.layout.overlay_of(host).is_none()
            {
                hints.entry(host).or_default().push(LayerRef::of(t.lane()));
            }
        }
        if hints.is_empty() && cx.layout.overlays.is_empty() {
            return out;
        }
        let info = |l: LaneTrack| by_lane.get(&LaneTrack { run: None, ..l }).copied().ok_or(LayerRefused::NotShown(l.track));
        let made = cx.layout.overlays.iter().map(|o| (o.host_lane(), o.layers.as_slice()));
        for (host, layers) in made.chain(hints.iter().map(|(h, l)| (*h, l.as_slice()))) {
            let Some(h) = by_lane.get(&host).copied() else { continue };
            if out.taken.contains(&host) || out.layers.contains_key(&host) {
                continue;
            }
            let mut kept: Vec<LayerRef> = Vec::new();
            for &l in layers {
                if out.check(h, &kept, l, info).is_ok() {
                    if l.lane() != host {
                        out.taken.insert(l.lane());
                    }
                    kept.push(l);
                }
            }
            if !kept.is_empty() {
                out.layers.insert(host, kept);
            }
        }
        out
    }

    /// Whether `layer` can be drawn over `host`'s lane on top of `kept`; `info` finds a shown lane of the lane group.
    fn check<'t>(
        &self,
        host: &TrackInfo,
        kept: &[LayerRef],
        layer: LayerRef,
        info: impl Fn(LaneTrack) -> Result<&'t TrackInfo, LayerRefused>,
    ) -> Result<(), LayerRefused> {
        let lane = layer.lane();
        if lane == host.lane() && layer.run.is_none() {
            return Err(LayerRefused::Itself);
        }
        if kept.contains(&layer) {
            return Err(LayerRefused::Twice);
        }
        let t = info(lane)?;
        if lane != host.lane() && (self.taken.contains(&lane) || self.layers.contains_key(&lane)) {
            return Err(LayerRefused::Taken(layer.track));
        }
        if let Some(graph) = [host, t].into_iter().find(|i| i.graph.is_some()) {
            return Err(LayerRefused::Graph(graph.id));
        }
        if kept.len() >= LAYERS_MAX {
            return Err(LayerRefused::Full);
        }
        let mut scales: Vec<&ValueType> = host.values.iter().collect();
        for k in kept {
            if let Some(v) = info(k.lane()).ok().and_then(|i| i.values.as_ref())
                && !scales.contains(&v)
            {
                scales.push(v);
            }
        }
        if let Some(v) = &t.values
            && !scales.contains(&v)
            && scales.len() >= SCALES_MAX
        {
            return Err(LayerRefused::ThirdScale(layer.track));
        }
        Ok(())
    }
}

/// How many leading segments `a` and `b` share.
fn shared(a: &[String], b: &[String]) -> usize {
    a.iter().zip(b).take_while(|(x, y)| x == y).count()
}

/// The layout with its lane settings by lane and group membership by track.
struct Cx<'a> {
    layout: &'a LayoutOwned,
    /// Each lane's first setting
    defs: BTreeMap<LaneTrack, LaneDef>,
    /// The first group a person made that names each track
    groups: BTreeMap<TrackId, usize>,
}

impl<'a> Cx<'a> {
    fn new(layout: &'a LayoutOwned) -> Self {
        let mut defs = BTreeMap::new();
        for l in &layout.lanes {
            defs.entry(l.lane()).or_insert(*l);
        }
        let mut groups = BTreeMap::new();
        for (i, g) in layout.groups.iter().enumerate() {
            for t in &g.members {
                groups.entry(*t).or_insert(i);
            }
        }
        Self { layout, defs, groups }
    }

    /// As [Self::new], the numbers of `tracks`' items in the group of their track until a person takes one out
    /// ([LaneDef::detach]).
    fn with_graphs(layout: &'a LayoutOwned, tracks: &[TrackInfo]) -> Self {
        let mut cx = Self::new(layout);
        for t in tracks {
            if let Some(of) = t.number_of()
                && let Some(&group) = cx.groups.get(&of.track)
                && !cx.def(t.lane()).is_some_and(|d| d.detach)
            {
                cx.groups.entry(t.id).or_insert(group);
            }
        }
        cx
    }

    fn def(&self, lane: LaneTrack) -> Option<&LaneDef> {
        self.defs.get(&lane)
    }

    fn hidden(&self, t: &TrackInfo) -> bool {
        crate::layout::hides(self.def(t.lane()), &t.hints)
    }

    fn pinned(&self, lane: LaneTrack) -> bool {
        self.def(lane).is_some_and(|l| l.pinned)
    }

    /// The group a person made that holds `lane`'s track; none for a pinned lane.
    fn group(&self, lane: LaneTrack) -> Option<usize> {
        if self.pinned(lane) {
            None
        } else {
            self.groups.get(&lane.track).copied()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{GroupDefOwned, LanePlaceOwned};

    const HOST: ClockKey = ClockKey(1);
    const ROWS: ClockKey = ClockKey(2);

    fn info(id: u64, path: &str, clock: ClockKey) -> TrackInfo {
        let path = path.split('.').map(str::to_owned).collect();
        TrackInfo {
            counts_time: clock != ROWS,
            ..TrackInfo::new(TrackId(id), path, clock)
        }
    }

    fn built(tracks: &[TrackInfo], layout: &LayoutOwned) -> Lanes {
        build(tracks, layout, HOST, |from, to| from == to)
    }

    /// Two recordings and two columns of a table (DATA-2), one of them hinted into a recording's lane.
    fn beside_a_table() -> (Vec<TrackInfo>, Vec<TrackInfo>) {
        let recorded = vec![info(1, "rx.level", HOST), info(2, "rx.mode", HOST)];
        let mut gain = info(3, "gain", ROWS);
        gain.hints.place = PlaceHint::Over(TrackId(1));
        let mut all = vec![gain, info(4, "note", ROWS)];
        all.extend(recorded.iter().cloned());
        (recorded, all)
    }

    #[test]
    fn a_table_changes_no_lane_of_the_recordings_beside_it() {
        let (recorded, all) = beside_a_table();
        let layout = LayoutOwned::new("v");
        assert_eq!(built(&all, &layout), built(&recorded, &layout));
        let tables = all.get(..2).expect("the two columns");
        assert_eq!(built(tables, &layout), Lanes::default(), "a table alone has no group of its own");
    }

    #[test]
    fn a_layout_that_names_rows_gives_them_no_lane_and_lists_them() {
        let (recorded, all) = beside_a_table();
        let column = LaneTrack::of(TrackId(3));
        let layer = LayerRef::of(column);
        type Edit<'a> = &'a dyn Fn(&mut LayoutOwned);
        let ways: [(&str, Edit<'_>); 5] = [
            ("lane", &|l| l.lane_mut(column).pinned = true),
            ("order", &|l| l.order.push(LanePlaceOwned { track: column.track, project: None, group: None })),
            ("group", &|l| {
                l.groups.push(GroupDefOwned {
                    name: "g".to_owned(),
                    members: vec![column.track],
                    views: Vec::new(),
                });
            }),
            ("host", &|l| set_overlay(l, column, vec![LayerRef::of(LaneTrack::of(TrackId(1)))], &[])),
            ("layer", &|l| set_overlay(l, LaneTrack::of(TrackId(1)), vec![layer], &[])),
        ];
        for (way, edit) in ways {
            let mut layout = LayoutOwned::new("v");
            edit(&mut layout);
            let lanes = built(&all, &layout);
            assert_eq!(lanes.rows, [column], "{way}");
            assert_eq!(Lanes { rows: Vec::new(), ..lanes }, built(&recorded, &layout), "{way}");
        }
        let mut hidden = LayoutOwned::new("v");
        hidden.lane_mut(column).hidden = true;
        let lanes = built(&all, &hidden);
        assert_eq!((lanes.rows, lanes.hidden), (vec![], vec![]), "what a person hid is not spoken of");
    }

    #[test]
    fn rows_are_drawn_over_no_lane_and_no_lane_over_them() {
        let (_, all) = beside_a_table();
        let mut layout = LayoutOwned::new("v");
        let mut add = |host: u64, layer: u64| {
            let layer = LayerRef::of(LaneTrack::of(TrackId(layer)));
            add_layer(&mut layout, &all, HOST, |from, to| from == to, TrackId(host), layer)
        };
        assert_eq!(add(1, 3), Err(LayerRefused::Rows(TrackId(3))));
        assert_eq!(add(4, 1), Err(LayerRefused::Rows(TrackId(4))));
        assert_eq!(LayerRefused::Rows(TrackId(4)).to_string(), ROWS_NOT_TIME);
        assert_eq!(layout, LayoutOwned::new("v"));
    }

    /// Two projects kept apart whose ids sort the other way than they were attached: the lane order follows
    /// `apart`'s attach order, never the ids' own random bytes (TRK-21).
    #[test]
    fn ordered_ties_break_by_attach_order_not_project_id() {
        let track = TrackId(1);
        let (first, second) = (ProjectId([9; 16]), ProjectId([1; 16]));
        assert!(second < first, "the second attached must sort first by raw id for this test to matter");
        let mut layout = LayoutOwned::new("v");
        layout.set_apart(first, true);
        layout.set_apart(second, true);

        let mut a = TrackInfo::new(track, vec!["t".to_owned()], ClockKey(0));
        a.project = Some(first);
        let mut b = TrackInfo::new(track, vec!["t".to_owned()], ClockKey(0));
        b.project = Some(second);

        let order: Vec<Option<ProjectId>> = ordered(&[b, a], &layout).into_iter().map(|t| t.project).collect();
        assert_eq!(order, [Some(first), Some(second)], "attach order wins over the id's own bytes");
    }
}
