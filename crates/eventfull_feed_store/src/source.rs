//! Tracks of a store's runs as the source of a feed.

use std::collections::VecDeque;
use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use eventfull_core::{RunId, TrackId};
use eventfull_feed::{Begin, CutError, CutLimits, Cutter, FormError, Source, Supply};
use eventfull_feed_api::{Gap, GapCause};
use eventfull_store::{Pressure, Store, StoreError};
use ww_tape::{DescribeError, ItemNum, TrackNum};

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
    /// The run does not define the track.
    NoTrack(StoreTrack),
    /// The other side asks for an item past those there are.
    Ahead {
        /// The track.
        track: StoreTrack,
        /// The item it asked for.
        asked: ItemNum,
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
            Self::NoTrack(t) => write!(f, "track {}: its run does not define it", t.number.get()),
            Self::Ahead { track, asked } => write!(f, "track {}: item {} is not there yet", track.number.get(), asked.get()),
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
            Self::NoTrack(_) | Self::Ahead { .. } | Self::Map(_) => None,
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
                    let gap = Gap { track: form.number, first_item: from, items, cause: GapCause::Damaged };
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
        self.steps = Some(Steps::begin(&self.store, &self.tracks, self.pressure, &begin.go_on, begin.delay_max)?);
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
