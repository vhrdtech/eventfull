//! What a lane shows of each run, for its filter (TL-387).

use eventfull_core::RunId;
use eventfull_store::{LaneTrack, Store, TrackFacts, TrackShape, Tracks};
use eventfull_time::{Clock, ClockKey, Tick, TickSpan};
use eventfull_view::events::{EventLayer, EventLayers};
use eventfull_view::filter::{ItemPart, LaneFilter, LaneParts, Matches, Numbering, TimePart};
use exact_units::Ratio64;

use super::{LaneError, Readers, layer_reach};

/// What a lane is laid out from, as its filter names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PartsOf {
    /// The items of an events track.
    Items,
    /// The time of a track: of samples, time steps, pictures, or the numbers in its items.
    Time,
}

/// A lane as its filter is read against it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FilteredLane<'a> {
    /// The catalogue's tracks.
    pub tracks: &'a Tracks,
    /// The lane's track.
    pub track: LaneTrack,
    /// Whether the host handed frames for it: it shows pictures.
    pub pictures: bool,
    /// The run it shows in place of its track's layers.
    pub instead: Option<RunId>,
}

impl<'r> Readers<'r> {
    /// What `lane` shows of each run; `filter` for whether it still names a state track's items.
    pub(crate) fn filter_parts(&mut self, store: &Store, lane: &FilteredLane<'_>, filter: &LaneFilter) -> Result<LaneParts, LaneError> {
        let facts = lane.tracks.stored(lane.track).ok_or(LaneError::NotReadable)?;
        let alone = lane.track.run.or(lane.instead);
        let of = if lane.pictures || lane.tracks.field(lane.track).is_some() {
            PartsOf::Time
        } else {
            PartsOf::Items
        };
        match facts.kind {
            TrackShape::Events { .. } => self.event_parts(store, facts, (of, alone), filter),
            // a run of these does not show alone
            _ if alone.is_some() => Ok(LaneParts::None),
            TrackShape::Series { .. } => self.series_parts(store, facts),
            TrackShape::Grid { .. } => self.step_parts(store, facts),
        }
    }

