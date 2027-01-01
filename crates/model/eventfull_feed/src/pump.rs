//! From a reader into a writer.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::task::{Context, Poll, ready};

use eventfull_feed_api::Gap;
use eventfull_time::Tick;
use ww_tape::{DescribeOwned, ItemNum, SeriesGrid, TrackDefOwned, TrackKindOwned, TrackNum};

use crate::batch::{News, SampleBatch};
use crate::read::{NEWS_MAX, ReadItems};
use crate::write::WriteItems;

/// Writes everything a reader gives: a feed into a store, or a store into a feed.
///
/// - A writer that keeps the numbers of its source gets each item, gap and grid under the number it has at the reader:
///   [FeedWriter::inputs](crate::FeedWriter::inputs).
/// - A writer that counts its own items answers with its next number, and what follows is counted from there: the first
///   item read is its item 0, a gap 40 items later its item 40. [FeedWriter::new](crate::FeedWriter::new) is one.
///
/// It is for one reader and one writer.
#[derive(Debug, Default)]
pub struct Pump {
    tracks: BTreeMap<TrackNum, Track>,
}

#[derive(Debug, Default)]
struct Track {
    definition: Option<TrackDefOwned>,
    /// None until its first item, gap or end
    shift: Option<Shift>,
    /// The time grid the samples are on, as the reader and as the writer number it. It holds over a gap: samples after it
    /// on the same grid keep their distance to those before
    grid: Option<(SeriesGrid, SeriesGrid)>,
    /// On [grid](Self::grid) the writer's times may be less than one tick before those of the reader
    early: bool,
    /// A gap came after the last samples: the writer is told where the next ones start
    anew: bool,
    /// A feed that goes on over a new link says the end again
    ended: bool,
}

/// The number of one item where it comes from, and where it goes.
#[derive(Debug, Clone, Copy)]
struct Shift {
    from: ItemNum,
    to: ItemNum,
}

impl Shift {
    /// The writer's number of `item`. One past the last number becomes the last, which no writer takes an item at.
    fn item(self, item: ItemNum) -> ItemNum {
        ItemNum::new(item.get().saturating_sub(self.from.get()).saturating_add(self.to.get()))
    }

    /// The grid of `batch` by the numbers of the writer: the times are the same. Where the grid begins before what the
    /// writer can number, a later sample at a whole tick takes the place of its beginning; before the first of those the
    /// times of a period that is no whole number of ticks may be less than one tick early, which it says beside the grid.
    fn grid(self, batch: &SampleBatch, definition: Option<&TrackDefOwned>) -> (SeriesGrid, bool) {
        let SeriesGrid { grid_index, grid_tick, scale } = batch.grid;
        let same = || {
            // how far the first item that the writer can number lies after the beginning of the grid
            let before = self.from.get().saturating_sub(self.to.get()).saturating_sub(grid_index);
            let (index, tick) = if before == 0 {
                (grid_index, grid_tick)
            } else {
                let TrackKindOwned::Series(series) = &definition?.kind else {
                    return None;
                };
                let (ticks, samples) = series.period.parts();
                let times = before.div_ceil(samples);
                let index = grid_index.checked_add(times.checked_mul(samples)?)?;
                let ticks = i64::try_from(times).ok()?.checked_mul(i64::try_from(ticks).ok()?)?;
                (index, grid_tick.checked_add(ticks)?)
            };
            let moved = i128::from(index) - i128::from(self.from.get()) + i128::from(self.to.get());
            let begins = index <= batch.first_item.get();
            begins.then_some(SeriesGrid { grid_index: u64::try_from(moved).ok()?, grid_tick: tick, scale })
        };
        match same() {
            Some(grid) => (grid, false),
            None => (SeriesGrid::start(self.item(batch.first_item).get(), batch.first_tick, scale), true),
        }
    }
}

/// Which side of a [Pump] failed.
#[derive(Debug)]
pub enum PumpError<R, W> {
    /// The reader.
    Read(R),
    /// The writer.
    Write(W),
}

impl<R, W> fmt::Display for PumpError<R, W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Read(_) => "the items do not read",
            Self::Write(_) => "the items do not write",
        })
    }
}

