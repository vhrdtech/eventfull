//! A series lane drawn on another axis than the one it was laid out on ([SeriesLane::move_along]).

use super::SeriesLane;
use crate::axis_move::AxisMove;

impl SeriesLane {
    /// Moves everything the lane shows as `by` says.
    ///
    /// The values at the cursor and at the pointer are let go: they were read for other places.
    pub fn move_along(&mut self, by: &AxisMove<'_>) {
        if let Some(d) = &mut self.dropped {
            by.stretch(&mut d.along);
        }
        for h in &mut self.holes {
            by.stretch(&mut h.along);
        }
        self.gone.move_along(by);
        for c in &mut self.columns {
            by.point(&mut c.along);
        }
        for p in &mut self.points {
            by.point(&mut p.along);
        }
        for end in self.traces.iter_mut().flat_map(|t| [&mut t.from_edge, &mut t.to_edge]).flatten() {
            by.point(&mut end.along);
        }
        for b in &mut self.bits {
            by.point(&mut b.along0);
            by.point(&mut b.along1);
        }
        for m in &mut self.marks {
            by.point(&mut m.along0);
            by.point(&mut m.along1);
        }
        for m in self.widenings.iter_mut().chain(&mut self.rescales) {
            by.point(&mut m.along);
        }
        for c in self.cuts.iter_mut().chain(&mut self.seams) {
            by.point(&mut c.along0);
            by.point(&mut c.along1);
        }
        if let Some(at) = &mut self.truncated_at {
            by.point(at);
        }
        (self.cursor, self.hover, self.pointed) = (None, None, None);
        by.point(&mut self.pan_anchor);
        self.samples_per_px /= by.scale();
    }
}
