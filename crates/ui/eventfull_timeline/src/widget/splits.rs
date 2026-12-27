//! Which tracks open into graphs of the numbers in their items (TRK-9), found from their types and the layout alone: no
//! item is read for it, and the store keeps one track.
//!
//! A track stays in one lane where a graph could not stand for it: a decoder of the host's shows its items, it is drawn
//! over another track or under one, it draws as icons or packet rows, it is hidden, or a person asked for its items.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{PlaceHint, RunId, ShownHint, TrackId};
use eventfull_store::describe::Described;
use eventfull_store::{LaneTrack, SplitTrack, Store, TrackFacts, TrackShape, Tracks};
use eventfull_view::decode::{Decoders, GraphFields};
use eventfull_view::icons::LaneForm;
use eventfull_view::numbers::LaneNumbers;
use eventfull_view::packets::LaneLook;
use eventfull_view::{LaneDef, LayoutOwned};
use ww_tape::TrackDefOwned;

use crate::lane::layout::DecodersRef;
use crate::lane::reads::Readers;

/// The numbers in the items of track `def`, of a run `described`, that draw as graphs; none where a decoder of the host's
/// shows the items its own way.
pub(crate) fn graphs_of(decoders: &Decoders, (def, described): (&TrackDefOwned, &Described)) -> GraphFields {
    if eventfull_view::clips::is_clip_track(def) || decoders.per_run(&def.items, described) {
        return GraphFields::default();
    }
    decoders.for_described_def(def, described).graphs()
}

/// The numbers a track's items hold, as its lane's menu tells them apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct HeldNumbers {
    pub shape: NumberShape,
    pub counters: HeldCounters,
}

/// Where the numbers are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum NumberShape {
    /// None a graph could draw.
    #[default]
    None,
    /// Each item is a number.
    One,
    /// Fields of an item are numbers.
    Fields,
}

/// How many of the numbers only count items.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum HeldCounters {
    #[default]
    None,
    Some,
    All,
}

impl From<&GraphFields> for HeldNumbers {
    fn from(graphs: &GraphFields) -> Self {
        Self {
            shape: match graphs {
                g if g.is_empty() => NumberShape::None,
                g if g.is_number() => NumberShape::One,
                _ => NumberShape::Fields,
            },
            counters: match (graphs.counters.is_empty(), graphs.paths.is_empty()) {
                (true, _) => HeldCounters::None,
                (false, false) => HeldCounters::Some,
                (false, true) => HeldCounters::All,
            },
        }
    }
}

/// What a layout says of one lane, as far as graphs go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LaneSays {
    lane: LaneTrack,
    numbers: LaneNumbers,
    hidden: bool,
    /// It draws in a way that shows each item: icons or packet rows.
    whole: bool,
    /// Its graphs take in the numbers that only count items.
    counters: bool,
}

impl LaneSays {
    fn of(def: &LaneDef) -> Self {
        Self {
            lane: def.lane(),
            numbers: def.numbers,
            hidden: def.hidden,
            whole: def.form == LaneForm::Icons || def.look == LaneLook::Packets,
            counters: def.counters,
        }
    }
}

/// The lanes `layout` draws in one lane with others.
fn overlaid(layout: &LayoutOwned) -> impl Iterator<Item = LaneTrack> + '_ {
    let some = layout.overlays.iter().filter(|o| !o.layers.is_empty());
    some.flat_map(|o| core::iter::once(o.host_lane()).chain(o.layers.iter().map(|l| LaneTrack { run: None, ..l.lane() })))
}

/// The tracks of a timeline with the numbers of their items as lanes, kept from frame to frame.
#[derive(Default)]
pub(super) struct Splits {
    decoders: Option<DecodersRef>,
    /// What the layout says of every track.
    numbers: LaneNumbers,
    lanes: Vec<LaneSays>,
    overlaid: Vec<LaneTrack>,
    /// The one lane shown, if one is shown alone.
    alone: Option<LaneTrack>,
    /// One of those above changed since [Self::follow].
    due: bool,
    /// The numbers of each track asked for, found once per run.
    graphs: BTreeMap<LaneTrack, (RunId, GraphFields)>,
    /// The catalogue's tracks [Self::out] was made from, and what was split in them.
    from: Option<(Arc<Tracks>, Vec<SplitTrack>)>,
    out: Arc<Tracks>,
}

