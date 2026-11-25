//! The track catalogue: what a view places lanes by, one [TrackFacts] per track identity.
//!
//! A view shows the tracks with a current pointer and the tracks of runs being written that no pointer names yet.
//! Facts come from the newest layer whose run defines the track, else from the run being written that holds it.
//! Each run's definitions are read once and kept ([Store::described]); a run being written is asked again at each
//! structural change, which costs only what its writer added since.
//!
//! [Catalogue::refresh] takes the [Change]s a [Subscription](crate::Subscription) gave. Only a structural change
//! reads anything: a run seen or let go, a project change (puts, withdrawals), or a track not seen before in its run.
//! Item changes return at once without allocating. The [Tracks] version moves only when the facts or the clock
//! paths changed, so a view rebuilds its lanes on the version alone.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{RunId, TrackHints, TrackId};
use eventfull_time::{Clock, ClockKey};
use ww_tape::{ElementDesc, Ends, ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use crate::StoreError;
use crate::describe::{Described, track_def_id};
use crate::store::{Change, Store};

/// How a track's items are stored, as placement and drawing need it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrackShape {
    /// Items with a start, maybe an end and a flags word.
    Events {
        /// Items may have an end.
        spans: bool,
        /// Items carry a flags word.
        flags: bool,
    },
    /// Samples at a fixed period.
    Series {
        /// Values per sample.
        channels: u16,
    },
}

/// The type of one value of a series: what tells whether two series can share a value range.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ValueType {
    /// How one value is stored.
    pub element: ElementDesc,
    /// The exact_units type of one value (`Fixed<Ampere, Milli, i32>`); none for a plain number.
    pub unit: Option<TypeRefOwned>,
}

/// One relation a track declares: its name and the track its values point into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelationFact {
    /// The relation's name (`source`, `parent`, `context`, `entity.<field>`).
    pub name: String,
    /// The target track's identity; None for a relation without a target (entity keys).
    pub target: Option<TrackId>,
}

/// What a view knows of one track identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackFacts {
    /// The track's identity.
    pub id: TrackId,
    /// The run the facts come from: the newest layer's whose run defines the track, else the run being written.
    pub run: RunId,
    /// Whether [Self::run] is being written, in this process or another.
    pub live: bool,
    /// The producer's name for people (`link[1].rx.frames`); the id in hex when the producer gave none.
    pub label: String,
    /// The label split at each `.`.
    pub path: Vec<String>,
    /// The label, followed by the dimensions that tell it apart from other tracks of the same label.
    pub display: String,
    /// The identity's dimensions (name, value), in ascending order of name.
    pub dimensions: Vec<(String, String)>,
    /// The clock the track's items count.
    pub clock: ClockKey,
    /// How its items are stored.
    pub kind: TrackShape,
    /// The type of one value, for a series whose items are numbers; none for an events track.
    pub values: Option<ValueType>,
    /// Its relations, in the order declared.
    pub relations: Vec<RelationFact>,
    /// What its producer hints about its lane, written in [Self::run]; the default when it gave none.
    pub hints: TrackHints,
}

/// The facts of every track a view shows, with a version; cheap to share behind its [Arc].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tracks {
    version: u64,
    facts: BTreeMap<TrackId, TrackFacts>,
    /// Each clock's group: clocks of one group have a map path between them
    clocks: BTreeMap<ClockKey, u32>,
}

impl Tracks {
    /// Moves only when the facts or the clock paths change; 0 before the first refresh.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Every track's facts, in order of id.
    pub fn facts(&self) -> impl ExactSizeIterator<Item = &TrackFacts> + '_ {
        self.facts.values()
    }

    /// The facts of track `id`.
    pub fn get(&self, id: TrackId) -> Option<&TrackFacts> {
        self.facts.get(&id)
    }

    /// Whether ticks of clock `from` reach clock `to` through the maps of the runs read: a map either way, any
    /// number of them. Every clock reaches itself.
    pub fn has_path(&self, from: ClockKey, to: ClockKey) -> bool {
        from == to || self.clocks.get(&from).is_some_and(|g| self.clocks.get(&to) == Some(g))
    }
}

