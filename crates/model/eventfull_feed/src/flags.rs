//! The flags of samples.

use std::num::TryFromIntError;
use std::ops::Range;

use ww_tape::FlagRuns;
use ww_tape::flag_runs::{FLAG_RUN_LEN, FLAG_RUNS_MAX};

/// The flags of samples that follow each other, as runs of samples that share one word.
///
/// Samples count from 0, each of all channels. A sample in no run has flags 0.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SampleFlags {
    /// In order and apart, none of them empty or of flags 0; two that touch have other flags
    runs: Vec<(Range<usize>, u32)>,
}

impl SampleFlags {
    /// Flags `samples` with `flags`. They come after those flagged before, which keep their flags. No samples and flags
    /// 0 change nothing.
    pub fn push(&mut self, samples: Range<usize>, flags: u32) {
        let samples = samples.start.max(self.end())..samples.end;
        if samples.is_empty() || flags == 0 {
            return;
        }
        match self.runs.last_mut() {
            Some((last, before)) if last.end == samples.start && *before == flags => last.end = samples.end,
            _ => self.runs.push((samples, flags)),
        }
    }

    /// The runs of flagged samples and their flags, in order.
    pub fn runs(&self) -> impl Iterator<Item = (Range<usize>, u32)> {
        self.runs.iter().cloned()
    }

    /// Whether no sample is flagged.
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// One past the last flagged sample; 0 for none.
    pub fn end(&self) -> usize {
        self.runs.last().map_or(0, |(run, _)| run.end)
    }

    /// The samples `0..count` cut where their flags change, each part with its flags, 0 for those in no run.
    pub fn spans(&self, count: usize) -> impl Iterator<Item = (Range<usize>, u32)> {
        let mut runs = self.within(0..count).peekable();
        let mut at = 0;
        std::iter::from_fn(move || {
            if at >= count {
                return None;
            }
            let (end, flags) = match runs.next_if(|(run, _)| run.start <= at) {
                Some((run, flags)) => (run.end, flags),
                None => (runs.peek().map_or(count, |(run, _)| run.start), 0),
            };
            let span = at..end;
            at = end;
            Some((span, flags))
        })
    }

    /// The runs of a chunk.
    pub(crate) fn of_chunk(runs: FlagRuns<'_>) -> Result<Self, TryFromIntError> {
        let mut flags = Self::default();
        for run in runs.iter() {
            let first = usize::try_from(run.first)?;
            flags.push(first..first.saturating_add(usize::try_from(run.count)?), run.flags);
        }
        Ok(flags)
    }

    /// The flags of the samples `range`, which count from 0 again.
    pub(crate) fn part(&self, range: Range<usize>) -> Self {
        let from = range.start;
        let mut part = Self::default();
        for (run, flags) in self.within(range) {
            part.push(run.start.saturating_sub(from)..run.end.saturating_sub(from), flags);
        }
        part
    }

    /// The bytes that the runs take in memory.
    pub(crate) fn size(&self) -> usize {
        size_of_val(self.runs.as_slice())
    }

    /// Where a block of the samples from the start of `window` on has to end, at the end of `window` at the latest: it
    /// takes `room` bytes, of which each sample needs `sample`, and as many runs as a chunk holds. The start of `window`
    /// where its first sample does not fit beside its flags.
    pub(crate) fn block_end(&self, window: Range<usize>, room: usize, sample: usize) -> usize {
        let (start, mut end) = (window.start, window.end);
        for (i, (run, _)) in self.within(window).enumerate() {
            if run.start >= end {
                break;
            }
            let column = i.saturating_add(1).saturating_mul(FLAG_RUN_LEN);
            let samples = room.saturating_sub(column).checked_div(sample).unwrap_or(0);
            let fits = start.saturating_add(samples);
            if i >= FLAG_RUNS_MAX || fits <= run.start {
                return run.start;
            }
            end = end.min(fits);
        }
        end
    }

