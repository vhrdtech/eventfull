//! The layers of a track: the puts that show it, ordered by the puts each one goes over.
//!
//! A put names in [Put::over](crate::Put::over) the puts that were the tops of its tracks when it was written. Put b
//! is above put a when b reaches a through `over`, through any puts, those withdrawn since included. Two puts of a
//! track neither of which reaches the other are concurrent: both are layers, ordered by wall time, then run and
//! ordinal, and each says so. An unranged put hides every put it reaches: in a track without concurrent puts, the
//! list ends at the newest unranged one.
//!
//! A person's pins of the track come above every put, a newer pin above an older one ([Pin](crate::Pin)).
//!
//! A project's view lies in bands, bottom to top: the view of the project it rests on ([Create::base](crate::Create)),
//! the view of each project it references whole ([Reference](crate::Reference)), in the order of their first
//! reference, each resolved the same way, then its own puts and pins. An own unranged put of a track hides every band
//! beneath it. [ProjectModel::stack] lists the hidden layers too, each with what hides it.

use std::collections::{BTreeMap, BTreeSet};
use std::vec::Vec;

use eventfull_time::{ClockSpan, Tick};

use crate::entry::{EntryRef, FactRef, ProjectId};
use crate::ids::{RunId, TrackId};
use crate::model::ProjectModel;

/// One layer of a track: a put or a pin that shows a run over it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layer {
    /// The run shown.
    pub run: RunId,
    /// The entry that shows it, an entry of the project [Source::shown_by] names.
    pub by: Shows,
    /// What of the run it shows: a range, or everything the run holds.
    pub range: Option<ClockSpan>,
    /// Another put of the track neither reaches this one nor is reached by it: two puts made at once, which a reader
    /// names rather than picks one.
    pub concurrent: bool,
    /// Whose entry shows the run and whose file holds its data.
    pub source: Source,
    /// The put that hides this layer, in [ProjectModel::stack]; none for a layer shown.
    pub hidden_by: Option<Hider>,
}

/// Where a [Layer] comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    /// The project whose put or pin makes it a layer.
    pub shown_by: ProjectId,
    /// The project whose file holds the run's data.
    pub data_in: ProjectId,
    /// The references followed from the open project to [Source::shown_by], nearest first; empty for its own.
    pub via: Vec<ProjectId>,
    /// The project holding the data, or one on the way to it, was not found: the run reads as missing.
    pub missing: bool,
    /// The project the put that shows it names its run from ([Put::from](crate::Put)); none for an own run's put or
    /// a pin.
    pub from: Option<ProjectId>,
}

/// What shows a [Layer]'s run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shows {
    /// A put, on the facts track of the run it shows.
    Put(FactRef),
    /// A pin, the newest entry in force that set it.
    Pin(EntryRef),
}

/// The unranged put that hides a [Layer]: a put of `project`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hider {
    pub project: ProjectId,
    pub put: FactRef,
}

impl Layer {
    /// The put of this layer; none for a pin.
    pub fn put(&self) -> Option<FactRef> {
        match self.by {
            Shows::Put(p) => Some(p),
            Shows::Pin(_) => None,
        }
    }

    /// Whether the layer is the open project's own: shown by its own put or pin.
    pub fn is_own(&self) -> bool {
        self.source.via.is_empty()
    }

    /// The project the layer comes from as the open project sees it: the project referenced whole it lies beneath,
    /// else the project its put names its run from, else the project holding its data.
    pub fn origin(&self) -> ProjectId {
        self.source.via.first().copied().or(self.source.from).unwrap_or(self.source.data_in)
    }

    /// The part of its track the layer lies in when the layers of the projects in `apart` are kept apart: its
    /// [origin](Self::origin) when `apart` names it, else none, the part of every other project.
    pub fn part(&self, apart: &BTreeSet<ProjectId>) -> Option<ProjectId> {
        Some(self.origin()).filter(|p| apart.contains(p))
    }
}

/// Which layers of a track one read takes: those of one part, where the layers of some projects are kept apart.
#[derive(Debug, Clone, Copy)]
struct Part<'a> {
    /// The projects whose layers are kept apart.
    apart: &'a BTreeSet<ProjectId>,
    /// The part taken: one of `apart`, or none for every other project.
    key: Option<ProjectId>,
}