/// The track catalogue of one store, see the [module docs](self); kept by the thread that reads for a view.
#[derive(Debug, Default)]
pub struct Catalogue {
    /// Definitions of the runs the facts come from
    runs: BTreeMap<RunId, Arc<Described>>,
    /// Runs and tracks the facts know, and tracks changes named since: a change of one of these is no structural one
    seen: BTreeSet<(RunId, TrackId)>,
    tracks: Arc<Tracks>,
    failed: BTreeMap<RunId, StoreError>,
    /// The first refresh was done
    built: bool,
}

impl Catalogue {
    /// An empty catalogue: the first [Self::refresh] reads every run it needs.
    pub fn new() -> Self {
        Self::default()
    }

    /// The facts as of the last refresh.
    pub fn tracks(&self) -> &Arc<Tracks> {
        &self.tracks
    }

    /// Runs whose definitions failed to read at the last refresh: their tracks are left out until a later refresh
    /// reads them.
    pub fn failed(&self) -> &BTreeMap<RunId, StoreError> {
        &self.failed
    }

    /// Whether `changes` may change the facts: a run or project change, or a track not seen in its run.
    pub fn structural(&self, changes: &[Change]) -> bool {
        changes.iter().any(|c| match *c {
            Change::Run { .. } | Change::Project { .. } => true,
            Change::Track { run, track, .. } => !self.seen.contains(&(run, track)),
        })
    }

    /// Take `changes` from `store`; the first call reads whatever the store shows. True when the version moved.
    /// Reads files only for runs not read before; a run whose definitions don't read is listed in [Self::failed].
    pub fn refresh(&mut self, store: &Store, changes: &[Change]) -> Result<bool, StoreError> {
        if self.built && !self.structural(changes) {
            return Ok(false);
        }
        for c in changes {
            match *c {
                // reopened, closed or gone: read again
                Change::Run { run, .. } => _ = self.runs.remove(&run),
                Change::Track { run, track, .. } => _ = self.seen.insert((run, track)),
                Change::Project { .. } => {}
            }
        }
        let snap = store.snapshot()?;
        let mut want: BTreeSet<RunId> = snap.runs.keys().copied().collect();
        want.extend(snap.layers.values().flatten().map(|l| l.put.run));
        self.runs.retain(|r, _| want.contains(r));
        self.failed.clear();
        for &run in &want {
            if self.runs.contains_key(&run) && !snap.runs.contains_key(&run) {
                continue;
            }
            match store.described(run) {
                Ok(d) => _ = self.runs.insert(run, d),
                Err(e) => {
                    self.runs.remove(&run);
                    self.failed.insert(run, e);
                }
            }
        }
        let mut facts = BTreeMap::new();
        for (&track, layers) in &snap.layers {
            let found = layers.iter().rev().find_map(|l| Some((l.put.run, self.runs.get(&l.put.run)?.track_by_id(track)?)));
            if let Some((run, def)) = found
                && let Some(d) = self.runs.get(&run)
                && let Some(f) = facts_of(track, run, snap.runs.contains_key(&run), d, def)
            {
                facts.insert(track, f);
            }
        }
        for run in snap.runs.keys() {
            let Some(d) = self.runs.get(run) else { continue };
            for def in d.tracks.values() {
                let id = track_def_id(def);
                if !facts.contains_key(&id)
                    && let Some(f) = facts_of(id, *run, true, d, def)
                {
                    facts.insert(id, f);
                }
            }
        }
        name_variants(&mut facts);
        for (run, d) in &self.runs {
            self.seen.extend(d.tracks.values().map(|t| (*run, track_def_id(t))));
        }
        self.built = true;
        let clocks = clock_groups(self.runs.values().map(Arc::as_ref));
        if facts == self.tracks.facts && clocks == self.tracks.clocks {
            return Ok(false);
        }
        let version = self.tracks.version + 1;
        self.tracks = Arc::new(Tracks { version, facts, clocks });
        Ok(true)
    }
}

