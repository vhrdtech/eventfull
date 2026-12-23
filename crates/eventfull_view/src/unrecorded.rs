//! The stretches of a lane no run recorded (TL-277), or that its computation leaves out (TL-363).
//!
//! These lie before a track's first run, between two of its runs, and after its last stopped run up to the host's
//! now. A lane marks them as not recording, so a stretch without data reads apart from one where nothing recorded.
//!
//! A run records a track over the ticks its layer owns, up to where the run ended; a run being written records on, so
//! nothing past its start is marked.

use eventfull_time::{Affine, FloatSecs, Tick, TickSpan};

use crate::absence::Absence;
use crate::axis::TimeAxis;

/// A stretch of a track's ticks a run recorded: its first tick, and the tick it recorded no more at, excluded; no end
/// for a run being written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Recorded {
    /// Its first tick.
    pub from: Tick,
    /// Its end, excluded; none while its run is written.
    pub to: Option<Tick>,
}

impl Recorded {
    /// The stretch on another clock, each tick moved by `to`. A start with no tick before it keeps none.
    #[must_use]
    pub fn placed(self, to: impl Fn(Tick) -> Tick) -> Self {
        let from = if self.from == Tick(i64::MIN) { self.from } else { to(self.from) };
        Self { from, to: self.to.map(to) }
    }
}

/// A stretch of a lane no run recorded, or its computation leaves out, as the lane draws it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UnrecordedMark {
    /// Where it starts and ends along the axis, held to the axis.
    pub along: (f64, f64),
    /// Its ticks.
    pub span: TickSpan,
    /// Why it has no data: [Absence::NotRecording], or [Absence::NotComputed].
    pub absence: Absence,
}

/// Fills `out` with the ticks of `within` that none of `recorded` holds, in order; `recorded` in any order,
/// overlapping or not, and left sorted by start.
pub fn spans(recorded: &mut [Recorded], within: TickSpan, out: &mut Vec<TickSpan>) {
    out.clear();
    recorded.sort_unstable_by_key(|r| r.from);
    let mut at = within.start();
    for &r in &*recorded {
        if r.from > at
            && let Some(gap) = TickSpan::new(at, r.from.min(within.end()))
            && !gap.is_instant()
        {
            out.push(gap);
        }
        match r.to {
            Some(to) => at = at.max(to),
            None => return,
        }
        if at >= within.end() {
            return;
        }
    }
    if let Some(rest) = TickSpan::new(at, within.end()).filter(|s| !s.is_instant()) {
        out.push(rest);
    }
}

/// `marks` held to `now`, a tick and where it lies along the axis: one starting at or past it left out, one reaching
/// past it cut there. All of them without a `now`.
pub fn up_to(marks: &[UnrecordedMark], now: Option<(Tick, f64)>) -> impl Iterator<Item = UnrecordedMark> + '_ {
    marks.iter().filter_map(move |&m| {
        let Some((tick, along)) = now else { return Some(m) };
        let span = TickSpan::new(m.span.start(), m.span.end().min(tick)).filter(|s| !s.is_instant())?;
        Some(UnrecordedMark { along: (m.along.0, m.along.1.min(along)), span, ..m })
    })
}

/// Where tick `t` lies along `axis`, at seconds `aff` from its anchor, held to the axis.
pub fn along(axis: &TimeAxis, aff: &Affine, t: Tick) -> f64 {
    axis.along_clamped(FloatSecs::of(aff.x(t)))
}

/// Fills `out` with the marks of `spans`, without data for `absence`, on `axis`, their ticks at seconds `aff` from the axis' anchor: those outside
/// the axis left out, in order along the axis.
pub fn marks((spans, absence): (&[TickSpan], Absence), axis: &TimeAxis, aff: &Affine, out: &mut Vec<UnrecordedMark>) {
    out.clear();
    let (start, end) = (axis.start().get(), axis.end().get());
    out.extend(spans.iter().filter_map(|&span| {
        let (a, b) = (aff.x(span.start()), aff.x(span.end()));
        (b > start && a < end).then(|| UnrecordedMark {
            along: (along(axis, aff, span.start()), along(axis, aff, span.end())),
            span,
            absence,
        })
    }));
}
