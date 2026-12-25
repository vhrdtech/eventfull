//! The clock graph: one current map per clock pair, joined into a forest, and conversions along its paths (CORE-28).
//!
//! Per ordered clock pair (from, to) the current map is, in this order:
//!
//! 1. the pair's map track, as the timeline merges its layers ([map_track](crate::map_track));
//! 2. else the maps the runs read give in their definitions ([RunWriter::add_map](crate::RunWriter::add_map)); runs that
//!    give differing maps are a [MapConflict], and the one of the lowest run id is taken;
//! 3. with the project's manual segments of the pair in force over their ranges
//!    ([ProjectState::with_manual]); a pair with manual segments only is a map of those.
//!
//! The pairs with a current map are the edges of a graph of clocks, either way. It must be a forest, so the path
//! between two clocks, and with it a conversion, is unique. Edges are taken in a fixed order: pairs with manual segments
//! only, then map tracks, then maps of the definitions, each by clock keys. An edge between clocks already joined is
//! left out and reported as a [MapLoop] that names the path joining them.
//!
//! The maps of runs that modules made ([Described::by_module]) come after all these, each by clock keys: such a map
//! only places a clock of the module's own, so a module never says how two recordings lie against each other (FEED-7).
//! A clock is a module's own when only such runs define it; every other clock is foreign: one that any other run the
//! project knows defines, shown or not, or that a map track or a manual segment names. A module's map joins two trees
//! of the forest only when one of them has no foreign clock. A clock of their own that modules' runs of several
//! families (a run, its backfill runs and its straightened runs) give maps of is placed only while these runs give the
//! same maps of it. A map track counts without the layers of modules' runs. What is left out for these reasons is a
//! [MapLeftOut].
//!
//! A conversion composes the maps along the path, a map walked backwards through its inverse, and reports the maps it
//! used and the error bound. A one-way map is walked forward only.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::num::NonZeroUsize;
use std::sync::Arc;

use eventfull_core::{MapItem, ProjectState, RunId, StoreNote, TrackId, map_of_items};
use eventfull_time::{At, Clock, ClockKey, ClockMap, ComposeError, ConvertError, MapError, Mapped, Refit, Rounding, Tick};
use shrink_wrap::prelude::*;

use crate::StoreError;
use crate::describe::Described;
use crate::store::Inner;
use crate::timeline::{Hole, Timeline};

/// Most ticks a composition may refit a slope past `u64` by ([Refit::Within]); the cost goes into the error bound.
pub const REFIT_TICKS_MAX: u64 = 1;

/// Most runs walked from one to the run it was made of, and on: a straightened copy of a straightened copy counts two.
const FAMILY_DEPTH_MAX: usize = 64;

/// Items a map track is read in per batch.
const MAP_BATCH_ITEMS: usize = 1024;

/// Where a pair's current map comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MapSource {
    /// The pair's map track: its id and the runs of its layers that gave items, in order of id.
    Track { track: TrackId, runs: Vec<RunId> },
    /// The definitions of run `run`.
    Described { run: RunId },
    /// The project's manual segments alone.
    Manual,
}

/// The current map of one clock pair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CurrentMap {
    /// The map, the manual segments in force.
    pub map: ClockMap,
    /// Where the estimate comes from.
    pub source: MapSource,
    /// Manual segments of the pair are in force over part of it.
    pub manual: bool,
}

/// A pair's map left out of the forest: its clocks were already joined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapLoop {
    /// The pair's source clock.
    pub from: ClockKey,
    /// The pair's target clock.
    pub to: ClockKey,
    /// Where the left-out map comes from.
    pub source: MapSource,
    /// The clocks of the path that already joined them, `from` first, `to` last.
    pub path: Vec<ClockKey>,
}

/// Runs whose definitions give differing maps of one pair, which no map track settles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapConflict {
    /// The pair's source clock.
    pub from: ClockKey,
    /// The pair's target clock.
    pub to: ClockKey,
    /// The runs, in order of id: the first one's map is taken.
    pub runs: Vec<RunId>,
}

/// A map of modules' runs left out of the forest, as a module places clocks of its own only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapLeftOut {
    /// The pair's source clock.
    pub from: ClockKey,
    /// The pair's target clock.
    pub to: ClockKey,
    /// The modules' runs that give it, in order of id.
    pub runs: Vec<RunId>,
    /// Why it is left out.
    pub why: LeftOutWhy,
}