    /// The end of the run that sample `at` is in; the sample after it where it is in none.
    pub(crate) fn run_end(&self, at: usize) -> usize {
        let next = at.saturating_add(1);
        self.within(at..next).next().map_or(next, |_| {
            let i = self.runs.partition_point(|(run, _)| run.end <= at);
            self.runs.get(i).map_or(next, |(run, _)| run.end)
        })
    }

    /// The flags column of a block of the samples `range`; empty where none of them is flagged: it has no column then.
    pub(crate) fn column(&self, range: Range<usize>) -> Vec<u8> {
        let from = range.start;
        let word = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        self.within(range)
            .flat_map(|(run, flags)| [word(run.start.saturating_sub(from)), word(run.len()), flags])
            .flat_map(u32::to_le_bytes)
            .collect()
    }

    /// The runs that meet the samples `range`, cut to it.
    fn within(&self, range: Range<usize>) -> impl Iterator<Item = (Range<usize>, u32)> {
        let (start, end) = (range.start, range.end);
        let first = self.runs.partition_point(|(run, _)| run.end <= start);
        let runs = self.runs.get(first..).unwrap_or_default().iter();
        runs.take_while(move |(run, _)| run.start < end)
            .map(move |(run, flags)| (run.start.max(start)..run.end.min(end), *flags))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flags(runs: &[(Range<usize>, u32)]) -> SampleFlags {
        let mut flags = SampleFlags::default();
        for (run, f) in runs {
            flags.push(run.clone(), *f);
        }
        flags
    }

    #[test]
    fn runs_that_touch_with_the_same_flags_are_one() {
        let flags = flags(&[(2..4, 1), (4..6, 1), (6..7, 2), (7..7, 3), (8..9, 0), (9..12, 2), (10..13, 4)]);
        let runs: Vec<_> = flags.runs().collect();
        assert_eq!(runs, [(2..6, 1), (6..7, 2), (9..12, 2), (12..13, 4)], "the first flags of a sample stay");
        let spans: Vec<_> = flags.spans(11).collect();
        assert_eq!(spans, [(0..2, 0), (2..6, 1), (6..7, 2), (7..9, 0), (9..11, 2)], "every sample once");
        assert_eq!(SampleFlags::default().spans(3).collect::<Vec<_>>(), [(0..3, 0)], "no flags");
        assert_eq!(flags.spans(0).count(), 0, "no samples");
    }

    #[test]
    fn a_part_counts_from_its_first_sample() {
        let flags = flags(&[(2..6, 1), (6..7, 2), (9..12, 2)]);
        let part: Vec<_> = flags.part(3..10).runs().collect();
        assert_eq!(part, [(0..3, 1), (3..4, 2), (6..7, 2)], "cut at both ends");
        assert!(flags.part(7..9).is_empty(), "between two runs");
        let column: Vec<u8> = [0_u32, 3, 1, 3, 1, 2, 6, 1, 2].iter().flat_map(|n| n.to_le_bytes()).collect();
        assert_eq!(flags.column(3..10), column, "as a chunk holds them");
        assert_eq!(flags.run_end(4), 6, "in a run");
        assert_eq!(flags.run_end(7), 8, "in none");
    }

    #[test]
    fn a_block_ends_where_its_runs_no_longer_fit() {
        let flags = flags(&[(2..6, 1), (9..12, 2)]);
        assert_eq!(flags.block_end(0..20, 100, 2), 20, "room for all");
        assert_eq!(flags.block_end(0..20, 40, 2), 9, "14 samples beside one run, 8 beside two");
        assert_eq!(flags.block_end(0..20, 14, 2), 2, "one sample beside a run: it goes on its own");
        assert_eq!(flags.block_end(2..20, 13, 2), 2, "none at all");
        assert_eq!(flags.block_end(6..9, 4, 2), 9, "no run, no room for one");
    }
}
