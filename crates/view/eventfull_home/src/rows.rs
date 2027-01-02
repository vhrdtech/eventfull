//! The rows of each list, all of one version.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::{Layer, ProjectId, RunId, RunState, Shows, TrackId};
use eventfull_marks_api::limits::SHOWS_MAX;
use eventfull_marks_api::{
    BundleHeldOwned, BundleRowOwned, ClocksAskOwned, ClocksOfOwned, LaneKey, LanesOwned, MapFromOwned, MapRowOwned, OriginRowOwned,
    ProjectFacts, RangesOwned, RecordHeldOwned, Refusal, RunRowOwned, RunShows, RunStage, RunsAskOwned, RunsOfOwned, TrackRowOwned,
    TracksAskOwned, TypesAskOwned, UserAskOwned, UserHeldOwned, UserRowOwned,
};
use eventfull_source::{is_asked, reach};
use eventfull_store::{BankFacts, CurrentMap, LaneTrack, MapSource, Store, StoreError, StoreSnapshot, TrackFacts, Tracks};
use eventfull_time::{ClockDefOwned, ClockKey, ClockMapDefOwned, ClockSpan};
use exact_units::{Bytes, Count};

use crate::known::Facts;
use crate::pages::{List, Row, bundle, too_large};

/// Why a list is not made.
#[derive(Debug)]
pub(crate) enum NoList {
    Refused(Refusal),
    Store(StoreError),
}

impl From<StoreError> for NoList {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// A store at one version.
pub(crate) struct Lists<'a> {
    pub store: &'a Store,
    pub tracks: Arc<Tracks>,
    pub facts: Arc<Facts>,
}

pub(crate) fn lane_of(key: LaneKey) -> LaneTrack {
    LaneTrack { track: key.track, project: key.project, run: key.run }
}

pub(crate) fn key_of(lane: LaneTrack) -> LaneKey {
    LaneKey { track: lane.track, project: lane.project, run: lane.run }
}

fn bank_lane(bank: &BankFacts) -> LaneKey {
    LaneKey { track: bank.id, project: None, run: Some(bank.run) }
}

