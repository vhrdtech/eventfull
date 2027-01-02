//! An event lane drawn on another axis than the one it was laid out on ([EventLane::move_along]).

use super::{EventLane, Glyph};
use crate::axis_move::AxisMove;

impl EventLane {
    /// Moves everything the lane shows as `by` says, its texts as wide as before.
    ///
    /// A lane drawn smaller than it was laid out lets its labels go: they no longer have the room they were given.
    pub fn move_along(&mut self, by: &AxisMove<'_>) {
        if let Some(d) = &mut self.dropped {
            by.stretch(&mut d.along);
        }
        for h in &mut self.holes {
            by.stretch(&mut h.along);
        }
        self.gone.move_along(by);
        for m in &mut self.marks {
            by.point(&mut m.along0);
            by.point(&mut m.along1);
            by.stretch(&mut m.reach);
            if let Glyph::Group(g) = &mut m.glyph {
                let end = by.along(g.bins_from + g.bin_px);
                by.point(&mut g.bins_from);
                g.bin_px = end - g.bins_from;
            }
        }
        if by.scale() < 1.0 {
            self.labels.clear();
        }
        for l in &mut self.labels {
            let moved = by.along(l.along0) - l.along0;
            for at in [&mut l.along0, &mut l.along1, &mut l.reach.0, &mut l.reach.1] {
                *at += moved;
            }
        }
        for c in &mut self.coarse {
            by.stretch(&mut c.along);
        }
        if let Some(at) = &mut self.truncated_at {
            by.point(at);
        }
        for c in &mut self.cells {
            by.point(&mut c.along0);
            by.point(&mut c.along1);
        }
        for r in &mut self.read {
            by.point(&mut r.along0);
            by.point(&mut r.along1);
        }
    }
}