impl Part<'_> {
    /// Whether a layer coming from `origin` lies in this part.
    fn takes(&self, origin: ProjectId) -> bool {
        Some(origin).filter(|p| self.apart.contains(p)) == self.key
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
    /// The layers of `track` shown, oldest first: the bands of the projects beneath, then the puts that show it,
    /// above each other by their over-references, without those an unranged put reaches, then its pins.
    pub fn layers(&self, track: TrackId) -> Vec<Layer> {
        let mut layers = self.stack(track);
        layers.retain(|l| l.hidden_by.is_none());
        layers
    }

    /// Every layer of `track`, oldest first, those hidden included, each hidden one with the put that hides it: what a
    /// reader lists to show what lies beneath a track's current source.
    pub fn stack(&self, track: TrackId) -> Vec<Layer> {
        self.stack_of(&|_, p| p.tracks.contains(&track), Some(track), None)
    }

    /// The layers of `track` shown, as [Self::layers] gives them, with the layers of each project in `apart` kept
    /// apart ([Layer::part]): by part, each part's oldest first, parts without a layer left out.
    ///
    /// A put hides only layers of its own part, and is concurrent only with puts of it: two attached projects' runs
    /// of one track stay two parts, each merged as its project's reruns are. An empty `apart` gives one part, none,
    /// whose layers are [Self::layers].
    pub fn layers_apart(&self, track: TrackId, apart: &BTreeSet<ProjectId>) -> BTreeMap<Option<ProjectId>, Vec<Layer>> {
        let mut parts = self.stack_apart(track, apart);
        for layers in parts.values_mut() {
            layers.retain(|l| l.hidden_by.is_none());
        }
        parts.retain(|_, l| !l.is_empty());
        parts
    }

    /// Every layer of `track`, those hidden included, as [Self::stack] lists them, with the layers of each project in
    /// `apart` kept apart as [Self::layers_apart] keeps them: by part, parts without a layer left out.
    pub fn stack_apart(&self, track: TrackId, apart: &BTreeSet<ProjectId>) -> BTreeMap<Option<ProjectId>, Vec<Layer>> {
        let keys = core::iter::once(None).chain(apart.iter().copied().map(Some));
        keys.map(|key| {
            let part = Part { apart, key };
            (key, self.stack_of(&|_, p| p.tracks.contains(&track), Some(track), Some(part)))
        })
        .filter(|(_, l)| !l.is_empty())
        .collect()
    }

    /// The puts of `track` on top now: the newest own put layer and those concurrent with it, below any pin. A new
    /// put of the track goes over them; the bands beneath are never named.
    pub fn put_tops(&self, track: TrackId) -> Vec<FactRef> {
        let mut layers = self.own_puts(&|_, p| p.tracks.contains(&track));
        layers.retain(|l| l.hidden_by.is_none());
        let last = layers.last().and_then(Layer::put);
        layers.iter().filter(|l| l.concurrent || l.put() == last).filter_map(Layer::put).collect()
    }

    /// The layers of a track no put names, shown wherever one of `runs` is put, over any of its tracks, oldest
    /// first: a run's memory-only track (CORE-157), which no entry of the project names.
    pub fn run_layers(&self, runs: &BTreeSet<RunId>) -> Vec<Layer> {
        let mut layers = self.stack_of(&|at, _| runs.contains(&at.run), None, None);
        layers.retain(|l| l.hidden_by.is_none() && l.put().is_some());
        layers
    }

    /// Every track a put or a pin of this project's view shows, the bands beneath included.
    pub fn shown_tracks(&self) -> BTreeSet<TrackId> {
        let own = self.state.puts.values().flat_map(|p| p.tracks.iter().copied());
        let mut tracks: BTreeSet<TrackId> = own.chain(self.state.pins.keys().map(|(t, _)| *t)).collect();
        for (_, model) in self.bands() {
            tracks.extend(model.shown_tracks());
        }
        tracks
    }

    /// The layers the puts `shows` takes make in every band, with the pins of `track` when one is given; of one part
    /// alone when one is given, a band whole in the part of its project.
    fn stack_of(
        &self,
        shows: &dyn Fn(&FactRef, &crate::model::PutState) -> bool,
        track: Option<TrackId>,
        part: Option<Part>,
    ) -> Vec<Layer> {
        let takes = |origin: ProjectId| part.is_none_or(|p| p.takes(origin));
        let mut layers = Vec::new();
        for (project, model) in self.bands().into_iter().filter(|(p, _)| takes(*p)) {
            for mut l in model.stack_of(shows, track, None) {
                l.source.via.insert(0, project);
                layers.push(l);
            }
        }
        let origin = |at: &FactRef, p: &crate::model::PutState| p.from.or_else(|| self.data_in(at.run)).unwrap_or(self.project);
        let mut own = self.own_puts(&|at, p| shows(at, p) && takes(origin(at, p)));
        // an own unranged put hides every band beneath: the newest shown one names it
        let hider = own.iter().rev().find(|l| l.hidden_by.is_none() && l.range.is_none()).and_then(Layer::put);
        if let Some(put) = hider {
            let by = Hider { project: self.project, put };
            for l in layers.iter_mut().filter(|l| l.hidden_by.is_none()) {
                l.hidden_by = Some(by);
            }
        }
        layers.append(&mut own);
        if let Some(track) = track {
            let pins = self
                .pin_layers(track)
                .into_iter()
                .filter(|(_, run, _)| takes(self.data_in(*run).unwrap_or(self.project)));
            layers.extend(pins.map(|(at, run, range)| Layer {
                run,
                by: Shows::Pin(at),
                range,
                concurrent: false,
                source: self.source_of(run, None),
                hidden_by: None,
            }));
        }
        layers
    }

    /// The layers this project's own puts that `shows` takes make, oldest first, those an unranged put hides
    /// included and marked.
    fn own_puts(&self, shows: &dyn Fn(&FactRef, &crate::model::PutState) -> bool) -> Vec<Layer> {
        let puts: BTreeMap<FactRef, (&crate::model::PutState, BTreeSet<FactRef>)> = self
            .state
            .puts
            .iter()
            .filter(|(at, p)| shows(at, p))
            .map(|(at, p)| (*at, (p, reached(&self.made, *at))))
            .collect();
        let mut hidden: BTreeMap<FactRef, FactRef> = BTreeMap::new();
        for (at, (p, below)) in &puts {
            if p.range.is_none() {
                for b in below.iter().filter(|b| puts.contains_key(b)) {
                    // the newest hider names it: one a later put reaches is itself hidden
                    let newer = hidden.get(b).is_none_or(|h| puts.get(at).is_some_and(|(_, under)| under.contains(h)));
                    if newer {
                        hidden.insert(*b, *at);
                    }
                }
            }
        }
        let shown: BTreeMap<FactRef, &BTreeSet<FactRef>> = puts
            .iter()
            .filter(|(at, _)| !hidden.contains_key(at))
            .map(|(at, (_, below))| (*at, below))
            .collect();
        let key = |at: &FactRef| (self.made.get(at).map_or(Tick(0), |m| m.wall), at.run, at.ordinal);
        let concurrent = |at: &FactRef, below: &BTreeSet<FactRef>| {
            shown.iter().any(|(other, under)| other != at && !below.contains(other) && !under.contains(at))
        };
        // the hidden puts first, then those shown, each set ordered alone: the shown order is the one without them
        let mut layers = Vec::with_capacity(puts.len());
        for hidden_set in [true, false] {
            let mut left: BTreeSet<FactRef> = puts.keys().filter(|at| hidden.contains_key(at) == hidden_set).copied().collect();
            while let Some((at, (p, below))) = puts
                .iter()
                .filter(|(at, (_, below))| left.contains(at) && below.is_disjoint(&left))
                .min_by_key(|(at, _)| key(at))
            {
                left.remove(at);
                let hidden_by = hidden.get(at).map(|put| Hider { project: self.project, put: *put });
                layers.push(Layer {
                    run: at.run,
                    by: Shows::Put(*at),
                    range: p.range,
                    concurrent: hidden_by.is_none() && concurrent(at, below),
                    source: self.source_of(at.run, p.from),
                    hidden_by,
                });
            }
            debug_assert!(left.is_empty(), "over-references name only earlier entries, so they hold no cycle");
        }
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