/// Why a map of a module's run is left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeftOutWhy {
    /// It would say how clocks lie against each other that are not the module's own: directly, over clocks of its own,
    /// or in place of a map that is there.
    Foreign,
    /// Runs of modules that have nothing to do with each other give differing maps of `clock`, which none but them
    /// define: it is not placed.
    Contested { clock: ClockKey },
    /// It is a map track. A module gives the maps of its own clocks in its run's definitions.
    Track { track: TrackId },
}

/// Why a pair has no current map though something gives one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapFault {
    /// The segments don't make a map: they overlap or, in a two-way map, go back.
    Map(MapError),
    /// The map track has a hole: a layer's run gives no items over part of it.
    Hole(Hole),
    /// An item of the map track starting at `start` holds no [MapItem].
    Payload { start: Tick, why: shrink_wrap::Error },
}

/// A pair with no current map, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapFailure {
    /// The pair's source clock.
    pub from: ClockKey,
    /// The pair's target clock.
    pub to: ClockKey,
    /// What failed to give a map.
    pub source: MapSource,
    /// Why it failed.
    pub why: MapFault,
}

/// One map a route uses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapUse {
    /// The map's source clock.
    pub from: ClockKey,
    /// The map's target clock.
    pub to: ClockKey,
    /// Where it comes from.
    pub source: MapSource,
    /// Manual segments are in force over part of it.
    pub manual: bool,
    /// The route walks it from `to` to `from`, through its inverse.
    pub backward: bool,
}

/// The map from one clock to another along the forest's path, with the maps it used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// The composed map; one-way when a map it used is.
    pub map: ClockMap,
    /// The maps along the path, in order; none from a clock to itself.
    pub used: Vec<MapUse>,
}

impl Route {
    /// `at` on the route's target clock, with its error bound and the maps used.
    pub fn convert(&self, at: At, rounding: Rounding) -> Result<Conversion, ConvertError> {
        Ok(Conversion { mapped: self.map.convert(at, rounding)?, used: self.used.clone() })
    }
}

/// A point converted along a route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conversion {
    /// The point on the target clock and its error bound.
    pub mapped: Mapped,
    /// The maps used, in order.
    pub used: Vec<MapUse>,
}

/// Why there is no route between two clocks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteRefused {
    /// No path of current maps joins the clocks.
    NoPath { from: ClockKey, to: ClockKey },
    /// The path walks the one-way map from `from` to `to` backwards.
    OneWay { from: ClockKey, to: ClockKey },
    /// The inverse of the map from `from` to `to` doesn't fit.
    Inverse { from: ClockKey, to: ClockKey, why: MapError },
    /// The maps along the path don't compose.
    Compose(ComposeError),
    /// The point is not on the route's source clock, or is unmapped.
    Convert(ConvertError),
}

impl core::fmt::Display for RouteRefused {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoPath { from, to } => write!(f, "no map path from clock {:x} to clock {:x}", from.0, to.0),
            Self::OneWay { from, to } => write!(f, "the map from clock {:x} to clock {:x} is one-way", from.0, to.0),
            Self::Inverse { from, to, why } => write!(f, "the map from clock {:x} to clock {:x} has no inverse: {why}", from.0, to.0),
            Self::Compose(e) => write!(f, "the maps along the path don't compose: {e}"),
            Self::Convert(e) => write!(f, "{e}"),
        }
    }
}

impl core::error::Error for RouteRefused {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Inverse { why, .. } => Some(why),
            Self::Compose(e) => Some(e),
            Self::Convert(e) => Some(e),
            Self::NoPath { .. } | Self::OneWay { .. } => None,
        }
    }
}

/// A map a producer gave: of a map track or of a run's definitions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Estimate {
    /// The map, or why its track gave none.
    pub map: Result<ClockMap, MapFault>,
    /// The pair's source clock.
    pub from: ClockKey,
    /// The pair's target clock.
    pub to: ClockKey,
    /// Where it comes from: [MapSource::Track] or [MapSource::Described].
    pub source: MapSource,
}

/// The order edges are taken in: manual-only pairs, map tracks, definitions.
fn rank(source: &MapSource) -> u8 {
    match source {
        MapSource::Manual => 0,
        MapSource::Track { .. } => 1,
        MapSource::Described { .. } => 2,
    }
}

