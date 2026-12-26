//! Reads the tracks of a store in the same program, without blocks (FEED-7).

use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_feed::{CutError, EventBatch, News, ReadItems, SampleBatch, TrackForm, TrackShape, Wrong};
use eventfull_feed_api::{Bad, Gap, GapCause};
use eventfull_store::{Pressure, Store};
use shrink_wrap::prelude::*;
use ww_tape::{DescribeOwned, ItemNum};

use crate::define::Definer;
use crate::source::{SourceError, StoreTrack};
use crate::steps::{Step, Steps};

/// Gives the items of tracks of a store's runs, written now or closed, as a feed of the same tracks would.
///
/// - What reads a [FeedReader](eventfull_feed::FeedReader) reads this too: the same definitions and items, a [Gap] for
///   what the store lacks, marks, late counts and ends. Only where one batch ends and the next begins differs.
/// - Items are given as soon as the store has them, before a chunk is sealed.
/// - The writer of a run never waits for it. How far behind it may be is the [Pressure]'s to say.
/// - A chunk over 64 MiB unpacked is left out whole, as one [Gap] ([GapCause::TooLarge]), small items in it too.
/// - After an error it gives no more: each poll is [SourceError::Stopped], and a new reader goes on where it is told to.
pub struct StoreReader {
    /// None after an error: the items it was about are gone, and the next ones would hide that
    steps: Option<Steps>,
}

impl StoreReader {
    /// Reads `tracks` of `store`, each number once, from the first item each names.
    pub fn new(store: &Arc<Store>, tracks: &[StoreTrack], pressure: Pressure) -> Result<Self, SourceError> {
        // nothing is gained by waiting: no block gets fuller
        Ok(Self {
            steps: Some(Steps::begin(&mut Definer::default(), store, tracks, pressure, &[], Duration::ZERO)?),
        })
    }

    /// The news of `step`; an error stops the reader.
    fn give(&mut self, step: Result<Option<Step>, SourceError>) -> Result<Option<News>, SourceError> {
        let given = step.and_then(|step| step.map(news).transpose());
        if given.is_err() {
            self.steps = None;
        }
        given
    }
}

impl ReadItems for StoreReader {
    type Error = SourceError;

    fn poll_next(&mut self, cx: &mut Context<'_>) -> Poll<Result<Option<News>, SourceError>> {
        let Some(steps) = &mut self.steps else {
            return Poll::Ready(Err(SourceError::Stopped));
        };
        // nothing waits for a time, so none is needed
        let step = ready!(steps.poll_next(cx, Duration::ZERO));
        Poll::Ready(self.give(step))
    }
}

fn news(step: Step) -> Result<News, SourceError> {
    Ok(match step {
        Step::Define(record) => News::Define(Box::new(DescribeOwned::from_ww_bytes_owned(&record).map_err(SourceError::Record)?)),
        Step::Chunk { form, from, next_item, bytes } => chunk(&form, (from, next_item), &bytes),
        Step::Events { form, first_item, items } => News::Events(EventBatch { track: form.number, first_item, items }),
        Step::Samples { form, first_item, grid, values, flags } => {
            let TrackShape::Series { shape, period } = &form.shape else {
                return Err(SourceError::Cut(CutError::Kind(form.number)));
            };
            let first_tick = grid.tick(*period, first_item).ok_or(SourceError::Cut(CutError::ItemsOverflow(form.number)))?;
            News::Samples(SampleBatch {
                track: form.number,
                first_item,
                first_tick,
                grid,
                shape: *shape,
                values,
                flags,
            })
        }
        Step::Gap(gap) => News::Gap(gap),
        Step::Mark(mark) => News::Mark(mark),
        Step::Late(late) => News::Late(late),
        Step::End(end) => News::End(end),
    })
}

/// The items `from` up to `next_item` of a sealed chunk; a gap where it is damaged, or too large to unpack.
fn chunk(form: &TrackForm, (from, next_item): (ItemNum, ItemNum), bytes: &[u8]) -> News {
    let items = next_item.get().saturating_sub(from.get());
    let cause = match News::of_chunk(form, from, bytes) {
        // the store counts the items of the chunk too
        Ok(news) if count(&news) == items => return news,
        Err(Wrong::Frame(Bad::TooLarge { .. })) => GapCause::TooLarge,
        Ok(_) | Err(_) => GapCause::Damaged,
    };
    News::Gap(Gap { track: form.number, first_item: from, items, cause })
}

fn count(news: &News) -> u64 {
    let count = match news {
        News::Events(batch) => batch.items.len(),
        News::Samples(batch) => batch.len(),
        _ => 0,
    };
    u64::try_from(count).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::task::Waker;

    use eventfull_store::{MemoryBound, StoreOptions};
    use ww_tape::{RelationSet, TrackId, TrackNum};

    use super::*;

    #[test]
    fn a_damaged_chunk_is_a_gap_of_its_items() {
        let shape = TrackShape::Events {
            spans: false,
            flags: false,
            stored: RelationSet::EMPTY,
            monotone: RelationSet::EMPTY,
        };
        let number = TrackNum::new(4);
        let form = TrackForm { id: TrackId::new(1), number, shape };
        let news = chunk(&form, (ItemNum::new(3), ItemNum::new(8)), b"no chunk");
        let want = Gap {
            track: number,
            first_item: ItemNum::new(3),
            items: 5,
            cause: GapCause::Damaged,
        };
        assert_eq!(news, News::Gap(want), "the items that the store counts in it");
    }

    #[test]
    fn after_an_error_a_reader_only_says_that_it_stopped() {
        let store = Arc::new(Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a memory store"));
        let mut reader = StoreReader::new(&store, &[], Pressure::Everything).expect("begins");
        let failed = reader.give(Ok(Some(Step::Define(Vec::new().into()))));
        assert!(matches!(failed, Err(SourceError::Record(_))), "no bytes are no definition: {failed:?}");
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..2 {
            let again = reader.poll_next(&mut cx);
            assert!(matches!(again, Poll::Ready(Err(SourceError::Stopped))), "not the news after it: {again:?}");
        }
    }
}
