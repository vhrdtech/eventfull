//! What a lane laid out draws bright, dimmed and not judged, beside the layout, which a filter never changes.

use std::ops::Range;

use eventfull_time::Clock;

use super::{LaneFilter, LaneParts, Shade, Verdict};
use crate::axis::TimeAxis;
use crate::events::{EventLane, Glyph, RowIndex};
use crate::icons::IconLane;
use crate::lane_map::LaneMap;
use crate::packets::PacketLane;

/// The most matches looked at for one of a mark's own row, on a lane in rows: a group whose items share their numbers
/// with more matches of other rows is drawn bright.
pub const ROW_MATCHES_MAX: usize = 64;

/// A filter's verdicts of one lane as it is laid out, each list as long as the lane's own and in its order. Made anew
/// for a layout or a newer result, its room kept.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Shading {
    /// Of an event lane's marks, a packet lane's groups, or an icon lane's icons of events.
    marks: Vec<Verdict>,
    /// Of a packet lane's rows.
    rows: Vec<Verdict>,
    /// Of an event lane's labels.
    labels: Vec<Verdict>,
    /// Of a histogram's bars.
    bars: Vec<Verdict>,
    /// The dimmed stretches of a lane of a value over time.
    stretches: Vec<Shade>,
}

impl Shading {
    fn clear(&mut self) {
        self.marks.clear();
        self.rows.clear();
        self.labels.clear();
        self.bars.clear();
        self.stretches.clear();
    }

    /// Of `lane`, an event lane of `parts`; `rows` the index a lane in rows was laid out by.
    pub fn events(&mut self, (parts, filter): (&LaneParts, &LaneFilter), lane: &EventLane, rows: Option<&RowIndex>) {
        self.clear();
        let on = On { parts, filter };
        let rows = rows.filter(|_| !lane.rows.is_empty());
        self.marks.extend(lane.marks.iter().map(|m| {
            let held = rows.zip(lane.rows.get(usize::from(m.row))).map(|(index, r)| (index, &r.rows));
            on.in_rows(&m.ordinals, held)
        }));
        self.labels.extend(lane.labels.iter().map(|l| on.verdict(&l.ordinals)));
        on.bars(lane.bin_items(), &mut self.bars);
        if let Some(index) = rows {
            // a bar of a lane in rows counts its own row's items alone
            for m in &lane.marks {
                let (Glyph::Group(g), Some(r)) = (&m.glyph, lane.rows.get(usize::from(m.row))) else {
                    continue;
                };
                let items = lane.bin_items().get(g.bins.clone()).unwrap_or_default();
                let own = self.bars.get_mut(g.bins.clone()).unwrap_or_default();
                for (bar, items) in own.iter_mut().zip(items).filter(|(b, i)| **b == Verdict::Match && !i.is_empty()) {
                    *bar = on.in_rows(items, Some((index, &r.rows)));
                }
            }
        }
    }

    /// Of `lane`, a packet lane of `parts`.
    pub fn packets(&mut self, (parts, filter): (&LaneParts, &LaneFilter), lane: &PacketLane) {
        self.clear();
        let on = On { parts, filter };
        self.marks.extend(lane.groups.iter().map(|g| on.verdict(&g.ordinals)));
        self.rows.extend(lane.rows.iter().map(|r| on.verdict(&(r.ordinal..r.ordinal.saturating_add(1)))));
        on.bars(lane.bar_items(), &mut self.bars);
    }

    /// Of `lane`, an icon lane of the events of `parts`.
    pub fn icons(&mut self, (parts, filter): (&LaneParts, &LaneFilter), lane: &IconLane) {
        self.clear();
        let on = On { parts, filter };
        self.marks.extend(lane.icons.iter().map(|i| on.verdict(&i.ordinals)));
    }

    /// Of a lane of a value over time along `axis`, its track counting `clock`, drawn through `map` where the axis
    /// counts another.
    pub fn stretches_of(
        &mut self,
        (parts, filter): (&LaneParts, &LaneFilter),
        axis: &TimeAxis,
        (clock, map): (&Clock, Option<LaneMap<'_>>),
    ) {
        self.clear();
        self.stretches = parts.shades(filter, axis, (clock, map));
    }

    /// The verdict of mark `i` of the lane: an event lane's mark, a packet lane's group, an icon.
    pub fn mark(&self, i: usize) -> Verdict {
        of(&self.marks, i)
    }

    /// The verdict of row `i` of a packet lane.
    pub fn row(&self, i: usize) -> Verdict {
        of(&self.rows, i)
    }

    /// The verdict of label `i` of an event lane.
    pub fn label(&self, i: usize) -> Verdict {
        of(&self.labels, i)
    }

    /// The verdicts of the bars `bars` of a group of the lane ([GroupMark::bins](crate::events::GroupMark::bins)).
    pub fn bars(&self, bars: &Range<usize>) -> &[Verdict] {
        self.bars.get(bars.clone()).unwrap_or_default()
    }

    /// The dimmed stretches of a lane of a value over time, in order along it.
    pub fn stretches(&self) -> &[Shade] {
        &self.stretches
    }
}

/// Entry `i`; one the lane laid out after the filter was read is not judged.
fn of(verdicts: &[Verdict], i: usize) -> Verdict {
    verdicts.get(i).copied().unwrap_or(Verdict::NotJudged)
}

/// A filter on a lane's parts.
struct On<'a> {
    parts: &'a LaneParts,
    filter: &'a LaneFilter,
}

impl On<'_> {
    fn verdict(&self, ordinals: &Range<u64>) -> Verdict {
        self.parts.verdict(self.filter, ordinals)
    }

    /// The verdict of the items `ordinals` that lie in the rows `rows` of the index: numbers in between belong to other
    /// rows.
    fn in_rows(&self, ordinals: &Range<u64>, rows: Option<(&RowIndex, &Range<u16>)>) -> Verdict {
        let verdict = self.verdict(ordinals);
        let Some((index, rows)) = rows else { return verdict };
        if verdict != Verdict::Match || ordinals.end - ordinals.start == 1 {
            return verdict;
        }
        let mut from = ordinals.start;
        for _ in 0..ROW_MATCHES_MAX {
            let Some(o) = self.parts.match_from(self.filter, from).filter(|o| *o < ordinals.end) else {
                return if self.parts.not_judged(self.filter, ordinals) == 0 {
                    Verdict::NoMatch
                } else {
                    Verdict::NotJudged
                };
            };
            if rows.contains(&index.row(o)) {
                return Verdict::Match;
            }
            from = o + 1;
        }
        Verdict::Match
    }

    /// The verdict of each bar of `items`; a bar that only shares its neighbours' items takes the one before it.
    fn bars(&self, items: &[Range<u64>], out: &mut Vec<Verdict>) {
        let mut before = None;
        for (i, held) in items.iter().enumerate() {
            if !held.is_empty() {
                before = Some(self.verdict(held));
            }
            let next = || items.iter().skip(i).find(|r| !r.is_empty()).map(|r| self.verdict(r));
            let v = before.or_else(next).unwrap_or(Verdict::NotJudged);
            before = Some(v);
            out.push(v);
        }
    }
}