/// One edge of the forest at a clock: the clock it leads to and the pair whose map it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Edge {
    other: ClockKey,
    pair: (ClockKey, ClockKey),
}

/// The current maps of a store's clock pairs as a forest, see the [module docs](self).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ClockGraph {
    /// The maps in the forest, by (from, to)
    maps: BTreeMap<(ClockKey, ClockKey), CurrentMap>,
    /// Each clock's edges in the forest
    edges: BTreeMap<ClockKey, Vec<Edge>>,
    loops: Vec<MapLoop>,
    conflicts: Vec<MapConflict>,
    failed: Vec<MapFailure>,
    left_out: Vec<MapLeftOut>,
    /// The pairs of the forest whose map is of a module's run
    by_module: BTreeSet<(ClockKey, ClockKey)>,
}

/// What the maps of modules' runs need to know of the project's runs ([Inner::modules]).
#[derive(Debug, Default)]
pub(crate) struct Modules {
    /// The runs that modules made, each with the first run of its family
    families: BTreeMap<RunId, RunId>,
    /// Clocks that not only modules' runs define or name: of those that the maps of modules' runs name, all
    foreign: BTreeSet<ClockKey>,
}

impl Modules {
    fn made(&self, source: &MapSource) -> bool {
        run_of(source).is_some_and(|r| self.families.contains_key(&r))
    }

    /// The modules' own clocks that runs of several families place, unless each of these runs gives the same maps of it.
    fn contested(&self, given: &[(RunId, ClockMap)]) -> BTreeSet<ClockKey> {
        let mut of_clock: BTreeMap<ClockKey, BTreeMap<RunId, Vec<&ClockMap>>> = BTreeMap::new();
        for (run, map) in given {
            for clock in [map.from(), map.to()] {
                if !self.foreign.contains(&clock) {
                    of_clock.entry(clock).or_default().entry(*run).or_default().push(map);
                }
            }
        }
        // each run's maps are in order of their clocks, so equal ones are equal lists
        let contested = |runs: &BTreeMap<RunId, Vec<&ClockMap>>| {
            let families: BTreeSet<_> = runs.keys().map(|r| self.families.get(r)).collect();
            let mut maps = runs.values();
            let first = maps.next();
            families.len() > 1 && maps.any(|m| Some(m) != first)
        };
        of_clock.into_iter().filter(|(_, runs)| contested(runs)).map(|(clock, _)| clock).collect()
    }
}

impl ClockGraph {
    /// The graph of `estimates` with the manual segments of `state` in force; `clocks` are clocks known without a
    /// map, each its own tree. Map tracks come first per pair, then definitions, see the [module docs](self). No
    /// estimate counts as a module's.
    pub fn build(estimates: Vec<Estimate>, state: &ProjectState, clocks: impl IntoIterator<Item = ClockKey>) -> Self {
        Self::build_with(estimates, state, clocks, &Modules::default())
    }

