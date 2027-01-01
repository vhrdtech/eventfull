//! A reader that loses items at seeded places.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ops::Range;
use std::task::{Context, Poll, ready};

use eventfull_feed::{EventBatch, LevelsBatch, News, ReadItems};
use eventfull_feed_api::{EndOwned, Gap, GapCause};
use eventfull_time::Tick;
use ww_tape::{DescribeOwned, ItemNum, Ratio64, TrackKindOwned, TrackNum};

/// One batch in so many loses items.
const ONE_IN: usize = 3;

/// What `R` reads, but for some items: a [Gap] stands in their place.
///
/// Items and samples are lost from within a batch. A batch too short for that is lost whole, unless it is the first of its
/// track. Of each track the first batch that can lose something does, so only one with a single short batch stays whole.
pub(crate) struct Lossy<R> {
    reader: R,
    dice: Dice,
    /// What follows of the batch that lost items
    rest: VecDeque<News>,
    /// The ticks between two samples, of each track of samples
    periods: BTreeMap<TrackNum, Ratio64>,
    /// The tracks of which something came
    seen: BTreeSet<TrackNum>,
    /// The tracks that lost something
    lost: BTreeSet<TrackNum>,
    /// The changes lost of each bank: its gaps count none, so what follows is numbered as if they never were
    changes_lost: BTreeMap<TrackNum, u64>,
}

impl<R> Lossy<R> {
    pub(crate) fn new(reader: R, seed: u64) -> Self {
        Self {
            reader,
            dice: Dice::new(seed),
            rest: VecDeque::new(),
            periods: BTreeMap::new(),
            seen: BTreeSet::new(),
            lost: BTreeSet::new(),
            changes_lost: BTreeMap::new(),
        }
    }

    /// Whether the next batch of `track` loses items.
    fn loses(&mut self, track: TrackNum) -> bool {
        let is_first = self.lost.insert(track);
        self.dice.below(ONE_IN) == 0 || is_first
    }

    /// `news`, or what is left of it: its first part, with the others in [rest](Self::rest).
    fn thinned(&mut self, news: News) -> News {
        if let News::Levels(batch) = news {
            return self.thinned_levels(batch);
        }
        let news = match news {
            News::Gap(gap) => News::Gap(Gap { first_item: self.renumbered(gap.track, gap.first_item), ..gap }),
            News::End(end) => News::End(EndOwned { items: self.renumbered(end.track, end.items), ..end }),
            other => other,
        };
        let (track, first_item, len) = match &news {
            News::Events(batch) => (batch.track, batch.first_item, batch.items.len()),
            News::Samples(batch) => (batch.track, batch.first_item, batch.len()),
            News::Define(definition) => {
                if let DescribeOwned::Track(def) = definition.as_ref()
                    && let TrackKindOwned::Series(grid) = &def.kind
                {
                    self.periods.insert(def.number, grid.period);
                }
                return news;
            }
            _ => return news,
        };
        let period = self.periods.get(&track).copied();
        let least = period.map_or(1, samples_min);
        // one stays before them and one after
        let can_cut = len >= least.saturating_add(2);
        let is_first = self.seen.insert(track);
        if len < least || (is_first && !can_cut) || !self.loses(track) {
            return news;
        }
        if !can_cut {
            return lost(track, first_item, len);
        }
        let from = 1 + self.dice.below(len - least - 1);
        let until = from + least + self.dice.below(len - from - least);
        let part = |range| part(&news, range, period).expect("a part of an even batch");
        self.rest.extend([lost(track, number(first_item, from), until - from), part(until..len)]);
        part(0..from)
    }

    /// The number of item `of` of a bank without the changes that were lost.
    fn renumbered(&self, track: TrackNum, of: ItemNum) -> ItemNum {
        ItemNum::new(of.get() - self.changes_lost.get(&track).copied().unwrap_or_default())
    }

    /// `batch` of a bank, or what it does before the ticks that are lost.
    fn thinned_levels(&mut self, mut batch: LevelsBatch) -> News {
        let (track, from) = (batch.track, batch.from.0);
        batch.first_item = self.renumbered(track, batch.first_item);
        let ticks = usize::try_from(batch.to.0.abs_diff(from)).unwrap_or(usize::MAX);
        // a tick before them, one of them and one after
        if ticks < 3 || !self.loses(track) {
            return News::Levels(batch);
        }
        let lost = 1 + self.dice.below(ticks - 2);
        let until = lost + 1 + self.dice.below(ticks - lost - 1);
        let at = |tick: usize| Tick(from + i64::try_from(tick).expect("inside the batch"));
        let (before, rest) = batch.split(at(lost));
        let first_item = rest.first_item;
        let (gone, mut after) = rest.split(at(until));
        *self.changes_lost.entry(track).or_default() += wide(gone.len());
        after.first_item = first_item;
        let gap = Gap { track, first_item, items: 0, cause: GapCause::FellBehind };
        self.rest.extend([News::Gap(gap), News::Levels(after)]);
        News::Levels(before)
    }
}

/// The fewest samples `period` apart whose loss a store takes: those after them begin more than a period, both rounded to
/// whole ticks, after those before.
fn samples_min(period: Ratio64) -> usize {
    let (ticks, samples) = period.parts();
    let far = ticks.div_ceil(samples).saturating_add(1);
    let least = far.saturating_mul(samples).checked_div(ticks).unwrap_or(1).max(1);
    usize::try_from(least).unwrap_or(usize::MAX)
}

impl<R: ReadItems> ReadItems for Lossy<R> {
    type Error = R::Error;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, R::Error>> {
        if let Some(news) = self.rest.pop_front() {
            return Poll::Ready(Ok(Some(news)));
        }
        let news = ready!(self.reader.poll_next(cx))?;
        Poll::Ready(Ok(news.map(|news| self.thinned(news))))
    }
}

