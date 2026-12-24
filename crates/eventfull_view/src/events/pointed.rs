//! What the pointer points at in an event lane (TL-206): one item, or the beam over what lies under it.
//!
//! An item alone whose mark is drawn at least the pick length long is wide enough to point at: hover picks it, and it
//! lights alone. Anything else under the pointer, a group or an item too short to point at, is the beam: every mark
//! among its items lights, in every row, and its card lists them. The choice is made per mark, so in one lane a wide
//! item is picked alone while a cluster of tiny ones beside it still shows the beam.

use core::ops::Range;

use super::{EventLane, Mark};

/// How far along from a mark the pointer still points at it, in points.
pub const HOVER_REACH_PX: f64 = 3.0;

/// The pick length a new layout has: an item alone drawn at least this long is picked alone, in points.
pub const PICK_MIN_PX_DEFAULT: u8 = 6;

/// The least and the most a host's setting offers for the torch's width, in points along (TL-55).
pub const TORCH_RANGE_PX: (u8, u8) = (8, 200);

/// The items the pointer points at in an event lane, and how they light: what the lane draws in focus.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Focus {
    /// The first item's ordinal.
    pub from: u64,
    /// Past the last item's ordinal.
    pub to: u64,
    /// One item picked alone: only its own mark lights. Else the beam: every mark holding any of the items lights.
    pub alone: bool,
}

impl Focus {
    /// The beam over the items `ordinals`.
    pub fn beam(ordinals: &Range<u64>) -> Self {
        Self { from: ordinals.start, to: ordinals.end, alone: false }
    }

    /// The items, by ordinal.
    pub fn ordinals(&self) -> Range<u64> {
        self.from..self.to
    }

    /// Whether the mark or label of the items `ordinals` lights: an item picked alone lights its own mark only; the
    /// beam lights every mark holding any of its items.
    pub fn lights(&self, ordinals: &Range<u64>) -> bool {
        if self.alone {
            ordinals.start == self.from && ordinals.end == self.to
        } else {
            ordinals.end > self.from && ordinals.start < self.to
        }
    }
}

impl EventLane {
    /// What the pointer at `along` and `across`, in points from the lane's start and its edge, points at: in a lane in
    /// rows among the marks of the row under it, the topmost mark drawn under the pointer, else the nearest within
    /// [HOVER_REACH_PX] along. An item alone drawn at least `pick_min_px` long is picked alone; anything else is the
    /// beam over its items. None where no mark is within reach.
    pub fn pointed(&self, at: (f64, f64), pick_min_px: f64) -> Option<Focus> {
        let m = self.mark_at(at)?;
        let alone = m.ordinals.end.checked_sub(m.ordinals.start) == Some(1) && m.along1 - m.along0 >= pick_min_px;
        Some(Focus { alone, ..Focus::beam(&m.ordinals) })
    }

    /// The torch over the group the pointer at `at` points at: `width_px` around the pointer, held to the group's ends,
    /// from and to along. None on a group no wider than that and on an item alone.
    pub fn torch(&self, at: (f64, f64), width_px: f64) -> Option<(f64, f64)> {
        let m = self.mark_at(at)?;
        let group = m.ordinals.end.saturating_sub(m.ordinals.start) > 1;
        // written so that a width that is no number gives none
        let wider = m.along1 - m.along0 > width_px;
        if !(group && wider) {
            return None;
        }
        let from = (at.0 - width_px / 2.0).clamp(m.along0, m.along1 - width_px);
        Some((from, from + width_px))
    }

    /// The mark [Self::pointed] points at.
    fn mark_at(&self, (along, across): (f64, f64)) -> Option<&Mark> {
        let row = self.row_at(across).map(|r| r.across);
        let in_row = |m: &Mark| self.rows.is_empty() || row.is_some_and(|(a0, a1)| m.band.0 < a1 && m.band.1 > a0);
        let gap = |m: &Mark| (m.along0 - along).max(along - m.along1).max(0.0);
        // marks are drawn in order, the last on top: of those as near, the topmost
        self.marks
            .iter()
            .rev()
            .filter(|m| in_row(m) && gap(m) <= HOVER_REACH_PX)
            .min_by(|x, y| gap(x).total_cmp(&gap(y)))
    }
}

#[cfg(test)]
mod tests {
    use eventfull_time::Tick;

    use super::super::{Glyph, RowMark, Severity};
    use super::*;

    /// An item alone, or a group of `ordinals`, drawn from `along` in row `row` of rows 20 points thick.
    fn mark((along0, along1): (f64, f64), ordinals: Range<u64>, row: u16) -> Mark {
        let o = f64::from(row) * 20.0;
        Mark {
            along0,
            along1,
            reach: (along0, along1),
            start: Tick(0),
            end: Tick(1),
            count: ordinals.end - ordinals.start,
            ordinals,
            flags: 0,
            flags_known: true,
            unread: 0,
            unknown: false,
            severity: Severity::Normal,
            category: None,
            glyph: Glyph::Span,
            band: (o + 5.0, o + 15.0),
            row,
        }
    }

