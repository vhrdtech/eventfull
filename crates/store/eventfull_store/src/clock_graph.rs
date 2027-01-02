//! The clock graph: one current map per clock pair, joined into a forest, and conversions along its paths (CORE-28).
//!
//! Per ordered clock pair (from, to) the current map is, in this order:
//!
//! 1. the pair's map track, as the timeline merges its layers ([map_track](crate::map_track));
//! 2. else the maps the runs read give in their definitions ([RunWriter::add_map](crate::RunWriter::add_map)); runs that
//!    give differing maps are a [MapConflict]: each run's data goes through its own ([ClockGraph::route_for]), all else
//!    through that of the run that began first;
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
//! A clock here goes by its name of [clock_names](crate::clock_names): its key, but where runs define one key as clocks of
//! different rates or origins. Those are several clocks ([ClockNames::conflicts]), and a map joins the ones its own run
//! defines.
//!
//! A conversion composes the maps along the path, a map walked backwards through its inverse, and reports the maps it
//! used and the error bound. A one-way map is walked forward only.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::num::NonZeroUsize;
use std::sync::Arc;

use eventfull_core::{ClockRef, MapItem, ProjectState, RunId, StoreNote, TrackId, map_of_items};
use eventfull_time::{At, Clock, ClockKey, ClockMap, ComposeError, ConvertError, MapError, MapSegment, Mapped, Refit, Rounding, Tick};
use shrink_wrap::prelude::*;

use crate::chain::ClosedPiece;
use crate::clock_names::{ClockNames, Said};
use crate::describe::{Described, track_def_id};
use crate::error::StoreError;
use crate::files::away::whole;
use crate::parts::Need;
use crate::read::OpenStreams;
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
    /// The runs, in the order they began: each reads its data through its own map, and the first one's is taken for data
    /// of no such run.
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
    /// A manual segment names a clock by a run that says nothing of it any more: it is on no clock.
    NoClock,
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
    /// The maps of each run whose maps are not all in the forest as it gives them, but those of pairs with a map track
    own: BTreeMap<RunId, OwnMaps>,
    names: Arc<ClockNames>,
}

/// A run's own maps, by (from, to).
type OwnMaps = BTreeMap<(ClockKey, ClockKey), ClockMap>;

