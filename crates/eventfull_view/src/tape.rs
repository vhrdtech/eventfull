//! Where the project starts and ends on the view's clock (TL-311): its tape, from the first tick any of its runs
//! recorded to the last.
//!
//! The lanes end at the tape's ends: past them nothing was recorded and nothing is marked as such, so the view does
//! not look as if there were more to find. A run being written keeps the end open: it is the live edge, not an end.

use eventfull_time::{Affine, FloatSecs, Tick};

use crate::axis::TimeAxis;
use crate::unrecorded::along;

/// The ticks a project's runs span together, gaps between them included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tape {
    /// The first tick a run recorded.
    pub from: Tick,
    /// The last known end of a run, excluded; what a run being written holds is not counted.
    pub to: Tick,
    /// A run is being written: the tape grows on past [Self::to], up to the live edge.
    pub live: bool,
}

impl Tape {
    /// The tape that spans `other` too.
    #[must_use]
    pub fn and(self, other: Self) -> Self {
        Self {
            from: self.from.min(other.from),
            to: self.to.max(other.to),
            live: self.live || other.live,
        }
    }

    /// Where the tape ends in a frame whose live edge is `edge`: its own end, or `edge` where a run being written has
    /// come further.
    pub fn end(&self, edge: Option<Tick>) -> Tick {
        edge.filter(|_| self.live).map_or(self.to, |e| e.max(self.to))
    }

    /// The tape's ends on `axis`, its ticks at seconds `aff` from the axis' anchor, in a frame whose live edge is
    /// `edge`.
    pub fn ends(&self, axis: &TimeAxis, aff: &Affine, edge: Option<Tick>) -> TapeEnds {
        let at = |t: Tick| FloatSecs::of(aff.x(t)).get();
        let end = self.end(edge);
        let known = !self.live || edge.is_some();
        TapeEnds {
            start: (at(self.from) > axis.start().get()).then(|| along(axis, aff, self.from)),
            end: (known && at(end) < axis.end().get()).then(|| along(axis, aff, end)),
            live: self.live,
        }
    }
}

/// The tape's ends as the lanes draw them, in points along the axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TapeEnds {
    /// Where the tape starts, the time before it outside the project; none where it starts before the axis does.
    pub start: Option<f64>,
    /// Where it ends, the time after it outside the project; none where it reaches past the axis, or grows with no edge
    /// known.
    pub end: Option<f64>,
    /// Its end is the live edge of a run being written, not torn.
    pub live: bool,
}
