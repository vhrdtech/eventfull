//! What an author wrote and the other side did not take yet, as a source.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_feed_api::{FrameOwned, Gap, HowOwned, Limits};
use eventfull_time::Tick;
use exact_units::Bytes;
use shrink_wrap::prelude::*;
use ww_tape::{Definitions, DescribeOwned, ItemNum, Magnitude, Slot, TrackNum};

use super::error::{Misuse, WriteError};
use super::lane::Lane;
use crate::cut::{CutLimits, Cutter};
use crate::form::TrackForm;
use crate::source::{Begin, Source, Supply};

/// The definitions and tracks of an author.
///
/// It never wakes a task: it gets more only from the one who polls it, between two polls.
#[derive(Debug)]
pub(super) struct Written {
    /// It has no room from here on
    pub waiting_max: Bytes<u64>,
    /// Every record defined, in order: they go over each link first
    records: Vec<Arc<[u8]>>,
    known: BTreeSet<Arc<[u8]>>,
    /// The same ones as the other side checks them
    definitions: Definitions,
    /// How many were supplied over this link
    defined: usize,
    lanes: BTreeMap<TrackNum, Lane>,
    /// The lanes with something to supply, in turn
    row: VecDeque<TrackNum>,
    /// The bytes that the lanes keep
    held: u64,
    limits: CutLimits,
    cutter: Cutter,
    finishing: bool,
}

impl Written {
    pub fn new(waiting_max: Bytes<u64>) -> Self {
        let limits = cut_limits(&Limits::DEFAULT);
        Self {
            waiting_max,
            records: Vec::new(),
            known: BTreeSet::new(),
            definitions: Definitions::new(),
            defined: 0,
            lanes: BTreeMap::new(),
            row: VecDeque::new(),
            held: 0,
            limits,
            cutter: Cutter::new(limits),
            finishing: false,
        }
    }

    /// Whether more may be written. One who keeps nothing always has room, so a limit of 0 stops nobody for ever.
    pub fn has_room(&self) -> bool {
        self.held == 0 || self.held < self.waiting_max.get()
    }

    pub fn define(&mut self, definition: &DescribeOwned) -> Result<(), WriteError> {
        let record: Arc<[u8]> = Arc::from(definition.to_ww_bytes_owned().map_err(WriteError::Encode)?);
        if self.known.contains(&record) {
            return Ok(());
        }
        if self.finishing {
            return Err(WriteError::Stopped);
        }
        let slot = match definition {
            DescribeOwned::Track(t) => Some(Slot::Track { number: t.number }),
            DescribeOwned::Clock(c) => Some(Slot::Clock { number: c.number }),
            DescribeOwned::Map(m) => Some(Slot::Map { from: m.from, to: m.to }),
            _ => None,
        };
        if slot.is_some_and(|s| self.definitions.get(&s).is_some()) {
            return Err(WriteError::Redefined);
        }
        let form = match definition {
            DescribeOwned::Track(_) => Some(TrackForm::read(&record).map_err(WriteError::Form)?),
            _ => None,
        };
        self.definitions.take_items([&*record]).map_err(|e| WriteError::Definition(Box::new(e)))?;
        if let Some(form) = form {
            self.lanes.insert(form.number, Lane::new(form));
        }
        self.known.insert(Arc::clone(&record));
        self.records.push(record);
        Ok(())
    }

    /// Lets `write` change `track`, defined and not ended.
    pub fn write(&mut self, track: TrackNum, write: impl FnOnce(&mut Lane) -> Result<(), WriteError>) -> Result<(), WriteError> {
        self.change(track, |lane, _| {
            if lane.has_ended() {
                return Err(lane.misuse(Misuse::Ended));
            }
            write(lane)
        })
    }

    pub fn start_samples(&mut self, track: TrackNum, tick: Tick, scale: Magnitude) -> Result<(), WriteError> {
        self.change(track, |lane, cutter| {
            if lane.has_ended() {
                return Err(lane.misuse(Misuse::Ended));
            }
            lane.start_samples(tick, scale, cutter)
        })
    }

    pub fn gap(&mut self, gap: Gap) -> Result<(), WriteError> {
        // whatever the other side takes, a gap has items
        FrameOwned::Gap(gap).check(&Limits::DEFAULT).map_err(WriteError::Refused)?;
        self.change(gap.track, |lane, cutter| {
            if lane.has_ended() {
                return Err(lane.misuse(Misuse::Ended));
            }
            lane.gap(gap, cutter)
        })
    }

