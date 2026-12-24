//! Tracks of a store's runs as the source of a feed.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_core::{RunId, TrackId};
use eventfull_feed::{Begin, CutError, CutLimits, Cutter, FormError, Source, Supply};
use eventfull_feed_api::{Gap, GapCause};
use eventfull_store::{Pressure, Store, StoreError};
use ww_tape::{DescribeError, ItemNum, TrackNum};

use crate::define::Definer;
use crate::steps::{Step, Steps};

/// A track of a run to send.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoreTrack {
    /// Its number in the feed.
    pub number: TrackNum,
    /// The run.
    pub run: RunId,
    /// The track of the run.
    pub id: TrackId,
    /// Its first item in the feed.
    pub first_item: ItemNum,
}

/// Sends tracks of a store's runs, written now or closed.
///
/// How far behind the other side may be is the [Pressure]'s to say. A [Gap] names each item that does not go: one the
/// policy left out, or one the store no longer has. A mark says up to when each track is complete, after each block and
/// whenever the store says that a run is written further, so a track without items holds nobody up.
pub struct StoreSource {
    store: Arc<Store>,
    tracks: Vec<StoreTrack>,
    pressure: Pressure,
    definer: Definer,
    /// None before it begins
    steps: Option<Steps>,
    cutter: Cutter,
    ready: VecDeque<Supply>,
}

/// Why a store cannot supply a feed.
#[derive(Debug)]
pub enum SourceError {
    /// The store does not read.
    Store(StoreError),
    /// The run does not define the track, or the store made it for itself, as an origin map.
    NoTrack(StoreTrack),
    /// The track holds states, each in force until the next. A feed does not carry them yet.
    StateTrack(StoreTrack),
    /// The run holds late items of another, which come in no order. A run made by [Store::straighten] has them in order.
    Backfill(StoreTrack),
    /// The other side asks to go on at an item where the track cannot: one before those attached or past those there are.
    Position {
        /// The track.
        track: StoreTrack,
        /// The item it asked for.
        asked: ItemNum,
        /// From the first item that goes up to the one after the last there is: it can go on at either.
        there: Range<ItemNum>,
    },
    /// A feed does not carry the track.
    Form(FormError),
    /// A clock map of the run has no form in a feed.
    Map(RunId),
    /// A definition does not encode.
    Record(shrink_wrap::Error),
    /// The definitions do not go together.
    Definition(Box<DescribeError>),
    /// Items do not go into blocks.
    Cut(CutError),
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(_) => f.write_str("the store does not read"),
            Self::NoTrack(t) => write!(f, "track {}: its run has no such track to send", t.number.get()),
            Self::StateTrack(t) => write!(f, "track {}: a feed does not carry state tracks yet", t.number.get()),
            Self::Backfill(t) => {
                let number = t.number.get();
                write!(f, "track {number}: its run holds late items in no order; send the run that Store::straighten makes")
            }
            Self::Position { track, asked, there } => {
                let (number, asked) = (track.number.get(), asked.get());
                write!(
                    f,
                    "track {number}: it goes on between items {} and {}, not at {asked}",
                    there.start.get(),
                    there.end.get()
                )
            }
            Self::Form(_) => f.write_str("a feed does not carry the track"),
            Self::Map(run) => write!(f, "run {run:?}: a clock map has no form in a feed"),
            Self::Record(_) => f.write_str("a definition does not encode"),
            Self::Definition(_) => f.write_str("the definitions do not go together"),
            Self::Cut(_) => f.write_str("items do not go into blocks"),
        }
    }
}

impl Error for SourceError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Form(e) => Some(e),
            Self::Record(e) => Some(e),
            Self::Definition(e) => Some(e),
            Self::Cut(e) => Some(e),
            Self::NoTrack(_) | Self::StateTrack(_) | Self::Backfill(_) | Self::Position { .. } | Self::Map(_) => None,
        }
    }
}

impl StoreSource {
    /// A source of `tracks` of `store`, each number once, that goes on under `pressure` when the other side is slow.
    pub fn new(store: Arc<Store>, tracks: Vec<StoreTrack>, pressure: Pressure) -> Self {
        Self {
            store,
            tracks,
            pressure,
            definer: Definer::default(),
            steps: None,
            cutter: Cutter::new(CutLimits::of(&eventfull_feed_api::Limits::DEFAULT)),
            ready: VecDeque::new(),
        }
    }

