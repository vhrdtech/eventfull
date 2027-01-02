//! A play under way (IX-15): where its playhead stands at any time, by one formula for the view that plays and for the
//! views linked to it.

use std::sync::Arc;

use eventfull_time::{AxisAnchor, Clock, FloatSecs, Moment, Rounding, Tick};

use crate::context::ViewId;
use crate::moments::{Exact, MomentSpan, offset_of};
use crate::through::Through;
use crate::transport::{PlayClock, Speed};

/// The numbers of a play: where it was at one time of the play clock, how fast it goes, and where it stops or wraps.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Course {
    /// Where the playhead stood at `since`.
    pub(crate) from: Exact,
    /// The play clock's time then.
    pub(crate) since: FloatSecs,
    pub(crate) speed: Speed,
    /// The range it plays again and again.
    pub(crate) loops: Option<MomentSpan>,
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
    pub(crate) at: Exact,
    /// Whether it stands at its end.
    pub(crate) ended: bool,
}

impl Course {
    /// Where the playhead stands on `clock` when the play clock says `now`: at the exact start, then on whole ticks, never
    /// back before the start, and at the exact ends of a loop.
    pub(crate) fn stand(&self, clock: &Clock, now: FloatSecs) -> Stand {
        let reverse = self.speed.is_reverse();
        let gone = FloatSecs::of((now - self.since).get().max(0.0) * f64::from(self.speed.times()));
        let reached = self.reached(clock, gone);
        let at = reached.unwrap_or_else(|| Tick(if reverse { i64::MIN } else { i64::MAX }).into());
        // a stop at the loop's far end or past it is never reached
        let stop = self.stop.filter(|&s| {
            let s = Moment::at(s);
            self.loops.is_none_or(|l| if reverse { s > l.start() } else { s < l.end() })
        });
        let past = |s: Moment| if reverse { at.moment() <= s } else { at.moment() >= s };
        if let Some(stop) = stop.filter(|&s| past(Moment::at(s))) {
            return Stand { at: stop.into(), ended: true };
        }
        match self.loops {
            Some(span) => Stand { at: wrapped(at, span, reverse), ended: false },
            None => Stand { at, ended: reached.is_none() },
        }
    }

    /// The place `gone` past the start: the start itself, else the nearest tick not before it; none past the clock's ends.
    fn reached(&self, clock: &Clock, gone: FloatSecs) -> Option<Exact> {
        if gone.get() == 0.0 {
            return Some(self.from);
        }
        let start = self.from.moment();
        let anchor = AxisAnchor::new(clock.key(), self.from.tick());
        let at = anchor.tick_at(clock, offset_of(anchor, clock, start)? + gone, Rounding::NearestEven)?;
        let behind = if self.speed.is_reverse() {
            Moment::at(at) > start
        } else {
            Moment::at(at) < start
        };
        Some(if behind { self.from } else { at.into() })
    }
}

/// Parts of a tick a loop's length is measured in, as a power of two.
const LOOP_PART_BITS: u32 = 32;

/// `m` in parts of a tick, rounded down.
#[expect(clippy::cast_possible_truncation, reason = "a fraction below 1 in 2^32 parts")]
fn in_parts(m: Moment) -> i128 {
    let part = m.lossy_since(Moment::at(m.floor())) * f64::from(LOOP_PART_BITS).exp2();
    (i128::from(m.floor().0) << LOOP_PART_BITS) + part as i128
}

/// `t` within the loop over `span`, which holds its start playing forward and its end playing backward: on a whole tick,
/// else at that end.
fn wrapped(t: Exact, span: MomentSpan, reverse: bool) -> Exact {
    let holds = |m: Moment| {
        if reverse {
            span.start() < m && m <= span.end()
        } else {
            span.start() <= m && m < span.end()
        }
    };
    if holds(t.moment()) {
        return t;
    }
    let (start, end, at) = (in_parts(span.start()), in_parts(span.end()), in_parts(t.moment()));
    let len = (end - start).max(1);
    let (into, from) = if reverse {
        (-(end - at).rem_euclid(len), span.end())
    } else {
        ((at - start).rem_euclid(len), span.start())
    };
    let half = 1_i128 << (LOOP_PART_BITS - 1);
    let near = (in_parts(from) + into + half) >> LOOP_PART_BITS;
    let near = i64::try_from(near).ok().map(Tick).filter(|&t| into != 0 && holds(Moment::at(t)));
    near.map_or_else(|| from.into(), Exact::from)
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
    cursor: Option<Exact>,
    by: ViewId,
}

impl RunningPlay {
    pub(crate) fn new(
        course: Course,
        (clock, play_clock): (&Arc<Clock>, &Arc<dyn PlayClock>),
        through: Option<&Arc<Through>>,
        (cursor, by): (Option<Exact>, ViewId),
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
        let (at, moves) = self.place();
        Playhead { at: at.map(Exact::tick), moves }
    }

    /// Where the playhead stands now, as a tick and exactly, and whether it goes on.
    pub(crate) fn place(&self) -> (Option<Exact>, bool) {
        let stand = self.course.stand(&self.clock, self.play_clock.now());
        let at = match &self.through {
            Some(through) => through.place_out(stand.at),
            None => Some(stand.at),
        };
        (at, !stand.ended)
    }

    /// The view that plays.
    pub fn by(&self) -> ViewId {
        self.by
    }

    /// Whether the shared cursor is still where the view that plays put it.
    pub(crate) fn holds(&self, cursor: Option<Exact>) -> bool {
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
