//! Which lanes derive from which (TL-240), and the lines a hovered head draws to its sources and its derived lanes.
//!
//! A derived track is one a run wrote from inputs: the run's record names each track it read
//! ([RunRecord::inputs](eventfull_core::RunRecord)), the source of truth for the relation. [Lineage::reread] takes the
//! inputs of every run a catalogued track shows, its shown layers and the run its facts come from. A host names more
//! with [Lineage::name], a relation it knows before any run records it (a recipe that derives one track from
//! another). A run that read only a range of its input records it: [Lineage::spans] has the ranges of a relation
//! every run of it read so, and its [Link] says it is a span relation.
//!
//! [links] lays out the lines of a hovered slot over an [Arrangement]: one per source and one per derived lane, from
//! an anchor near the head's outer edge to the other head's. A lane scrolled away ends its line at the edge of the
//! lanes' heads it lies past, for the painter to name it there. A track in no slot draws no line.

use std::collections::{BTreeMap, BTreeSet};

use eventfull_core::{ClockSpan, InputReadOwned, RunId, TrackId, TrackReadOwned};
use eventfull_store::{ClockNames, LaneTrack, Store, Tracks};

use crate::Orientation;
use crate::arrange::{Area, Arrangement, Slot, SlotKind};

/// From a head's outer edge to its anchor, in points.
pub const ANCHOR_INSET_PX: f32 = 6.0;

/// Which tracks derive from which: recorded by runs, or named by the host.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lineage {
    /// The sources of each derived track, as runs recorded them, in the order read.
    recorded: BTreeMap<TrackId, Vec<TrackId>>,
    /// The sources the host named for each derived track.
    named: BTreeMap<TrackId, Vec<TrackId>>,
    /// The ranges of a source a derived track's runs read, by (derived, source), each once: only where every run
    /// read a range of it.
    spans: BTreeMap<(TrackId, TrackId), Vec<(RunId, ClockSpan)>>,
}

impl Lineage {
    /// Reads again what the runs of `store` recorded, for each track in `tracks`: the inputs of the runs of its shown
    /// layers and of the run its facts come from. A run whose record does not read is left out. The host's names
    /// stay.
    pub fn reread(&mut self, store: &Store, tracks: &Tracks) {
        let layers = store.all_layers();
        let names = tracks.clock_graph().names();
        let mut inputs: BTreeMap<RunId, Vec<ReadOf>> = BTreeMap::new();
        let mut recorded: BTreeMap<TrackId, Vec<TrackId>> = BTreeMap::new();
        let mut spans: BTreeMap<(TrackId, TrackId), Vec<(RunId, ClockSpan)>> = BTreeMap::new();
        let mut whole: BTreeSet<(TrackId, TrackId)> = BTreeSet::new();
        for facts in tracks.stored_tracks() {
            let shown = layers.get(&facts.id).into_iter().flatten().filter(|l| l.hidden_by.is_none()).map(|l| l.run);
            let runs: BTreeSet<RunId> = shown.chain([facts.run]).collect();
            for run in runs {
                let read = inputs.entry(run).or_insert_with(|| read_by(store, names, run));
                for &(source, of, range) in read.iter().filter(|(s, ..)| *s != facts.id) {
                    let into = recorded.entry(facts.id).or_default();
                    if !into.contains(&source) {
                        into.push(source);
                    }
                    let pair = (facts.id, source);
                    match range {
                        None => _ = whole.insert(pair),
                        Some(r) => {
                            let into = spans.entry(pair).or_default();
                            if !into.contains(&(of, r)) {
                                into.push((of, r));
                            }
                        }
                    }
                }
            }
        }
        spans.retain(|pair, _| !whole.contains(pair));
        self.recorded = recorded;
        self.spans = spans;
    }

    /// Names `sources` as what `derived` derives from, in place of what the host named for it before; none drops the
    /// host's names for it. What the runs recorded stays.
    pub fn name(&mut self, derived: TrackId, sources: Vec<TrackId>) {
        if sources.is_empty() {
            self.named.remove(&derived);
        } else {
            self.named.insert(derived, sources);
        }
    }

    /// What `derived` derives from: what its runs recorded, then what the host named, each once.
    pub fn sources(&self, derived: TrackId) -> Vec<TrackId> {
        let mut out: Vec<TrackId> = Vec::new();
        let all = self.recorded.get(&derived).into_iter().chain(self.named.get(&derived)).flatten();
        for &s in all {
            if s != derived && !out.contains(&s) {
                out.push(s);
            }
        }
        out
    }

    /// The tracks that derive from `source`, in order of id, each once.
    pub fn derived(&self, source: TrackId) -> Vec<TrackId> {
        let all = self.recorded.iter().chain(&self.named);
        let set: BTreeSet<TrackId> = all.filter(|(d, s)| **d != source && s.contains(&source)).map(|(d, _)| *d).collect();
        set.into_iter().collect()
    }

    /// The ranges of `source` that `derived` read, each with the run it was read of and on that run's clock by its name
    /// ([ClockNames]), when every run of `derived` that read it
    /// recorded a range; empty when one read all of it, or the relation is only named.
    pub fn spans(&self, derived: TrackId, source: TrackId) -> &[(RunId, ClockSpan)] {
        self.spans.get(&(derived, source)).map_or(&[], Vec::as_slice)
    }

