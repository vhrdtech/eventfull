//! The view's play to the end of a recorded stretch and its jumps between their starts and ends (TL-359).

use std::sync::Arc;

use eventfull_time::{AxisAnchor, FloatSecs, Rounding, Tick, TickSpan};

use super::ViewState;
use crate::spans::Spans;
use crate::transport::Speed;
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
            self.transport.pause();
            return Ok(true);
        }
        let speed = self.transport.playing().unwrap_or(Speed::FORWARD);
        let reverse = speed.is_reverse();
        let ends = (self.stretches.as_slice().first(), self.stretches.as_slice().last());
        let (Some(first), Some(last)) = ends else { return Ok(false) };
        let again = if reverse { last.end() } else { first.start() };
        let from = self.stands_at(reverse)?;
        if self.stretches.stretch_stop(from, reverse).is_none() {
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
        self.transport.pause();
        Ok(true)
    }

    /// What the second play button and Shift+Space do (TL-359): plays on over the gaps to the end of the run
    /// ([Transport::play_through](crate::Transport::play_through)), or pauses while it does.
    pub fn toggle_through(&mut self) {
        if self.transport.plays_through() {
            self.transport.pause();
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
    pub(super) fn aim(&mut self, from: Tick) {
        if !self.transport.plays_stretch() || self.transport.until.is_some() {
            return;
        }
        let reverse = self.transport.playing().is_some_and(Speed::is_reverse);
        self.transport.until = self.stretches.stretch_stop(from, reverse);
    }

    /// Where the jump to the nearest start or end of a recorded stretch goes, the `later` one or the earlier (TL-359), in a
    /// view of `run`: before the first one, the run's start. None where there is none that way. While it plays, one passed
    /// within the last half second counts as behind it.
    pub fn stretch_edge(&self, later: bool, run: Option<TickSpan>) -> Option<Tick> {
        let at = self.stands_at(false).ok()?;
        let from = self.passed_from(at, later);
        if later {
            // what is being written ends where the run does now
            let end = |t: Tick| run.map_or(t, |r| if t == Tick(i64::MAX) { r.end() } else { t });
            return self.stretches.edge_after(from).map(end).filter(|&t| t > at && t < Tick(i64::MAX));
        }
        let start = || run.map(|r| r.start()).filter(|&t| t < from);
        self.stretches.edge_before(from).filter(|&t| t > Tick(i64::MIN)).or_else(start)
    }

    /// Puts the playhead at the nearest start or end of a recorded stretch, the `later` one or the earlier, as
    /// [Self::rewind] does ([Self::stretch_edge], TL-359). False where there is none that way.
    ///
    /// # Errors
    ///
    /// The window could not move there.
    pub fn jump_stretch(&mut self, later: bool, run: Option<TickSpan>) -> Result<bool, WindowError> {
        let Some(to) = self.stretch_edge(later, run) else {
            return Ok(false);
        };
        self.rewind(to)?;
        Ok(true)
    }

    /// Where a jump from `at` counts from: while playing away from the target, a little past it, so the edge just left does
    /// not hold the playhead.
    fn passed_from(&self, at: Tick, later: bool) -> Tick {
        let Some(speed) = self.transport.playing().filter(|s| s.is_reverse() == later) else {
            return at;
        };
        let back = FloatSecs::of(-PASSED.get() * f64::from(speed.times()));
        AxisAnchor::new(self.clock.key(), at)
            .tick_at(&self.clock, back, Rounding::NearestEven)
            .unwrap_or(at)
    }

    /// Where a play begins: the cursor, else the edge of the window it plays from.
    pub(super) fn stands_at(&self, reverse: bool) -> Result<Tick, WindowError> {
        if let Some(t) = self.cursor {
            return Ok(t);
        }
        let visible = self.visible()?;
        Ok(if reverse { visible.end() } else { visible.start() })
    }
}
