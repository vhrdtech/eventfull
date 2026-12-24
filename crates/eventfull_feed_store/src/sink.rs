//! What a feed brings, into a run of a store.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::task::{Context, Poll};

use eventfull_feed::{EventRef, FeedSample, WriteItems};
use eventfull_feed_api::{Gap, HowOwned, Late};
use eventfull_store::describe::{clock_from_tape, segment_from_tape};
use eventfull_store::{CloseAs, EventsOptions, EventsWriter, RunClosed, SeriesChain, SeriesWriter, StoreError, StoreWriter};
use eventfull_time::{Clock, ClockMap, MapError, Tick};
use ww_tape::{ClockNum, DescribeOwned, Magnitude, TrackKindOwned, TrackNum};

/// Writes the items of a feed into a run of a store, which numbers clocks and tracks its own way.
///
/// The run is begun by the caller, whose record says what made it. The store numbers the items it holds: after a [Gap]
/// their numbers are not those of the feed.
pub struct StoreSink {
    writer: StoreWriter,
    /// Each clock with its number in the run
    clocks: BTreeMap<ClockNum, (u32, Clock)>,
    tracks: BTreeMap<TrackNum, SinkTrack>,
    /// Definitions taken, to know one that comes again
    defined: Vec<DescribeOwned>,
    /// Why a track did not finish
    failed: Option<String>,
}

struct SinkTrack {
    clock: ClockNum,
    /// None once it ended
    items: Option<Items>,
    /// Its items before it are written
    mark: Option<Tick>,
    /// Items the other side says came too late for it
    late: u64,
}

enum Items {
    Events {
        writer: EventsWriter,
        /// Items were left out before the next one
        gap: bool,
    },
    Series(SeriesWriter),
}

/// Why a store cannot take what a feed brings.
#[derive(Debug)]
pub enum SinkError {
    /// The store refused it.
    Store(StoreError),
    /// Clock `0` was not defined before.
    NoClock(ClockNum),
    /// The track was not defined, has ended, or is of the other kind.
    NoTrack(TrackNum),
    /// The clock map is refused.
    Map(MapError),
    /// A segment of the map of this clock is refused.
    Segment(ClockNum),
    /// A definition that a feed does not carry.
    Definition,
}

impl fmt::Display for SinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(_) => f.write_str("the store refused what the feed brought"),
            Self::NoClock(c) => write!(f, "clock {}: not defined", c.get()),
            Self::NoTrack(t) => write!(f, "track {}: not defined, ended or of the other kind", t.get()),
            Self::Map(_) => f.write_str("the clock map is refused"),
            Self::Segment(c) => write!(f, "clock {}: a segment of its map is refused", c.get()),
            Self::Definition => f.write_str("a definition that a feed does not carry"),
        }
    }
}

impl Error for SinkError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Map(e) => Some(e),
            Self::NoClock(_) | Self::NoTrack(_) | Self::Segment(_) | Self::Definition => None,
        }
    }
}

impl From<StoreError> for SinkError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl StoreSink {
    /// A sink into the run of `writer`.
    pub fn new(writer: StoreWriter) -> Self {
        Self {
            writer,
            clocks: BTreeMap::new(),
            tracks: BTreeMap::new(),
            defined: Vec::new(),
            failed: None,
        }
    }

    /// The run's writer.
    pub fn writer(&self) -> &StoreWriter {
        &self.writer
    }

    /// How many items came too late for `track` where the feed comes from: this run lacks them. None before the track
    /// is defined.
    pub fn late_items(&self, track: TrackNum) -> Option<u64> {
        self.tracks.get(&track).map(|t| t.late)
    }

    /// Closes the run: as whole when every track finished, else as aborted, and why.
    pub fn close(mut self) -> Result<RunClosed, SinkError> {
        let halfway = self.tracks.values().any(|t| t.items.is_some());
        let halfway = halfway.then(|| "the feed ended before its tracks did".to_owned());
        self.tracks.clear();
        let how = match self.failed.as_ref().or(halfway.as_ref()) {
            Some(why) => CloseAs::Aborted { why },
            None => CloseAs::Closed,
        };
        Ok(self.writer.close(how)?)
    }

    fn series(&mut self, track: TrackNum) -> Result<&mut SeriesWriter, SinkError> {
        match self.tracks.get_mut(&track).and_then(|t| t.items.as_mut()) {
            Some(Items::Series(writer)) => Ok(writer),
            _ => Err(SinkError::NoTrack(track)),
        }
    }

    fn clock(&self, clock: ClockNum) -> Result<&(u32, Clock), SinkError> {
        self.clocks.get(&clock).ok_or(SinkError::NoClock(clock))
    }

