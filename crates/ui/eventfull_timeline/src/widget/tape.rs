//! Where the project's tape starts and ends on the view's clock (TL-311), found from every track of the catalogue,
//! shown in a lane or not.

use std::sync::Arc;

use eventfull_store::{Change, LayerPlace, Store, TrackFacts, TrackShape, Tracks};
use eventfull_time::{ClockKey, Tick};
use eventfull_view::TimeAxis;
use eventfull_view::events::EventLayers;
use eventfull_view::tape::{Tape, TapeEnds};
use eventfull_view::unrecorded::along;

use super::Timeline;
use crate::lane::reads::{Reach, Readers};
use crate::lane::routes::Routes;

/// The tape found last, and whether it is due again.
#[derive(Debug, Default)]
pub(crate) struct TapeFinder {
    /// The view's clock it was found on.
    on: Option<ClockKey>,
    /// A project call that touched a track, a run or a catalogue change happened since.
    due: bool,
    /// A run being written held nothing when it was found: its first items say where it starts.
    waiting: bool,
    tape: Option<Tape>,
    /// One track's stretches, kept for their room.
    scratch: Vec<Reach>,
}

impl TapeFinder {
    /// Takes in what the store changed, the catalogue `moved` among it.
    pub(crate) fn changed(&mut self, moved: bool, changes: &[Change]) {
        let may_move = |c: &Change| match c {
            Change::Track { .. } | Change::Covered { .. } => false,
            Change::Project { tracks, .. } => !tracks.is_none(),
            Change::Run { .. } => true,
        };
        self.due |= moved || self.waiting || changes.iter().any(may_move);
    }

    /// Has the tape found again: a read of the last look lacked bytes of another PC that came since.
    pub(crate) fn again(&mut self) {
        self.due = true;
    }

    /// The tape on the view's clock `to`, found again after a change; none while no run holds anything. A track
    /// without a map to that clock is left out: it draws on an axis of its own.
    pub(crate) fn find(
        &mut self,
        store: &Store,
        (readers, tracks): (&mut Readers, &Tracks),
        routes: &mut Routes,
        to: ClockKey,
    ) -> Option<Tape> {
        if !self.due && self.on == Some(to) {
            return self.tape;
        }
        (self.due, self.on, self.waiting, self.tape) = (false, Some(to), false, None);
        for facts in tracks.stored_tracks() {
            let Ok(map) = routes.get(tracks.clock_graph(), facts.run, facts.clock, to) else {
                continue;
            };
            let place = map.map(|m| LayerPlace::new(Arc::clone(m)));
            readers.reach(facts, &mut self.scratch);
            for r in &self.scratch {
                let Some(from) = r.from.or_else(|| first_item(store, readers, facts)) else {
                    self.waiting |= r.live;
                    continue;
                };
                let end = r.to.map_or(from, |t| t.max(from));
                let on = |t: Tick| place.as_ref().map_or(t, |p| Tick(p.bound(t.0)));
                let found = Tape { from: on(from), to: on(end), live: r.live };
                self.tape = Some(self.tape.map_or(found, |t| t.and(found)));
            }
        }
        self.tape
    }
}

/// The start of the first item of `facts`' track; none while it holds none.
pub(crate) fn first_item(store: &Store, readers: &mut Readers, facts: &TrackFacts) -> Option<Tick> {
    let first = match facts.kind {
        TrackShape::Events { .. } => EventLayers::Many(readers.reads(store, facts).ok()?).first_start().ok()?,
        TrackShape::Series { .. } => readers.series_first(store, facts),
        TrackShape::Grid { .. } => readers.grid_first(store, facts),
    };
    first.map(Tick)
}

impl Timeline {
    /// Where the project starts and ends on the view's clock, as last laid out (TL-311); none while no run holds
    /// anything.
    pub fn tape(&self) -> Option<Tape> {
        self.shown.tape.map(|(t, _)| t)
    }

    /// The tape's ends on `axis` in this frame, its live edge [Self::live_edge].
    pub(super) fn tape_ends(&self, axis: &TimeAxis) -> Option<TapeEnds> {
        let (tape, _) = self.shown.tape?;
        let aff = axis.anchor().same_clock(&self.request.clock)?;
        Some(tape.ends(axis, &aff, self.live_edge()))
    }

    /// How far the project has come in this frame, on the view's clock: the host's now, else the frame's run end, or
    /// the live edge of a lane's run where that has come further.
    pub(super) fn live_edge(&self) -> Option<Tick> {
        let clock = self.request.clock.key();
        let edges = self.request.edges.iter().filter(|e| e.clock == clock).map(|e| e.at);
        self.now.or(self.request.end).into_iter().chain(edges).max()
    }

    /// The tick the not recording marks are held to and where it lies along the axis: the host's now while a run is
    /// being written, or the end of a stopped one past it; none where the marks end by themselves.
    pub(super) fn marks_to(&self) -> Option<(Tick, f64)> {
        let (tape, to_along) = self.shown.tape.filter(|(t, _)| t.live)?;
        let now = self.now_at?;
        Some(if tape.to > now.0 { (tape.to, to_along) } else { now })
    }
}

/// `tape` with where its last known end lies along `axis`, for clock `clock` of the view.
pub(crate) fn laid(tape: Option<Tape>, axis: &TimeAxis, clock: &eventfull_time::Clock) -> Option<(Tape, f64)> {
    let tape = tape?;
    Some((tape, along(axis, &axis.anchor().same_clock(clock)?, tape.to)))
}