    /// Ends `track`. A reason longer than the contract allows is refused.
    pub fn end(&mut self, track: TrackNum, how: &HowOwned) -> Result<(), WriteError> {
        self.change(track, |lane, _| {
            let end = FrameOwned::End(lane.ending(how.clone()));
            end.check(&Limits::DEFAULT).map_err(WriteError::Refused)?;
            match end {
                FrameOwned::End(end) => lane.end(end),
                _ => Ok(()),
            }
        })
    }

    /// Nothing follows. Every track has to have ended.
    pub fn finish(&mut self) -> Result<(), WriteError> {
        if let Some(lane) = self.lanes.values().find(|lane| !lane.has_ended()) {
            return Err(lane.misuse(Misuse::NotEnded));
        }
        self.finishing = true;
        Ok(())
    }

    /// Runs `change` on `track`, counts what it keeps after it, and puts it in the row while it waits.
    fn change<T>(
        &mut self,
        track: TrackNum,
        change: impl FnOnce(&mut Lane, &mut Cutter) -> Result<T, WriteError>,
    ) -> Result<T, WriteError> {
        let undefined = WriteError::Track { track, item: ItemNum::ZERO, why: Misuse::NotDefined };
        self.counted(track, change).ok_or(undefined)?
    }

    /// [change](Self::change), None for a track not defined.
    fn counted<T>(&mut self, track: TrackNum, change: impl FnOnce(&mut Lane, &mut Cutter) -> T) -> Option<T> {
        let lane = self.lanes.get_mut(&track)?;
        let before = lane.held;
        let done = change(lane, &mut self.cutter);
        self.held = self.held.saturating_sub(before).saturating_add(lane.held);
        if lane.waits() && !lane.queued {
            lane.queued = true;
            self.row.push_back(track);
        }
        Some(done)
    }
}

impl Source for Written {
    type Error = WriteError;

    fn begin(&mut self, begin: &Begin) -> Result<(), WriteError> {
        let go_on: BTreeMap<TrackNum, ItemNum> = begin.go_on.iter().map(|n| (n.track, n.item)).collect();
        let from = |track: TrackNum| go_on.get(&track).copied().unwrap_or(ItemNum::ZERO);
        if let Some((track, asked)) = go_on.iter().find(|(t, item)| **item > ItemNum::ZERO && !self.lanes.contains_key(t)) {
            return Err(WriteError::Ahead { track: *track, asked: *asked });
        }
        // all of them before any changes
        self.lanes.iter().try_for_each(|(track, lane)| lane.can_go_on(from(*track)))?;
        let limits = cut_limits(&begin.limits);
        let smaller = limits.block_max < self.limits.block_max || limits.unpacked_max < self.limits.unpacked_max;
        self.cutter = Cutter::new(limits);
        self.defined = 0;
        self.row.clear();
        let tracks: Vec<TrackNum> = self.lanes.keys().copied().collect();
        for track in tracks {
            self.change(track, |lane, cutter| {
                lane.queued = false;
                lane.go_on(from(track), cutter, smaller)
            })?;
        }
        // last: after an error the next link has all of them cut anew
        self.limits = limits;
        Ok(())
    }

    fn poll_next(&mut self, _: &mut Context<'_>, _: Duration) -> Poll<Result<Option<Supply>, WriteError>> {
        if let Some(record) = self.records.get(self.defined) {
            self.defined += 1;
            return Poll::Ready(Ok(Some(Supply::Define(Arc::clone(record)))));
        }
        while let Some(track) = self.row.pop_front() {
            let supply = self.change(track, |lane, cutter| {
                // it goes to the end of the row while it has more
                lane.queued = false;
                lane.supply(cutter)
            })?;
            if supply.is_some() {
                return Poll::Ready(Ok(supply));
            }
        }
        if self.finishing { Poll::Ready(Ok(None)) } else { Poll::Pending }
    }

    fn wake_at(&self) -> Option<Duration> {
        None
    }

    fn taken(&mut self, track: TrackNum, next_item: ItemNum) {
        self.counted(track, |lane, _| lane.taken(next_item));
    }
}

/// The most a block may be for a side with `limits`: it also has to hold the block unfinished, and this side to take it
/// apart again where a feed goes on within it.
fn cut_limits(limits: &Limits) -> CutLimits {
    let CutLimits { block_max, unpacked_max } = CutLimits::of(limits);
    let unfinished = usize::try_from(limits.unfinished.get()).unwrap_or(usize::MAX);
    CutLimits {
        block_max: block_max.min(unfinished),
        unpacked_max: unpacked_max.min(CutLimits::of(&Limits::DEFAULT).unpacked_max),
    }
}