impl<R: Error + 'static, W: Error + 'static> Error for PumpError<R, W> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Read(e) => Some(e),
            Self::Write(e) => Some(e),
        }
    }
}

/// How a [Pump] ended.
pub type PumpResult<R, W> = Result<(), PumpError<<R as ReadItems>::Error, <W as WriteItems>::Error>>;

impl Pump {
    /// Writes what `reader` has into `writer`. Ready once every track has ended.
    ///
    /// Nothing is read while the writer has no room, so nothing is held here between two calls. After a bounded number of
    /// them it wakes its own task and is pending, so others run.
    pub fn poll<R: ReadItems, W: WriteItems>(&mut self, cx: &mut Context<'_>, reader: &mut R, writer: &mut W) -> Poll<PumpResult<R, W>> {
        for _ in 0..NEWS_MAX {
            ready!(writer.poll_room(cx)).map_err(PumpError::Write)?;
            let Some(news) = ready!(reader.poll_next(cx)).map_err(PumpError::Read)? else {
                return Poll::Ready(Ok(()));
            };
            self.write(&news, writer).map_err(PumpError::Write)?;
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }

    fn write<W: WriteItems>(&mut self, news: &News, writer: &mut W) -> Result<(), W::Error> {
        match news {
            News::Define(definition) => {
                if let DescribeOwned::Track(def) = definition.as_ref() {
                    let t = self.tracks.entry(def.number).or_default();
                    // defined otherwise than before, a track is another one
                    if t.definition.as_ref() != Some(def) {
                        *t = Track { definition: Some(def.clone()), ..Track::default() };
                    }
                }
                writer.define(definition)
            }
            News::Restart(track) => {
                self.tracks.remove(track);
                writer.restart(*track)
            }
            News::Events(batch) => {
                self.begin(batch.track, batch.first_item, writer)?;
                writer.push_items(batch.track, &batch.items)
            }
            News::Samples(batch) => {
                let (t, shift) = self.begin(batch.track, batch.first_item, writer)?;
                let before = t.grid.filter(|(grid, _)| grid.same_grid(&batch.grid));
                if t.anew || before.is_none_or(|(grid, _)| grid != batch.grid) {
                    let (grid, early) = match before {
                        Some((_, moved)) => (moved.rescaled(batch.grid.scale), t.early),
                        None => shift.grid(batch, t.definition.as_ref()),
                    };
                    writer.start_samples(batch.track, grid)?;
                    t.grid = Some((batch.grid, grid));
                    t.early = early;
                    t.anew = false;
                }
                writer.push_batch(batch)
            }
            News::Levels(batch) => {
                self.begin(batch.track, batch.first_item, writer)?;
                writer.push_levels(batch)
            }
            News::Gap(gap) => {
                let (t, shift) = self.begin(gap.track, gap.first_item, writer)?;
                t.anew = true;
                writer.gap(Gap { first_item: shift.item(gap.first_item), ..*gap })
            }
            News::Mark(mark) => {
                // a sample at the mark may be written a tick before it, and the writer would refuse that one
                let early = self.tracks.get(&mark.track).is_some_and(|t| t.early);
                writer.mark(mark.track, Tick(mark.until.0.saturating_sub(i64::from(early))))
            }
            News::Late(late) => writer.late(*late),
            News::End(end) => {
                if self.tracks.get(&end.track).is_some_and(|t| t.ended) {
                    return Ok(());
                }
                self.begin(end.track, end.items, writer)?.0.ended = true;
                writer.end(end.track, &end.how)
            }
        }
    }

    /// Says to `writer` that `track` begins at `item`, the first time that an item is named.
    fn begin<W: WriteItems>(&mut self, track: TrackNum, item: ItemNum, writer: &mut W) -> Result<(&mut Track, Shift), W::Error> {
        let t = self.tracks.entry(track).or_default();
        let shift = match t.shift {
            Some(shift) => shift,
            None => Shift { from: item, to: writer.begin_track(track, item)? },
        };
        t.shift = Some(shift);
        Ok((t, shift))
    }
}
