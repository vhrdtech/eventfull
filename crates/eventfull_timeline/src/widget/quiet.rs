//! The stretches where no shown track has data (TL-50), which a view folds: found from what the store's timeline says
//! each track's layers own, never from items, once per project call or catalogue change.
//!
//! A track's data is each stretch of its ticks a layer owns ([TimelineTrack::coverage]): its put's range, else what
//! its run covers, else the run's extent. A gap a producer recorded ([Store::gaps]) is owned by no layer, so it is
//! quiet too. The last stretch of a run being written reaches on past its end unless its put has a range: the live
//! edge never folds, and a producer's run shown over its input's span keeps the folds after it. A track with no
//! layer is its run alone, whose extent the timeline does not give: it holds every tick, so nothing folds. A track
//! on a clock with no map to the view's draws on its own axis and is left out. A run being written whose layer owns
//! no tick yet (no item, no range) is looked at again on its next items.

use std::collections::BTreeSet;
use std::sync::Arc;

use eventfull_core::RunId;
use eventfull_store::{Change, Store, TimelineTrack, Tracks};
use eventfull_time::{ClockKey, ClockMap, Tick, TickSpan};
use eventfull_view::Spans;

use super::routes::Routes;

/// The quiet stretches found last, and whether they are due again.
#[derive(Debug, Default)]
pub(crate) struct Quiet {
    /// The view's clock they were found on.
    on: Option<ClockKey>,
    /// A project call or a catalogue change happened since.
    due: bool,
    /// A layer of a run being written owned no tick when they were found: its first items will.
    waiting: bool,
    spans: Arc<Spans>,
}

impl Quiet {
    /// Takes in what the store changed: a put, a withdrawal, a run begun or closed, the catalogue `moved`; new items
    /// only while a run being written owned no tick.
    pub(crate) fn changed(&mut self, moved: bool, changes: &[Change]) {
        let timeline = |c: &Change| match c {
            Change::Project { .. } | Change::Run { .. } => true,
            Change::Track { .. } => self.waiting,
        };
        self.due |= moved || changes.iter().any(timeline);
    }

    /// The quiet stretches of `tracks` on the view's clock `to`, found again when the timeline or the clock changed.
    pub(crate) fn spans(&mut self, store: &Store, tracks: &Tracks, routes: &mut Routes, to: ClockKey) -> &Arc<Spans> {
        if self.due || self.on != Some(to) {
            let (found, waiting) = find(store, tracks, routes, to);
            self.waiting = waiting;
            if found != *self.spans {
                self.spans = Arc::new(found);
            }
            self.on = Some(to);
            self.due = false;
        }
        &self.spans
    }
}

/// Where no track of `tracks` has data on clock `to`, between the first data and the last; whether a layer of a run
/// being written owned no tick.
fn find(store: &Store, tracks: &Tracks, routes: &mut Routes, to: ClockKey) -> (Spans, bool) {
    let Ok(timeline) = store.timeline_apart(tracks.apart()) else {
        return (Spans::default(), false);
    };
    let mut live: BTreeSet<RunId> = store.snapshot().map(|s| s.runs.keys().copied().collect()).unwrap_or_default();
    live.extend(tracks.facts().filter(|f| f.live).map(|f| f.run));
    let (mut data, mut waiting) = (Vec::new(), false);
    for f in tracks.facts() {
        let layers = timeline.lane_layers(f.lane());
        if layers.is_empty() {
            return (Spans::default(), false);
        }
        let Ok(track) = timeline.lane(f.lane()) else {
            return (Spans::default(), false);
        };
        let Ok(map) = routes.get(tracks.clock_graph(), track.clock.unwrap_or(f.clock), to) else {
            continue;
        };
        let owners = owned(&track, &live, map.map(Arc::as_ref), &mut data);
        waiting |= layers.iter().any(|l| live.contains(&l.run) && !owners.contains(&l.run));
    }
    (Spans::new(data).between(), waiting)
}

/// Pushes onto `out` each stretch of `track` a layer owns, on the view's clock through `map`, the last of a run in
/// `live` reaching on unless a range bounds it; the runs owning some tick.
fn owned(track: &TimelineTrack, live: &BTreeSet<RunId>, map: Option<&ClockMap>, out: &mut Vec<TickSpan>) -> BTreeSet<RunId> {
    let every = TickSpan::new(Tick(i64::MIN), Tick(i64::MAX)).expect("the whole tick line is ordered");
    let covered = track.coverage(every);
    let last = covered.iter().rposition(|c| c.owner.is_some());
    let mut owners = BTreeSet::new();
    for (k, c) in covered.iter().enumerate() {
        let Some(owner) = c.owner else { continue };
        owners.insert(owner.run);
        let open = Some(k) == last && live.contains(&owner.run) && reaches_on(track, owner.run);
        let span = match map {
            None => Some(c.span),
            Some(m) => m.image(c.span).hull,
        };
        let Some(span) = span else { continue };
        let end = if open { Tick(i64::MAX) } else { span.end() };
        out.extend(TickSpan::new(span.start(), end));
    }
    owners
}

/// Whether run `run` may come to own ticks past what it owns now: its newest layer of `track` is put without a range.
/// A range bounds it, as a producer's run shown over its input's span.
fn reaches_on(track: &TimelineTrack, run: RunId) -> bool {
    track.layers.iter().rev().find(|l| l.run == run).is_none_or(|l| l.range.is_none())
}
