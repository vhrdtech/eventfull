//! The track catalogue: what a view places lanes by, one [TrackFacts] per track identity.
//!
//! A view shows the tracks with a current pointer and the tracks of runs being written that no pointer names yet.
//! Facts come from the newest layer whose run defines the track, else from the run being written that holds it.
//! Each run's definitions are read once and kept ([Store::described]); a run being written is asked again at each
//! structural change, which costs only what its writer added since.
//!
//! A catalogue may keep the layers of some projects apart ([Catalogue::set_apart], [LaneTrack]): a track
//! shown by several parts has facts per part, each from its part's newest layer.
//!
//! [Catalogue::refresh] takes the [Change]s a [Subscription](crate::Subscription) gave. Only a structural change
//! reads anything: a run seen or let go, a project change (puts, withdrawals), or a track not seen before in its run.
//! Item changes return at once without allocating, except those of a map track, which change the clock graph. The
//! [Tracks] version moves only when the facts or the [clock graph](crate::clock_graph) changed, so a view rebuilds its
//! lanes on the version alone.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{ProjectId, RunId, TrackHints, TrackId};
use eventfull_time::{Clock, ClockKey};
use ww_tape::{ElementDesc, Ends, ItemsOwned, TrackDefOwned, TrackKindOwned, TypeRefOwned};

use crate::StoreError;
use crate::apart::{Apart, LaneTrack};
use crate::clock_graph::{ClockGraph, graph_of};
use crate::clock_names::ClockNames;
use crate::describe::{Described, track_def_id};
use crate::files::Missed;
use crate::files::away::lacking;
use crate::opener::{Lacked, RunOpener};
use crate::parts::Need;
use crate::store::{Change, Store};

mod banks;
mod fields;

pub use banks::BankFacts;
pub use fields::{FieldFacts, SplitTrack};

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
    /// Time steps at a fixed period, each a grid of cells over fixed axes beside time: a spectrogram's frequency
    /// (ww_tape's grids), read by tile ([ChainReader::grid_index](crate::ChainReader::grid_index)).
    Grid {
        /// The fixed axes.
        axes: u8,
        /// Values per cell.
        channels: u16,
    },
}

impl TrackShape {
    /// How a track defined as `kind` is stored; None for bytes, a bank of
    /// digital signals, a kind this build does not know, more channels than a
    /// [u16] counts or more fixed axes than a [u8].
    pub fn of(kind: &TrackKindOwned) -> Option<Self> {
        Some(match kind {
            TrackKindOwned::Events(e) => Self::Events { spans: e.ends == Ends::Spans, flags: e.flags },
            TrackKindOwned::Series(s) if !s.axes.is_empty() => Self::Grid {
                axes: u8::try_from(s.axes.len()).ok()?,
                channels: u16::try_from(s.channels.0).ok()?,
            },
            TrackKindOwned::Series(s) => Self::Series { channels: u16::try_from(s.channels.0).ok()? },
            // bytes, a bank of digital signals or a kind this reader doesn't know: no lane can draw it
            TrackKindOwned::Bytes | TrackKindOwned::Levels(_) | TrackKindOwned::Unknown(_) => return None,
        })
    }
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
    /// The project kept apart whose layers the facts are of; none for the layers of every other project.
    pub project: Option<ProjectId>,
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
    /// Whether that clock counts time; one that counts the rows of a table does not ([Clock::counts_time], DATA-2).
    pub counts_time: bool,
    /// How its items are stored.
    pub kind: TrackShape,
    /// The type of one value, for a series whose items are numbers; none for an events track.
    pub values: Option<ValueType>,
    /// Its relations, in the order declared.
    pub relations: Vec<RelationFact>,
    /// What its producer hints about its lane, written in [Self::run]; the default when it gave none.
    pub hints: TrackHints,
    /// Where its items come from, name and value as its producer gave them in [Self::run] (CORE-200): the device a
    /// stream was recorded from, its serial number and firmware; empty when it gave none.
    pub origin: Vec<(String, String)>,
}

impl TrackFacts {
    /// The part of the track the facts are of.
    pub fn lane(&self) -> LaneTrack {
        LaneTrack { track: self.id, project: self.project, run: None }
    }
}

