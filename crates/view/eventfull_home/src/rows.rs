//! The rows of each list, all of one version.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, MutexGuard};

use eventfull_core::{EntryRef, Layer, OnOwned, PlaceHint, ProjectId, RunId, RunRecordOwned, Shows, TrackId, UserItemOwned};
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
use ww_tape::{ClockNum, ItemsOwned, TrackNum};

use crate::grant::{Grant, LanesGranted, RunsGranted, UserGranted};
use crate::known::{Known, Layers, RunFacts, Runs, UserFacts, UserItems};
use crate::pages::{List, Row, bundle, too_large};

/// Why a list is not made.
#[derive(Debug)]
pub(crate) enum NoList {
    Refused(Refusal),
    Store(StoreError),
    /// The project moved meanwhile: it is made anew
    Moved,
}

impl From<StoreError> for NoList {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

/// A store at one version.
pub(crate) struct Lists<'a> {
    pub store: &'a Store,
    pub known: &'a Mutex<Known>,
    pub version: u64,
    pub tracks: Arc<Tracks>,
    /// Where each track shows, for a window that sees only what shows
    pub shown: Option<Arc<Layers>>,
    pub grant: &'a Grant,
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

/// The banks that `key` names: that of its run, or those of every run.
fn banks_of(tracks: &Tracks, key: LaneKey) -> impl Iterator<Item = &BankFacts> {
    let of = move |b: &&BankFacts| b.id == key.track && key.project.is_none() && key.run.is_none_or(|r| r == b.run);
    tracks.banks().iter().filter(of)
}

impl Lists<'_> {
    fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().expect("no panic while it is held")
    }

    fn runs_known(&self) -> Result<Arc<Runs>, NoList> {
        self.known().runs(self.store, self.version)?.ok_or(NoList::Moved)
    }

    fn user_known(&self) -> Result<Arc<UserFacts>, NoList> {
        self.known().user(self.store, self.version)?.ok_or(NoList::Moved)
    }

    /// The layers of `track`, where the window sees only what shows.
    fn shown(&self, track: TrackId) -> &[Layer] {
        self.shown.as_ref().and_then(|s| s.get(&track)).map_or(&[], |l| l)
    }

    /// Whether there is lane `key` for the window, a bank of digital signals too.
    pub fn has_lane(&self, key: LaneKey) -> bool {
        let is_there = self.tracks.get(lane_of(key)).is_some() || banks_of(&self.tracks, key).next().is_some();
        is_there && self.grant.has(key.track) && (!self.grant.is_narrow() || self.shows_in(key))
    }

    /// Whether a layer shows what `key` names: a window that sees some lanes sees them as they show.
    fn shows_in(&self, key: LaneKey) -> bool {
        let is_shown = |run| self.shown(key.track).iter().any(|l| l.run == run);
        key.project.is_none() && key.run.is_none_or(is_shown)
    }

    /// The lanes of the window.
    fn facts_seen(&self) -> impl Iterator<Item = &TrackFacts> {
        self.tracks.facts().filter(|t| self.grant.has(t.id))
    }

    fn banks_seen(&self) -> impl Iterator<Item = &BankFacts> {
        self.tracks.banks().iter().filter(|b| self.grant.has(b.id))
    }

    pub fn project(&self, list: &mut List) -> Result<(), NoList> {
        let (all_runs, all_items) = self.store.project().with_state(|s| (s.runs.len(), s.items.len()));
        let lanes = self.facts_seen().count() + self.banks_seen().count();
        let runs = match (self.grant.runs, &self.grant.lanes) {
            (RunsGranted::None, _) | (_, LanesGranted::None) => None,
            (_, LanesGranted::All) => Some(all_runs),
            (_, LanesGranted::Only(tracks)) => {
                let layers = tracks.iter().flat_map(|t| self.shown(*t));
                Some(layers.map(|l| l.run).collect::<BTreeSet<_>>().len())
            }
        };
        let user_items = match self.grant.user {
            UserGranted::None => None,
            UserGranted::OfLanes => Some(self.user_seen(&self.user_known()?.items).len()),
            UserGranted::All => Some(all_items),
        };
        list.push(Row::Project(ProjectFacts {
            id: self.store.project().id(),
            read_only: self.store.is_read_only(),
            lanes: Count::new(lanes as u64),
            runs: runs.map(|n| Count::new(n as u64)),
            user_items: user_items.map(|n| Count::new(n as u64)),
        }));
        Ok(())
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
        let mut by: BTreeMap<ClockKey, RunId> = BTreeMap::new();
        let narrow = self.grant.is_narrow();
        if !narrow {
            by.extend(graph.clocks().filter_map(|c| Some((c, graph.names().saved(c).run?))));
        }
        by.extend(self.banks_seen().map(|b| (b.clock, b.run)));
        by.extend(self.facts_seen().map(|t| (t.clock, t.run)));
        by.extend(
            asked
                .iter()
                .filter(|_| !narrow)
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
        let seen: Vec<ClockKey> = by.keys().copied().filter(|c| wanted(*c)).collect();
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
        if narrow {
            for map in self.maps_seen(&seen) {
                if !push(list, Row::Map(map)) {
                    break;
                }
            }
            return Ok(());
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

    /// The maps between `clocks` alone, each made of all on its way: no clock beside them is named.
    fn maps_seen(&self, clocks: &[ClockKey]) -> Vec<MapRowOwned> {
        let graph = self.tracks.clock_graph();
        let mut left: Vec<ClockKey> = clocks.to_vec();
        let mut maps = Vec::new();
        // each group that maps join, from its first clock
        while let Some(from) = left.first().copied() {
            left.retain(|to| {
                if *to == from {
                    return false;
                }
                let Ok(route) = graph.route(from, *to).or_else(|_| graph.route(*to, from)) else {
                    return true;
                };
                maps.push(MapRowOwned {
                    map: ClockMapDefOwned::from(&route.map),
                    from: MapFromOwned::Hidden,
                    by_hand: false,
                });
                false
            });
        }
        maps
    }

    pub fn tracks(&self, ask: &TracksAskOwned, list: &mut List) -> Result<(), NoList> {
        let mut rows: BTreeMap<LaneKey, Lane<'_>> = BTreeMap::new();
        let tracks = &*self.tracks;
        match &ask.lanes {
            LanesOwned::All => {
                rows.extend(self.facts_seen().map(|t| (key_of(t.lane()), Lane::Track(t))));
                rows.extend(self.banks_seen().map(|b| (bank_lane(b), Lane::Bank(b))));
            }
            LanesOwned::Of(lanes) => {
                for key in lanes.iter().filter(|key| self.has_lane(**key)) {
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
        let out = match of {
            Lane::Track(t) => row(&t.display, t.live, t.clock, t.counts_time, t.hints, &t.origin),
            Lane::Bank(b) => {
                let hints = described.hints.get(&b.id).copied().unwrap_or_default();
                let origin = described.track_origins.get(&b.id).map_or(&[][..], |o| o);
                row(&b.label, b.live, b.clock, true, hints, origin)
            }
        };
        Ok(Some(if self.grant.is_narrow() { self.narrowed(out) } else { out }))
    }

    /// `row` without what it says of other tracks, of its file and of the device.
    fn narrowed(&self, mut row: TrackRowOwned) -> TrackRowOwned {
        let label = &row.def.label;
        let is_alike = |t: &TrackFacts| t.id != row.lane.track && t.label == *label;
        // told apart only from those that the window has too
        if !self.facts_seen().any(is_alike) {
            row.name.clone_from(label);
        }
        row.origin.clear();
        row.hints.place = match row.hints.place {
            PlaceHint::Beside(t) | PlaceHint::Over(t) if !self.grant.has(t) => PlaceHint::Auto,
            place => place,
        };
        row.def.number = TrackNum::MIN;
        row.def.clock = ClockNum::MIN;
        row.def.owner = [0; 32];
        row.def.relations.retain(|r| r.target.as_ref().is_some_and(|t| self.grant.has(TrackId(t.track.0))));
        row
    }

    pub fn runs(&self, ask: &RunsAskOwned, list: &mut List) -> Result<(), NoList> {
        let snapshot = self.store.snapshot()?;
        let shows = self.shows(ask, &snapshot)?;
        let known = self.runs_known()?;
        let mut runs: Vec<RunId> = match &ask.runs {
            RunsOfOwned::Shown => shows.keys().copied().collect(),
            RunsOfOwned::All if self.grant.is_narrow() => shows.keys().copied().collect(),
            RunsOfOwned::All => known.keys().chain(shows.keys()).copied().collect::<BTreeSet<_>>().into_iter().collect(),
            RunsOfOwned::Of(runs) => {
                let is_there = |r: &&RunId| shows.contains_key(r) || (!self.grant.is_narrow() && known.contains_key(r));
                runs.iter().filter(is_there).copied().collect()
            }
            RunsOfOwned::Unknown(_) => return Err(NoList::Refused(Refusal::NotKnown)),
        };
        // a run of a referenced project has no begin here: those come last
        runs.sort_by_key(|r| (Reverse(known.get(r).map(|s| s.began)), *r));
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
            if !list.push(Row::Run(self.run((run, known.get(&run)), shows, ask.with_records, &snapshot))) {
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
                    let put = put.filter(|_| !self.grant.is_narrow());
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
                let banks: BTreeSet<LaneKey> = self.banks_seen().map(|b| key_of(of(b.id, None))).collect();
                self.facts_seen().map(|t| key_of(t.lane())).chain(banks).collect()
            }
            LanesOwned::Of(lanes) => lanes.iter().filter(|l| self.has_lane(**l)).copied().collect(),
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

    fn run(&self, (id, of): (RunId, Option<&RunFacts>), shows: &[RunShows], with_record: bool, snapshot: &StoreSnapshot) -> RunRowOwned {
        let is_live = snapshot.runs.contains_key(&id) && !snapshot.closed.contains(&id);
        let stage = match of {
            _ if is_live => RunStage::Live,
            Some(r) => r.stage,
            // one of a referenced project shows only closed
            None => RunStage::Closed,
        };
        let (given, more) = shows.split_at(shows.len().min(SHOWS_MAX));
        let mut row = RunRowOwned {
            id,
            stage,
            hidden: of.is_some_and(|r| r.hidden),
            removed: of.is_some_and(|r| r.removed),
            shows: given.to_vec(),
            more_shows: Count::new(u32::try_from(more.len()).unwrap_or(u32::MAX)),
            record: RecordHeldOwned::None,
        };
        if with_record && self.grant.runs == RunsGranted::WithRecords {
            let record = self.store.run_record(id).map(|r| if self.grant.is_narrow() { bare(r) } else { r });
            row.record = record.map_or(RecordHeldOwned::Unreadable, RecordHeldOwned::Here);
            row = smaller(row, Row::Run, |r, len| r.record = RecordHeldOwned::TooLarge(len));
        }
        row
    }

    pub fn user(&self, ask: &UserAskOwned, list: &mut List) -> Result<(), NoList> {
        if let LanesOwned::Unknown(_) = ask.lanes {
            return Err(NoList::Refused(Refusal::NotKnown));
        }
        let project = self.store.project();
        let known = self.user_known()?;
        let items = &known.items;
        let seen = (self.grant.user == UserGranted::OfLanes).then(|| self.user_seen(items));
        let mut actors = BTreeSet::new();
        let mut rows = 0;
        for (id, (item, changed)) in items.iter().filter(|(id, _)| ask.after.is_none_or(|after| **id > after)) {
            if seen.as_ref().is_some_and(|s| !s.contains(id))
                || !is_asked(ask, item, &reach(item, |id| items.get(&id).map(|(item, _)| item)))
            {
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
            let by = by.filter(|by| actors.insert(*by)).and_then(|by| known.actors.get(&by));
            if !list.push(Row::User(row)) || by.is_some_and(|by| !list.push(Row::Actor(by.clone()))) {
                break;
            }
        }
        Ok(())
    }

    /// The user items that are about granted lanes alone.
    fn user_seen(&self, items: &UserItems) -> BTreeSet<EntryRef> {
        let mut known: BTreeMap<EntryRef, bool> = BTreeMap::new();
        items.keys().filter(|id| self.is_user_seen(**id, items, &mut known)).copied().collect()
    }

    /// Whether every place that item `id` names is granted, and every item that it is about is seen too.
    fn is_user_seen(&self, id: EntryRef, items: &UserItems, known: &mut BTreeMap<EntryRef, bool>) -> bool {
        let mut way = vec![id];
        let mut seen = BTreeSet::new();
        // an item is seen when all on its way are: none of them is asked twice
        let is_seen = loop {
            let Some(next) = way.pop() else { break true };
            if let Some(known) = known.get(&next) {
                if *known {
                    continue;
                }
                break false;
            }
            if !seen.insert(next) {
                continue;
            }
            let Some((item, _)) = items.get(&next) else {
                break false;
            };
            let Some(others) = self.about(item) else { break false };
            way.extend(others);
        };
        if is_seen {
            known.extend(seen.into_iter().map(|id| (id, true)));
        } else {
            known.insert(id, false);
        }
        is_seen
    }

    /// The items that `item` is about; None when it names something that is not granted, or nothing at all.
    fn about(&self, item: &UserItemOwned) -> Option<Vec<EntryRef>> {
        let mut others: Vec<EntryRef> = item.parent.into_iter().collect();
        for anchor in &item.anchors {
            match &anchor.on {
                OnOwned::User(id) => others.push(*id),
                on => _ = on.track().filter(|t| self.grant.has(*t))?,
            }
        }
        let is_about_something = !item.anchors.is_empty() || item.parent.is_some();
        let clip = item.clip().transpose().ok()?;
        let plays = clip.iter().flat_map(|c| &c.sources).all(|s| self.grant.has(s.track));
        let is_based = item.based_on.is_none_or(|from| self.grant.has(from.track));
        (is_about_something && plays && is_based).then_some(others)
    }

    /// The definitions that the window's lanes name.
    fn bundles_seen(&self) -> BTreeSet<Vec<u8>> {
        let runs = self.facts_seen().map(|t| (t.id, t.run)).chain(self.banks_seen().map(|b| (b.id, b.run)));
        let layers = self.shown.iter().flat_map(|s| s.iter()).filter(|(t, _)| self.grant.has(**t));
        let older = layers.flat_map(|(t, layers)| layers.iter().map(|l| (*t, l.run)));
        let mut out = BTreeSet::new();
        for (track, run) in runs.chain(older) {
            let Ok(described) = self.store.described(run) else { continue };
            match described.track_by_id(track).map(|d| &d.items) {
                Some(ItemsOwned::WireWeaver { bundle, item, .. }) => {
                    out.insert(bundle.clone());
                    out.extend(item.as_ref().map(|i| i.bundle.clone()));
                }
                Some(ItemsOwned::ShrinkWrap(ty)) => _ = out.insert(ty.bundle.clone()),
                _ => {}
            }
        }
        out
    }

    pub fn types(&self, ask: &TypesAskOwned, list: &mut List) -> Result<(), NoList> {
        let mut left: BTreeMap<&[u8], u32> = ask.bundles.iter().zip(0..).map(|(b, n)| (&b.hash[..], n)).collect();
        if self.grant.is_narrow() {
            let seen = self.bundles_seen();
            left.retain(|hash, n| {
                let is_seen = seen.contains(*hash);
                if !is_seen {
                    list.push(Row::Bundle(BundleRowOwned { bundle: *n, held: BundleHeldOwned::NotKnown }));
                }
                is_seen
            });
        }
        let newest = self.tracks.facts().map(|t| t.run).chain(self.tracks.banks().iter().map(|b| b.run));
        let mut seen = BTreeSet::new();
        // an older layer may have items of another definition
        let older = self.runs_known()?;
        for run in newest.chain(older.keys().copied()) {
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
        Ok(())
    }
}

/// What a window that sees some lanes may know of `record`: made of that alone, so that what a later version adds to a
/// record is left out.
fn bare(record: RunRecordOwned) -> RunRecordOwned {
    RunRecordOwned {
        producer: record.producer,
        settings: None,
        inputs: vec![],
        covers: record.covers,
        application: None,
        aliases: vec![],
        covers_parts: record.covers_parts,
    }
}

/// `row`, its large part left out by `leave` where it is larger than a row may be.
fn smaller<T: Clone>(mut row: T, as_row: impl Fn(T) -> Row, leave: impl Fn(&mut T, Bytes<u64>)) -> T {
    if let Some(len) = too_large(&as_row(row.clone())) {
        leave(&mut row, len);
    }
    row
}
