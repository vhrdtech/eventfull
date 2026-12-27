//! Draws the numbers of items one after another into a lane's channel: as a line through each, or as columns a point
//! wide with their least, greatest and mean.

use super::super::read::Chan;
use super::super::{Column, Off, TracePoint};
use super::Between;

/// One number and where it goes.
#[derive(Debug, Clone, Copy)]
pub(super) struct At {
    /// Points along the axis, outside it too.
    pub along: f64,
    /// The lane's ordinal of its item.
    pub index: u64,
    /// The item's start on the track's clock.
    pub tick: i64,
}

/// Several numbers folded: the least, the greatest, the sum and how many.
#[derive(Debug, Clone, Copy)]
pub(super) struct Folded {
    pub min: f64,
    pub max: f64,
    pub sum: f64,
    pub count: u32,
}

/// A column being folded: its place on the grid of points.
#[derive(Debug, Clone, Copy)]
struct Open {
    place: f64,
    folded: Folded,
    items: (u64, u64),
}

pub(super) struct Pen<'a> {
    pub chan: &'a mut Chan,
    pub between: Between,
    /// Fold into columns; else a line.
    pub envelope: bool,
    pub len_px: f64,
    /// The values the lane has room for.
    pub range: (f64, f64),
    /// Where the grid of columns starts, a part of a point ([crate::TimeAxis::pan_anchor]).
    pub grid: f64,
    /// The last number, held until the next.
    last: Option<(f64, At)>,
    open: Option<Open>,
}

impl<'a> Pen<'a> {
    pub fn new(chan: &'a mut Chan, (between, envelope): (Between, bool), (len_px, range, grid): (f64, (f64, f64), f64)) -> Self {
        Self {
            chan,
            between,
            envelope,
            len_px,
            range,
            grid: grid.rem_euclid(1.0),
            last: None,
            open: None,
        }
    }

    /// Adds the number of one item; None for an item without one, which ends the line.
    pub fn item(&mut self, value: Option<f64>, at: At) {
        let Some(v) = value.filter(|v| v.is_finite()) else {
            if let Some(v) = value.filter(|_| self.inside(at.along)) {
                self.chan.leave_out(Off::of(v), at.along, at.index);
            }
            self.lift(Some(at.along));
            return;
        };
        if self.inside(at.along) && (v < self.range.0 || v > self.range.1) {
            self.chan.leave_out(if v > self.range.1 { Off::Above } else { Off::Below }, at.along, at.index);
        }
        if self.envelope {
            self.fold(Folded { min: v, max: v, sum: v, count: 1 }, (at.along, at.along), (at.index, at.index));
        } else {
            if self.between == Between::Held
                && let Some((held, from)) = self.last
            {
                self.chan.points.push(point(held, At { along: at.along, ..from }));
            }
            self.chan.points.push(point(v, at));
        }
        self.last = Some((v, at));
    }

    /// Adds a block of items folded, all in about a point: `along` of its first and last item, `last` the number and the
    /// place its last item holds on from.
    pub fn block(&mut self, folded: Folded, along: (f64, f64), items: (u64, u64), last: Option<(f64, At)>) {
        if folded.count > 0 {
            self.fold(folded, along, items);
        }
        match last {
            Some(last) => self.last = Some(last),
            None => self.lift(Some(along.1)),
        }
    }

    /// The tick the line goes on from: the start of its last item, or where that one's number was known again.
    pub fn last_tick(&self) -> Option<i64> {
        self.last.map(|(_, at)| at.tick)
    }

    /// Ends the line, its last number held up to `until`.
    pub fn lift(&mut self, until: Option<f64>) {
        self.close();
        if self.between == Between::Held
            && let (Some((held, from)), Some(until)) = (self.last, until)
            && until > from.along
        {
            if self.envelope {
                self.flat((from.along, until), held, from.index);
            } else {
                self.chan.points.push(point(held, At { along: until, ..from }));
            }
        }
        self.last = None;
        self.chan.end(self.envelope);
    }

    /// Ends the line at a gap that starts `from` points along; where the number held is known `again`, points along and
    /// ticks, it goes on from there.
    pub fn gap(&mut self, from: f64, again: Option<(f64, i64)>) {
        let held = self.last.filter(|_| self.between == Between::Held);
        self.lift(Some(from));
        if let (Some((v, at)), Some((along, tick))) = (held, again) {
            let at = At { along, tick, ..at };
            if !self.envelope {
                self.chan.points.push(point(v, at));
            }
            self.last = Some((v, at));
        }
    }

    fn inside(&self, along: f64) -> bool {
        (0.0..=self.len_px).contains(&along)
    }