/// What a lane is listed from.
enum Lane<'a> {
    Track(&'a TrackFacts),
    Bank(&'a BankFacts),
}

/// Whether `tracks` has lane `key`, a bank of digital signals too.
pub(crate) fn has_lane(tracks: &Tracks, key: LaneKey) -> bool {
    tracks.get(lane_of(key)).is_some() || banks_of(tracks, key).next().is_some()
}

/// The banks that `key` names: that of its run, or those of every run.
fn banks_of(tracks: &Tracks, key: LaneKey) -> impl Iterator<Item = &BankFacts> {
    let of = move |b: &&BankFacts| b.id == key.track && key.project.is_none() && key.run.is_none_or(|r| r == b.run);
    tracks.banks().iter().filter(of)
}

impl Lists<'_> {
    pub fn project(&self, list: &mut List) {
        let state = &self.facts.state;
        list.push(Row::Project(ProjectFacts {
            id: self.store.project().id(),
            read_only: self.store.is_read_only(),
            lanes: Count::new((self.tracks.facts().len() + self.tracks.banks().len()) as u64),
            runs: Some(Count::new(state.runs.len() as u64)),
            user_items: Some(Count::new(state.items.len() as u64)),
        }));
    }

    pub fn clocks(&self, ask: &ClocksAskOwned, list: &mut List) -> Result<(), NoList> {
        let graph = self.tracks.clock_graph();
        let asked: Option<BTreeSet<ClockKey>> = match &ask.clocks {
            ClocksOfOwned::All => None,
            ClocksOfOwned::Of(clocks) => Some(clocks.iter().copied().collect()),
            ClocksOfOwned::Unknown(_) => return Err(NoList::Refused(Refusal::NotKnown)),
        };
        let wanted = |clock: ClockKey| asked.as_ref().is_none_or(|a| a.contains(&clock));
        // who defines each clock: the run of a track on it, else a run that a map is saved with
        let mut by: BTreeMap<ClockKey, RunId> = graph.clocks().filter_map(|c| Some((c, graph.names().saved(c).run?))).collect();
        by.extend(self.tracks.banks().iter().map(|b| (b.clock, b.run)));
        by.extend(self.tracks.facts().map(|t| (t.clock, t.run)));
        by.extend(
            asked
                .iter()
                .flatten()
                .filter(|c| !by.contains_key(c))
                .filter_map(|c| Some((*c, graph.names().saved(*c).run?)))
                .collect::<Vec<_>>(),
        );
        let mut left = ask.rows.get();
        let mut push = |list: &mut List, row| {
            if left == 0 {
                list.cut();
            }
            left = left.saturating_sub(1);
            list.push(row)
        };
        for (clock, run) in by.into_iter().filter(|(c, _)| wanted(*c)) {
            let Ok(described) = self.store.described(run) else { continue };
            let def = graph.names().clock_of(run, &described, clock);
            // one that counts places has no definition on a wire: its rows count, not time
            let Some(Ok(def)) = def.map(|c| ClockDefOwned::try_from(&*c)) else {
                continue;
            };
            if !push(list, Row::Clock(def)) {
                return Ok(());
            }
        }
        let routes: Vec<&CurrentMap> = match &asked {
            None => graph.maps().collect(),
            // those on the way from one to another, each once
            Some(asked) => {
                let mut on_the_way = BTreeMap::new();
                for to in asked.iter().skip(1) {
                    let Some(path) = asked.first().and_then(|from| graph.path(*from, *to)) else {
                        continue;
                    };
                    for pair in path.windows(2) {
                        let [a, b] = pair else { continue };
                        if let Some(map) = graph.current(*a, *b).or_else(|| graph.current(*b, *a)) {
                            on_the_way.insert((map.map.from(), map.map.to()), map);
                        }
                    }
                }
                on_the_way.into_values().collect()
            }
        };
        for map in routes {
            let from = match &map.source {
                MapSource::Track { track, runs } => MapFromOwned::Track { track: *track, runs: runs.clone() },
                MapSource::Described { run } => MapFromOwned::Run(*run),
                MapSource::Manual => MapFromOwned::Hand,
            };
            if !push(list, Row::Map(MapRowOwned { map: ClockMapDefOwned::from(&map.map), from, by_hand: map.manual })) {
                return Ok(());
            }
        }
        Ok(())
    }

    pub fn tracks(&self, ask: &TracksAskOwned, list: &mut List) -> Result<(), NoList> {
        let mut rows: BTreeMap<LaneKey, Lane<'_>> = BTreeMap::new();
        let tracks = &*self.tracks;
        match &ask.lanes {
            LanesOwned::All => {
                rows.extend(tracks.facts().map(|t| (key_of(t.lane()), Lane::Track(t))));
                rows.extend(tracks.banks().iter().map(|b| (bank_lane(b), Lane::Bank(b))));
            }
            LanesOwned::Of(lanes) => {
                for key in lanes {
                    rows.extend(tracks.get(lane_of(*key)).map(|t| (*key, Lane::Track(t))));
                    rows.extend(banks_of(tracks, *key).map(|b| (bank_lane(b), Lane::Bank(b))));
                }
            }
            LanesOwned::Unknown(_) => return Err(NoList::Refused(Refusal::NotKnown)),
        }
        let after = rows.into_iter().filter(|(key, _)| ask.after.is_none_or(|after| *key > after));
        for (n, (key, lane)) in after.enumerate() {
            if n >= ask.rows.get() as usize {
                list.cut();
                break;
            }
            if let Some(row) = self.track(key, &lane)?
                && !list.push(Row::Track(Box::new(row)))
            {
                break;
            }
        }
        Ok(())
    }

    fn track(&self, lane: LaneKey, of: &Lane<'_>) -> Result<Option<TrackRowOwned>, NoList> {
        let run = match of {
            Lane::Track(t) => lane.run.unwrap_or(t.run),
            Lane::Bank(b) => b.run,
        };
        let described = self.store.described(run)?;
        // a lane pinned to a run that does not have the track
        let Some(def) = described.track_by_id(lane.track).cloned() else {
            return Ok(None);
        };
        let row = |name: &str, live, clock, counts_time, hints, origin: &[(String, String)]| {
            let origin = origin
                .iter()
                .map(|(name, value)| OriginRowOwned { name: name.clone(), value: value.clone() })
                .collect();
            TrackRowOwned {
                lane,
                run,
                live,
                name: name.to_owned(),
                clock,
                counts_time,
                hints,
                origin,
                def,
            }
        };
        Ok(Some(match of {
            Lane::Track(t) => row(&t.display, t.live, t.clock, t.counts_time, t.hints, &t.origin),
            Lane::Bank(b) => {
                let hints = described.hints.get(&b.id).copied().unwrap_or_default();
                let origin = described.track_origins.get(&b.id).map_or(&[][..], |o| o);
                row(&b.label, b.live, b.clock, true, hints, origin)
            }
        }))
    }

    pub fn runs(&self, ask: &RunsAskOwned, list: &mut List) -> Result<(), NoList> {
        let snapshot = self.store.snapshot()?;
        let shows = self.shows(ask, &snapshot)?;
        let state = &self.facts.state;
        let mut runs: Vec<RunId> = match &ask.runs {
            RunsOfOwned::Shown => shows.keys().copied().collect(),
            RunsOfOwned::All => state.runs.keys().chain(shows.keys()).copied().collect::<BTreeSet<_>>().into_iter().collect(),
            RunsOfOwned::Of(runs) => runs.iter().filter(|r| state.runs.contains_key(r) || shows.contains_key(r)).copied().collect(),
            RunsOfOwned::Unknown(_) => return Err(NoList::Refused(Refusal::NotKnown)),
        };
        // a run of a referenced project has no begin here: those come last
        runs.sort_by_key(|r| (Reverse(state.runs.get(r).map(|s| s.began)), *r));
        let from = match ask.after {
            None => 0,
            Some(after) => 1 + runs.iter().position(|r| *r == after).ok_or(NoList::Refused(Refusal::Malformed))?,
        };
        for (n, run) in runs.into_iter().skip(from).enumerate() {
            if n >= ask.rows.get() as usize {
                list.cut();
                break;
            }
            let shows = shows.get(&run).map_or(&[][..], |s| s);
            if !list.push(Row::Run(self.run(run, shows, ask.with_records, &snapshot))) {
                break;
            }
        }
        Ok(())
    }

    /// Where each run shows, in the lanes that `ask` names.
    fn shows(&self, ask: &RunsAskOwned, snapshot: &StoreSnapshot) -> Result<BTreeMap<RunId, Vec<RunShows>>, NoList> {
        let names = self.tracks.clock_graph().names();
        let here = |range: Option<ClockSpan>| match (&ask.ranges, range) {
            (RangesOwned::All | RangesOwned::Unknown(_), _) | (_, None) => true,
            (RangesOwned::Of(clocks), Some(range)) => {
                let on = clocks.iter().find(|c| c.clock == range.clock);
                on.is_none_or(|c| c.ranges.iter().any(|r| r.start() < range.span.end() && range.span.start() < r.end()))
            }
        };
        let mut out: BTreeMap<RunId, Vec<RunShows>> = BTreeMap::new();
        let mut add = |lane: LaneKey, layers: &[Layer]| {
            for (depth, layer) in layers.iter().rev().enumerate() {
                let range = layer.range.map(|r| names.span(layer.run, r));
                if here(range) {
                    let put = if let Shows::Put(put) = layer.by { Some(put) } else { None };
                    let depth = u32::try_from(depth).unwrap_or(u32::MAX);
                    out.entry(layer.run)
                        .or_default()
                        .push(RunShows { lane, depth, range, put, concurrent: layer.concurrent });
                }
            }
        };
        let apart: eventfull_store::Apart = ask.apart.iter().copied().collect();
        let all;
        let layers: &dyn Fn(LaneTrack) -> Option<Vec<Layer>> = if apart.is_empty() {
            &|lane| lane.project.is_none().then(|| snapshot.layers.get(&lane.track).cloned()).flatten()
        } else {
            all = self.store.layers_apart(&apart);
            &|lane| all.get(&LaneTrack { run: None, ..lane }).cloned()
        };
        let of = |track: TrackId, project: Option<ProjectId>| LaneTrack { track, project, run: None };
        let lanes: Vec<LaneKey> = match &ask.lanes {
            LanesOwned::All => {
                let banks: BTreeSet<LaneKey> = self.tracks.banks().iter().map(|b| key_of(of(b.id, None))).collect();
                self.tracks.facts().map(|t| key_of(t.lane())).chain(banks).collect()
            }
            LanesOwned::Of(lanes) => lanes.iter().filter(|l| has_lane(&self.tracks, **l)).copied().collect(),
            LanesOwned::Unknown(_) => return Err(NoList::Refused(Refusal::NotKnown)),
        };
        for lane in lanes {
            let of = layers(of(lane.track, lane.project)).unwrap_or_default();
            match lane.run {
                None => add(lane, &of),
                Some(run) => add(lane, &of.into_iter().filter(|l| l.run == run).collect::<Vec<_>>()),
            }
        }
        Ok(out)
    }

    fn run(&self, id: RunId, shows: &[RunShows], with_record: bool, snapshot: &StoreSnapshot) -> RunRowOwned {
        let of = self.facts.state.runs.get(&id);
        let is_live = snapshot.runs.contains_key(&id) && !snapshot.closed.contains(&id);
        let stage = match of {
            _ if is_live => RunStage::Live,
            Some(r) if r.recovered => RunStage::Recovered,
            Some(r) if r.aborted => RunStage::Aborted,
            // one of a referenced project shows only closed
            None => RunStage::Closed,
            Some(r) if r.is_closed() => RunStage::Closed,
            Some(_) => RunStage::Left,
        };
        let (given, more) = shows.split_at(shows.len().min(SHOWS_MAX));
        let mut row = RunRowOwned {
            id,
            stage,
            hidden: of.is_some_and(|r: &RunState| r.hidden),
            removed: of.is_some_and(|r| r.removed),
            shows: given.to_vec(),
            more_shows: Count::new(u32::try_from(more.len()).unwrap_or(u32::MAX)),
            record: RecordHeldOwned::None,
        };
        if with_record {
            row.record = self.store.run_record(id).map_or(RecordHeldOwned::Unreadable, RecordHeldOwned::Here);
            row = smaller(row, Row::Run, |r, len| r.record = RecordHeldOwned::TooLarge(len));
        }
        row
    }

    pub fn user(&self, ask: &UserAskOwned, list: &mut List) -> Result<(), NoList> {
        if let LanesOwned::Unknown(_) = ask.lanes {
            return Err(NoList::Refused(Refusal::NotKnown));
        }
        let project = self.store.project();
        let items = &self.facts.items;
        let mut actors = BTreeSet::new();
        let mut rows = 0;
        for (id, (item, changed)) in items.iter().filter(|(id, _)| ask.after.is_none_or(|after| **id > after)) {
            if !is_asked(ask, item, &reach(item, |id| items.get(&id).map(|(item, _)| item))) {
                continue;
            }
            if rows >= ask.rows.get() {
                list.cut();
                break;
            }
            rows += 1;
            let by = project.actor_of(*changed);
            let row = UserRowOwned {
                id: *id,
                changed: *changed,
                by,
                wall: project.wall_of(*changed),
                item: UserHeldOwned::Here(item.clone()),
            };
            let row = smaller(row, Row::User, |r, len| r.item = UserHeldOwned::TooLarge(len));
            // who made it beside it, so that a list cut short has everyone it names
            let by = by.filter(|by| actors.insert(*by)).and_then(|by| self.facts.actor(by));
            if !list.push(Row::User(row)) || by.is_some_and(|by| !list.push(Row::Actor(by.clone()))) {
                break;
            }
        }
        Ok(())
    }

    pub fn types(&self, ask: &TypesAskOwned, list: &mut List) {
        let mut left: BTreeMap<&[u8], u32> = ask.bundles.iter().zip(0..).map(|(b, n)| (&b.hash[..], n)).collect();
        let newest = self.tracks.facts().map(|t| t.run).chain(self.tracks.banks().iter().map(|b| b.run));
        let mut seen = BTreeSet::new();
        // an older layer may have items of another definition
        let older = self.facts.state.runs.keys().copied();
        for run in newest.chain(older) {
            if left.is_empty() {
                break;
            }
            if !seen.insert(run) {
                continue;
            }
            let Ok(described) = self.store.described(run) else { continue };
            left.retain(|hash, n| {
                let bytes = described.bundles.get(*hash);
                if let Some(bytes) = bytes {
                    let row = bundle(list, *n, bytes);
                    list.push(row);
                }
                bytes.is_none()
            });
        }
        for n in left.into_values() {
            list.push(Row::Bundle(BundleRowOwned { bundle: n, held: BundleHeldOwned::NotKnown }));
        }
    }
}

/// `row`, its large part left out by `leave` where it is larger than a row may be.
fn smaller<T: Clone>(mut row: T, as_row: impl Fn(T) -> Row, leave: impl Fn(&mut T, Bytes<u64>)) -> T {
    if let Some(len) = too_large(&as_row(row.clone())) {
        leave(&mut row, len);
    }
    row
}