/// The facts of track `id` defined by `def` in run `run`, described by `d`; None when its clock isn't defined or it
/// has more channels than a [u16] counts, or its kind is not known.
fn facts_of(id: TrackId, run: RunId, live: bool, d: &Described, def: &TrackDefOwned) -> Option<TrackFacts> {
    let clock = d.clocks.get(&def.clock.get()).map(Clock::key)?;
    let label = if def.label.is_empty() {
        format!("{:016x}", id.0)
    } else {
        def.label.clone()
    };
    let kind = match &def.kind {
        TrackKindOwned::Events(e) => TrackShape::Events { spans: e.ends == Ends::Spans, flags: e.flags },
        TrackKindOwned::Series(s) => TrackShape::Series { channels: u16::try_from(s.channels.0).ok()? },
        // bytes, or a kind this reader doesn't know: no lane can draw it
        TrackKindOwned::Bytes | TrackKindOwned::Unknown(_) => return None,
    };
    Some(TrackFacts {
        id,
        run,
        live,
        path: label.split('.').map(str::to_owned).collect(),
        display: label.clone(),
        label,
        dimensions: def.dimensions.iter().map(|d| (d.name.clone(), d.value.clone())).collect(),
        clock,
        values: match (&kind, &def.items) {
            (TrackShape::Series { .. }, ItemsOwned::Numbers { element, unit }) => Some(ValueType { element: *element, unit: unit.clone() }),
            _ => None,
        },
        kind,
        relations: def
            .relations
            .iter()
            .map(|r| RelationFact {
                name: r.name.clone(),
                target: r.target.map(|t| TrackId(t.track.get())),
            })
            .collect(),
        hints: d.hints.get(&id).copied().unwrap_or_default(),
    })
}

/// Give tracks that share a label a display name with the dimensions that tell them apart: those whose value is not
/// the same in every track of the label (`frames (input=cam1)`).
fn name_variants(facts: &mut BTreeMap<TrackId, TrackFacts>) {
    let mut by_label: BTreeMap<&str, Vec<TrackId>> = BTreeMap::new();
    for f in facts.values() {
        by_label.entry(f.label.as_str()).or_default().push(f.id);
    }
    let shared: Vec<Vec<TrackId>> = by_label.into_values().filter(|ids| ids.len() > 1).collect();
    for ids in shared {
        let all: Vec<&TrackFacts> = ids.iter().filter_map(|id| facts.get(id)).collect();
        let names: BTreeSet<&str> = all.iter().flat_map(|f| f.dimensions.iter().map(|(n, _)| n.as_str())).collect();
        let telling: BTreeSet<String> = names
            .into_iter()
            .filter(|n| {
                let value = |f: &TrackFacts| f.dimensions.iter().find(|(m, _)| m == n).map(|(_, v)| v.clone());
                let first = all.first().map(|f| value(f));
                all.iter().any(|f| Some(value(f)) != first)
            })
            .map(str::to_owned)
            .collect();
        for id in ids {
            let Some(f) = facts.get_mut(&id) else { continue };
            let dims: Vec<String> = f.dimensions.iter().filter(|(n, _)| telling.contains(n)).map(|(n, v)| format!("{n}={v}")).collect();
            if !dims.is_empty() {
                f.display = format!("{} ({})", f.label, dims.join(", "));
            }
        }
    }
}

/// Each clock of `runs` with the number of its group: clocks a map joins, either way, share a group.
fn clock_groups<'a>(runs: impl Iterator<Item = &'a Described>) -> BTreeMap<ClockKey, u32> {
    let mut parent: BTreeMap<ClockKey, ClockKey> = BTreeMap::new();
    fn root(parent: &BTreeMap<ClockKey, ClockKey>, mut k: ClockKey) -> ClockKey {
        while let Some(&p) = parent.get(&k).filter(|p| **p != k) {
            k = p;
        }
        k
    }
    for d in runs {
        for c in d.clocks.values() {
            parent.entry(c.key()).or_insert(c.key());
        }
        for m in d.maps.values() {
            let (a, b) = (root(&parent, m.from()), root(&parent, m.to()));
            parent.entry(m.from()).or_insert(m.from());
            parent.entry(m.to()).or_insert(m.to());
            if a != b {
                parent.insert(a.max(b), a.min(b));
            }
        }
    }
    let roots: BTreeSet<ClockKey> = parent.keys().map(|k| root(&parent, *k)).collect();
    let number: BTreeMap<ClockKey, u32> = roots.into_iter().zip(0..).collect();
    parent.keys().filter_map(|k| Some((*k, *number.get(&root(&parent, *k))?))).collect()
}