    /// [Self::build], the estimates of the runs that `modules` names counted as modules' maps.
    pub(crate) fn build_with(
        estimates: Vec<Estimate>,
        state: &ProjectState,
        clocks: impl IntoIterator<Item = ClockKey>,
        modules: &Modules,
    ) -> Self {
        let mut g = Self::default();
        let (of_modules, estimates): (Vec<_>, Vec<_>) = estimates.into_iter().partition(|e| modules.made(&e.source));
        let mut by_pair: BTreeMap<(ClockKey, ClockKey), Vec<Estimate>> = BTreeMap::new();
        for e in estimates {
            by_pair.entry((e.from, e.to)).or_default().push(e);
        }
        let mut current: Vec<CurrentMap> = Vec::new();
        for ((from, to), mut found) in by_pair {
            found.sort_by(|a, b| rank(&a.source).cmp(&rank(&b.source)).then_with(|| run_of(&a.source).cmp(&run_of(&b.source))));
            let Some(first) = found.first() else { continue };
            let taken = if matches!(first.source, MapSource::Track { .. }) {
                first.clone()
            } else {
                let maps: Vec<&Estimate> = found.iter().filter(|e| e.map.is_ok()).collect();
                if let Some(head) = maps.first()
                    && maps.iter().any(|e| e.map != head.map)
                {
                    let runs = maps.iter().filter_map(|e| run_of(&e.source)).collect();
                    g.conflicts.push(MapConflict { from, to, runs });
                }
                maps.first().map_or_else(|| first.clone(), |e| (*e).clone())
            };
            let estimate = match taken.map {
                Ok(m) => m,
                Err(why) => {
                    g.failed.push(MapFailure { from, to, source: taken.source, why });
                    continue;
                }
            };
            let manual = !state.manual_segments(from, to).is_empty();
            match state.with_manual(&estimate) {
                Ok(map) => current.push(CurrentMap { map, source: taken.source, manual }),
                Err(e) => g.failed.push(MapFailure { from, to, source: taken.source, why: MapFault::Map(e) }),
            }
        }
        for (from, to) in state.manual_pairs() {
            if current.iter().any(|c| (c.map.from(), c.map.to()) == (from, to)) || g.failed.iter().any(|f| (f.from, f.to) == (from, to)) {
                continue;
            }
            match state.manual_map(from, to) {
                Some(Ok(map)) => current.push(CurrentMap { map, source: MapSource::Manual, manual: true }),
                Some(Err(e)) => g.failed.push(MapFailure { from, to, source: MapSource::Manual, why: MapFault::Map(e) }),
                None => {}
            }
        }
        current.sort_by(|a, b| {
            rank(&a.source)
                .cmp(&rank(&b.source))
                .then_with(|| (a.map.from(), a.map.to()).cmp(&(b.map.from(), b.map.to())))
        });
        for c in clocks {
            g.edges.entry(c).or_default();
        }
        for c in current {
            g.join(c);
        }
        g.join_modules(of_modules, modules);
        g
    }

    /// Put the maps `given` by modules' runs in the forest, below all others, or say why each is left out.
    fn join_modules(&mut self, given: Vec<Estimate>, modules: &Modules) {
        let mut given: Vec<(RunId, ClockMap)> = given.into_iter().filter_map(|e| Some((run_of(&e.source)?, e.map.ok()?))).collect();
        given.sort_by_key(|(run, m)| (m.from(), m.to(), *run));
        let contested = modules.contested(&given);
        for same in given.chunk_by(|(_, a), (_, b)| (a.from(), a.to()) == (b.from(), b.to())) {
            let Some((first, map)) = same.first() else { continue };
            let (from, to) = (map.from(), map.to());
            let left_out = |runs: Vec<RunId>, why| MapLeftOut { from, to, runs, why };
            if let Some(clock) = [from, to].into_iter().find(|c| contested.contains(c)) {
                let runs = same.iter().map(|(r, _)| *r).collect();
                self.left_out.push(left_out(runs, LeftOutWhy::Contested { clock }));
                continue;
            }
            if let Some(held) = self.maps.get(&(from, to)) {
                // a map track is the pair's map whatever the definitions say
                let other: Vec<RunId> = same.iter().filter(|(_, m)| *m != held.map).map(|(r, _)| *r).collect();
                if !other.is_empty() && !matches!(held.source, MapSource::Track { .. }) {
                    self.left_out.push(left_out(other, LeftOutWhy::Foreign));
                }
                continue;
            }
            if self.path(from, to).is_none() && [from, to].into_iter().all(|c| self.reaches_any(c, &modules.foreign)) {
                let runs = same.iter().map(|(r, _)| *r).collect();
                self.left_out.push(left_out(runs, LeftOutWhy::Foreign));
                continue;
            }
            if same.iter().any(|(_, m)| m != map) {
                let runs = same.iter().map(|(r, _)| *r).collect();
                self.conflicts.push(MapConflict { from, to, runs });
            }
            self.join(CurrentMap {
                map: map.clone(),
                source: MapSource::Described { run: *first },
                manual: false,
            });
            if self.maps.contains_key(&(from, to)) {
                self.by_module.insert((from, to));
            }
        }
    }

    /// Whether the tree of clock `from` has one of `clocks`.
    fn reaches_any(&self, from: ClockKey, clocks: &BTreeSet<ClockKey>) -> bool {
        let mut seen = BTreeSet::from([from]);
        let mut next = vec![from];
        while let Some(c) = next.pop() {
            if clocks.contains(&c) {
                return true;
            }
            let others = self.edges.get(&c).into_iter().flatten().map(|e| e.other);
            next.extend(others.filter(|o| seen.insert(*o)));
        }
        false
    }

