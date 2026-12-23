//! Where a lane's value stands while the pointer rests on the ruler (TL-323): inside its own lane beside the pointer's
//! column, where the lane draws nothing, else in the lane's head.
//!
//! [value_place] is pure: the lane says what it draws between two points along time, and the answer is an area. Only the
//! part of a lane in view counts; a lane out of view gets no place, so its value need not be read.

use crate::Orientation;
use crate::arrange::Area;

/// Points between a value and the pointer's column, or the line it stands beside.
pub const VALUE_GAP_PX: f32 = 6.0;
/// A lane less thick than this has its value in its head, in points.
pub const VALUE_LANE_MIN_PX: f32 = 22.0;
/// Points between a value in a head and the head's edges.
const HEAD_GAP_PX: f32 = 5.0;

/// What a lane draws between two points along the screen, in window points: from where to where across it, None for
/// nothing there.
pub type Drawn<'a> = &'a dyn Fn(f32, f32) -> Option<(f32, f32)>;

/// What kind of picture the value must keep clear of.
#[derive(Clone, Copy)]
pub enum ValueLane<'a> {
    /// Items: the value stands in the free strip over them, else under them.
    Items(Drawn<'a>),
    /// Lines: right of the column, else left of it, at the lane's top or foot.
    Lines(Drawn<'a>),
    /// A heat map, which has no free place: the strongest point's label stands at its foot, over the data.
    HeatMap,
    /// No value there: the dash, and its reason, stand in the middle of the lane.
    Empty(Drawn<'a>),
    /// A folded group: it has no single value.
    Folded,
}

/// What [value_place] is asked, in window points.
#[derive(Clone, Copy)]
pub struct ValueAsk<'a> {
    /// The lane's body.
    pub body: Area,
    /// The part of `body` in view.
    pub view: Area,
    /// The lane's head, the part in view.
    pub head: Area,
    /// Where the pointer's column stands: its x, with time running down its y.
    pub column: f32,
    /// The value's width and height as written.
    pub size: (f32, f32),
    /// What the lane draws.
    pub lane: ValueLane<'a>,
    /// Which way time runs.
    pub orientation: Orientation,
}

/// Where a lane's value stands.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ValuePlace {
    /// In the lane.
    Lane(Area),
    /// At the end of the lane's head.
    Head(Area),
}

/// Where the value of `ask` stands; None for a folded group and a lane out of view.
pub fn value_place(ask: &ValueAsk<'_>) -> Option<ValuePlace> {
    if matches!(ask.lane, ValueLane::Folded) || ask.view.is_empty() {
        return None;
    }
    let (thick, found) = match ask.orientation {
        Orientation::Horizontal => (ask.body.height(), across_time(ask)),
        Orientation::Vertical => (ask.body.width(), down_time(ask)),
    };
    let found = found.filter(|_| thick >= VALUE_LANE_MIN_PX);
    Some(found.map_or_else(|| ValuePlace::Head(in_head(ask)), ValuePlace::Lane))
}

/// The value's place in its lane with time running across.
fn across_time(ask: &ValueAsk<'_>) -> Option<Area> {
    let ValueAsk { view, column, size: (w, h), .. } = *ask;
    let top = view.y0;
    let foot = view.y1 - h;
    if foot < top {
        return None;
    }
    let sides = [column + VALUE_GAP_PX, column - VALUE_GAP_PX - w].map(|x| Some(x).filter(|&x| x >= view.x0 && x + w <= view.x1));
    let area = |x: f32, y: f32| Area::new(x, y, x + w, y + h);
    let free = |drawn: Drawn<'_>, x: f32, y: f32| drawn(x, x + w).is_none_or(|(from, to)| to <= y || from >= y + h);
    let [right, left] = sides;
    let (tries, drawn) = match ask.lane {
        // the strip first, then the side; for a line the side first
        ValueLane::Items(d) => ([(right, top), (left, top), (right, foot), (left, foot)], d),
        ValueLane::Lines(d) => ([(right, top), (right, foot), (left, top), (left, foot)], d),
        ValueLane::Empty(d) => {
            let middle = f32::midpoint(top, foot);
            ([(right, middle), (left, middle), (right, top), (left, top)], d)
        }
        ValueLane::HeatMap => return right.or(left).map(|x| area(x, foot)),
        ValueLane::Folded => return None,
    };
    tries.into_iter().find_map(|(x, y)| x.filter(|&x| free(drawn, x, y)).map(|x| area(x, y)))
}

