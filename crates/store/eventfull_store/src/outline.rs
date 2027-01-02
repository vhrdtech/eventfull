//! The outline of a timeline's track: what a question asks of it that reads no item (CORE-291).
//!
//! It names the run owning each tick, each run's state and the ticks its items take, and holds no file of a run open. A store
//! keeps the outlines of settled tracks longer than their opened runs ([crate::opened_runs]).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_time::{ClockKey, TickSpan};

use crate::held_bytes::{of_list, of_map, of_nodes};
use crate::merge::Owned;
use crate::timeline::{Covered, Owner, TrackState};

/// One run of an outline.
#[derive(Debug, Clone, Copy)]
pub(crate) struct OutlineRun {
    pub run: RunId,
    pub state: TrackState,
    /// The ticks its items take, on the track's clock
    pub extent: Option<TickSpan>,
    /// Whether its record was read
    pub has_record: bool,
}

/// See the [module docs](self).
#[derive(Debug)]
pub(crate) struct Outline {
    pub clock: Option<ClockKey>,
    runs: Vec<OutlineRun>,
    slots: BTreeMap<RunId, usize>,
    /// The backfill runs read with them
    backfills: BTreeSet<RunId>,
    owned: Arc<[Owned]>,
    /// The runs owning some tick, in order of their newest layer, newest first
    current: Vec<RunId>,
}

impl Outline {
    /// Of the runs `runs`, read with `backfills`, each owning the ticks `owned` names by its slot, their layers' runs `layers`, oldest first.
    pub(crate) fn new(
        clock: Option<ClockKey>,
        (runs, backfills): (Vec<OutlineRun>, BTreeSet<RunId>),
        owned: Arc<[Owned]>,
        layers: impl DoubleEndedIterator<Item = RunId>,
    ) -> Self {
        let slots: BTreeMap<RunId, usize> = runs.iter().enumerate().map(|(slot, r)| (r.run, slot)).collect();
        let mut owns = vec![false; runs.len()];
        for o in owned.iter() {
            if let Some(owns) = owns.get_mut(o.run) {
                *owns = true;
            }
        }
        // each once: a run is taken out as it is named
        let mut take = |run: &RunId| slots.get(run).and_then(|slot| owns.get_mut(*slot)).is_some_and(std::mem::take);
        let current = layers.rev().filter(|run| take(run)).collect();
        Self { clock, runs, slots, backfills, owned, current }
    }

    /// Run `run` of the track.
    pub(crate) fn run(&self, run: RunId) -> Option<&OutlineRun> {
        self.slots.get(&run).and_then(|slot| self.runs.get(*slot))
    }

    /// [TimelineTrack::current](crate::TimelineTrack::current).
    pub(crate) fn current(&self) -> &[RunId] {
        &self.current
    }

    /// [TimelineTrack::coverage](crate::TimelineTrack::coverage).
    pub(crate) fn coverage(&self, range: TickSpan) -> Vec<Covered> {
        let mut out = Vec::new();
        let instant = range.is_instant();
        let mut at = range.start();
        let from = self.owned.partition_point(|o| o.span.end() <= range.start());
        for o in self.owned.get(from..).unwrap_or_default() {
            if o.span.start() >= range.end() && !(instant && o.span.start() == range.start()) {
                break;
            }
            let Some(span) = o.span.intersect(range) else { continue };
            if instant && !o.span.contains(range.start()) {
                continue;
            }
            if span.start() > at {
                out.push(Covered {
                    span: TickSpan::new(at, span.start()).expect("ordered"),
                    owner: None,
                });
            }
            let run = self.runs.get(o.run).expect("owned spans name the track's runs");
            out.push(Covered { span, owner: Some(Owner { run: run.run, state: run.state }) });
            at = span.end();
        }
        if at < range.end() || (instant && out.is_empty()) {
            out.push(Covered {
                span: TickSpan::new(at, range.end()).expect("ordered"),
                owner: None,
            });
        }
        out
    }

    /// Whether the track reads run `run`, a layer's or a backfill run.
    pub(crate) fn reads(&self, run: RunId) -> bool {
        self.slots.contains_key(&run) || self.backfills.contains(&run)
    }

    /// About how many bytes it takes.
    pub(crate) fn held_bytes(&self) -> usize {
        size_of::<Self>()
            + of_list(&self.runs)
            + of_map(&self.slots)
            + of_nodes(self.backfills.len(), size_of::<RunId>())
            + size_of_val(&*self.owned)
            + of_list(&self.current)
    }
}