    /// Put `c` in the forest, or report it as a loop when its clocks are joined already.
    fn join(&mut self, c: CurrentMap) {
        let (from, to) = (c.map.from(), c.map.to());
        if let Some(path) = self.path(from, to) {
            self.loops.push(MapLoop { from, to, source: c.source, path });
            return;
        }
        self.edges.entry(from).or_default().push(Edge { other: to, pair: (from, to) });
        self.edges.entry(to).or_default().push(Edge { other: from, pair: (from, to) });
        self.maps.insert((from, to), c);
    }

    /// The current map from `from` to `to` in the forest; None for a pair without one, or left out as a loop.
    pub fn current(&self, from: ClockKey, to: ClockKey) -> Option<&CurrentMap> {
        self.maps.get(&(from, to))
    }

    /// Every map in the forest, by (from, to).
    pub fn maps(&self) -> impl Iterator<Item = &CurrentMap> + '_ {
        self.maps.values()
    }

    /// Every clock the graph knows: of a map, or given as known.
    pub fn clocks(&self) -> impl Iterator<Item = ClockKey> + '_ {
        self.edges.keys().copied()
    }

    /// Maps left out of the forest, each with the path that already joined its clocks.
    pub fn loops(&self) -> &[MapLoop] {
        &self.loops
    }

    /// Pairs whose runs give differing maps in their definitions.
    pub fn conflicts(&self) -> &[MapConflict] {
        &self.conflicts
    }

    /// Pairs with no current map though something gives one, and why.
    pub fn failed(&self) -> &[MapFailure] {
        &self.failed
    }

    /// Maps of modules' runs left out, as a module places clocks of its own only.
    pub fn left_out(&self) -> &[MapLeftOut] {
        &self.left_out
    }

    /// Whether [Self::path] joins `from` and `to` without a map of a module's run.
    pub(crate) fn has_path_without_modules(&self, from: ClockKey, to: ClockKey) -> bool {
        let path = self.path(from, to);
        path.is_some_and(|p| {
            p.windows(2).all(|hop| match hop {
                &[a, b] => !self.by_module.contains(&(a, b)) && !self.by_module.contains(&(b, a)),
                _ => true,
            })
        })
    }

    /// Whether a path of current maps joins `from` and `to`, either way; every clock reaches itself.
    pub fn has_path(&self, from: ClockKey, to: ClockKey) -> bool {
        from == to || self.path(from, to).is_some()
    }

    /// The clocks of the path from `from` to `to`, both included; None when no path joins them. In a forest the path
    /// is unique.
    pub fn path(&self, from: ClockKey, to: ClockKey) -> Option<Vec<ClockKey>> {
        if from == to {
            return Some(vec![from]);
        }
        let mut came: BTreeMap<ClockKey, ClockKey> = BTreeMap::new();
        let mut seen: BTreeSet<ClockKey> = BTreeSet::from([from]);
        let mut queue = VecDeque::from([from]);
        while let Some(c) = queue.pop_front() {
            for e in self.edges.get(&c).into_iter().flatten() {
                if !seen.insert(e.other) {
                    continue;
                }
                came.insert(e.other, c);
                if e.other == to {
                    let mut path = vec![to];
                    let mut at = to;
                    while let Some(&p) = came.get(&at) {
                        path.push(p);
                        at = p;
                    }
                    path.reverse();
                    return Some(path);
                }
                queue.push_back(e.other);
            }
        }
        None
    }

    /// The map from `from` to `to` along the forest's path, composed, with the maps it used.
    pub fn route(&self, from: ClockKey, to: ClockKey) -> Result<Route, RouteRefused> {
        let path = self.path(from, to).ok_or(RouteRefused::NoPath { from, to })?;
        let mut used = Vec::with_capacity(path.len().saturating_sub(1));
        let mut map: Option<ClockMap> = None;
        for hop in path.windows(2) {
            let &[a, b] = hop else { continue };
            let (step, u) = self.hop(a, b)?;
            used.push(u);
            map = Some(match map {
                None => step,
                Some(m) => m.then(&step, Refit::Within(REFIT_TICKS_MAX)).map_err(RouteRefused::Compose)?,
            });
        }
        let map = map.unwrap_or_else(|| ClockMap::offset(from, from, Tick(i64::MIN), Tick(i64::MIN)));
        Ok(Route { map, used })
    }

    /// The map of one hop from `a` to `b` of a path, and its use.
    fn hop(&self, a: ClockKey, b: ClockKey) -> Result<(ClockMap, MapUse), RouteRefused> {
        if let Some(c) = self.maps.get(&(a, b)) {
            let u = MapUse {
                from: a,
                to: b,
                source: c.source.clone(),
                manual: c.manual,
                backward: false,
            };
            return Ok((c.map.clone(), u));
        }
        let c = self.maps.get(&(b, a)).ok_or(RouteRefused::NoPath { from: a, to: b })?;
        let map = c.map.inverse().map_err(|why| match why {
            MapError::OneWay => RouteRefused::OneWay { from: b, to: a },
            why => RouteRefused::Inverse { from: b, to: a, why },
        })?;
        Ok((
            map,
            MapUse {
                from: b,
                to: a,
                source: c.source.clone(),
                manual: c.manual,
                backward: true,
            },
        ))
    }

    /// `at` on clock `to`, along the forest's path, with its error bound and the maps used.
    pub fn convert(&self, at: At, to: ClockKey, rounding: Rounding) -> Result<Conversion, RouteRefused> {
        self.route(at.clock, to)?.convert(at, rounding).map_err(RouteRefused::Convert)
    }
}