/// The value's place in its lane with time running down: beside what is drawn, below the pointer's row, else above it.
fn down_time(ask: &ValueAsk<'_>) -> Option<Area> {
    let ValueAsk { view, column, size: (w, h), .. } = *ask;
    let rows = [column + VALUE_GAP_PX, column - VALUE_GAP_PX - h];
    rows.into_iter().filter(|&y| y >= view.y0 && y + h <= view.y1).find_map(|y| {
        let first = view.x0 + VALUE_GAP_PX;
        let (after, before) = match ask.lane {
            ValueLane::Items(d) | ValueLane::Lines(d) | ValueLane::Empty(d) => match d(y, y + h) {
                Some((from, to)) => (to + VALUE_GAP_PX, from - VALUE_GAP_PX - w),
                None => (first, first),
            },
            ValueLane::HeatMap => (first, first),
            ValueLane::Folded => return None,
        };
        let x = [after, before].into_iter().find(|&x| x >= view.x0 && x + w <= view.x1)?;
        Some(Area::new(x, y, x + w, y + h))
    })
}

/// The value's place in its head: at the right end in the middle, with time running down at the head's foot.
fn in_head(ask: &ValueAsk<'_>) -> Area {
    let ValueAsk { head, size: (w, h), .. } = *ask;
    let (x, y) = match ask.orientation {
        Orientation::Horizontal => (head.x1 - HEAD_GAP_PX - w, f32::midpoint(head.y0, head.y1) - h / 2.0),
        Orientation::Vertical => (head.x0 + HEAD_GAP_PX, head.y1 - HEAD_GAP_PX - h),
    };
    Area::new(x, y, x + w, y + h)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value of 60 by 13.
    const SIZE: (f32, f32) = (60.0, 13.0);

    /// A lane of `tall` points at y 100, 400 wide beside a head of 160, wholly in view.
    fn ask(tall: f32, lane: ValueLane<'_>) -> ValueAsk<'_> {
        let body = Area::new(160.0, 100.0, 560.0, 100.0 + tall);
        ValueAsk {
            body,
            view: body,
            head: Area::new(0.0, 100.0, 160.0, 100.0 + tall),
            column: 300.0,
            size: SIZE,
            lane,
            orientation: Orientation::Horizontal,
        }
    }

    /// The corner the value stands at in its lane.
    fn in_lane(a: &ValueAsk<'_>) -> (f32, f32) {
        match value_place(a) {
            Some(ValuePlace::Lane(r)) => (r.x0, r.y0),
            other => panic!("in the lane: {other:?}"),
        }
    }

    #[test]
    fn an_item_s_value_stands_in_the_free_strip_over_it_else_under_it() {
        let low = |_, _| Some((113.0, 129.0));
        assert_eq!(in_lane(&ask(42.0, ValueLane::Items(&low))), (306.0, 100.0));
        let high = |_, _| Some((102.0, 118.0));
        assert_eq!(in_lane(&ask(42.0, ValueLane::Items(&high))), (306.0, 129.0));
        // a tall item only right of the column: the strip over the others comes before the foot
        let right = |_, to: f32| if to > 310.0 { Some((102.0, 118.0)) } else { Some((113.0, 129.0)) };
        assert_eq!(in_lane(&ask(42.0, ValueLane::Items(&right))), (234.0, 100.0));
    }

    /// Beside a line: right of the column at the top, then the foot, then the same left of it.
    #[test]
    fn a_line_s_value_stands_where_the_line_is_not() {
        let line = |right: (f32, f32), left: (f32, f32)| move |_: f32, to: f32| Some(if to > 310.0 { right } else { left });
        let (low, high, all) = ((130.0, 160.0), (101.0, 140.0), (101.0, 160.0));
        for (right, left, want) in [
            (low, low, (306.0, 100.0)),
            (high, low, (306.0, 149.0)),
            (all, low, (234.0, 100.0)),
            (all, high, (234.0, 149.0)),
        ] {
            assert_eq!(in_lane(&ask(62.0, ValueLane::Lines(&line(right, left)))), want, "{right:?} {left:?}");
        }
        let full = line(all, all);
        let head = value_place(&ask(62.0, ValueLane::Lines(&full)));
        assert_eq!(head, Some(ValuePlace::Head(Area::new(95.0, 124.5, 155.0, 137.5))), "no free place");
    }

    #[test]
    fn near_the_lane_s_end_a_value_stands_left_of_the_column() {
        let low = |_, _| Some((130.0, 140.0));
        let at = |column| ValueAsk { column, ..ask(62.0, ValueLane::Lines(&low)) };
        assert_eq!(in_lane(&at(494.0)).0, 500.0);
        assert_eq!(in_lane(&at(495.0)).0, 429.0);
    }

    #[test]
    fn a_thin_lane_s_value_stands_in_its_head() {
        let none = |_, _| None;
        assert!(matches!(value_place(&ask(21.0, ValueLane::Items(&none))), Some(ValuePlace::Head(_))));
        assert_eq!(in_lane(&ask(22.0, ValueLane::Items(&none))), (306.0, 100.0));
    }

    #[test]
    fn a_heat_map_s_value_stands_at_its_foot_over_the_data() {
        assert_eq!(in_lane(&ask(84.0, ValueLane::HeatMap)), (306.0, 171.0));
    }

    #[test]
    fn a_dash_stands_in_the_middle() {
        let none = |_, _| None;
        assert_eq!(in_lane(&ask(43.0, ValueLane::Empty(&none))), (306.0, 115.0));
        let item_right = |_, to: f32| (to > 320.0).then_some((113.0, 129.0));
        assert_eq!(in_lane(&ask(43.0, ValueLane::Empty(&item_right))).0, 234.0, "off the next item");
    }

    /// A lane half in view keeps its value in the part in view; one out of view and a folded group have none.
    #[test]
    fn only_the_part_in_view_counts() {
        let low = |_, _| Some((150.0, 160.0));
        let whole = ask(90.0, ValueLane::Lines(&low));
        let half = ValueAsk { view: Area::new(160.0, 130.0, 560.0, 190.0), ..whole };
        assert_eq!(in_lane(&half), (306.0, 130.0));
        let sliver = ValueAsk { view: Area::new(160.0, 180.0, 560.0, 190.0), ..whole };
        assert!(matches!(value_place(&sliver), Some(ValuePlace::Head(_))), "less in view than the value is high");
        let out = ValueAsk { view: Area::new(160.0, 190.0, 560.0, 190.0), ..whole };
        assert_eq!(value_place(&out), None);
        assert_eq!(value_place(&ask(90.0, ValueLane::Folded)), None);
    }

    /// Time down: right of the line, else left of it, below the row, above it at the lane's end, else at the head's foot.
    #[test]
    fn with_time_down_a_value_stands_beside_the_line() {
        fn down(column: f32, lane: ValueLane<'_>) -> ValueAsk<'_> {
            let body = Area::new(100.0, 40.0, 230.0, 400.0);
            ValueAsk {
                body,
                view: body,
                head: Area::new(100.0, 0.0, 230.0, 40.0),
                column,
                size: SIZE,
                lane,
                orientation: Orientation::Vertical,
            }
        }
        let line = |_, _| Some((120.0, 140.0));
        assert_eq!(in_lane(&down(150.0, ValueLane::Lines(&line))), (146.0, 156.0));
        assert_eq!(in_lane(&down(390.0, ValueLane::Lines(&line))), (146.0, 371.0));
        let right = |_, _| Some((190.0, 210.0));
        assert_eq!(in_lane(&down(150.0, ValueLane::Lines(&right))), (124.0, 156.0));
        let wide = |_, _| Some((106.0, 224.0));
        let head = value_place(&down(150.0, ValueLane::Items(&wide)));
        assert_eq!(head, Some(ValuePlace::Head(Area::new(105.0, 22.0, 165.0, 35.0))));
    }
}
