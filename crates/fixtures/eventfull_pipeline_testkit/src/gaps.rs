//! A reader that loses items at seeded places.

use std::collections::{BTreeSet, VecDeque};
use std::task::{Context, Poll, ready};

use eventfull_feed::{EventBatch, News, ReadItems};
use eventfull_feed_api::{Gap, GapCause};
use ww_tape::{ItemNum, TrackNum};

/// One batch in so many loses items.
const ONE_IN: usize = 3;
/// The fewest items of a batch that loses some: one stays before them and one after.
const ITEMS_MIN: usize = 3;

/// What `R` reads, but for some items: a [Gap] stands in their place.
///
/// Items are lost from within a batch, samples as whole batches. The first batch of samples of a track stays, and the
/// first batch that can lose something does.
pub(crate) struct Lossy<R> {
    reader: R,
    dice: Dice,
    /// What follows of the batch that lost items
    rest: VecDeque<News>,
    /// The tracks of which samples came
    sampled: BTreeSet<TrackNum>,
    lost: bool,
}

impl<R> Lossy<R> {
    pub(crate) fn new(reader: R, seed: u64) -> Self {
        Self {
            reader,
            dice: Dice::new(seed),
            rest: VecDeque::new(),
            sampled: BTreeSet::new(),
            lost: false,
        }
    }

    /// Whether the next batch loses items.
    fn loses(&mut self) -> bool {
        let loses = self.dice.below(ONE_IN) == 0 || !self.lost;
        self.lost = true;
        loses
    }

    /// `news`, or what is left of it: its first part, with the others in [rest](Self::rest).
    fn thinned(&mut self, news: News) -> News {
        match news {
            News::Events(batch) if batch.items.len() >= ITEMS_MIN && self.loses() => {
                let len = batch.items.len();
                let from = 1 + self.dice.below(len - 2);
                let until = from + 1 + self.dice.below(len - 1 - from);
                let [before, gap, after] = cut(&batch, from, until).expect("a part of the items of an even batch");
                self.rest.extend([gap, after]);
                before
            }
            News::Samples(batch) if !batch.is_empty() && !self.sampled.insert(batch.track) && self.loses() => {
                lost(batch.track, batch.first_item, batch.len())
            }
            other => other,
        }
    }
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

/// `batch` without its items from `from` until `until`, the gap between the two parts.
fn cut(batch: &EventBatch, from: usize, until: usize) -> Option<[News; 3]> {
    let after = number(batch.first_item, until);
    Some([
        News::Events(EventBatch { items: batch.items.part(0..from)?, ..batch.clone() }),
        lost(batch.track, number(batch.first_item, from), until - from),
        News::Events(EventBatch {
            first_item: after,
            items: batch.items.part(until..batch.items.len())?,
            ..batch.clone()
        }),
    ])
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

    /// `count` batches of items, each of which starts at its number.
    fn batches(count: usize) -> Told {
        let batch = |n: usize| {
            let first = n * LEN;
            let starts: Vec<i64> = (first..first + LEN).map(|at| i64::try_from(at).expect("small")).collect();
            let items = EventItems {
                ends: starts.clone(),
                starts,
                flags: vec![0; LEN],
                payload: vec![7; LEN],
                lengths: vec![1; LEN],
                relations: vec![],
            };
            News::Events(EventBatch { track: TRACK, first_item: ItemNum::new(wide(first)), items })
        };
        Told((0..count).map(batch).collect())
    }

    fn read(seed: u64) -> Vec<News> {
        let mut lossy = Lossy::new(batches(20), seed);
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
    fn a_seed_always_loses_the_same_and_another_seed_something_else() {
        assert_eq!(read(1), read(1));
        assert_ne!(read(1), read(2));
    }
}