    /// Tells the store up to when each clock is covered: up to the mark of the slowest of its tracks.
    fn cover(&self, clock: ClockNum) -> Result<(), SinkError> {
        let going = self.tracks.values().filter(|t| t.clock == clock && t.items.is_some());
        // None, for a track without a mark, is before any
        if let Some(until) = going.map(|t| t.mark).min().flatten() {
            self.writer.cover_to(&self.clock(clock)?.1, until);
        }
        Ok(())
    }
}

impl WriteItems for StoreSink {
    type Error = SinkError;

    /// Always: a store takes items as they come.
    fn poll_room(&mut self, _: &mut Context<'_>) -> Poll<Result<(), SinkError>> {
        Poll::Ready(Ok(()))
    }

    fn define(&mut self, definition: &DescribeOwned) -> Result<(), SinkError> {
        if self.defined.contains(definition) {
            return Ok(());
        }
        match definition {
            DescribeOwned::Clock(def) => {
                let clock = clock_from_tape(def)?;
                let number = self.writer.add_clock(&clock)?;
                self.clocks.insert(def.number, (number, clock));
            }
            DescribeOwned::Map(map) => {
                let segments: Option<Vec<_>> = map.segments.iter().map(segment_from_tape).collect();
                let segments = segments.ok_or(SinkError::Segment(map.from))?;
                let (from, to) = (self.clock(map.from)?.1.key(), self.clock(map.to)?.1.key());
                self.writer.add_map(&ClockMap::new(from, to, segments).map_err(SinkError::Map)?)?;
            }
            DescribeOwned::Bundle { hash, bytes } => self.writer.add_bundle(hash, bytes)?,
            DescribeOwned::Track(def) => {
                let mut own = def.clone();
                own.number = TrackNum::new(u32::try_from(self.tracks.len()).unwrap_or(u32::MAX).saturating_add(1));
                own.clock = ClockNum::new(self.clock(def.clock)?.0);
                // the run's
                own.owner = [0; 32];
                let items = if let TrackKindOwned::Series(_) = &def.kind {
                    // the first stretch says the first tick
                    Items::Series(self.writer.add_series_track(&own, Tick(0), None, SeriesChain::Shared)?)
                } else {
                    // a feed gives them in order
                    let options = EventsOptions { window: Some(0), ..EventsOptions::default() };
                    Items::Events {
                        writer: self.writer.add_events_track_with(&own, options)?,
                        gap: false,
                    }
                };
                self.tracks
                    .insert(def.number, SinkTrack { clock: def.clock, items: Some(items), mark: None, late: 0 });
            }
            _ => return Err(SinkError::Definition),
        }
        self.defined.push(definition.clone());
        Ok(())
    }

    fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), SinkError> {
        let Some(Items::Events { writer, gap }) = self.tracks.get_mut(&track).and_then(|t| t.items.as_mut()) else {
            return Err(SinkError::NoTrack(track));
        };
        if std::mem::take(gap) {
            writer.gap(item.start)?;
        }
        Ok(writer.push_related(item.start, item.end, item.flags, item.payload, item.relations)?)
    }

    fn start_samples(&mut self, track: TrackNum, tick: Tick, scale: Magnitude) -> Result<(), SinkError> {
        Ok(self.series(track)?.restart(tick, scale)?)
    }

    fn push_samples<T: FeedSample>(&mut self, track: TrackNum, values: &[T]) -> Result<(), SinkError> {
        Ok(self.series(track)?.push_samples(values)?)
    }

    fn gap(&mut self, gap: Gap) -> Result<(), SinkError> {
        match self.tracks.get_mut(&gap.track).and_then(|t| t.items.as_mut()) {
            Some(Items::Events { gap, .. }) => *gap = true,
            // the next stretch starts past it
            Some(Items::Series(_)) => {}
            None => return Err(SinkError::NoTrack(gap.track)),
        }
        Ok(())
    }

    fn mark(&mut self, track: TrackNum, until: Tick) -> Result<(), SinkError> {
        let t = self.tracks.get_mut(&track).filter(|t| t.items.is_some()).ok_or(SinkError::NoTrack(track))?;
        t.mark = Some(until);
        let clock = t.clock;
        self.cover(clock)
    }

    fn late(&mut self, late: Late) -> Result<(), SinkError> {
        let t = self.tracks.get_mut(&late.track).filter(|t| t.items.is_some());
        t.ok_or(SinkError::NoTrack(late.track))?.late = late.items;
        Ok(())
    }

    fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), SinkError> {
        let t = self.tracks.get_mut(&track).filter(|t| t.items.is_some()).ok_or(SinkError::NoTrack(track))?;
        t.items = None;
        match how {
            HowOwned::Finished => {}
            HowOwned::Failed(why) => self.failed = Some(why.clone()),
            _ => self.failed = Some("a track was stopped before its end".to_owned()),
        }
        Ok(())
    }
}