    /// The one layer of a lane of `facts` that shows run `alone` in place of its track's layers; None where it shows those.
    pub(crate) fn lone_layer(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        alone: Option<RunId>,
    ) -> Result<Option<EventLayer<'r>>, LaneError> {
        let Some(run) = alone else { return Ok(None) };
        let reads = self.pinned_reads(store, facts, run)?;
        Ok(Some(EventLayer::placed(reads, self.peek_place(facts, run), i64::MIN, None)?))
    }

    /// What `f` makes of the layers a lane of `facts` reads: run `alone` in place of its track's, where it shows one.
    pub(crate) fn with_layers<R>(
        &mut self,
        store: &Store,
        (facts, alone): (&TrackFacts, Option<RunId>),
        f: impl FnOnce(EventLayers<'_, 'r>) -> R,
    ) -> Result<R, LaneError> {
        Ok(match self.lone_layer(store, facts, alone)? {
            Some(layer) => f(EventLayers::Many(core::slice::from_ref(&layer))),
            None => f(EventLayers::Many(self.reads(store, facts)?)),
        })
    }

    /// Whether run `run` still writes `facts`' track.
    fn is_written(&self, facts: &TrackFacts, run: RunId) -> bool {
        self.runs.live.contains(&run) && !self.runs.stopped.contains(&facts.lane())
    }

    /// Ticks a second of the clock `key` in run `run`; None for one that counts places, or is not known.
    fn rate(&mut self, store: &Store, run: RunId, key: ClockKey) -> Option<Ratio64> {
        let described = self.described(store, run).ok()?;
        described.clocks.values().find(|k| k.key() == key).and_then(Clock::ticks_per_second)
    }

    fn event_parts(
        &mut self,
        store: &Store,
        facts: &TrackFacts,
        (of, alone): (PartsOf, Option<RunId>),
        filter: &LaneFilter,
    ) -> Result<LaneParts, LaneError> {
        let described = self.described(store, facts.run)?;
        let def = described.track_by_id(facts.id);
        if of == PartsOf::Items && def.is_some_and(eventfull_view::clips::is_clip_track) {
            return Ok(LaneParts::None);
        }
        let is_state = def.is_some_and(|d| d.repeat.state().is_some());
        let peeked = self.lone_layer(store, facts, alone)?;
        let (runs, layers): (Vec<RunId>, &[EventLayer<'_>]) = if let Some(layer) = &peeked {
            (alone.into_iter().collect(), core::slice::from_ref(layer))
        } else {
            self.reads(store, facts)?;
            (self.layer_runs(facts).collect(), self.layers(facts.lane()).unwrap_or_default())
        };
        let runs: Vec<(RunId, bool)> = runs.into_iter().map(|r| (r, self.is_written(facts, r))).collect();
        if of == PartsOf::Items {
            let is_live: Vec<bool> = runs.iter().map(|(_, live)| *live).collect();
            let mut parts = EventLayers::Many(layers).item_parts(&is_live)?;
            number(&mut parts, layers, (&runs, is_state), filter);
            return Ok(LaneParts::Items(parts));
        }
        let found: Vec<_> = layers
            .iter()
            .zip(&runs)
            .filter_map(|(l, (run, is_live))| {
                let reach = layer_reach(l)?;
                let shown = TickSpan::new(Tick(reach.first), Tick(reach.end))?;
                Some((*run, *is_live, shown, l.reads().place().cloned()))
            })
            .collect();
        let mut parts = Vec::with_capacity(found.len());
        for (run, is_live, shown, place) in found {
            let clock = place.as_ref().map_or(facts.clock, |p| p.map().from());
            parts.push(TimePart { run, shown, rate: self.rate(store, run, clock), place, is_live });
        }
        Ok(LaneParts::Time(parts))
    }

    /// The parts of a series: a run's stretches without another's between them are one, the gaps in it not judged.
    fn series_parts(&mut self, store: &Store, facts: &TrackFacts) -> Result<LaneParts, LaneError> {
        let s = self.series_of(store, facts)?;
        let places: Vec<_> = s.merge.sources.iter().map(|x| (x.run, s.layers.place(x.run))).collect();
        let mut found: Vec<(usize, TickSpan)> = Vec::new();
        for st in s.track.stretches() {
            let Some(span) = st.first_tick().zip(st.last_tick()).and_then(|(a, b)| TickSpan::new(Tick(a), Tick(b))) else {
                continue;
            };
            match found.last_mut() {
                Some((source, held)) if *source == st.source => *held = held.hull(span),
                _ => found.push((st.source, span)),
            }
        }
        let mut parts = Vec::with_capacity(found.len());
        for (source, shown) in found {
            let (run, place) = places.get(source).cloned().unwrap_or((facts.run, None));
            let clock = place.as_ref().map_or(facts.clock, |p| p.map().from());
            parts.push(TimePart {
                run,
                shown,
                rate: self.rate(store, run, clock),
                place,
                is_live: self.is_written(facts, run),
            });
        }
        Ok(LaneParts::Time(parts))
    }

    /// The parts of a grid: the time steps each run owns.
    fn step_parts(&mut self, store: &Store, facts: &TrackFacts) -> Result<LaneParts, LaneError> {
        let mut parts = Vec::new();
        for (run, part) in self.grid_parts(store, facts)? {
            let Some(shown) = part.shown().and_then(|(_, (a, b))| TickSpan::new(Tick(a), Tick(b))) else {
                continue;
            };
            let clock = part.place.as_ref().map_or(facts.clock, |p| p.map().from());
            parts.push(TimePart {
                run,
                shown,
                rate: self.rate(store, run, clock),
                place: part.place,
                is_live: self.is_written(facts, run),
            });
        }
        Ok(LaneParts::Time(parts))
    }
}

/// Says of each of `parts` whether the result of its run in `filter` still names them, for states
/// and open items: three reads a layer. [LateVerdicts](eventfull_view::filter::LateVerdicts) asks it of those of backfill runs.
fn number(parts: &mut [ItemPart], layers: &[EventLayer<'_>], (runs, is_state): (&[(RunId, bool)], bool), filter: &LaneFilter) {
    for part in parts {
        let Some(Matches::Items(m)) = filter.run(part.run) else { continue };
        let Some(layer) = layers.iter().zip(runs).find(|(_, (r, _))| *r == part.run).map(|(l, _)| l) else {
            continue;
        };
        let reads = layer.reads().run_reads().own();
        part.numbering = match m.is_numbered_as(|o| reads.start(o).ok().flatten().map(Tick)) {
            Some(false) => Numbering::Moved,
            None if is_state => Numbering::Unknown,
            Some(true) | None => Numbering::Kept,
        };
    }
}
