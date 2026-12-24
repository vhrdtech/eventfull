//! A play under way (IX-15): where its playhead stands at any time, by one formula for the view that plays and for the
//! views linked to it.

use std::sync::Arc;

use eventfull_time::{AxisAnchor, Clock, FloatSecs, Rounding, Tick, TickSpan};

use crate::context::ViewId;
use crate::through::Through;
use crate::transport::{PlayClock, Speed};

/// The numbers of a play: where it was at one time of the play clock, how fast it goes, and where it stops or wraps.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Course {
    /// Where the playhead stood at `since`.
    pub(crate) from: Tick,
    /// The play clock's time then.
    pub(crate) since: FloatSecs,
    pub(crate) speed: Speed,
    /// The range it plays again and again.
    pub(crate) loops: Option<TickSpan>,
    /// Where it ends.
    pub(crate) stop: Option<Tick>,
}

impl PartialEq for Course {
    /// Equal fields, the time as `f64` compares it.
    fn eq(&self, o: &Self) -> bool {
        (self.from, self.speed, self.loops, self.stop) == (o.from, o.speed, o.loops, o.stop) && self.since.get() == o.since.get()
    }
}

/// Where a play stands at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stand {
    pub(crate) at: Tick,
    /// Whether it stands at its end.
    pub(crate) ended: bool,
}

impl Course {
    /// Where the playhead stands on `clock` when the play clock says `now`.
    pub(crate) fn stand(&self, clock: &Clock, now: FloatSecs) -> Stand {
        let reverse = self.speed.is_reverse();
        let gone = FloatSecs::of((now - self.since).get().max(0.0) * f64::from(self.speed.times()));
        let reached = AxisAnchor::new(clock.key(), self.from).tick_at(clock, gone, Rounding::NearestEven);
        let at = reached.unwrap_or(if reverse { Tick(i64::MIN) } else { Tick(i64::MAX) });
        // a stop at the loop's far end or past it is never reached
        let stop = self.stop.filter(|&s| self.loops.is_none_or(|l| if reverse { s > l.start() } else { s < l.end() }));
        if let Some(stop) = stop.filter(|&s| if reverse { at <= s } else { at >= s }) {
            return Stand { at: stop, ended: true };
        }
        match self.loops {
            Some(span) => Stand { at: wrapped(at, span, reverse), ended: false },
            None => Stand { at, ended: reached.is_none() },
        }
    }
}

/// `t` within the loop over `span`, which holds its start playing forward and its end playing backward.
fn wrapped(t: Tick, span: TickSpan, reverse: bool) -> Tick {
    let (start, end, t) = (i128::from(span.start().0), i128::from(span.end().0), i128::from(t.0));
    let len = (end - start).max(1);
    let at = if reverse {
        end - (end - t).rem_euclid(len)
    } else {
        start + (t - start).rem_euclid(len)
    };
    Tick(i64::try_from(at).expect("a tick within the span is an i64"))
}

/// A play under way, as the view that plays shares it.
///
/// Any view linked to it ([Shared::play](crate::Shared::play)) works out from it where the playhead stands at its own
/// frame, whenever the view that plays last drew. It only reads: the view that plays decides when play ends.
#[derive(Debug, Clone)]
pub struct RunningPlay {
    course: Course,
    /// The reference clock of the view that plays.
    clock: Arc<Clock>,
    play_clock: Arc<dyn PlayClock>,
    /// The way to the context's clock, where the view links through a map.
    through: Option<Arc<Through>>,
    /// The shared cursor as the view that plays put it: another one there is a jump, which ends this play's word.
    cursor: Option<Tick>,
    by: ViewId,
}

impl RunningPlay {
    pub(crate) fn new(
        course: Course,
        (clock, play_clock): (&Arc<Clock>, &Arc<dyn PlayClock>),
        through: Option<&Arc<Through>>,
        (cursor, by): (Option<Tick>, ViewId),
    ) -> Self {
        Self {
            course,
            clock: Arc::clone(clock),
            play_clock: Arc::clone(play_clock),
            through: through.cloned(),
            cursor,
            by,
        }
    }

    /// Where the playhead stands now, on the context's clock, never past where play stops.
    pub fn now(&self) -> Playhead {
        let stand = self.course.stand(&self.clock, self.play_clock.now());
        let at = match &self.through {
            Some(through) => through.tick_out(stand.at),
            None => Some(stand.at),
        };
        Playhead { at, moves: !stand.ended }
    }

    /// The view that plays.
    pub fn by(&self) -> ViewId {
        self.by
    }

    /// Whether the shared cursor is still where the view that plays put it.
    pub(crate) fn holds(&self, cursor: Option<Tick>) -> bool {
        self.cursor == cursor
    }
}

impl PartialEq for RunningPlay {
    /// The same play from the same place, by the same clocks and map.
    fn eq(&self, o: &Self) -> bool {
        let same_way = match (&self.through, &o.through) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        same_way
            && (self.course, self.cursor, self.by) == (o.course, o.cursor, o.by)
            && Arc::ptr_eq(&self.play_clock, &o.play_clock)
            && self.clock == o.clock
    }
}

/// Where the shared playhead stands at one time ([Shared::playhead](crate::Shared::playhead)).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Playhead {
    /// The tick on the context's clock; none without a cursor.
    pub at: Option<Tick>,
    /// Whether it goes on by itself: a view that shows it draws again.
    pub moves: bool,
}
