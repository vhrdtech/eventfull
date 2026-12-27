//! A packet lane drawn on another axis than the one it was laid out on ([PacketLane::move_along]).

use super::PacketLane;
use crate::axis_move::AxisMove;

impl PacketLane {
    /// Moves everything the lane shows as `by` says, its rows as thick as before; the selected item's card is let go.
    pub fn move_along(&mut self, by: &AxisMove<'_>) {
        for r in &mut self.rows {
            by.point(&mut r.line);
            by.point(&mut r.at);
        }
        for g in &mut self.groups {
            let end = by.along(g.bars_from + g.bar_px);
            for at in [&mut g.along0, &mut g.along1, &mut g.at0, &mut g.at1, &mut g.line, &mut g.bars_from] {
                by.point(at);
            }
            if let Some(line) = &mut g.over_line {
                by.point(line);
            }
            g.bar_px = end - g.bars_from;
        }
        self.has_card = false;
        self.events.move_along(by);
    }
}