impl Splits {
    /// Takes what `layout`, the decoders and the lane shown `alone` say of graphs. Allocates nothing where nothing changed.
    pub(super) fn ask(&mut self, layout: &LayoutOwned, decoders: &DecodersRef, alone: Option<LaneTrack>) {
        if self.decoders.as_ref() != Some(decoders) {
            self.decoders = Some(decoders.clone());
            self.graphs.clear();
            self.due = true;
        }
        if (self.numbers, self.alone) != (layout.numbers, alone) {
            (self.numbers, self.alone) = (layout.numbers, alone);
            self.due = true;
        }
        if !self.lanes.iter().copied().eq(layout.lanes.iter().map(LaneSays::of)) {
            self.lanes.clear();
            self.lanes.extend(layout.lanes.iter().map(LaneSays::of));
            self.due = true;
        }
        if !self.overlaid.iter().copied().eq(overlaid(layout)) {
            self.overlaid.clear();
            self.overlaid.extend(overlaid(layout));
            self.due = true;
        }
    }

    /// Has the graphs found again: a run was not described before its bytes came from another PC.
    pub(super) fn again(&mut self) {
        self.due = true;
    }

    /// `tracks`, the catalogue's, with a lane for each number that draws as a graph; the same as last where nothing moved.
    pub(super) fn follow(&mut self, store: &Store, readers: &mut Readers<'_>, tracks: &Arc<Tracks>) -> Arc<Tracks> {
        let same = self.from.as_ref().is_some_and(|(from, _)| Arc::ptr_eq(from, tracks));
        if same && !self.due {
            return Arc::clone(&self.out);
        }
        self.due = false;
        let split = self.plan(store, readers, tracks);
        if same && self.from.as_ref().is_some_and(|(_, was)| *was == split) {
            return Arc::clone(&self.out);
        }
        // a version is never given twice, whichever way the tracks came by it
        let last = self.out.version();
        self.out = if tracks.version() == 0 || (split.is_empty() && tracks.version() > last) {
            Arc::clone(tracks)
        } else {
            Arc::new(tracks.with_fields(&split, tracks.version().max(last + 1)))
        };
        self.from = Some((Arc::clone(tracks), split));
        Arc::clone(&self.out)
    }

    /// The tracks of `tracks` that open into graphs.
    fn plan(&mut self, store: &Store, readers: &mut Readers<'_>, tracks: &Tracks) -> Vec<SplitTrack> {
        let Some(DecodersRef(decoders)) = self.decoders.clone() else {
            return Vec::new();
        };
        let hosts: BTreeSet<TrackId> = tracks.facts().filter_map(host_of).collect();
        let alone = self.alone;
        let mut out = Vec::new();
        for facts in tracks.facts() {
            let lane = facts.lane();
            let TrackShape::Events { spans, flags } = facts.kind else {
                continue;
            };
            let counters = self.lanes.iter().any(|l| l.lane == lane && l.counters);
            let Some(choice) = self.choice(facts).filter(|_| host_of(facts).is_none() && !hosts.contains(&facts.id)) else {
                continue;
            };
            let Some(graphs) = self.graphs(store, readers, (facts, &decoders)) else {
                continue;
            };
            let paths = graphs.drawn(counters);
            if paths.is_empty() || (alone == Some(lane) && !graphs.is_number()) {
                continue;
            }
            out.push(SplitTrack {
                lane,
                paths,
                // an end or a flag of an item is in no graph
                items: choice != LaneNumbers::GraphsOnly && (graphs.rest_beside(counters) || spans || flags),
            });
        }
        out
    }

    /// How the numbers of the track of `facts` draw, where graphs can stand for it; None where it stays in one lane.
    fn choice(&self, facts: &TrackFacts) -> Option<LaneNumbers> {
        let lane = facts.lane();
        let says = self.lanes.iter().find(|l| l.lane == lane);
        let choice = says.map_or(LaneNumbers::Auto, |s| s.numbers).or(self.numbers);
        let hidden = says.map_or(facts.hints.shown == ShownHint::Hidden, |s| s.hidden);
        let one = hidden || !facts.counts_time || says.is_some_and(|s| s.whole) || self.overlaid.contains(&lane);
        (choice.graphs() && !one).then_some(choice)
    }

    /// The numbers of the track of `facts` as its newest run describes its items; None while the run does not.
    fn graphs(
        &mut self,
        store: &Store,
        readers: &mut Readers<'_>,
        (facts, decoders): (&TrackFacts, &Arc<Decoders>),
    ) -> Option<&GraphFields> {
        let lane = facts.lane();
        if self.graphs.get(&lane).is_none_or(|(run, _)| *run != facts.run) {
            let described = readers.described(store, facts.run).ok()?;
            let def = described.track_by_id(facts.id)?;
            self.graphs.insert(lane, (facts.run, graphs_of(decoders, (def, &described))));
        }
        self.graphs.get(&lane).map(|(_, g)| g)
    }
}

/// The track the producer of `facts` asks to draw it over; none for another place, or its own lane.
fn host_of(facts: &TrackFacts) -> Option<TrackId> {
    match facts.hints.place {
        PlaceHint::Over(host) if host != facts.id => Some(host),
        _ => None,
    }
}