/// The facts of every track a view shows, with a version; cheap to share behind its [Arc].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tracks {
    version: u64,
    facts: BTreeMap<LaneTrack, TrackFacts>,
    /// The current maps between clocks, a forest
    clocks: Arc<ClockGraph>,
    /// The projects whose layers the facts keep apart
    apart: Apart,
    /// The numbers of events tracks that are graphs of their own, by their lanes ([Self::with_fields])
    fields: BTreeMap<LaneTrack, FieldFacts>,
    /// The tracks with such lanes: whether their items keep a lane too
    split: BTreeMap<LaneTrack, bool>,
    banks: Vec<BankFacts>,
}

impl Tracks {
    /// Moves only when the facts or the clock paths change; 0 before the first refresh.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Every track's facts, in order of id, a track's parts in order of project.
    pub fn facts(&self) -> impl ExactSizeIterator<Item = &TrackFacts> + '_ {
        self.facts.values()
    }

    /// The facts of part `lane` of a track; a [TrackId] names the part of the projects not kept apart. A `lane`
    /// pinned to a run (TRK-23) answers its track's own facts: a pin names which run to read, not another track.
    pub fn get(&self, lane: impl Into<LaneTrack>) -> Option<&TrackFacts> {
        let lane = lane.into();
        self.facts
            .get(&lane)
            .or_else(|| lane.run.is_some().then(|| self.facts.get(&LaneTrack { run: None, ..lane })).flatten())
    }

    /// The facts of every part of track `id`, in order of project.
    pub fn parts(&self, id: TrackId) -> impl Iterator<Item = &TrackFacts> + '_ {
        self.facts.range(LaneTrack::of(id)..).take_while(move |(l, _)| l.track == id).map(|(_, f)| f)
    }

    /// Whether ticks of clock `from` reach clock `to` through current maps ([ClockGraph::has_path]): a map either
    /// way, any number of them. Every clock reaches itself.
    pub fn has_path(&self, from: ClockKey, to: ClockKey) -> bool {
        self.clocks.has_path(from, to)
    }

    /// The current maps between clocks, routes and conversions among them.
    pub fn clock_graph(&self) -> &Arc<ClockGraph> {
        &self.clocks
    }

    /// The clock that the track of `facts` counts, as its run defines it in `described`, under the name the graph gives
    /// it ([ClockNames]); None when the run does not define it.
    pub fn clock_of<'d>(&self, facts: &TrackFacts, described: &'d Described) -> Option<Cow<'d, Clock>> {
        self.clocks.names().clock_of(facts.run, described, facts.clock)
    }

    /// The projects whose layers the facts keep apart ([Catalogue::set_apart]).
    pub fn apart(&self) -> &Apart {
        &self.apart
    }

    /// The banks of digital signals, each in each run that shows it: by label, the newest run of a bank first. They are
    /// no tracks of [Self::facts]: a lane draws one of their signals, not the bank.
    pub fn banks(&self) -> &[BankFacts] {
        &self.banks
    }
}

/// The track catalogue of one store, see the [module docs](self); kept by the thread that reads for a view.
#[derive(Debug, Default)]
pub struct Catalogue {
    /// Definitions of the runs the facts come from
    runs: BTreeMap<RunId, Arc<Described>>,
    /// Runs and tracks the facts know, and tracks changes named since: a change of one of these is no structural one
    seen: BTreeSet<(RunId, TrackId)>,
    /// Map tracks of the runs read: a change of one changes the clock graph
    map_tracks: BTreeSet<TrackId>,
    tracks: Arc<Tracks>,
    failed: BTreeMap<RunId, StoreError>,
    /// The projects whose layers are kept apart
    apart: Apart,
    /// The first refresh was done
    built: bool,
    /// What a refresh lacked, bytes of another PC or runs still being opened: once some came, the next one reads again
    lacked: Option<Lacked>,
}

impl Catalogue {
    /// An empty catalogue: the first [Self::refresh] reads every run it needs.
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep the layers of each project in `apart` apart from the next refresh on ([LaneTrack]): their tracks
    /// get facts per part. True when the set changed; the next refresh then reads whatever the store shows.
    pub fn set_apart(&mut self, apart: &Apart) -> bool {
        if self.apart == *apart {
            return false;
        }
        apart.clone_into(&mut self.apart);
        self.built = false;
        true
    }

