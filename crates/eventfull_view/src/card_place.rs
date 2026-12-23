//! Where a tooltip's card lies (TL-55): under its lane beside the pointer's column, so it hides neither.
//!
//! [place] takes the window, what the card is about ([Near]), the pointer and the card's size, and answers which edge of
//! the card lies where. An edge held against a lane stays there when the card's size turns out another than asked.
//!
//! With time running down the same rule is turned: beside the lane, below the pointer's row.

use crate::Orientation;
use crate::arrange::Area;

/// Points between a card and the lane, head or button it is about.
pub const CARD_GAP_PX: f32 = 4.0;
/// Points between a card and the pointer's column.
pub const CARD_COLUMN_GAP_PX: f32 = 12.0;
/// Points between a card and the pointer's column where the card lies in the lane.
pub const CARD_IN_LANE_GAP_PX: f32 = 24.0;
/// Points a card keeps from the window's edges.
pub const CARD_MARGIN_PX: f32 = 3.0;

/// What a card is about, as drawn in the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Near {
    /// A lane's body, or for linked items all from the first lane to the last one an arrow reaches: the card lies under
    /// it, else over it, else in it at the end away from the pointer.
    Lane(Area),
    /// A lane's head: the card lies in the lanes, beside the head.
    Head(Area),
    /// A button of the transport or the bottom bar: the card lies over it, else under it.
    Button(Area),
}

/// What [place] is asked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardAsk {
    /// The window the card stays in.
    pub window: Area,
    /// What the card is about.
    pub near: Near,
    /// The pointer, `(x, y)`.
    pub pointer: (f32, f32),
    /// The card's width and height.
    pub size: (f32, f32),
    /// Which way time runs.
    pub orientation: Orientation,
}

/// Which of the card's two edges along an axis is held, and where.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Held {
    /// Its left or top edge.
    Start(f32),
    /// Its right or bottom edge.
    End(f32),
}

impl Held {
    /// Where the card's left or top edge lies when it is `size` long.
    pub fn start(self, size: f32) -> f32 {
        match self {
            Self::Start(at) => at,
            Self::End(at) => at - size,
        }
    }
}

/// Where a card lies.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CardPlace {
    /// Its left or right edge.
    pub x: Held,
    /// Its top or bottom edge.
    pub y: Held,
}

impl CardPlace {
    /// The area of a card of `size`, its width and height.
    pub fn area(self, size: (f32, f32)) -> Area {
        let (x, y) = (self.x.start(size.0), self.y.start(size.1));
        Area::new(x, y, x + size.0, y + size.1)
    }
}

/// An area's extent along one axis.
#[derive(Clone, Copy)]
struct Extent {
    from: f32,
    to: f32,
}

impl Extent {
    /// The extents of `a` along time and across it.
    fn of(a: Area, o: Orientation) -> (Self, Self) {
        let (x, y) = (Self { from: a.x0, to: a.x1 }, Self { from: a.y0, to: a.y1 });
        turned(o, (x, y))
    }

    /// The extent less the margin a card keeps.
    fn inner(self) -> Self {
        Self { from: self.from + CARD_MARGIN_PX, to: self.to - CARD_MARGIN_PX }
    }

    /// `size` from `at`, moved into the extent; from its start where it is longer.
    fn hold(self, at: f32, size: f32) -> Held {
        Held::Start(at.min(self.to - size).max(self.from))
    }

    /// `size` after `after`, else before `before`; None where neither has room.
    fn beside(self, (before, after): (f32, f32), size: f32) -> Option<Held> {
        if after + size <= self.to {
            Some(Held::Start(after))
        } else if before - size >= self.from {
            Some(Held::End(before))
        } else {
            None
        }
    }

    /// `size` beside the column at `at` by `gap`: after it, else before it, else against the edge with more room.
    fn beside_column(self, at: f32, gap: f32, size: f32) -> Held {
        self.beside((at - gap, at + gap), size).unwrap_or(if self.to - at >= at - self.from {
            self.hold(self.to - size, size)
        } else {
            Held::Start(self.from)
        })
    }
}

/// A pair along x and y as along time and across it, and back.
fn turned<T>(o: Orientation, (a, b): (T, T)) -> (T, T) {
    match o {
        Orientation::Horizontal => (a, b),
        Orientation::Vertical => (b, a),
    }
}