/// The run of a source given by definitions.
fn run_of(source: &MapSource) -> Option<RunId> {
    match source {
        MapSource::Described { run } => Some(*run),
        MapSource::Track { .. } | MapSource::Manual => None,
    }
}

/// The estimates of `runs`' definitions, every map each holds; epoch links among them.
pub(crate) fn described_estimates<'a>(runs: impl Iterator<Item = (RunId, &'a Described)>) -> Vec<Estimate> {
    let mut out = Vec::new();
    for (run, d) in runs {
        for m in d.maps.values() {
            out.push(Estimate {
                map: Ok(m.clone()),
                from: m.from(),
                to: m.to(),
                source: MapSource::Described { run },
            });
        }
    }
    out
}

/// The estimate of map track `track` from `from` to `to`, read through `timeline`.
pub(crate) fn track_estimate(timeline: &Timeline, track: TrackId, from: ClockKey, to: ClockKey) -> Result<Estimate, StoreError> {
    let t = timeline.track(track)?;
    let mut cursor = t.cursor(None)?;
    let mut items = Vec::new();
    let mut runs = BTreeSet::new();
    let mut fault = None;
    let step = NonZeroUsize::new(MAP_BATCH_ITEMS).expect("not zero");
    while let Some(batch) = cursor.next_batch(step)? {
        if let Some(hole) = batch.holes.first() {
            fault.get_or_insert(MapFault::Hole(*hole));
        }
        for i in batch.items {
            runs.insert(i.layer);
            match MapItem::from_ww_bytes(&i.payload) {
                Ok(item) => items.push((Tick(i.start), Tick(i.end), item)),
                Err(why) => _ = fault.get_or_insert(MapFault::Payload { start: Tick(i.start), why }),
            }
        }
    }
    let source = MapSource::Track { track, runs: runs.into_iter().collect() };
    let map = match fault {
        Some(f) => Err(f),
        None => map_of_items(from, to, items).map_err(MapFault::Map),
    };
    Ok(Estimate { map, from, to, source })
}

