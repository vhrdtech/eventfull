//! What a run kept in memory dropped of a track, as its lane draws it: the stretch of the axis up to the start of the
//! last item dropped. A dropped stretch is never drawn as empty or as zero: the lanes name it and how many items it
//! held. Its end is open, as the last item dropped may run past its start; its start is the axis' own, as where the
//! first item dropped started is not known.

use eventfull_store::Dropped;
use eventfull_time::{Affine, FloatSecs, Tick};

use crate::axis::TimeAxis;

/// The stretch of a lane whose items were dropped.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DroppedMark {
    /// Where it starts and ends along the axis, held to the axis; its end is the start of the last item dropped, and
    /// that item may run past it.
    pub along: (f64, f64),
    /// Items dropped: every item before the first held, also those before the axis.
    pub items: u64,
}

/// The mark of `dropped` on `axis`, ticks at seconds `aff`; None when nothing was dropped or the last item dropped
/// starts before the axis.
pub(crate) fn mark(dropped: Option<Dropped>, axis: &TimeAxis, aff: &Affine) -> Option<DroppedMark> {
    mark_by(dropped, axis, |t| aff.x(Tick(t)))
}

/// The mark of `dropped` on `axis`, ticks at `seconds`; None as for [mark], or where `seconds` gives NaN.
pub(crate) fn mark_by(dropped: Option<Dropped>, axis: &TimeAxis, seconds: impl Fn(i64) -> f64) -> Option<DroppedMark> {
    let d = dropped?;
    let end = axis.along_clamped(FloatSecs::of(seconds(d.last_tick_dropped)));
    (end > 0.0).then_some(DroppedMark { along: (0.0, end), items: d.items.end - d.items.start })
}