    /// Whether no track derives from another.
    pub fn is_empty(&self) -> bool {
        self.recorded.is_empty() && self.named.is_empty()
    }
}

/// A track a run read, the run it was read of, and the range read.
type ReadOf = (TrackId, RunId, Option<ClockSpan>);

/// The tracks run `run` of `store` read, each range on its clock's name in `names`; none when its record does not read.
fn read_by(store: &Store, names: &ClockNames, run: RunId) -> Vec<ReadOf> {
    let Ok(record) = store.run_record(run) else { return Vec::new() };
    let of = |i: &InputReadOwned| {
        let from = i.run;
        let read = |t: &TrackReadOwned| (t.identity.id(), from, t.range.map(|r| names.span(from, r)));
        i.tracks.iter().map(read).collect::<Vec<_>>()
    };
    record.inputs.iter().flat_map(of).collect()
}

/// What the lane at a link's far end is to the lane hovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// A track the hovered lane derives from.
    Source,
    /// A track that derives from the hovered lane.
    Derived,
}

/// Where a link's far end lies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum End {
    /// At the anchor of a head.
    Head {
        /// The head's slot, an index into [Arrangement::slots].
        slot: usize,
        /// Its anchor.
        at: (f32, f32),
    },
    /// The lane is scrolled away before the lanes' heads: the line ends at this point of their near edge.
    Before((f32, f32)),
    /// The lane is scrolled away past the lanes' heads: the line ends at this point of their far edge.
    After((f32, f32)),
}

impl End {
    /// The point the line ends at.
    pub fn at(&self) -> (f32, f32) {
        match *self {
            Self::Head { at, .. } | Self::Before(at) | Self::After(at) => at,
        }
    }
}

/// A line from a hovered head to a lane it derives from, or that derives from it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Link {
    /// The hovered lane the line starts at.
    pub hovered: LaneTrack,
    /// The track at the far end.
    pub other: TrackId,
    /// What it is to the hovered lane.
    pub role: Role,
    /// The hovered head's anchor.
    pub from: (f32, f32),
    /// The far end.
    pub to: End,
    /// The derived track of the two read only ranges of the source ([Lineage::spans]).
    pub span: bool,
}

/// A head's anchor: [ANCHOR_INSET_PX] in from its outer edge, the left one where time runs across, the top one where
/// it runs down, at its middle the other way.
pub fn anchor(o: Orientation, head: &Area) -> (f32, f32) {
    match o {
        Orientation::Horizontal => (head.x0 + ANCHOR_INSET_PX, f32::midpoint(head.y0, head.y1)),
        Orientation::Vertical => (f32::midpoint(head.x0, head.x1), head.y0 + ANCHOR_INSET_PX),
    }
}

/// The lines of slot `hovered` of `a`, as `lineage` has them.
///
/// One runs to each source of its tracks, then one from each lane that derives from them. A track in no lane, or only
/// in the hovered one, draws none; an open group's row draws none.
pub fn links(a: &Arrangement, hovered: usize, lineage: &Lineage) -> Vec<Link> {
    let Some(slot) = a.slots.get(hovered) else {
        return Vec::new();
    };
    let from = anchor(a.orientation, &slot.head);
    let mut out = Vec::new();
    for &lane in shown(slot) {
        let others = lineage.sources(lane.track).into_iter().map(|t| (t, Role::Source));
        let others = others.chain(lineage.derived(lane.track).into_iter().map(|t| (t, Role::Derived)));
        for (other, role) in others {
            let mut holding = a
                .slots
                .iter()
                .enumerate()
                .filter(|(i, s)| *i != hovered && shown(s).iter().any(|t| t.track == other));
            // the track's own lane before a folded group holding it
            let Some((i, s)) = holding.clone().find(|(_, s)| s.track().is_some()).or_else(|| holding.next()) else {
                continue;
            };
            let to = end(a, i, s);
            if !out.iter().any(|l: &Link| l.other == other && l.role == role) {
                let (derived, source) = match role {
                    Role::Source => (lane.track, other),
                    Role::Derived => (other, lane.track),
                };
                let span = !lineage.spans(derived, source).is_empty();
                out.push(Link { hovered: lane, other, role, from, to, span });
            }
        }
    }
    out
}

/// The lanes `slot` stands for: its own, a folded group's members; none for an open group's row, whose members have
/// lanes of their own.
fn shown(slot: &Slot) -> &[LaneTrack] {
    match &slot.kind {
        SlotKind::Group { collapsed: false, .. } => &[],
        _ => slot.tracks(),
    }
}

/// Where a line to `slot`, slot `i` of `a`, ends: its head's anchor where the head shows, else the edge of the lanes'
/// heads it is scrolled past, across from the anchor.
fn end(a: &Arrangement, i: usize, slot: &Slot) -> End {
    let at @ (x, y) = anchor(a.orientation, &slot.head);
    let h = &a.heads;
    let (at_across, near, far) = match a.orientation {
        Orientation::Horizontal => (y, h.y0, h.y1),
        Orientation::Vertical => (x, h.x0, h.x1),
    };
    let edge = |c: f32| match a.orientation {
        Orientation::Horizontal => (x, c),
        Orientation::Vertical => (c, y),
    };
    if slot.pinned || (near..=far).contains(&at_across) {
        End::Head { slot: i, at }
    } else if at_across < near {
        End::Before(edge(near))
    } else {
        End::After(edge(far))
    }
}
