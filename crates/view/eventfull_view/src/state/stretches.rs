//! The view's play to the end of a recorded stretch and its jumps between their starts and ends (TL-359).

use std::sync::Arc;

use eventfull_time::{AxisAnchor, FloatSecs, Moment, Rounding, Tick, TickSpan};

use super::ViewState;
use crate::moments::Exact;
use crate::spans::Spans;
use crate::speed::Speed;
use crate::stretches::{EdgesOf, LaneEdges};
use crate::window::WindowError;

/// How long after a start or end was passed a jump back from a playing playhead still leaves it behind, on the clock of the
/// wall: repeated jumps get further back while it plays on.
const PASSED: FloatSecs = FloatSecs::of(0.5);

impl ViewState {
    /// The recorded stretches a play to a stretch's end and the jumps go by, on the reference clock (TL-359).
    pub fn stretches(&self) -> &Arc<Spans> {
        &self.stretches
    }

    /// Sets the recorded stretches: the widget sets those of the lanes selected, else of all lanes shown, each frame.
    pub fn set_stretches(&mut self, stretches: &Arc<Spans>) {
        if !Arc::ptr_eq(&self.stretches, stretches) {
            self.stretches = Arc::clone(stretches);
        }
    }

    /// Sets where the recorded stretches of any one of those lanes start and end, for the jumps by [EdgesOf::AnyLane]
    /// (TL-359); a host that sets none has no such jump but the one back to the run's start.
    pub fn set_lane_edges(&mut self, edges: &Arc<LaneEdges>) {
        if !Arc::ptr_eq(&self.lane_edges, edges) {
            self.lane_edges = Arc::clone(edges);
        }
    }

    /// Plays to the end of the recorded stretch under the playhead, or of the next one where there is none under it,
    /// and pauses there (TL-359); playing backward, to its start. Playing already, it goes on at its speed and stops
    /// there. With no stretch left that way it starts at the first one again, as a play from the end of a run does.
    /// While it plays to a stretch's end, it pauses. False without a recorded stretch: nothing changes.
    ///
    /// # Errors
    ///
    /// The window holds no time of the clock to play from.
    pub fn play_stretch(&mut self) -> Result<bool, WindowError> {
        if self.transport.plays_stretch() {
            self.pause();
            return Ok(true);
        }
        let speed = self.transport.playing().unwrap_or(Speed::FORWARD);
        let reverse = speed.is_reverse();
        let ends = (self.stretches.as_slice().first(), self.stretches.as_slice().last());
        let (Some(first), Some(last)) = ends else { return Ok(false) };
        let again = if reverse { last.end() } else { first.start() };
        let from = self.stands_at(reverse)?;
        if self.stretches.stretch_stop(tick_ahead(from, reverse), reverse).is_none() {
            self.set_cursor(Some(again));
        }
        if self.transport.playing().is_none() {
            self.transport.play(speed);
        }
        self.transport.set_stretch();
        Ok(true)
    }

    /// What the first play button and Space do (TL-359): pauses whatever plays, else plays to the end of a recorded stretch
    /// ([Self::play_stretch]). False where nothing changed.
    ///
    /// # Errors
    ///
    /// The window holds no time of the clock to play from.
    pub fn toggle_play(&mut self) -> Result<bool, WindowError> {
        if self.transport.playing().is_none() {
            return self.play_stretch();
        }
        self.pause();
        Ok(true)
    }

    /// What the second play button and Shift+Space do (TL-359): plays on over the gaps to the end of the run
    /// ([Transport::play_through](crate::Transport::play_through)), or pauses while it does.
    pub fn toggle_through(&mut self) {
        if self.transport.plays_through() {
            self.pause();
        } else {
            self.transport.play_through();
        }
    }

    /// Where the play under way pauses: the end of the recorded stretch it plays to (TL-359). None while it plays on, and
    /// while paused. A host's player asks each frame.
    pub fn play_until(&mut self) -> Option<Tick> {
        let from = self.cursor?;
        self.aim(from);
        self.transport.until
    }