/// The clock graph of `inner` as of now, from the definitions of `runs`: the runs being written and those its
/// layers show. Map tracks count once a current pointer names them, as any result. They are read through a timeline
/// that routes no layer through the graph ([Timeline::without_routes]): the graph is what routes them.
pub(crate) fn graph_of(
    inner: &Arc<Inner>,
    layers: &BTreeMap<TrackId, Vec<eventfull_core::Layer>>,
    runs: &BTreeMap<RunId, Arc<Described>>,
) -> Result<ClockGraph, StoreError> {
    let mut shown = inner.layers_apart(&crate::Apart::new());
    let by_module = |run: RunId| runs.get(&run).is_some_and(|d| d.by_module());
    let mut left_out = Vec::new();
    let mut pairs = Vec::new();
    for (&track, track_layers) in layers {
        let def = track_layers.iter().rev().find_map(|l| runs.get(&l.run)?.track_by_id(track));
        let Some(def) = def else { continue };
        let dims = def.dimensions.iter().map(|d| (d.name.as_str(), d.value.as_str()));
        let Some((from, to)) = eventfull_core::map_track_pair(def.key.get(), dims) else {
            continue;
        };
        let of_modules: BTreeSet<RunId> = track_layers.iter().map(|l| l.run).filter(|r| by_module(*r)).collect();
        if !of_modules.is_empty() {
            // the runs a module made say nothing of the pair, those beneath them go on
            if let Some(held) = Arc::make_mut(&mut shown).get_mut(&crate::LaneTrack::of(track)) {
                held.retain(|l| !by_module(l.run));
            }
            let why = LeftOutWhy::Track { track };
            left_out.push(MapLeftOut { from, to, runs: of_modules.iter().copied().collect(), why });
        }
        if track_layers.iter().any(|l| !of_modules.contains(&l.run)) {
            pairs.push((track, from, to));
        }
    }
    let timeline = Timeline::without_routes(Arc::clone(inner), shown);
    let mut estimates = described_estimates(runs.iter().map(|(r, d)| (*r, d.as_ref())));
    for &(track, from, to) in &pairs {
        estimates.push(track_estimate(&timeline, track, from, to)?);
    }
    let state = inner.project.state();
    let named = pairs.iter().map(|&(_, from, to)| (from, to)).chain(state.manual_pairs());
    let foreign = named.flat_map(|(from, to)| [from, to]).collect();
    let given: Vec<_> = runs.iter().map(|(r, d)| (*r, d.as_ref())).collect();
    let modules = inner.modules(&given, foreign);
    let clocks = runs.values().flat_map(|d| d.clocks.values().map(Clock::key));
    let mut graph = ClockGraph::build_with(estimates, &state, clocks, &modules);
    graph.left_out.extend(left_out);
    Ok(graph)
}

/// What a run's definitions say of whose its clocks are.
#[derive(Debug)]
pub(crate) struct RunClocks {
    by_module: bool,
    /// The run whose backfill run it is, or which it is a straightened copy of
    of: Option<RunId>,
    clocks: Vec<Clock>,
}

impl RunClocks {
    fn of(d: &Described) -> Self {
        Self {
            by_module: d.by_module(),
            of: made_of(d),
            clocks: d.clocks.values().cloned().collect(),
        }
    }
}

/// The run that the run of `d` is the backfill run or a straightened copy of.
fn made_of(d: &Described) -> Option<RunId> {
    d.notes.iter().find_map(|n| match n {
        StoreNote::Backfill { of } | StoreNote::Straightened { of } => Some(*of),
        StoreNote::FloatSeries { .. }
        | StoreNote::OriginMap { .. }
        | StoreNote::OriginBySource { .. }
        | StoreNote::ReadUpTo { .. }
        | StoreNote::FeedNumbers { .. }
        | StoreNote::ByModule
        | StoreNote::Unknown(_) => None,
    })
}

/// The clocks of runs closed, as [Inner::run_clocks] read them: each with the closes of the run and the start of its last
/// session as they were then.
pub(crate) type RunClocksRead = BTreeMap<RunId, ((u64, u64), Arc<RunClocks>)>;

impl Inner {
    /// What the maps of the modules' runs among `runs` need to know, `foreign` being clocks that something else names. A
    /// run may come more than once, with the definitions of each of its chains.
    ///
    /// Whether a clock is foreign is asked of every run the project knows, hidden and not opened ones too. That costs
    /// nothing while no module's run gives a map, or while every clock of these maps is found in `runs`. Else the
    /// definitions of each other run are read once, its items never, and what they say of clocks is kept
    /// ([Self::run_clocks]). A run whose bytes are gone or do not read defines nothing.
    pub(crate) fn modules(&self, runs: &[(RunId, &Described)], mut foreign: BTreeSet<ClockKey>) -> Modules {
        let mut families = BTreeMap::new();
        for (run, d) in runs.iter().filter(|(_, d)| d.by_module()) {
            families.insert(*run, made_of(d).map_or(*run, |of| self.family_of(of)));
        }
        let mut open: BTreeSet<ClockKey> = BTreeSet::new();
        for (run, d) in runs {
            if families.contains_key(run) {
                open.extend(d.maps.values().flat_map(|m| [m.from(), m.to()]));
            } else {
                foreign.extend(d.clocks.values().map(Clock::key));
            }
        }
        open.retain(|c| !foreign.contains(c));
        let given: BTreeSet<RunId> = runs.iter().map(|(r, _)| *r).collect();
        for run in self.known_runs().difference(&given) {
            if open.is_empty() {
                break;
            }
            if let Ok(Some(of)) = self.run_clocks(*run)
                && !of.by_module
            {
                foreign.extend(of.clocks.iter().map(Clock::key).filter(|c| open.remove(c)));
            }
        }
        Modules { families, foreign }
    }

