//! Rows picked out of a table.

use std::ops::Range;

use crate::{RowCount, RowIndex};

/// Rows of a table, each once, rising, as few ranges as they need: what a box in a plot picked, or what lies outside
/// a limit.
///
/// ```
/// use eventfull_dataset::{RowIndex, RowSet};
///
/// let rows: RowSet = [7, 3, 4, 5].map(RowIndex::new).into_iter().collect();
/// assert_eq!(rows.count().get(), 4);
/// assert_eq!(rows.ranges().len(), 2);
/// assert!(rows.contains(RowIndex::new(4)) && !rows.contains(RowIndex::new(6)));
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowSet(Vec<Range<RowIndex>>);

impl RowSet {
    /// No rows.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds the rows of `rows`; those already here stay once. Cheap at the end, where a scan of a table adds.
    pub fn insert(&mut self, rows: Range<RowIndex>) {
        if rows.start >= rows.end {
            return;
        }
        // the ranges that touch the new one, all of which it takes in
        let from = self.0.partition_point(|r| r.end < rows.start);
        let to = self.0.partition_point(|r| r.start <= rows.end);
        let start = self.0.get(from).filter(|_| from < to).map_or(rows.start, |r| r.start.min(rows.start));
        let end = to.checked_sub(1).filter(|_| from < to).and_then(|last| self.0.get(last));
        let end = end.map_or(rows.end, |r| r.end.max(rows.end));
        self.0.splice(from..to, [start..end]);
    }

    /// The rows as ranges that neither touch nor overlap, rising.
    pub fn ranges(&self) -> &[Range<RowIndex>] {
        &self.0
    }

    /// Each row, rising.
    pub fn iter(&self) -> impl Iterator<Item = RowIndex> + '_ {
        self.0.iter().flat_map(|r| (r.start.get()..r.end.get()).map(RowIndex::new))
    }

    /// Whether `row` is one of them.
    pub fn contains(&self, row: RowIndex) -> bool {
        let at = self.0.partition_point(|r| r.end <= row);
        self.0.get(at).is_some_and(|r| r.contains(&row))
    }

    /// How many rows there are.
    pub fn count(&self) -> RowCount {
        RowCount::new(self.0.iter().map(|r| r.end.get() - r.start.get()).sum())
    }

    /// The next stretch of a table to read for these rows: from the first of them at or after `from` to the last less
    /// than `rows_max` rows on. None where there is no more.
    pub(crate) fn within(&self, from: u64, rows_max: RowCount) -> Option<Range<RowIndex>> {
        let at = self.0.partition_point(|r| r.end.get() <= from);
        let start = self.0.get(at)?.start.get().max(from);
        let end = start.saturating_add(rows_max.get());
        let last = self.0.partition_point(|r| r.start.get() < end).checked_sub(1)?;
        Some(RowIndex::new(start)..RowIndex::new(self.0.get(last)?.end.get().min(end)))
    }

    /// Whether there is none.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl FromIterator<RowIndex> for RowSet {
    fn from_iter<I: IntoIterator<Item = RowIndex>>(rows: I) -> Self {
        let mut all = Self::new();
        all.extend(rows);
        all
    }
}

impl Extend<RowIndex> for RowSet {
    fn extend<I: IntoIterator<Item = RowIndex>>(&mut self, rows: I) {
        for row in rows {
            if let Some(next) = row.get().checked_add(1) {
                self.insert(row..RowIndex::new(next));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(ranges: &[(u64, u64)]) -> RowSet {
        let mut all = RowSet::new();
        for (a, b) in ranges {
            all.insert(RowIndex::new(*a)..RowIndex::new(*b));
        }
        all
    }

    #[test]
    fn ranges_that_touch_become_one() {
        assert_eq!(set(&[(0, 2), (4, 6), (2, 4)]).ranges().len(), 1);
        assert_eq!(set(&[(10, 12), (0, 2), (5, 6), (1, 11)]), set(&[(0, 12)]));
        assert_eq!(set(&[(10, 12), (0, 2)]).ranges().len(), 2);
        assert!(set(&[(3, 3)]).is_empty());
    }
}