/// The manual segments of a pair in force, and whether its map is one-way.
type Manual = (Vec<MapSegment>, bool);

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
        Self::build_with(estimates, state, clocks, &Modules::default(), Arc::default())
    }

    /// [Self::build], the estimates of the runs that `modules` names counted as modules' maps, every clock under its name
    /// of `names`.
    pub(crate) fn build_with(
        estimates: Vec<Estimate>,
        state: &ProjectState,
        clocks: impl IntoIterator<Item = ClockKey>,
        modules: &Modules,
        names: Arc<ClockNames>,
    ) -> Self {
        let mut g = Self { names, ..Self::default() };
        let manual = g.manual_of(state);
        let (of_modules, estimates): (Vec<_>, Vec<_>) = estimates.into_iter().partition(|e| modules.made(&e.source));
        let mut by_pair: BTreeMap<(ClockKey, ClockKey), Vec<Estimate>> = BTreeMap::new();
        for e in estimates {
            by_pair.entry((e.from, e.to)).or_default().push(e);
        }
        let mut current: Vec<CurrentMap> = Vec::new();
        let given: BTreeSet<(ClockKey, ClockKey)> = by_pair.keys().copied().collect();
        let mut own: BTreeMap<RunId, OwnMaps> = BTreeMap::new();
        for ((from, to), mut found) in by_pair {
            found.sort_by(|a, b| {
                rank(&a.source)
                    .cmp(&rank(&b.source))
                    .then_with(|| g.order_of(&a.source).cmp(&g.order_of(&b.source)))
            });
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
            let by_hand = manual.get(&(from, to));
            let described = matches!(taken.source, MapSource::Described { .. });
            match with_manual(&estimate, by_hand) {
                Ok(map) => current.push(CurrentMap { map, source: taken.source, manual: by_hand.is_some() }),
                Err(e) => g.failed.push(MapFailure { from, to, source: taken.source, why: MapFault::Map(e) }),
            }
            if described {
                g.take_own(&mut own, &found, by_hand);
            }
        }
        for ((from, to), (segments, one_way)) in manual {
            if given.contains(&(from, to)) {
                continue;
            }
            match ClockMap::of_kind(from, to, segments, one_way) {
                Ok(map) => current.push(CurrentMap { map, source: MapSource::Manual, manual: true }),
                Err(e) => g.failed.push(MapFailure { from, to, source: MapSource::Manual, why: MapFault::Map(e) }),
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
        // a run whose every map is in the forest as it gives it goes through the forest
        own.retain(|_, maps| maps.iter().any(|(pair, map)| g.maps.get(pair).is_none_or(|c| c.map != *map)));
        g.own = own;
        g.join_modules(of_modules, modules);
        g
    }

    /// The manual segments of `state` by the pairs of clocks they join, each pair's in order. One that names no clock the
    /// project knows is reported.
    fn manual_of(&mut self, state: &ProjectState) -> BTreeMap<(ClockKey, ClockKey), Manual> {
        let mut by_pair: BTreeMap<(ClockKey, ClockKey), Manual> = BTreeMap::new();
        for (from, to) in state.manual_pairs() {
            let (Some(a), Some(b)) = (self.names.resolve(from), self.names.resolve(to)) else {
                self.failed.push(MapFailure {
                    from: from.key,
                    to: to.key,
                    source: MapSource::Manual,
                    why: MapFault::NoClock,
                });
                continue;
            };
            let (segments, one_way) = by_pair.entry((a, b)).or_default();
            segments.extend(state.manual_segments(from, to));
            segments.sort_by_key(MapSegment::a0);
            *one_way |= state.manual_one_way(from, to);
        }
        by_pair
    }

    /// Where the map of `source` comes among those of its kind: the run that began first goes first.
    fn order_of(&self, source: &MapSource) -> Option<(usize, RunId)> {
        run_of(source).map(|run| (self.names.place(run), run))
    }

    /// Take each map in `found` as its run's own, the manual segments in force. Where these do not fit it, that is
    /// reported and the run keeps its map without them.
    fn take_own(&mut self, own: &mut BTreeMap<RunId, OwnMaps>, found: &[Estimate], by_hand: Option<&Manual>) {
        for e in found {
            let (Some(run), Ok(map)) = (run_of(&e.source), &e.map) else {
                continue;
            };
            let with = with_manual(map, by_hand).unwrap_or_else(|why| {
                let why = MapFault::Map(why);
                let failure = MapFailure { from: e.from, to: e.to, source: e.source.clone(), why };
                if !self.failed.contains(&failure) {
                    self.failed.push(failure);
                }
                map.clone()
            });
            own.entry(run).or_default().insert((e.from, e.to), with);
        }
    }

    /// Put the maps `given` by modules' runs in the forest, below all others, or say why each is left out.
    fn join_modules(&mut self, given: Vec<Estimate>, modules: &Modules) {
        let mut given: Vec<(RunId, ClockMap)> = given.into_iter().filter_map(|e| Some((run_of(&e.source)?, e.map.ok()?))).collect();
        given.sort_by_key(|(run, m)| (m.from(), m.to(), self.names.place(*run), *run));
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
                for (run, own) in same.iter().filter(|(_, m)| m != map) {
                    self.own.entry(*run).or_default().insert((from, to), own.clone());
                }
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
        path_in(&self.edges, from, to)
    }

    /// The names of the clocks: what the keys in a run's definitions and in saved things mean here.
    pub fn names(&self) -> &Arc<ClockNames> {
        &self.names
    }

    /// The map from `from` to `to` along the forest's path, composed, with the maps it used. For the data of a run,
    /// [Self::route_for].
    pub fn route(&self, from: ClockKey, to: ClockKey) -> Result<Route, RouteRefused> {
        self.route_by(from, to, None)
    }

    /// [Self::route] for the data of run `run`. Where the run's own maps join the clocks, no other run's map moves the
    /// data: the path goes through the run's own map of each pair without a map track, and past the forest where another
    /// run's map is on its path. Clocks the run's own maps do not join go through the forest.
    pub fn route_for(&self, run: RunId, from: ClockKey, to: ClockKey) -> Result<Route, RouteRefused> {
        self.route_by(from, to, self.own.get(&run).map(|own| (run, own)))
    }

    /// Whether run `run` gives a map that is not in the forest as it gives it: [Self::route_for] may differ from
    /// [Self::route].
    pub fn has_own_maps(&self, run: RunId) -> bool {
        self.own.contains_key(&run)
    }

    fn route_by(&self, from: ClockKey, to: ClockKey, own: Option<(RunId, &OwnMaps)>) -> Result<Route, RouteRefused> {
        let path = match own {
            Some((run, own)) if !self.is_of(run, own, from, to) => own_path(own, from, to),
            _ => None,
        };
        let path = path.or_else(|| self.path(from, to)).ok_or(RouteRefused::NoPath { from, to })?;
        let mut used = Vec::with_capacity(path.len().saturating_sub(1));
        let mut map: Option<ClockMap> = None;
        for hop in path.windows(2) {
            let &[a, b] = hop else { continue };
            let (step, u) = self.hop(a, b, own)?;
            used.push(u);
            map = Some(match map {
                None => step,
                Some(m) => m.then(&step, Refit::Within(REFIT_TICKS_MAX)).map_err(RouteRefused::Compose)?,
            });
        }
        let map = map.unwrap_or_else(|| ClockMap::offset(from, from, Tick(i64::MIN), Tick(i64::MIN)));
        Ok(Route { map, used })
    }

    /// Whether the forest's path from `from` to `to` takes no other run's definitions than those of `run`, whose own maps
    /// are `own`.
    fn is_of(&self, run: RunId, own: &OwnMaps, from: ClockKey, to: ClockKey) -> bool {
        let of_run = |pair: (ClockKey, ClockKey)| {
            let Some(c) = self.maps.get(&pair) else { return false };
            own.contains_key(&pair) || run_of(&c.source).is_none_or(|r| r == run)
        };
        let path = self.path(from, to);
        path.is_some_and(|p| p.windows(2).all(|hop| matches!(hop, &[a, b] if of_run((a, b)) || of_run((b, a)))))
    }

    /// The map of `pair` and its use forwards: the one of `own` where it has the pair, else the forest's.
    fn map_of(&self, pair: (ClockKey, ClockKey), own: Option<(RunId, &OwnMaps)>) -> Option<(ClockMap, MapUse)> {
        let current = self.maps.get(&pair);
        let own = own.and_then(|(run, maps)| Some((maps.get(&pair)?.clone(), MapSource::Described { run })));
        let (map, source) = own.or_else(|| current.map(|c| (c.map.clone(), c.source.clone())))?;
        let (from, to) = pair;
        let manual = current.is_some_and(|c| c.manual);
        Some((map, MapUse { from, to, source, manual, backward: false }))
    }

    /// The map of one hop from `a` to `b` of a path, and its use; the one of `own` where it has the pair.
    fn hop(&self, a: ClockKey, b: ClockKey, own: Option<(RunId, &OwnMaps)>) -> Result<(ClockMap, MapUse), RouteRefused> {
        let backward = own.is_some_and(|(_, maps)| maps.contains_key(&(b, a)) && !maps.contains_key(&(a, b)));
        if !backward && let Some(found) = self.map_of((a, b), own) {
            return Ok(found);
        }
        let (map, used) = self.map_of((b, a), own).ok_or(RouteRefused::NoPath { from: a, to: b })?;
        let map = map.inverse().map_err(|why| match why {
            MapError::OneWay => RouteRefused::OneWay { from: b, to: a },
            why => RouteRefused::Inverse { from: b, to: a, why },
        })?;
        Ok((map, MapUse { backward: true, ..used }))
    }

    /// `at` on clock `to`, along the forest's path, with its error bound and the maps used.
    pub fn convert(&self, at: At, to: ClockKey, rounding: Rounding) -> Result<Conversion, RouteRefused> {
        self.route(at.clock, to)?.convert(at, rounding).map_err(RouteRefused::Convert)
    }

    /// [Self::convert] for a point of the data of run `run` ([Self::route_for]).
    pub fn convert_for(&self, run: RunId, at: At, to: ClockKey, rounding: Rounding) -> Result<Conversion, RouteRefused> {
        self.route_for(run, at.clock, to)?.convert(at, rounding).map_err(RouteRefused::Convert)
    }
}

/// The shortest path from `from` to `to` through the maps of one run, either way; None when they do not join the two.
fn own_path(own: &OwnMaps, from: ClockKey, to: ClockKey) -> Option<Vec<ClockKey>> {
    let mut edges: BTreeMap<ClockKey, Vec<Edge>> = BTreeMap::new();
    for &pair in own.keys() {
        edges.entry(pair.0).or_default().push(Edge { other: pair.1, pair });
        edges.entry(pair.1).or_default().push(Edge { other: pair.0, pair });
    }
    path_in(&edges, from, to)
}

/// `map` with the manual segments of its pair in force.
fn with_manual(map: &ClockMap, manual: Option<&Manual>) -> Result<ClockMap, MapError> {
    match manual {
        None => Ok(map.clone()),
        Some((segments, true)) if !map.is_one_way() => map.clone().into_one_way().with_manual(segments),
        Some((segments, _)) => map.with_manual(segments),
    }
}

/// The clocks of a shortest path from `from` to `to` along `edges`, both included; None when none joins them.
fn path_in(edges: &BTreeMap<ClockKey, Vec<Edge>>, from: ClockKey, to: ClockKey) -> Option<Vec<ClockKey>> {
    if from == to {
        return Some(vec![from]);
    }
    let mut came: BTreeMap<ClockKey, ClockKey> = BTreeMap::new();
    let mut seen: BTreeSet<ClockKey> = BTreeSet::from([from]);
    let mut queue = VecDeque::from([from]);
    while let Some(c) = queue.pop_front() {
        for e in edges.get(&c).into_iter().flatten() {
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

/// The run of a source given by definitions.
fn run_of(source: &MapSource) -> Option<RunId> {
    match source {
        MapSource::Described { run } => Some(*run),
        MapSource::Track { .. } | MapSource::Manual => None,
    }
}

/// The estimates of `runs`' definitions, every map each holds, between the clocks `names` calls its run's; epoch links
/// among them.
pub(crate) fn described_estimates<'a>(runs: impl Iterator<Item = (RunId, &'a Described)>, names: &ClockNames) -> Vec<Estimate> {
    let mut out = Vec::new();
    for (run, d) in runs {
        for m in d.maps.values() {
            let (from, to) = (names.name(run, m.from()), names.name(run, m.to()));
            out.push(Estimate {
                map: Ok(m.clone().between(from, to)),
                from,
                to,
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
    names: &Arc<ClockNames>,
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
                Arc::make_mut(held).retain(|l| !by_module(l.run));
            }
            let why = LeftOutWhy::Track { track };
            left_out.push(MapLeftOut { from, to, runs: of_modules.iter().copied().collect(), why });
        }
        // layers whose runs mean different clocks are maps of different pairs
        let mut by_clocks: BTreeMap<(ClockKey, ClockKey), BTreeSet<RunId>> = BTreeMap::new();
        for l in track_layers.iter().filter(|l| !of_modules.contains(&l.run)) {
            let pair = (names.name(l.run, from), names.name(l.run, to));
            by_clocks.entry(pair).or_default().insert(l.run);
        }
        let several = by_clocks.len() > 1;
        pairs.extend(by_clocks.into_iter().map(|(pair, of)| (track, pair, several.then_some(of))));
    }
    let timeline = Timeline::without_routes(Arc::clone(inner), Arc::clone(&shown));
    let mut estimates = described_estimates(runs.iter().map(|(r, d)| (*r, d.as_ref())), names);
    for (track, (from, to), of) in &pairs {
        let estimate = match of {
            None => track_estimate(&timeline, *track, *from, *to)?,
            Some(of) => {
                let lane = crate::LaneTrack::of(*track);
                let held = shown.get(&lane).into_iter().flat_map(|l| l.iter());
                let layers: Vec<_> = held.filter(|l| of.contains(&l.run)).cloned().collect();
                let alone = Timeline::without_routes(Arc::clone(inner), Arc::new(BTreeMap::from([(lane, Arc::new(layers))])));
                track_estimate(&alone, *track, *from, *to)?
            }
        };
        estimates.push(estimate);
    }
    let state = inner.project.state();
    let resolved = |c: ClockRef| names.resolve(c);
    let by_hand = state.manual_pairs().flat_map(|(from, to)| [from, to]).filter_map(resolved);
    let foreign = pairs.iter().flat_map(|&(_, (from, to), _)| [from, to]).chain(by_hand).collect();
    let given: Vec<_> = runs.iter().map(|(r, d)| (*r, d.as_ref())).collect();
    let modules = inner.modules(&given, foreign, names);
    let clocks: BTreeSet<ClockKey> = runs.iter().flat_map(|(r, d)| d.clocks.values().map(|c| names.name(*r, c.key()))).collect();
    let mut graph = ClockGraph::build_with(estimates, &state, clocks, &modules, Arc::clone(names));
    graph.left_out.extend(left_out);
    Ok(graph)
}

/// The pieces of a closed run's stream files, by track.
type Streams = BTreeMap<TrackId, Vec<ClosedPiece>>;

/// What a run's definitions say of whose its clocks are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunClocks {
    /// The run whose late items it holds
    pub backfill_of: Option<RunId>,
    pub by_module: bool,
    /// The run whose backfill run it is, or which it is a straightened copy of
    of: Option<RunId>,
    /// What it says each key counts, by the numbers of the clocks; shared with the names made of it
    pub said: Arc<[Said]>,
}

impl RunClocks {
    /// What opening the run of `d` says once it is closed: its project file defines its tracks `shared` and gives it the
    /// clocks `clocks`, each track of `streams` has a stream file. None when some track is in neither.
    fn as_closed(d: &Described, (shared, mut clocks): (Vec<TrackId>, Vec<Clock>), streams: &Streams) -> Option<Self> {
        for t in d.tracks.values() {
            let id = track_def_id(t);
            if shared.contains(&id) {
                continue;
            }
            // a track that only its stream file defines brings its clock from there, unless the project file gives one
            let clock = streams.get(&id).and_then(|_| d.clocks.get(&t.clock.get()))?;
            if !clocks.iter().any(|c| c.key() == clock.key()) {
                clocks.push(clock.clone());
            }
        }
        Some(Self { said: said(&clocks), ..Self::of(d) })
    }

    pub(crate) fn of(d: &Described) -> Self {
        Self {
            backfill_of: d.notes.iter().find_map(|n| if let StoreNote::Backfill { of } = n { Some(*of) } else { None }),
            by_module: d.by_module(),
            of: made_of(d),
            said: said(d.clocks.values()),
        }
    }
}

/// What `clocks` say of their keys.
fn said<'a>(clocks: impl IntoIterator<Item = &'a Clock>) -> Arc<[Said]> {
    clocks.into_iter().map(|c| (c.key(), c.rate(), c.origin())).collect()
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

/// Which session of a closed run its clocks were read after: they change only with its sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Session {
    /// The compacts of the project before: each counts the entries anew
    compacts: u64,
    closes: u64,
    opened: u64,
}

impl Session {
    pub(crate) fn of(compacts: u64, state: &eventfull_core::RunState) -> Self {
        Self { compacts, closes: state.closes, opened: state.opened }
    }
}

/// Whether the project file's index can tell the clocks of the closed run of `state`: its bytes are there, and no track of
/// it is pruned, which its head defines and not its stream file.
pub(crate) fn can_tell_clocks(state: &eventfull_core::RunState) -> bool {
    !state.removed && state.pruned.is_empty()
}

/// The clocks of runs closed, as [Inner::run_clocks] read them.
pub(crate) type RunClocksRead = BTreeMap<RunId, (Session, Arc<RunClocks>)>;

impl Inner {
    /// What the maps of the modules' runs among `runs` need to know, `foreign` being clocks that something else names. A
    /// run may come more than once, with the definitions of each of its chains.
    ///
    /// A clock is foreign when a run that no module made defines it, any run the project knows, hidden and not opened
    /// ones too: `names` knows them all.
    pub(crate) fn modules(&self, runs: &[(RunId, &Described)], mut foreign: BTreeSet<ClockKey>, names: &ClockNames) -> Modules {
        let mut families = BTreeMap::new();
        for (run, d) in runs.iter().filter(|(_, d)| d.by_module()) {
            families.insert(*run, made_of(d).map_or(*run, |of| self.family_of(of)));
        }
        foreign.extend(names.recorded());
        // a run read before the project knows it
        for (run, d) in runs.iter().filter(|(run, _)| !families.contains_key(run)) {
            foreign.extend(d.clocks.values().map(|c| names.name(*run, c.key())));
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

    /// Whose the clocks of run `run` are; None for a run without a begin or whose bytes were removed. Those of a closed
    /// run are kept: they change only with its sessions.
    pub(crate) fn run_clocks(&self, run: RunId) -> Result<Option<Arc<RunClocks>>, StoreError> {
        if let Some(d) = self.described_held(run) {
            return Ok(Some(Arc::new(RunClocks::of(d?.as_ref()))));
        }
        let Some(false) = self.with_run_state(run, |r| r.removed) else {
            self.lock_run_clocks().remove(&run);
            return Ok(None);
        };
        // a run of another store is kept there, with the sessions that store knows
        if let Some(store) = self.unsaved_store(run) {
            return store.inner.run_clocks(run);
        }
        if let Some(p) = self.project.data_in(run)
            && p != self.project.id()
        {
            return self.referenced_store(p)?.inner.run_clocks(run);
        }
        let Some(session) = self.session_of(run) else { return Ok(None) };
        if let Some((of, held)) = self.lock_run_clocks().get(&run)
            && *of == session
        {
            return Ok(Some(Arc::clone(held)));
        }
        // not through the readers kept for timelines: this may be every run of the project, each asked once. What draws
        // keeps them open itself
        let mut d = match crate::RunOpener::of(self) {
            Some(_) => self.run_index_for(run, Need::Said)?.described()?,
            None => crate::parts::described_of(&self.open_run(run, OpenStreams::Untold)?)?,
        };
        let project = self.project.inner();
        // a stream file that is lost or damaged leaves its track's clock to what the project file says of it
        let index = project
            .path()
            .and_then(|path| crate::read::project_index::index_at(path, &self.files, project.grows()));
        if let Some(index) = index
            && crate::read::project_index::lacks_streams(&d)
        {
            index.take_beside(Arc::make_mut(&mut d), run);
        }
        let read = Arc::new(RunClocks::of(&d));
        self.lock_run_clocks().insert(run, (session, Arc::clone(&read)));
        Ok(Some(read))
    }

    /// The last session of run `run` as this store knows it.
    pub(crate) fn session_of(&self, run: RunId) -> Option<Session> {
        let compacts = self.project.inner().compacts();
        self.with_run_state(run, |r| Session::of(compacts, r))
    }

    /// Keep the clocks of the run of `live`, which its writer just closed with the stream files `streams`: its file grows
    /// with each run, and to read it again for one that ends would cost ever more, on the thread that asks next.
    pub(crate) fn keep_run_clocks(&self, live: &crate::live::LiveRun, streams: &Streams) {
        let Some((d, in_file)) = live.described().ok().zip(live.in_file()) else {
            return;
        };
        let Some(said) = RunClocks::as_closed(&d, in_file, streams) else {
            return;
        };
        if !said.by_module {
            let idle = crate::clock_names::clocks_of(live.run, &d).filter(|c| !said.said.iter().any(|s| s.0 == c.key));
            crate::clock_names::add_idle(&mut self.lock_idle_clocks(), idle);
        }
        let unsaved = self.unsaved_store(live.run);
        unsaved.as_ref().map_or(self, |s| &s.inner).keep_clocks(live.run, said);
    }

    /// Keep `said`, the clocks of the closed run `run` of this store, for its session.
    fn keep_clocks(&self, run: RunId, said: RunClocks) {
        // a pruned track is defined in its head, which no writer takes again
        if self.with_run_state(run, |r| r.pruned.is_empty()) == Some(true)
            && let Some(session) = self.session_of(run)
        {
            self.lock_run_clocks().insert(run, (session, Arc::new(said)));
        }
    }

    /// Read the clocks of `runs`, closed runs of this project's file in the sessions given, for [Self::run_clocks]: all in
    /// one pass over the file's index. Each says what opening it says; one the index can't tell for is left out, and the
    /// caller leaves out those that no index tells ([can_tell_clocks]).
    pub(crate) fn read_run_clocks(&self, runs: &[(RunId, Session)]) {
        let mut runs = runs.to_vec();
        {
            let held = self.lock_run_clocks();
            runs.retain(|(run, session)| held.get(run).is_none_or(|(of, _)| of != session));
        }
        let project = self.project.inner();
        let Some(path) = project.path().filter(|p| !runs.is_empty() && self.files.through().is_file(p)) else {
            return;
        };
        let Some(index) = crate::read::project_index::index_at(path, &self.files, project.grows()) else {
            return;
        };
        let mut read = Vec::new();
        for (run, session) in runs {
            if !self.copies(run) || !project.memory_tracks().chains_of(run).is_empty() {
                continue;
            }
            let Some((mut d, elsewhere)) = index.clocks_of(run.to_tape()) else {
                continue;
            };
            // clocks told without a file that is away are not kept
            if whole(|| self.take_stream_clocks(&mut d, run, path, &elsewhere)).is_ok() {
                read.push((run, (session, Arc::new(RunClocks::of(&d)))));
            }
        }
        self.lock_run_clocks().extend(read);
    }

    /// Take into `d`, what the project file `path` says of run `run`, the clocks of `tracks`, which only their stream files
    /// define, as [described_of](crate::parts::described_of) takes them. A file missing or that does not read gives none.
    fn take_stream_clocks(&self, d: &mut Described, run: RunId, path: &std::path::Path, tracks: &[TrackId]) -> Result<(), StoreError> {
        let dir = crate::layout::files_dir(path);
        for track in tracks {
            let Ok(place) = crate::stream_place::find_stream(&**self.files.through(), &dir, run, *track) else {
                continue;
            };
            let newest = place.newest(&**self.files.through()).path;
            if self.files.look(&newest, self.project.inner().grows()).is_none() {
                continue;
            }
            if let Ok(stream) = crate::project::stream_tracks::described(&place, &self.files, run.to_tape()) {
                crate::parts::take_stream_def(d, *track, (&stream, None))?;
            }
        }
        Ok(())
    }

    /// The clock graph as of now ([crate::Store::clock_graph]).
    pub(crate) fn clock_graph(self: &Arc<Self>) -> Result<ClockGraph, StoreError> {
        self.graph_of_shown(BTreeMap::new(), &self.clock_names())
    }

    /// [Self::clock_graph] as it is once run `run`, of definitions `described`, is shown; `names` name its clocks too.
    pub(crate) fn clock_graph_with(
        self: &Arc<Self>,
        run: RunId,
        described: Arc<Described>,
        names: &Arc<ClockNames>,
    ) -> Result<ClockGraph, StoreError> {
        self.graph_of_shown(BTreeMap::from([(run, described)]), names)
    }

    /// The clock graph of the runs shown or written and of `runs`.
    fn graph_of_shown(
        self: &Arc<Self>,
        mut runs: BTreeMap<RunId, Arc<Described>>,
        names: &Arc<ClockNames>,
    ) -> Result<ClockGraph, StoreError> {
        let layers = self.layers();
        let mut want: BTreeSet<RunId> = self.held_runs().into_iter().collect();
        want.extend(layers.values().flatten().map(|l| l.run));
        for run in want {
            if let Entry::Vacant(e) = runs.entry(run) {
                e.insert(self.described(run)?);
            }
        }
        graph_of(self, &layers, &runs, names)
    }
}

impl crate::StoreWriter {
    /// Whether runs of `inputs` define the key of `clock`, and none of them as `clock` does: what the run writes of it
    /// would not lie where its inputs do.
    ///
    /// No other run is asked: each run of a project reads its own clocks, and those that define a key otherwise are other
    /// clocks ([clock_names](crate::clock_names)). A run whose bytes are gone or do not read says nothing.
    #[must_use]
    pub fn clock_differs(&self, clock: &Clock, inputs: &BTreeSet<RunId>) -> bool {
        // whether the run says the same of the key; None where it says nothing
        let alike = |run: RunId| {
            let of = self.inner.described(run).ok()?;
            of.clocks.values().find(|c| c.key() == clock.key()).map(|c| c == clock)
        };
        let said: Vec<bool> = inputs.iter().filter_map(|run| alike(*run)).collect();
        !said.is_empty() && !said.contains(&true)
    }
}

impl crate::Store {
    /// The clock graph as of now, see the [module docs](self): the current map of every clock pair, the forest of
    /// them, loops, conflicts and failures, and routes between clocks.
    pub fn clock_graph(&self) -> Result<ClockGraph, StoreError> {
        self.inner.clock_graph()
    }
}