    /// Finds where a play to a stretch's end stops, going on from `from`, unless it is found already.
    pub(super) fn aim(&mut self, from: Exact) {
        if !self.transport.plays_stretch() || self.transport.until.is_some() {
            return;
        }
        let reverse = self.transport.playing().is_some_and(Speed::is_reverse);
        self.transport.until = self.stretches.stretch_stop(tick_ahead(from, reverse), reverse);
    }

    /// Whether a rewind to `start` would move the playhead. With none placed, only back: false where the view begins at
    /// `start` or before it.
    pub fn stands_off(&self, start: Tick) -> bool {
        match self.cursor {
            Some(at) => at.moment() != Moment::at(start),
            None => self.stands_at(false).is_ok_and(|at| at.tick() > start),
        }
    }

    /// Where the jump to the nearest start or end of a recorded stretch goes, the `later` one or the earlier (TL-359), in a
    /// view of `run`, stopping at those `of` says: before the first one, the run's start. None where there is none that
    /// way. While it plays, one passed within the last half second counts as behind it.
    pub fn stretch_edge(&self, later: bool, of: EdgesOf, run: Option<TickSpan>) -> Option<Tick> {
        let place = self.stands_at(false).ok()?.moment();
        // from between two ticks, the tick before is behind and the one after ahead
        let near = |m: Moment| if later { Some(m.floor()) } else { m.ceil() };
        let at = near(place)?;
        let from = self.passed_from((place, at), later).and_then(near).unwrap_or(at);
        if later {
            // what is being written ends where the run does now
            let end = |t: Tick| run.map_or(t, |r| if t == Tick(i64::MAX) { r.end() } else { t });
            let next = match of {
                EdgesOf::Together => self.stretches.edge_after(from),
                EdgesOf::AnyLane => self.lane_edges.after(from),
            };
            return next.map(end).filter(|&t| t > at && t < Tick(i64::MAX));
        }
        let start = || run.map(|r| r.start()).filter(|&t| t < from);
        let before = match of {
            EdgesOf::Together => self.stretches.edge_before(from),
            EdgesOf::AnyLane => self.lane_edges.before(from),
        };
        before.filter(|&t| t > Tick(i64::MIN)).or_else(start)
    }

    /// Puts the playhead at the nearest start or end of a recorded stretch, the `later` one or the earlier, as
    /// [Self::rewind] does ([Self::stretch_edge], TL-359). False where there is none that way.
    ///
    /// # Errors
    ///
    /// The window could not move there.
    pub fn jump_stretch(&mut self, later: bool, of: EdgesOf, run: Option<TickSpan>) -> Result<bool, WindowError> {
        let Some(to) = self.stretch_edge(later, of, run) else {
            return Ok(false);
        };
        self.rewind(to)?;
        Ok(true)
    }

    /// Where a jump from `place`, the tick `at` or beside it, counts from while playing away from the target: a little past
    /// it, so the edge just left does not hold the playhead. None while it plays no such way.
    fn passed_from(&self, (place, at): (Moment, Tick), later: bool) -> Option<Moment> {
        let speed = self.transport.playing().filter(|s| s.is_reverse() == later)?;
        if speed.whole().is_none() {
            // less than a tick at the slowest speeds
            return speed.turned().reach(place, PASSED, self.clock.ticks_per_second()?);
        }
        let back = FloatSecs::of(-PASSED.get() * speed.lossy());
        let anchor = AxisAnchor::new(self.clock.key(), at);
        anchor.tick_at(&self.clock, back, Rounding::NearestEven).map(Moment::at)
    }

    /// Where a play begins: the cursor, else the edge of the window it plays from.
    pub(super) fn stands_at(&self, reverse: bool) -> Result<Exact, WindowError> {
        if let Some(t) = self.cursor {
            return Ok(t);
        }
        let visible = self.visible()?;
        Ok(if reverse { visible.end().into() } else { visible.start().into() })
    }
}

/// The whole tick a play from `from` counts from: the one below it, playing backward (`reverse`) the one above, as the tick
/// below is still ahead then.
fn tick_ahead(from: Exact, reverse: bool) -> Tick {
    let above = from.moment().ceil().filter(|_| reverse && !from.is_whole());
    above.unwrap_or(from.tick())
}