    /// The first run of the family of run `run`: what it is a backfill run or a straightened copy of, and so on.
    fn family_of(&self, run: RunId) -> RunId {
        let mut first = run;
        // notes that lead in a circle end somewhere on it
        for _ in 0..FAMILY_DEPTH_MAX {
            match self.run_clocks(first).ok().flatten().and_then(|c| c.of) {
                Some(of) => first = of,
                None => break,
            }
        }
        first
    }

    /// Every run the project knows, those hidden, written now or read from another project too.
    fn known_runs(&self) -> BTreeSet<RunId> {
        let mut runs: BTreeSet<RunId> = self.lock_runs().keys().copied().collect();
        self.project.inner().with_model(|m| runs.extend(m.state.runs.keys().copied()));
        runs
    }

    /// Whose the clocks of run `run` are; None for a run without a begin or whose bytes were removed. Those of a closed
    /// run are kept: they change only with its sessions.
    fn run_clocks(&self, run: RunId) -> Result<Option<Arc<RunClocks>>, StoreError> {
        if let Some(d) = self.described_held(run) {
            return Ok(Some(Arc::new(RunClocks::of(d?.as_ref()))));
        }
        let Some(session) = self.with_run_state(run, |r| (!r.removed).then_some((r.closes, r.opened))).flatten() else {
            self.lock_run_clocks().remove(&run);
            return Ok(None);
        };
        if let Some((of, held)) = self.lock_run_clocks().get(&run)
            && *of == session
        {
            return Ok(Some(Arc::clone(held)));
        }
        // not through the readers kept for timelines: this may be every run of the project, each asked once
        let read = Arc::new(RunClocks::of(crate::parts::described_of(&self.open_run(run)?)?.as_ref()));
        self.lock_run_clocks().insert(run, (session, Arc::clone(&read)));
        Ok(Some(read))
    }

    /// The clock graph as of now ([crate::Store::clock_graph]).
    pub(crate) fn clock_graph(self: &Arc<Self>) -> Result<ClockGraph, StoreError> {
        let layers = self.layers();
        let mut want: BTreeSet<RunId> = self.held_runs().into_iter().collect();
        want.extend(layers.values().flatten().map(|l| l.run));
        let mut runs = BTreeMap::new();
        for run in want {
            runs.insert(run, self.described(run)?);
        }
        graph_of(self, &layers, &runs)
    }
}

impl crate::StoreWriter {
    /// Whether another run of the project defines the key of `clock` with another definition, shown or not: the two
    /// would count as one clock. It looks at the definitions of every run, each read once and kept, at no items.
    ///
    /// A clock that one of `inputs` defines alike differs from none, whatever the other runs say. A run whose bytes are gone or do
    /// not read says nothing.
    #[must_use]
    pub fn clock_differs(&self, clock: &Clock, inputs: &BTreeSet<RunId>) -> bool {
        // whether the run says the same of the key; None where it says nothing
        let alike = |run: RunId| {
            let of = self.inner.run_clocks(run).ok().flatten()?;
            of.clocks.iter().find(|c| c.key() == clock.key()).map(|c| c == clock)
        };
        if inputs.iter().any(|run| alike(*run) == Some(true)) {
            return false;
        }
        let own = self.id();
        self.inner.known_runs().into_iter().any(|run| run != own && alike(run) == Some(false))
    }
}

impl crate::Store {
    /// The clock graph as of now, see the [module docs](self): the current map of every clock pair, the forest of
    /// them, loops, conflicts and failures, and routes between clocks.
    pub fn clock_graph(&self) -> Result<ClockGraph, StoreError> {
        self.inner.clock_graph()
    }
}
