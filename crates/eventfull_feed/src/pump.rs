//! From a reader into a writer.

use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::task::{Context, Poll, ready};

use eventfull_time::Tick;
use ww_tape::{DescribeOwned, SeriesGrid, TrackDefOwned, TrackNum};

use crate::batch::News;
use crate::read::ReadItems;
use crate::write::WriteItems;

/// Writes everything a reader gives: a feed into a store, or a store into a feed.
#[derive(Debug, Default)]
pub struct Pump {
    /// The time grid each series is on; none after a gap, where the next stretch starts anew
    grids: BTreeMap<TrackNum, SeriesGrid>,
    tracks: BTreeMap<TrackNum, TrackDefOwned>,
    /// The tracks that ended: a feed that goes on over a new link says each end again
    ended: BTreeSet<TrackNum>,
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
    /// Nothing is read while the writer has no room, so nothing is held here between two calls.
    pub fn poll<R: ReadItems, W: WriteItems>(&mut self, cx: &mut Context<'_>, reader: &mut R, writer: &mut W) -> Poll<PumpResult<R, W>> {
        loop {
            ready!(writer.poll_room(cx)).map_err(PumpError::Write)?;
            let Some(news) = ready!(reader.poll_next(cx)).map_err(PumpError::Read)? else {
                return Poll::Ready(Ok(()));
            };
            self.write(&news, writer).map_err(PumpError::Write)?;
        }
    }

    fn write<W: WriteItems>(&mut self, news: &News, writer: &mut W) -> Result<(), W::Error> {
        match news {
            News::Define(definition) => {
                // defined otherwise than before, a track is another one
                if let DescribeOwned::Track(def) = definition.as_ref()
                    && self.tracks.insert(def.number, def.clone()).is_some_and(|before| before != *def)
                {
                    self.grids.remove(&def.number);
                    self.ended.remove(&def.number);
                }
                writer.define(definition)
            }
            News::Events(batch) => writer.push_items(batch.track, &batch.items),
            News::Samples(batch) => {
                if self.grids.get(&batch.track) != Some(&batch.grid) {
                    writer.start_samples(batch.track, Tick(batch.first_tick), batch.grid.scale)?;
                    self.grids.insert(batch.track, batch.grid);
                }
                writer.push_values(batch.track, &batch.values)
            }
            News::Gap(gap) => {
                self.grids.remove(&gap.track);
                writer.gap(*gap)
            }
            News::Mark(mark) => writer.mark(mark.track, mark.until),
            News::Late(late) => writer.late(*late),
            News::End(end) => {
                if self.ended.insert(end.track) {
                    writer.end(end.track, &end.how)
                } else {
                    Ok(())
                }
            }
        }
    }
}
