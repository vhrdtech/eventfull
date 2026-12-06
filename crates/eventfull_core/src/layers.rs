//! The layers of a track: the puts that show it, ordered by the puts each one goes over.
//!
//! A put names in [Put::over](crate::Put::over) the puts that were the tops of its tracks when it was written. Put b
//! is above put a when b reaches a through `over`, through any puts, those withdrawn since included. Two puts of a
//! track neither of which reaches the other are concurrent: both are layers, ordered by wall time, then run and
//! ordinal, and each says so. An unranged put hides every put it reaches: in a track without concurrent puts, the
//! list ends at the newest unranged one.
//!
//! A person's pins of the track come above every put, a newer pin above an older one ([Pin](crate::Pin)).

use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

use eventfull_time::{ClockSpan, Tick};

use crate::entry::{EntryRef, FactRef};
use crate::ids::{RunId, TrackId};
use crate::model::ProjectModel;

/// One layer of a track: a put or a pin that shows a run over it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layer {
    /// The run shown.
    pub run: RunId,
    /// The entry that shows it.
    pub by: Shows,
    /// What of the run it shows: a range, or everything the run holds.
    pub range: Option<ClockSpan>,
    /// Another put of the track neither reaches this one nor is reached by it: two puts made at once, which a reader
    /// names rather than picks one.
    pub concurrent: bool,
}

/// What shows a [Layer]'s run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows {
    /// A put, on the facts track of the run it shows.
    Put(FactRef),
    /// A pin, the newest entry in force that set it.
    Pin(EntryRef),
}

impl Layer {
    /// The put of this layer; none for a pin.
    pub fn put(&self) -> Option<FactRef> {
        match self.by {
            Shows::Put(p) => Some(p),
            Shows::Pin(_) => None,
        }
    }
}

/// A put as it was made: what it went over, its range and when, kept after a withdrawal so the order through it holds
/// and an undone withdrawal finds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Made {
    pub over: Vec<FactRef>,
    pub range: Option<ClockSpan>,
    pub wall: Tick,
}

impl ProjectModel {
    /// The layers of `track`, oldest first: the puts that show it, above each other by their over-references, without
    /// those an unranged put reaches, then its pins.
    pub fn layers(&self, track: TrackId) -> Vec<Layer> {
        let mut layers = self.put_layers(track);
        let pins = self.pin_layers(track).into_iter();
        layers.extend(pins.map(|(at, run, range)| Layer { run, by: Shows::Pin(at), range, concurrent: false }));
        layers
    }

    /// The puts of `track` on top now: the newest put layer and those concurrent with it, below any pin. A new put
    /// of the track goes over them.
    pub fn put_tops(&self, track: TrackId) -> Vec<FactRef> {
        let layers = self.put_layers(track);
        let last = layers.last().and_then(Layer::put);
        layers.iter().filter(|l| l.concurrent || l.put() == last).filter_map(Layer::put).collect()
    }

    /// The layers of a track no put names, shown wherever one of `runs` is put, over any of its tracks, oldest
    /// first: a run's memory-only track (CORE-157), which no entry of the project names.
    pub fn run_layers(&self, runs: &BTreeSet<RunId>) -> Vec<Layer> {
        self.layers_of(|at, _| runs.contains(&at.run))
    }

    /// The layers of `track` made by puts, oldest first.
    fn put_layers(&self, track: TrackId) -> Vec<Layer> {
        self.layers_of(|_, p| p.tracks.contains(&track))
    }

    /// The layers the puts `shows` takes make, oldest first.
    fn layers_of(&self, shows: impl Fn(&FactRef, &crate::model::PutState) -> bool) -> Vec<Layer> {
        let puts: BTreeMap<FactRef, (Option<ClockSpan>, BTreeSet<FactRef>)> = self
            .state
            .puts
            .iter()
            .filter(|(at, p)| shows(at, p))
            .map(|(at, p)| (*at, (p.range, reached(&self.made, *at))))
            .collect();
        let hidden: BTreeSet<FactRef> = puts
            .values()
            .filter(|(range, _)| range.is_none())
            .flat_map(|(_, below)| below.iter().copied())
            .collect();
        let shown: BTreeMap<FactRef, &(Option<ClockSpan>, BTreeSet<FactRef>)> =
            puts.iter().filter(|(at, _)| !hidden.contains(at)).map(|(at, p)| (*at, p)).collect();
        let key = |at: &FactRef| (self.made.get(at).map_or(Tick(0), |m| m.wall), at.run, at.ordinal);
        let concurrent = |at: &FactRef, below: &BTreeSet<FactRef>| {
            shown.iter().any(|(other, (_, under))| other != at && !below.contains(other) && !under.contains(at))
        };
        let mut left: BTreeSet<FactRef> = shown.keys().copied().collect();
        let mut layers = Vec::with_capacity(left.len());
        while let Some((at, (range, below))) = shown
            .iter()
            .filter(|(at, (_, below))| left.contains(at) && below.is_disjoint(&left))
            .min_by_key(|(at, _)| key(at))
        {
            left.remove(at);
            layers.push(Layer {
                run: at.run,
                by: Shows::Put(*at),
                range: *range,
                concurrent: concurrent(at, below),
            });
        }
        debug_assert!(left.is_empty(), "over-references name only earlier entries, so they hold no cycle");
        layers
    }
}

/// Every put `from` reaches through the over-references of the puts made.
fn reached(made: &BTreeMap<FactRef, Made>, from: FactRef) -> BTreeSet<FactRef> {
    let mut seen = BTreeSet::new();
    let mut next: Vec<FactRef> = made.get(&from).map(|m| m.over.clone()).unwrap_or_default();
    while let Some(p) = next.pop() {
        if seen.insert(p)
            && let Some(m) = made.get(&p)
        {
            next.extend(m.over.iter().copied());
        }
    }
    seen
}