/// Where the card of `ask` lies: wholly in the window wherever it fits there.
pub fn place(ask: &CardAsk) -> CardPlace {
    let CardAsk { window, near, pointer, size, orientation: o } = *ask;
    let (time, lanes) = Extent::of(window, o);
    let (time, lanes) = (time.inner(), lanes.inner());
    let (at, pointed) = turned(o, pointer);
    let (along, across) = turned(o, size);
    let (a, b) = match near {
        Near::Lane(lane) => {
            let (_, lane) = Extent::of(lane, o);
            match lanes.beside((lane.from - CARD_GAP_PX, lane.to + CARD_GAP_PX), across) {
                Some(held) => (time.beside_column(at, CARD_COLUMN_GAP_PX, along), held),
                None => {
                    let far = if pointed - lanes.from < lanes.to - pointed {
                        lanes.to - across
                    } else {
                        lanes.from
                    };
                    (time.beside_column(at, CARD_IN_LANE_GAP_PX, along), lanes.hold(far, across))
                }
            }
        }
        Near::Head(head) => {
            let (head_time, head_lanes) = Extent::of(head, o);
            (time.hold(head_time.to + CARD_GAP_PX, along), lanes.hold(head_lanes.from, across))
        }
        Near::Button(button) => {
            // over it whichever way time runs
            let x = Extent { from: window.x0, to: window.x1 }.inner().hold(button.x0, size.0);
            let y = Extent { from: window.y0, to: window.y1 }.inner();
            let over = button.y0 - CARD_GAP_PX;
            let y = if over - size.1 >= y.from {
                Held::End(over)
            } else {
                y.hold(button.y1 + CARD_GAP_PX, size.1)
            };
            return CardPlace { x, y };
        }
    };
    let (x, y) = turned(o, (a, b));
    CardPlace { x, y }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window of 800 by 600.
    const WINDOW: Area = Area::new(0.0, 0.0, 800.0, 600.0);
    /// The card.
    const SIZE: (f32, f32) = (200.0, 100.0);

    fn ask(near: Near, pointer: (f32, f32)) -> CardAsk {
        CardAsk {
            window: WINDOW,
            near,
            pointer,
            size: SIZE,
            orientation: Orientation::Horizontal,
        }
    }

    /// A lane from `y0` to `y1` beside heads of 160.
    fn lane(y0: f32, y1: f32) -> Near {
        Near::Lane(Area::new(160.0, y0, 800.0, y1))
    }

    /// The corner a card of [SIZE] lies at.
    fn corner(a: &CardAsk) -> (f32, f32) {
        let r = place(a).area(a.size);
        (r.x0, r.y0)
    }

    #[test]
    fn a_card_lies_under_its_lane_beside_the_column() {
        assert_eq!(corner(&ask(lane(100.0, 140.0), (300.0, 105.0))), (312.0, 144.0));
        assert_eq!(corner(&ask(lane(100.0, 140.0), (300.0, 139.0))), (312.0, 144.0), "wherever in the lane");
    }

    /// The last column with room on the right, and the first without.
    #[test]
    fn without_room_right_it_lies_left_of_the_column() {
        assert_eq!(corner(&ask(lane(100.0, 140.0), (585.0, 120.0))), (597.0, 144.0));
        let left = ask(lane(100.0, 140.0), (586.0, 120.0));
        assert_eq!(corner(&left), (374.0, 144.0));
        assert_eq!(place(&left).x, Held::End(574.0), "its right edge held, whatever its width turns out");
    }

    #[test]
    fn without_room_on_either_side_it_lies_against_the_edge_with_more_room() {
        let narrow = |x| CardAsk { size: (500.0, 100.0), ..ask(lane(100.0, 140.0), (x, 120.0)) };
        assert_eq!(corner(&narrow(350.0)), (297.0, 144.0));
        assert_eq!(corner(&narrow(450.0)), (3.0, 144.0));
        let wide = CardAsk { size: (900.0, 100.0), ..narrow(350.0) };
        assert_eq!(corner(&wide).0, 3.0, "wider than the window: its start in view");
    }

    #[test]
    fn without_room_under_it_lies_over_its_lane() {
        assert_eq!(corner(&ask(lane(450.0, 493.0), (300.0, 470.0))), (312.0, 497.0), "just room under");
        let over = ask(lane(450.0, 494.0), (300.0, 470.0));
        assert_eq!(corner(&over), (312.0, 346.0));
        assert_eq!(place(&over).y, Held::End(446.0), "its lower edge held, whatever its height turns out");
    }

    /// A lane as tall as the window: in it, further from the column, at the end away from the pointer.
    #[test]
    fn a_lane_as_tall_as_the_window_has_its_card_inside() {
        assert_eq!(corner(&ask(lane(0.0, 600.0), (300.0, 200.0))), (324.0, 497.0));
        assert_eq!(corner(&ask(lane(0.0, 600.0), (300.0, 400.0))), (324.0, 3.0));
        assert_eq!(corner(&ask(lane(0.0, 600.0), (700.0, 400.0))), (476.0, 3.0), "left of the column");
    }

    /// Time down: beside the lane and below the pointer's row, then above it, then before the lane.
    #[test]
    fn with_time_down_the_rule_is_turned() {
        let down = |x0: f32, pointer| CardAsk {
            orientation: Orientation::Vertical,
            ..ask(Near::Lane(Area::new(x0, 60.0, x0 + 80.0, 600.0)), pointer)
        };
        assert_eq!(corner(&down(100.0, (120.0, 300.0))), (184.0, 312.0));
        assert_eq!(corner(&down(100.0, (120.0, 550.0))), (184.0, 438.0));
        assert_eq!(corner(&down(600.0, (620.0, 300.0))), (396.0, 312.0));
    }

    #[test]
    fn a_head_s_card_lies_in_the_lanes_beside_it() {
        let head = |y0| ask(Near::Head(Area::new(0.0, y0, 160.0, y0 + 40.0)), (20.0, y0 + 5.0));
        assert_eq!(corner(&head(100.0)), (164.0, 100.0));
        assert_eq!(corner(&head(560.0)), (164.0, 497.0), "moved up into the window");
        let top = Near::Head(Area::new(300.0, 0.0, 380.0, 60.0));
        let down = CardAsk { orientation: Orientation::Vertical, ..ask(top, (310.0, 20.0)) };
        assert_eq!(corner(&down), (300.0, 64.0), "under a head on top of its lane");
    }

    #[test]
    fn a_button_s_card_lies_over_it_whichever_way_time_runs() {
        let button = Near::Button(Area::new(700.0, 570.0, 730.0, 600.0));
        for orientation in [Orientation::Horizontal, Orientation::Vertical] {
            let a = CardAsk { orientation, ..ask(button, (710.0, 580.0)) };
            assert_eq!(corner(&a), (597.0, 466.0), "{orientation:?}");
        }
        let top = Near::Button(Area::new(40.0, 0.0, 70.0, 30.0));
        assert_eq!(corner(&ask(top, (50.0, 10.0))), (40.0, 34.0), "no room over it");
    }

    /// Whatever the lane, the pointer and the size, a card that fits is wholly in the window, and it covers neither its
    /// lane where there is room outside it nor the pointer.
    #[test]
    fn a_card_that_fits_never_leaves_the_window_nor_covers_the_pointer() {
        let steps = |to: u8, step: f32| (0..=to).map(move |k| f32::from(k) * step);
        for (y0, tall) in steps(11, 50.0).flat_map(|y| steps(6, 100.0).map(move |t| (y, t + 20.0))) {
            for (x, share) in steps(10, 80.0).flat_map(|x| steps(4, 0.25).map(move |s| (x, s))) {
                let y1 = (y0 + tall).min(600.0);
                let pointer = (x, y0 + (y1 - y0) * share);
                for orientation in [Orientation::Horizontal, Orientation::Vertical] {
                    let a = CardAsk { orientation, ..ask(lane(y0, y1), pointer) };
                    let r = place(&a).area(SIZE);
                    assert!(r.x0 >= 3.0 && r.y0 >= 3.0 && r.x1 <= 797.0 && r.y1 <= 597.0, "{a:?}: {r:?}");
                    assert!(!r.contains(pointer.0, pointer.1), "{a:?}: {r:?}");
                }
            }
        }
    }
}