    /// A lane of two rows: in row 0 a wide item, a narrow one and a cluster side by side; in row 1 a group whose
    /// items hold the wide one's ordinal.
    fn lane() -> EventLane {
        let mut lane = EventLane::default();
        let row = |r: u16| {
            let o = f64::from(r) * 20.0;
            RowMark {
                across: (o, o + 20.0),
                band: (o + 5.0, o + 15.0),
                rows: r..r + 1,
                head: None,
            }
        };
        lane.rows.extend([row(0), row(1)]);
        lane.marks.extend([
            mark((10.0, 60.0), 5..6, 0),
            mark((64.0, 66.0), 7..8, 0),
            mark((80.0, 84.0), 9..40, 0),
            mark((0.0, 120.0), 0..40, 1),
        ]);
        lane.errors_from = lane.marks.len();
        lane
    }

    #[test]
    fn a_wide_item_is_picked_alone_and_lights_alone() {
        let lane = lane();
        let f = lane.pointed((30.0, 10.0), 6.0).expect("the wide item");
        assert_eq!((f.ordinals(), f.alone), (5..6, true));
        assert!(!f.lights(&(0..40)), "the group in the other row holding its ordinal stays dim");
        let beam = Focus::beam(&(5..6));
        assert!(beam.lights(&(0..40)), "the beam over the same item lights it");
    }

    /// In one lane, the item too short to point at and the cluster beside the wide item show the beam.
    #[test]
    fn short_items_and_clusters_show_the_beam_beside_it() {
        let lane = lane();
        let narrow = lane.pointed((65.0, 10.0), 6.0).expect("the narrow item");
        assert_eq!((narrow.ordinals(), narrow.alone), (7..8, false));
        let cluster = lane.pointed((82.0, 10.0), 6.0).expect("the cluster");
        assert_eq!((cluster.ordinals(), cluster.alone), (9..40, false));
        assert!(cluster.lights(&(0..40)), "the beam lights the other row's group too");
    }

    #[test]
    fn the_row_under_the_pointer_decides() {
        let lane = lane();
        let f = lane.pointed((30.0, 30.0), 6.0).expect("the group in row 1");
        assert_eq!((f.ordinals(), f.alone), (0..40, false));
    }

    #[test]
    fn the_nearest_within_reach_else_nothing() {
        let lane = lane();
        let near = lane.pointed((61.0, 10.0), 6.0).expect("within reach of two");
        assert_eq!(near.ordinals(), 5..6, "the nearer");
        assert_eq!(lane.pointed((100.0, 10.0), 6.0), None, "past every mark's reach");
    }

    /// Where marks overlap, as in a folded row, the one drawn last, on top, is picked.
    #[test]
    fn of_marks_drawn_over_each_other_the_topmost() {
        let mut lane = EventLane::default();
        lane.marks.extend([mark((0.0, 100.0), 1..2, 0), mark((50.0, 150.0), 2..3, 0)]);
        lane.errors_from = lane.marks.len();
        assert_eq!(lane.pointed((75.0, 10.0), 6.0).map(|f| f.ordinals()), Some(2..3));
        assert_eq!(lane.pointed((25.0, 10.0), 6.0).map(|f| f.ordinals()), Some(1..2));
    }

    /// The torch is centred on the pointer and stays whole at the group's ends; a narrow group and an item have none
    /// (TL-55).
    #[test]
    fn a_wide_group_has_a_torch_held_to_its_ends() {
        let marks = vec![
            mark((10.0, 210.0), 0..500, 0),
            mark((300.0, 324.0), 500..600, 0),
            mark((400.0, 600.0), 600..601, 0),
        ];
        let lane = EventLane { marks, ..EventLane::default() };
        let torch = |along| lane.torch((along, 10.0), 24.0);
        assert_eq!(torch(100.0), Some((88.0, 112.0)));
        assert_eq!(torch(100.5), Some((88.5, 112.5)), "it follows the pointer by any share of a point");
        for along in [8.0, 10.0, 15.0] {
            assert_eq!(torch(along), Some((10.0, 34.0)), "at the group's start");
        }
        assert_eq!(torch(209.0), Some((186.0, 210.0)), "at its end");
        assert_eq!(torch(310.0), None, "a group no wider than the torch");
        assert_eq!(torch(500.0), None, "an item alone");
        assert_eq!(torch(250.0), None, "nothing there");
        assert_eq!(lane.torch((100.0, 10.0), 80.0), Some((60.0, 140.0)), "as wide as asked");
        assert_eq!(lane.torch((100.0, 10.0), f64::NAN), None, "no width");
    }
}