    /// Makes `step` ready to send.
    fn supply(&mut self, step: Step) -> Result<(), SourceError> {
        let blocks = match step {
            Step::Chunk { form, from, next_item, bytes } => match self.cutter.chunk(&form, from, &bytes) {
                Err(CutError::Chunk(_)) => {
                    let items = next_item.get().saturating_sub(from.get());
                    let gap = Gap {
                        track: form.number,
                        first_item: from,
                        items,
                        cause: GapCause::Damaged,
                    };
                    self.ready.push_back(Supply::Gap(gap));
                    return Ok(());
                }
                cut => cut,
            },
            Step::Events { form, first_item, items } => self.cutter.events(&form, first_item, &items),
            Step::Samples { form, first_item, grid, values } => self.cutter.values(&form, (first_item, grid), &values, 0),
            Step::Define(record) => {
                self.ready.push_back(Supply::Define(record));
                return Ok(());
            }
            Step::Gap(gap) => {
                self.ready.push_back(Supply::Gap(gap));
                return Ok(());
            }
            Step::Mark(mark) => {
                self.ready.push_back(Supply::Mark(mark));
                return Ok(());
            }
            Step::Late(late) => {
                self.ready.push_back(Supply::Late(late));
                return Ok(());
            }
            Step::End(end) => {
                self.ready.push_back(Supply::End(end));
                return Ok(());
            }
        };
        self.ready.extend(blocks.map_err(SourceError::Cut)?.into_iter().map(Supply::Block));
        Ok(())
    }
}

impl Source for StoreSource {
    type Error = SourceError;

    fn begin(&mut self, begin: &Begin) -> Result<(), SourceError> {
        self.ready.clear();
        // the cursors before go first, so the store lists each reader once
        self.steps = None;
        self.cutter = Cutter::new(CutLimits::of(&begin.limits));
        self.steps = Some(Steps::begin(
            &mut self.definer,
            &self.store,
            &self.tracks,
            self.pressure,
            &begin.go_on,
            begin.delay_max,
        )?);
        Ok(())
    }

    /// Nothing before it begins: pending, and no task is woken.
    fn poll_next(&mut self, cx: &mut Context<'_>, now: Duration) -> Poll<Result<Option<Supply>, SourceError>> {
        loop {
            if let Some(supply) = self.ready.pop_front() {
                return Poll::Ready(Ok(Some(supply)));
            }
            let Some(steps) = &mut self.steps else {
                return Poll::Pending;
            };
            match ready!(steps.poll_next(cx, now))? {
                Some(step) => self.supply(step)?,
                None => return Poll::Ready(Ok(None)),
            }
        }
    }

    fn wake_at(&self) -> Option<Duration> {
        self.steps.as_ref().and_then(Steps::wake_at)
    }

    /// Nothing: the store keeps no item for a feed.
    fn taken(&mut self, _: TrackNum, _: ItemNum) {}
}

#[cfg(test)]
mod tests {
    use eventfull_feed::TrackForm;
    use eventfull_feed_api::Limits;
    use eventfull_store::{MemoryBound, StoreOptions};
    use shrink_wrap::prelude::*;
    use ww_tape::samples::Scalar;
    use ww_tape::{ClockNum, DescribeOwned, ElementDesc, EventsDef, ItemsOwned, Segment, TrackDefOwned, TrackKindOwned, TrackRepeat};

    use super::*;

    #[test]
    fn a_chunk_that_does_not_read_is_a_gap_of_its_items() {
        let def = TrackDefOwned {
            number: TrackNum::new(4),
            key: ww_tape::track_key(0xfeed, &[Segment::Name("events")]),
            clock: ClockNum::new(1),
            dimensions: vec![],
            items: ItemsOwned::Numbers { element: ElementDesc::of_scalar(Scalar::U8, 1), unit: None },
            label: "events".into(),
            repeat: TrackRepeat::Stream,
            kind: TrackKindOwned::Events(EventsDef::INSTANTS),
            owner: [0; 32],
            relations: vec![],
            defined_twice: false,
        };
        let record = DescribeOwned::Track(def).to_ww_bytes_owned().expect("a record");
        let form = Arc::new(TrackForm::read(&record).expect("a track of events"));
        let store = Store::memory(StoreOptions::deterministic(), MemoryBound::default()).expect("a store");
        let mut source = StoreSource::new(Arc::new(store), vec![], Pressure::Everything);
        source.cutter = Cutter::new(CutLimits::of(&Limits::DEFAULT));
        let chunk = Step::Chunk {
            form,
            from: ItemNum::new(30),
            next_item: ItemNum::new(50),
            bytes: Arc::from([0xff; 40]),
        };
        source.supply(chunk).expect("the feed goes on");
        let want = Gap {
            track: TrackNum::new(4),
            first_item: ItemNum::new(30),
            items: 20,
            cause: GapCause::Damaged,
        };
        let given: Vec<Supply> = source.ready.into();
        assert!(matches!(given.as_slice(), [Supply::Gap(gap)] if *gap == want), "one gap: {given:?}");
    }
}
