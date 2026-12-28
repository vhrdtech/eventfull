//! The shape of a range: least, most, mean and RMS of each of a number of equal buckets of time.

use std::ops::ControlFlow;

use eventfull_time::{Tick, TickSpan};
use serde::{Deserialize, Serialize};

use crate::error::QueryError;
use crate::moments::Moments;
use crate::names::TrackName;
use crate::page::up_to;
use crate::pick::{Picked, channel, number};
use crate::range::Span;
use crate::read::{Holding, closed, events_within, not_sealed, samples};
use crate::source::View;
use crate::times::Times;

/// Buckets unless the question says how many, and the most.
const BUCKETS: (u32, u32) = (50, 1000);

/// Which range, cut into how many buckets.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BucketsArgs {
    /// The track.
    pub track: String,
    /// Only this run of it.
    pub run: Option<String>,
    /// The clock of the range and of the answer's times. Without it that of the source
    /// ([Source::on_clock](crate::Source::on_clock)), else the track's own.
    pub clock: Option<String>,
    /// The field or channel. Items are only counted without one; samples give their first channel.
    pub field: Option<String>,
    /// Where the range starts.
    pub from: Option<String>,
    /// Where it ends.
    pub to: Option<String>,
    /// How many buckets.
    pub buckets: Option<u32>,
}

/// The answer to the question `buckets`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BucketsAnswer {
    /// The track.
    pub track: TrackName,
    /// The field or channel; empty where items are only counted.
    pub field: String,
    /// Its unit; empty for none.
    pub unit: String,
    /// The clock its times are on.
    pub clock: String,
    /// The range cut into buckets, its open ends held to the data.
    pub range: Span,
    /// What is counted: `items` or `samples`.
    pub of: &'static str,
    /// The length of a bucket, in words.
    pub step: String,
    /// The buckets in order, the empty ones too.
    pub buckets: Vec<BucketRow>,
    /// Where reading stopped at its limit, in the last bucket: ask again with it as `from`. None when all was read.
    pub cut_at: Option<i64>,
    /// What the answer lacks, a sentence each.
    pub trouble: Vec<String>,
}

/// A bucket: from its start to the start of the next.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BucketRow {
    /// Its first tick.
    pub start: Option<i64>,
    /// The same as a time.
    pub at: String,
    /// Items or samples that start in it.
    pub count: u64,
    /// The least of the finite numbers.
    pub least: Option<f64>,
    /// The most.
    pub most: Option<f64>,
    /// Their mean.
    pub mean: Option<f64>,
    /// The square root of their mean square.
    pub rms: Option<f64>,
}

/// A range cut into equal parts, to a tick.
struct Edges {
    start: i64,
    ticks: i128,
    count: i128,
}

impl Edges {
    fn new(range: TickSpan, count: usize) -> Self {
        let ticks = i128::from(range.end().0) - i128::from(range.start().0);
        Self { start: range.start().0, ticks, count: (count as i128).min(ticks) }
    }

    /// The part tick `t` is in.
    fn of(&self, t: i64) -> usize {
        let since = i128::from(t) - i128::from(self.start);
        usize::try_from((since * self.count / self.ticks).clamp(0, self.count - 1)).unwrap_or(0)
    }

    /// The first tick of part `k`.
    fn start(&self, k: usize) -> i64 {
        let since = (k as i128 * self.ticks + self.count - 1) / self.count;
        i64::try_from(i128::from(self.start) + since).unwrap_or(i64::MAX)
    }
}

pub(crate) fn answer(view: &View<'_>, args: &BucketsArgs) -> Result<BucketsAnswer, QueryError> {
    let chosen = view.track(&args.track, args.run.as_deref())?;
    let holding = Holding::of(&chosen)?;
    let times = Times::new(view, &chosen, args.clock.as_deref())?;
    let asked = times.range(view, &chosen, (args.from.as_deref(), args.to.as_deref()))?;
    let count = up_to("buckets", args.buckets, BUCKETS)?;
    // of a run named, items may be there that are not in the file yet
    let nothing = || QueryError::Nothing(not_sealed(view, &chosen).unwrap_or_else(|| "the track has no data in this range".to_owned()));
    let range = closed(view, &chosen, asked)?.ok_or_else(nothing)?;
    let edges = Edges::new(range, count);
    let mut buckets = vec![(0_u64, Moments::default()); usize::try_from(edges.count).unwrap_or(1)];
    let (field, unit, cut);
    match holding {
        Holding::Items => {
            let mut picked = args.field.as_deref().map(|f| Picked::new(view, &chosen, f));
            let mut items = 0;
            cut = events_within(view, &chosen, range, &mut |e| {
                items += 1;
                if let Some((count, moments)) = buckets.get_mut(edges.of(e.start)) {
                    *count += 1;
                    if let Some(p) = &mut picked {
                        p.read(e);
                        p.value().and_then(number).into_iter().for_each(|x| moments.add(x));
                    }
                }
                ControlFlow::Continue(())
            })?;
            picked.as_ref().map_or(Ok(()), |p| p.has_numbers(items))?;
            field = picked.as_ref().map(Picked::name).unwrap_or_default();
            unit = picked.map(|p| p.unit().to_owned()).unwrap_or_default();
        }
        Holding::Samples => {
            let channel = channel(&chosen, args.field.as_deref())?;
            cut = samples(view, &chosen, (range, view.budget().samples(channel.width)), &mut |part, first, numbers| {
                let end = first + (numbers.len() / channel.width) as u64;
                let mut values = channel.of(numbers);
                let mut from = first;
                while from < end {
                    let k = part.tick(from).map_or(0, |t| edges.of(t));
                    // the samples up to the next bucket go together
                    let to = part.first_at(Tick(edges.start(k + 1))).clamp(from + 1, end);
                    if let Some((count, moments)) = buckets.get_mut(k) {
                        *count += to - from;
                        let n = usize::try_from(to - from).unwrap_or(usize::MAX);
                        values.by_ref().take(n).for_each(|v| moments.add(part.value(v)));
                    }
                    from = to;
                }
                ControlFlow::Continue(())
            })?;
            (field, unit) = (channel.name, channel.unit);
        }
    }
    if let Some(cut) = cut {
        buckets.truncate(edges.of(cut.saturating_sub(1)) + 1);
    }
    let row = |(k, (count, m)): (usize, &(u64, Moments))| {
        let start = edges.start(k);
        BucketRow {
            start: times.tick(start),
            at: times.instant(start).text,
            count: *count,
            least: m.least(),
            most: m.most(),
            mean: m.mean(),
            rms: m.rms(),
        }
    };
    let first = TickSpan::new(range.start(), Tick(edges.start(1))).unwrap_or(range);
    Ok(BucketsAnswer {
        field,
        unit,
        clock: times.name(),
        range: times.span(range),
        of: holding.text(),
        step: times.span(first).length,
        buckets: buckets.iter().enumerate().map(row).collect(),
        cut_at: cut.and_then(|t| times.tick(t)),
        trouble: not_sealed(view, &chosen).into_iter().collect(),
        track: chosen.name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tick_is_in_the_bucket_that_starts_before_it() {
        for (start, end, n) in [(0, 10, 3), (-7, 5, 5), (3, 4, 9), (i64::MIN, i64::MAX, 7)] {
            let e = Edges::new(TickSpan::new(Tick(start), Tick(end)).expect("a span"), n);
            for k in 0..usize::try_from(e.count).expect("a few") {
                assert_eq!(e.of(e.start(k)), k);
                assert_eq!(e.of(e.start(k + 1) - 1), k);
            }
        }
    }
}