    /// The projects whose layers are kept apart.
    pub fn apart(&self) -> &Apart {
        &self.apart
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

    /// Whether `changes` may change the facts or the clock graph: a run's change, one of the project that touched a track, a
    /// track not seen in its run, or a map track's items. While a run's definitions don't read, any change of the project.
    pub fn structural(&self, changes: &[Change]) -> bool {
        changes.iter().any(|c| match c {
            Change::Run { .. } => true,
            Change::Project { tracks, .. } => !tracks.is_none() || !self.failed.is_empty(),
            Change::Covered { .. } => false,
            Change::Track { run, track, .. } => !self.seen.contains(&(*run, *track)) || self.map_tracks.contains(track),
        })
    }

    /// What the last refresh lacked: bytes of another PC, or runs that are still being opened ([RunOpener]). A refresh
    /// after some of it came takes in the tracks of those runs.
    pub fn missed(&self) -> Option<Missed> {
        self.lacked.map(|l| l.missed)
    }

    /// Take `changes` from `store`; the first call reads whatever the store shows. True when the version moved.
    /// Reads files only for runs not read before; a run whose definitions don't read is listed in [Self::failed]. One
    /// whose bytes are away is read again once bytes came, whatever `changes` says.
    pub fn refresh(&mut self, store: &Store, changes: &[Change]) -> Result<bool, StoreError> {
        let now = store.came();
        let came = self.lacked.is_some_and(|lacked| lacked.may_read_on(&store.inner));
        if self.built && !came && !self.structural(changes) {
            return Ok(false);
        }
        let (moved, missed) = lacking(|| self.read(store, changes));
        self.lacked = missed.map(|missed| Lacked { missed, came: now });
        moved
    }

    /// Take the definitions of `run`, or why they don't read.
    fn describe(&mut self, store: &Store, run: RunId) {
        match store.described(run) {
            Ok(d) => _ = self.runs.insert(run, d),
            Err(e) => {
                self.runs.remove(&run);
                // one still being opened did not fail
                if !matches!(e, StoreError::Opening { .. }) {
                    self.failed.insert(run, e);
                }
            }
        }
    }

    /// [Self::refresh], whatever `changes` are.
    fn read(&mut self, store: &Store, changes: &[Change]) -> Result<bool, StoreError> {
        for c in changes {
            match *c {
                // reopened, closed or gone: read again
                Change::Run { run, .. } => _ = self.runs.remove(&run),
                Change::Track { run, track, .. } => _ = self.seen.insert((run, track)),
                Change::Project { .. } | Change::Covered { .. } => {}
            }
        }
        let snap = store.snapshot()?;
        let lanes = if self.apart.is_empty() {
            snap.layers.iter().map(|(t, l)| (LaneTrack::of(*t), l.clone())).collect()
        } else {
            store.layers_apart(&self.apart)
        };
        let mut want: BTreeSet<RunId> = snap.runs.keys().copied().collect();
        want.extend(lanes.values().flatten().map(|l| l.run));
        want.extend(snap.layers.values().flatten().map(|l| l.run));
        self.runs.retain(|r, _| want.contains(r));
        self.failed.clear();
        if let Some(opener) = RunOpener::of(&store.inner) {
            opener.plan(
                &store.inner,
                Need::Said,
                &newest_first(&lanes, |run| want.contains(run) && !self.runs.contains_key(run)),
            );
        }
        for &run in &want {
            if !self.runs.contains_key(&run) || snap.runs.contains_key(&run) {
                self.describe(store, run);
            }
        }
        let names = store.inner.clock_names();
        let shown = lanes.iter().filter_map(|(&lane, layers)| {
            let known = |l: &eventfull_core::Layer| {
                let d = self.runs.get(&l.run)?;
                Some((l.run, d, d.track_by_id(lane.track)?))
            };
            let (run, d, def) = layers.iter().rev().find_map(known)?;
            let f = facts_of(lane.track, run, snap.runs.contains_key(&run), (d.as_ref(), names.as_ref()), def)?;
            Some((lane, TrackFacts { project: lane.project, ..f }))
        });
        // collected, not inserted one by one in ascending order, which leaves the map's nodes half empty
        let mut facts: BTreeMap<LaneTrack, TrackFacts> = shown.collect();
        for (run, written) in &snap.runs {
            if written.kept_back {
                continue;
            }
            let Some(d) = self.runs.get(run) else { continue };
            let own: BTreeSet<TrackId> = d.own_tracks().collect();
            for def in d.tracks.values() {
                let id = track_def_id(def);
                if own.contains(&id) {
                    continue;
                }
                let shown = facts.range(LaneTrack::of(id)..).next().is_some_and(|(l, _)| l.track == id);
                if !shown && let Some(f) = facts_of(id, *run, true, (d.as_ref(), names.as_ref()), def) {
                    facts.insert(LaneTrack::of(id), f);
                }
            }
        }
        name_variants(&mut facts);
        // a run written now is newer than every layer, one kept back shows nothing
        let age = |run: RunId, track: TrackId| {
            let parts = lanes.range(LaneTrack::of(track)..).take_while(|(l, _)| l.track == track);
            let depth = parts.filter_map(|(_, layers)| layers.iter().rev().position(|l| l.run == run)).min();
            let is_written = snap.runs.get(&run).is_some_and(|w| !w.kept_back);
            depth.map(|d| d + 1).or(is_written.then_some(0))
        };
        let banks = banks::banks_of(&self.runs, &names, age, |run| snap.runs.contains_key(&run));
        for (run, d) in &self.runs {
            self.seen.extend(d.tracks.values().map(|t| (*run, track_def_id(t))));
            let maps = d.tracks.values().filter(|t| t.key == eventfull_core::map_track_key());
            self.map_tracks.extend(maps.map(track_def_id));
        }
        self.built = true;
        let clocks = graph_of(&store.inner, &snap.layers, &self.runs, &names)?;
        if facts == self.tracks.facts && banks == self.tracks.banks && clocks == *self.tracks.clocks && self.apart == self.tracks.apart {
            return Ok(false);
        }
        let version = self.tracks.version + 1;
        let apart = self.apart.clone();
        self.tracks = Arc::new(Tracks {
            version,
            facts,
            banks,
            clocks: Arc::new(clocks),
            apart,
            ..Tracks::default()
        });
        Ok(true)
    }
}

/// The runs of the layers of `lanes` that `is_wanted` says so of, those of the newest layers first: each track is known
/// after its first run.
fn newest_first(lanes: &BTreeMap<LaneTrack, Vec<eventfull_core::Layer>>, is_wanted: impl Fn(&RunId) -> bool) -> Vec<RunId> {
    let mut by_depth: BTreeMap<RunId, usize> = BTreeMap::new();
    for layers in lanes.values() {
        for (depth, l) in layers.iter().rev().enumerate().filter(|(_, l)| is_wanted(&l.run)) {
            by_depth.entry(l.run).and_modify(|d| *d = (*d).min(depth)).or_insert(depth);
        }
    }
    let mut runs: Vec<(usize, RunId)> = by_depth.into_iter().map(|(run, depth)| (depth, run)).collect();
    runs.sort_unstable();
    runs.into_iter().map(|(_, run)| run).collect()
}

/// The facts of track `id` defined by `def` in run `run`, described by `d`, its
/// clocks named by `names`; None when its clock isn't defined or it
/// has more channels than a [u16] counts or more fixed axes than a [u8], or its kind is not known.
fn facts_of(id: TrackId, run: RunId, live: bool, (d, names): (&Described, &ClockNames), def: &TrackDefOwned) -> Option<TrackFacts> {
    let own = d.clocks.get(&def.clock.get())?;
    let label = if def.label.is_empty() {
        format!("{:016x}", id.0)
    } else {
        def.label.clone()
    };
    let kind = TrackShape::of(&def.kind)?;
    Some(TrackFacts {
        id,
        project: None,
        run,
        live,
        path: label.split('.').map(str::to_owned).collect(),
        display: label.clone(),
        label,
        dimensions: def.dimensions.iter().map(|d| (d.name.clone(), d.value.clone())).collect(),
        clock: names.name(run, own.key()),
        counts_time: own.counts_time(),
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
        origin: d.track_origins.get(&id).cloned().unwrap_or_default(),
    })
}

/// The name of `dimension` without the `input.` a result puts before each dimension it carries of its input
/// ([derived_dimensions](crate::describe::derived_dimensions)): `file` for `input.file`, and for `input.input.file`.
fn carried_name(mut dimension: &str) -> &str {
    while let Some(rest) = dimension.strip_prefix("input.") {
        dimension = rest;
    }
    dimension
}

/// Whether a dimension is the key of a result's input, a number that says nothing to a person.
fn is_input_key((name, value): &(String, String)) -> bool {
    carried_name(name) == "input" && value.starts_with("key 0x")
}

/// Give tracks that share a label a display name with the dimensions that tell them apart: those whose value is not
/// the same in every track of the label (`frames (input=cam1)`).
///
/// A dimension a result carries of its input stands by its own name (`bursts (file=ice.wav)`), unless two would have
/// that name. The key of the input stands only on tracks nothing else tells apart.
fn name_variants(facts: &mut BTreeMap<LaneTrack, TrackFacts>) {
    let mut by_label: BTreeMap<&str, Vec<LaneTrack>> = BTreeMap::new();
    for f in facts.values() {
        by_label.entry(f.label.as_str()).or_default().push(f.lane());
    }
    let shared: Vec<Vec<LaneTrack>> = by_label.into_values().filter(|ids| ids.len() > 1).collect();
    for ids in shared {
        let all: Vec<&TrackFacts> = ids.iter().filter_map(|id| facts.get(id)).collect();
        let telling = telling_dimensions(&all);
        let said = |f: &TrackFacts, with_keys: bool| -> String {
            let dims = f
                .dimensions
                .iter()
                .filter(|d| telling.contains_key(d.0.as_str()) && (with_keys || !is_input_key(d)));
            let dims: Vec<String> = dims.map(|(n, v)| format!("{}={v}", telling.get(n.as_str()).unwrap_or(&n.as_str()))).collect();
            dims.join(", ")
        };
        let mut times: BTreeMap<String, usize> = BTreeMap::new();
        for f in &all {
            *times.entry(said(f, false)).or_default() += 1;
        }
        let named: Vec<(LaneTrack, String)> = all
            .iter()
            .map(|f| {
                let short = said(f, false);
                let dims = if times.get(&short).is_some_and(|n| *n > 1) {
                    said(f, true)
                } else {
                    short
                };
                (f.lane(), dims)
            })
            .collect();
        for (id, dims) in named {
            if let Some(f) = facts.get_mut(&id).filter(|_| !dims.is_empty()) {
                f.display = format!("{} ({dims})", f.label);
            }
        }
    }
}

/// The dimensions whose value is not the same in each of `all`, each with the name it stands by: [carried_name], or its
/// own where another of them has that one too.
fn telling_dimensions<'a>(all: &[&'a TrackFacts]) -> BTreeMap<&'a str, &'a str> {
    let value = |f: &'a TrackFacts, name: &str| f.dimensions.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str());
    let names: BTreeSet<&str> = all.iter().flat_map(|f| f.dimensions.iter().map(|(n, _)| n.as_str())).collect();
    let telling: Vec<&str> = names
        .into_iter()
        .filter(|name| {
            let mut values = all.iter().map(|f| value(f, name));
            let first = values.next();
            values.any(|v| Some(v) != first)
        })
        .collect();
    let is_key = |name: &str| all.iter().flat_map(|f| &f.dimensions).filter(|d| d.0 == name).all(is_input_key);
    let named = |name: &'a str| {
        let short = carried_name(name);
        // a key is left out where another dimension tells the tracks apart
        let is_shared = telling.iter().filter(|other| carried_name(other) == short && !is_key(other)).count() > 1;
        (name, if is_shared || is_key(name) { name } else { short })
    };
    telling.iter().map(|name| named(name)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Refused, StoreOptions};

    /// What a refresh lacked bytes for is read again once bytes came, though no change names it, and not before.
    #[test]
    fn a_refresh_that_lacked_bytes_is_made_again_once_bytes_came() {
        let folder = tempfile::tempdir().expect("scratch");
        let store = Store::open(&folder.path().join("p.wwt"), StoreOptions::deterministic()).expect("create");
        let mut c = Catalogue::new();
        c.refresh(&store, &[]).expect("the first refresh");
        assert_eq!(c.lacked, None, "files of this PC are never away");

        let run = RunId { record: [1; 16], nonce: 0 };
        c.failed.insert(run, StoreError::Refused(Refused::ReadOnly));
        c.lacked = Some(Lacked { missed: Missed::NotHere, came: store.came() });
        c.refresh(&store, &[]).expect("nothing came");
        assert_eq!(c.failed.len(), 1, "not read again before bytes came");
        c.lacked = c.lacked.map(Lacked::before);
        c.refresh(&store, &[]).expect("bytes came");
        assert!(c.failed.is_empty(), "read again");
        assert_eq!(c.lacked, None);
    }
}