/// Items or samples `range` of `news`; `period` is that of samples. None when there are not as many.
fn part(news: &News, range: Range<usize>, period: Option<Ratio64>) -> Option<News> {
    match news {
        News::Events(batch) => Some(News::Events(EventBatch {
            track: batch.track,
            first_item: number(batch.first_item, range.start),
            items: batch.items.part(range)?,
        })),
        News::Samples(batch) => {
            let first_tick = batch.grid.tick(period?, number(batch.first_item, range.start))?;
            batch.part(range, first_tick).map(News::Samples)
        }
        _ => None,
    }
}

/// The number of the item `count` after `first`.
fn number(first: ItemNum, count: usize) -> ItemNum {
    first.checked_add(wide(count)).expect("the recording numbers its items")
}

fn lost(track: TrackNum, first_item: ItemNum, count: usize) -> News {
    News::Gap(Gap {
        track,
        first_item,
        items: wide(count),
        cause: GapCause::FellBehind,
    })
}

fn wide(count: usize) -> u64 {
    u64::try_from(count).expect("a count in memory")
}

/// Numbers that look random and are the same for a seed: xorshift64.
struct Dice(u64);

impl Dice {
    fn new(seed: u64) -> Self {
        // spread over all bits, and never zero, which would stay zero
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    /// One from 0 up to `end`, itself not. `end` is 1 or more.
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        // the low bits of small seeds are alike
        usize::try_from((self.0 >> 32) % wide(end)).expect("less than a count in memory")
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::future::poll_fn;

    use eventfull_feed::EventItems;
    use futures_lite::future::block_on;
    use ww_tape::{Magnitude, SeriesGrid};

    use super::*;

    const TRACK: TrackNum = TrackNum::new(1);
    /// Items of a batch.
    const LEN: usize = 10;

    /// Gives its news.
    struct Told(VecDeque<News>);

    impl ReadItems for Told {
        type Error = Infallible;

        fn poll_next(&mut self, _: &mut Context<'_>) -> Poll<Result<Option<News>, Infallible>> {
            Poll::Ready(Ok(self.0.pop_front()))
        }
    }

    /// `count` batches of `len` items of `track`, each of which starts at its number.
    fn batches(track: TrackNum, count: usize, len: usize) -> Vec<News> {
        let batch = |n: usize| {
            let first = n * len;
            let starts: Vec<i64> = (first..first + len).map(|at| i64::try_from(at).expect("small")).collect();
            let items = EventItems {
                ends: starts.clone(),
                starts,
                flags: vec![0; len],
                payload: vec![7; len],
                lengths: vec![1; len],
                relations: vec![],
            };
            News::Events(EventBatch { track, first_item: ItemNum::new(wide(first)), items })
        };
        (0..count).map(batch).collect()
    }

    fn read(seed: u64) -> Vec<News> {
        thinned(batches(TRACK, 20, LEN), seed)
    }

    fn thinned(news: Vec<News>, seed: u64) -> Vec<News> {
        let mut lossy = Lossy::new(Told(news.into()), seed);
        let mut all = Vec::new();
        while let Ok(Some(news)) = block_on(poll_fn(|cx| lossy.poll_next(cx))) {
            all.push(news);
        }
        all
    }

    #[test]
    fn every_item_comes_or_is_named_by_a_gap() {
        for seed in 0..50 {
            let (mut next, mut gaps) = (0, 0);
            for news in read(seed) {
                match news {
                    News::Events(batch) => {
                        assert!(batch.items.is_even(), "seed {seed}");
                        assert_eq!(batch.first_item.get(), next, "seed {seed}");
                        assert_eq!(batch.items.starts.first().copied(), i64::try_from(next).ok(), "seed {seed}");
                        next += wide(batch.items.len());
                    }
                    News::Gap(gap) => {
                        assert_eq!(gap.first_item.get(), next, "seed {seed}");
                        assert!(gap.items > 0, "seed {seed}");
                        next += gap.items;
                        gaps += 1;
                    }
                    other => panic!("{other:?}"),
                }
            }
            assert_eq!(next, wide(20 * LEN), "seed {seed}");
            assert!(gaps > 0, "seed {seed} loses something");
        }
    }

    #[test]
    fn every_track_loses_something() {
        let short = TrackNum::new(2);
        for seed in 0..50 {
            // the second comes after the first lost something, in batches too short to cut
            let news = batches(TRACK, 5, LEN).into_iter().chain(batches(short, 5, 2)).collect();
            let gaps: BTreeSet<_> = thinned(news, seed)
                .iter()
                .filter_map(|news| if let News::Gap(gap) = news { Some(gap.track) } else { None })
                .collect();
            assert_eq!(gaps, BTreeSet::from([TRACK, short]), "seed {seed}");
        }
    }

    #[test]
    fn so_many_samples_are_lost_that_a_store_sees_the_break() {
        for (ticks, samples) in [(10, 1), (1, 1), (8, 30), (512, 30), (1, 1000)] {
            let period = Ratio64::new(ticks, samples).expect("a period");
            let grid = SeriesGrid::start(0, 0, Magnitude::ONE);
            let tick = |at| grid.tick(period, ItemNum::new(at)).expect("a tick");
            let apart = wide(samples_min(period)) + 1;
            for last in 0..200 {
                let is_gap = ww_tape::series::is_gap(period, tick(last), tick(last + apart));
                assert!(is_gap, "{ticks}/{samples}: {apart} samples after sample {last}");
            }
        }
    }

    #[test]
    fn a_seed_always_loses_the_same_and_another_seed_something_else() {
        assert_eq!(read(1), read(1));
        assert_ne!(read(1), read(2));
    }
}
