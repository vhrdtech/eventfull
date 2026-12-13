//! The commentary lane's layout: each thread at the hull of its anchors on the view's clock, overlapping threads
//! stacked in rows, and those the rows cannot hold grouped into count marks on the last row.

use core::num::NonZeroUsize;

use eventfull_time::{Clock, Tick};

use super::CommentView;
use crate::axis::TimeAxis;

/// The shortest a thread's mark is along the axis, in points: a thread at one instant still takes this much.
pub const MARK_MIN_PX: f64 = 12.0;
/// The room kept between two marks of one row, in points.
pub const MARK_GAP_PX: f64 = 2.0;

/// One mark of the commentary lane: a thread, or a count of threads the rows had no room for.
#[derive(Debug, Clone, PartialEq)]
pub struct LaneMark {
    /// Its row, from 0.
    pub row: usize,
    /// Where it starts along the axis, in points from the start edge.
    pub along0: f64,
    /// Where it ends along the axis; at least [MARK_MIN_PX] after `along0`.
    pub along1: f64,
    /// Indices into [CommentView::threads]: one for a thread's mark, more for a count mark, in order of their starts.
    pub threads: Vec<usize>,
}

impl LaneMark {
    /// Whether it groups several threads into a count.
    pub fn is_count(&self) -> bool {
        self.threads.len() > 1
    }
}

/// The commentary lane laid out: its marks in rows, none of one row overlapping.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LaneLayout {
    /// Rows the lane has.
    pub rows: usize,
    /// Marks in order of their starts within each row, rows in turn.
    pub marks: Vec<LaneMark>,
}

impl LaneLayout {
    /// The mark that holds thread `index` of [CommentView::threads].
    pub fn mark_of(&self, index: usize) -> Option<&LaneMark> {
        self.marks.iter().find(|m| m.threads.contains(&index))
    }
}

impl CommentView {
    /// The commentary lane over `axis`, `clock` the view's reference clock, in `rows` rows: each placed thread in the
    /// window at the hull of its anchors, in the first row with room. The last row takes what the others cannot
    /// hold: a mark there that would overlap the one before joins it into a count mark.
    pub fn lane(&self, axis: &TimeAxis, clock: &Clock, rows: NonZeroUsize) -> LaneLayout {
        let rows = rows.get();
        let along = |t: Tick| axis.offset_of(clock, t).map(|s| axis.along_clamped(s));
        let (start_s, end_s) = (axis.start().get(), axis.end().get());
        // where each row but the last ends
        let mut ends = vec![f64::NEG_INFINITY; rows - 1];
        let mut marks: Vec<LaneMark> = Vec::new();
        // the newest mark of the last row, which the next overlapping thread joins
        let mut last: Option<LaneMark> = None;
        for (i, t) in self.threads.iter().enumerate() {
            let Some(hull) = t.hull else { continue };
            let (Some(s0), Some(s1)) = (axis.offset_of(clock, hull.start()), axis.offset_of(clock, hull.end())) else {
                continue;
            };
            if s1.get() < start_s || s0.get() > end_s {
                continue;
            }
            let (Some(along0), Some(end)) = (along(hull.start()), along(hull.end())) else {
                continue;
            };
            let along1 = end.max(along0 + MARK_MIN_PX);
            if let Some((row, e)) = ends.iter_mut().enumerate().find(|(_, e)| **e + MARK_GAP_PX <= along0) {
                *e = along1;
                marks.push(LaneMark { row, along0, along1, threads: vec![i] });
                continue;
            }
            match &mut last {
                Some(m) if m.along1 + MARK_GAP_PX > along0 => {
                    m.along1 = m.along1.max(along1);
                    m.threads.push(i);
                }
                _ => marks.extend(last.replace(LaneMark { row: rows - 1, along0, along1, threads: vec![i] })),
            }
        }
        marks.extend(last);
        marks.sort_by(|a, b| a.row.cmp(&b.row).then(a.along0.total_cmp(&b.along0)));
        LaneLayout { rows, marks }
    }
}