    fn fold(&mut self, f: Folded, (from, to): (f64, f64), items: (u64, u64)) {
        let place = (f64::midpoint(from, to) - self.grid).floor();
        if let Some(open) = &mut self.open
            && open.place >= place
        {
            open.folded = Folded {
                min: open.folded.min.min(f.min),
                max: open.folded.max.max(f.max),
                sum: open.folded.sum + f.sum,
                count: open.folded.count.saturating_add(f.count),
            };
            open.items.1 = items.1;
            return;
        }
        let before = self.open.map(|o| o.place);
        self.close();
        // over an empty stretch the number before holds on, flat
        if self.between == Between::Held
            && let Some((held, at)) = self.last
            && before.is_none_or(|b| place > b + 1.0)
        {
            self.flat((at.along, place - 0.5 + self.grid), held, at.index);
        }
        self.open = Some(Open { place, folded: f, items });
    }

    /// Writes the open column where it lies on the lane.
    fn close(&mut self) {
        let Some(Open { place, folded: f, items }) = self.open.take() else {
            return;
        };
        let along = place + 0.5 + self.grid;
        if (-1.0..=self.len_px + 1.0).contains(&along) {
            self.chan.columns.push(Column {
                along,
                min: f.min,
                max: f.max,
                mean: f.sum / f64::from(f.count),
                first: items.0,
                last: items.1,
            });
        }
    }

    /// Two columns of one value `v`, at the ends of the part of `from` to `to` on the lane.
    fn flat(&mut self, (from, to): (f64, f64), v: f64, index: u64) {
        let (from, to) = (from.max(0.0), to.min(self.len_px));
        if to <= from {
            return;
        }
        let after = self.chan.columns.last().map_or(f64::NEG_INFINITY, |c| c.along);
        for along in [from, to].into_iter().filter(|a| *a > after) {
            self.chan.columns.push(Column { along, min: v, max: v, mean: v, first: index, last: index });
        }
    }
}

/// A point of a line: `at` with the value `v`.
fn point(value: f64, at: At) -> TracePoint {
    TracePoint { along: at.along, value, index: at.index, tick: at.tick }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEN: f64 = 100.0;

    fn drawn(between: Between, envelope: bool, numbers: &[(f64, Option<f64>)], until: Option<f64>) -> Chan {
        let mut chans = Vec::new();
        Chan::reset(&mut chans, 1);
        let mut chan = chans.remove(0);
        let mut pen = Pen::new(&mut chan, (between, envelope), (LEN, (f64::NEG_INFINITY, f64::INFINITY), 0.0));
        for (index, &(along, value)) in (0..).zip(numbers) {
            pen.item(value, At { along, index, tick: 0 });
        }
        pen.lift(until);
        chan
    }

    fn line(chan: &Chan) -> Vec<Vec<(f64, f64)>> {
        let run = |r: std::ops::Range<usize>| chan.points.get(r).expect("a run").iter().map(|p: &TracePoint| (p.along, p.value)).collect();
        chan.runs(chan.points.len()).map(run).collect()
    }

    #[test]
    fn a_held_number_draws_steps_to_the_live_edge() {
        let chan = drawn(Between::Held, false, &[(10.0, Some(1.0)), (30.0, Some(2.0))], Some(90.0));
        assert_eq!(line(&chan), [[(10.0, 1.0), (30.0, 1.0), (30.0, 2.0), (90.0, 2.0)]]);
    }

    #[test]
    fn a_line_goes_from_number_to_number_and_ends_at_the_last() {
        let chan = drawn(Between::Line, false, &[(10.0, Some(1.0)), (30.0, Some(2.0))], Some(90.0));
        assert_eq!(line(&chan), [[(10.0, 1.0), (30.0, 2.0)]]);
    }

    #[test]
    fn an_empty_option_is_a_gap() {
        let numbers = [(10.0, Some(1.0)), (20.0, None), (30.0, Some(2.0))];
        let held = drawn(Between::Held, false, &numbers, Some(40.0));
        assert_eq!(line(&held), [[(10.0, 1.0), (20.0, 1.0)], [(30.0, 2.0), (40.0, 2.0)]]);
        let straight = drawn(Between::Line, false, &numbers, None);
        assert_eq!(line(&straight), [[(10.0, 1.0)], [(30.0, 2.0)]]);
        assert!(held.marks.is_empty(), "nothing to mark: there is no number");
    }

    #[test]
    fn a_number_that_is_none_is_marked() {
        let chan = drawn(Between::Held, false, &[(10.0, Some(f64::NAN))], Some(40.0));
        assert_eq!(chan.marks.len(), 1);
        assert_eq!(chan.points, []);
    }

    #[test]
    fn columns_hold_the_number_over_an_empty_stretch() {
        let chan = drawn(Between::Held, true, &[(10.1, Some(1.0)), (10.4, Some(3.0)), (50.2, Some(2.0))], Some(80.0));
        let columns: Vec<_> = chan.columns.iter().map(|c| (c.along, c.min, c.max)).collect();
        assert_eq!(columns.first(), Some(&(10.5, 1.0, 3.0)));
        assert!(columns.contains(&(49.5, 3.0, 3.0)), "{columns:?}");
        assert_eq!(columns.last(), Some(&(80.0, 2.0, 2.0)));
        assert!(columns.is_sorted_by(|a, b| a.0 < b.0), "{columns:?}");
    }
}
