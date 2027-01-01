//! What an author wrote and the other side did not take yet, as a source.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use eventfull_feed_api::{Bad, DEFINITIONS_MAX, FrameOwned, Gap, HowOwned, Limits, Next, Part, REPLACED_MAPS_MAX, TRACKS_MAX};
use exact_units::Bytes;
use shrink_wrap::prelude::*;
use ww_tape::open::check_definition;
use ww_tape::{ClockOrigin, Definitions, Describe, DescribeError, DescribeOwned, ItemNum, SeriesGrid, Slot, TrackDefOwned, TrackNum};

use super::error::{Misuse, WriteError};
use super::lane::Lane;
use crate::cut::{CutLimits, Cutter};
use crate::form::{FormError, TrackForm};
use crate::levels::LevelsBatch;
use crate::receiver::texts;
use crate::source::{Begin, Source, Supply};
use crate::values::FeedSample;
use crate::write::EventRef;

/// Which way the items go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Direction {
    /// To a module, from any recording
    Inputs,
    /// Out of a module
    Output,
}

/// The definitions and tracks of an author.
///
/// It never wakes a task: it gets more only from the one who polls it, between two polls.
#[derive(Debug)]
pub(super) struct Written {
    /// It has no room from here on
    pub waiting_max: Bytes<u64>,
    direction: Direction,
    /// Every record defined, in order: they go over each link first
    records: Vec<Arc<[u8]>>,
    /// The bytes of all of them
    records_len: usize,
    /// The bytes of the maps that took the place of another
    replaced_len: usize,
    known: BTreeSet<Arc<[u8]>>,
    /// The same ones as the other side checks them
    definitions: Definitions,
    /// An epoch clock whose link did not come yet
    unlinked: Option<Arc<[u8]>>,
    /// How many were supplied over this link
    defined: usize,
    /// Maps that took the place of one supplied over this link before
    replaced: VecDeque<Arc<[u8]>>,
    lanes: BTreeMap<TrackNum, Lane>,
    /// Where the other side waits for the first item of inputs not defined yet
    asked: BTreeMap<TrackNum, Next>,
    /// The signals that the other side takes of some banks
    wanted: BTreeMap<TrackNum, Vec<u32>>,
    /// The lanes with something to supply, in turn
    row: VecDeque<TrackNum>,
    /// The bytes that the lanes keep
    held: u64,
    limits: CutLimits,
    /// What the other side takes
    takes: Limits,
    cutter: Cutter,
    finishing: bool,
}

impl Written {
    pub fn new(waiting_max: Bytes<u64>, direction: Direction) -> Self {
        let limits = CutLimits::of(&Limits::DEFAULT);
        Self {
            waiting_max,
            direction,
            records: Vec::new(),
            records_len: 0,
            replaced_len: 0,
            known: BTreeSet::new(),
            definitions: Definitions::new(),
            unlinked: None,
            defined: 0,
            replaced: VecDeque::new(),
            lanes: BTreeMap::new(),
            asked: BTreeMap::new(),
            wanted: BTreeMap::new(),
            row: VecDeque::new(),
            held: 0,
            limits,
            takes: Limits::DEFAULT,
            cutter: Cutter::new(limits),
            finishing: false,
        }
    }

    /// Whether more may be written. One who keeps nothing always has room, so a limit of 0 stops nobody for ever.
    pub fn has_room(&self) -> bool {
        self.held == 0 || self.held < self.waiting_max.get()
    }

    /// Takes a definition as the other side will: what that refuses is refused here, before it is sent.
    pub fn define(&mut self, definition: &DescribeOwned) -> Result<(), WriteError> {
        let encoded = |d: &DescribeOwned| d.to_ww_bytes_owned().map_err(WriteError::Encode);
        let record: Arc<[u8]> = Arc::from(encoded(definition)?);
        if self.known.contains(&record) {
            return Ok(());
        }
        if self.finishing {
            return Err(WriteError::Stopped);
        }
        let taken = match definition {
            DescribeOwned::Bundle { hash, .. } => self.definitions.bundle(hash).is_some(),
            DescribeOwned::Schema(schema) => self.definitions.schema(&schema.hash).is_some(),
            other => slot(other)?.is_some_and(|s| self.definitions.get(&s).is_some()),
        };
        if taken && !matches!(definition, DescribeOwned::Map(_)) {
            return Err(WriteError::Redefined);
        }
        // the texts of an input are shown as those of the recording they come from
        if self.direction == Direction::Output {
            texts::check(definition).map_err(|e| WriteError::Text(Box::new(e)))?;
        }
        let before = if taken { self.record_of(definition)? } else { None };
        self.fits(definition, record.len(), before.as_deref()).map_err(WriteError::Refused)?;
        if taken {
            return self.replace(before, record);
        }
        match definition {
            // no epoch clock stands without the map to the clock before it, which comes next
            DescribeOwned::Clock(c) if c.origin == ClockOrigin::Epoch && self.unlinked.is_none() => {
                let clock = Describe::from_ww_bytes(&record).map_err(WriteError::Encode)?;
                check_definition(&clock).map_err(refused)?;
                self.unlinked = Some(Arc::clone(&record));
            }
            DescribeOwned::Track(def) => {
                // the wish to be written twice is the reader's to follow, and costs time here at each definition
                let once = encoded(&DescribeOwned::Track(TrackDefOwned { defined_twice: false, ..def.clone() }))?;
                let form = TrackForm::read(&once).map_err(WriteError::Form)?;
                let wanted = self.wanted.get(&form.number).cloned();
                let asked = self.asked.get(&form.number).copied();
                let mut lane = Lane::new(form, self.direction, asked.map(|next| next.item));
                if lane.is_bank() || wanted.is_some() {
                    lane.can_go_on(asked)?;
                    lane.go_on(asked, wanted, &mut self.cutter, false)?;
                }
                self.hold(&once)?;
                self.asked.remove(&def.number);
                self.lanes.insert(def.number, lane);
            }
            _ => self.hold(&record)?,
        }
        self.known.insert(Arc::clone(&record));
        self.records_len = self.records_len.saturating_add(record.len());
        self.records.push(record);
        Ok(())
    }

    /// The record held for what `definition`, one held by its number, defines.
    fn record_of(&self, definition: &DescribeOwned) -> Result<Option<Arc<[u8]>>, WriteError> {
        let held = slot(definition)?.and_then(|s| self.definitions.get(&s));
        Ok(held.and_then(|held| self.known.get(held)).cloned())
    }

    /// Holds `record`, a map, in the place of `before`: another one between the same clocks.
    fn replace(&mut self, before: Option<Arc<[u8]>>, record: Arc<[u8]>) -> Result<(), WriteError> {
        self.hold(&record)?;
        let place = before.as_ref().and_then(|before| self.records.iter().position(|r| r == before));
        let held = place.and_then(|place| Some((place, self.records.get_mut(place)?)));
        let (Some(before), Some((place, held))) = (before, held) else {
            // each record held is kept
            return Err(WriteError::Redefined);
        };
        self.known.remove(&before);
        self.known.insert(Arc::clone(&record));
        self.records_len = self.records_len.saturating_sub(before.len()).saturating_add(record.len());
        self.replaced_len = self.replaced_len.saturating_add(record.len());
        // over the next link it goes where the one before went: an epoch clock may stand by it
        *held = Arc::clone(&record);
        if place < self.defined {
            self.replaced.retain(|r| *r != before);
            self.replaced.push_back(record);
        }
        Ok(())
    }

    /// Whether the other side takes `definition`, of `len` bytes, beside those before it and in the place of `before`.
    ///
    /// One sent past its limits would end the feed over this link and each after it.
    fn fits(&self, definition: &DescribeOwned, len: usize, before: Option<&[u8]>) -> Result<(), Bad> {
        let within = |part, len, at_most: u32| {
            let (len, at_most) = (u64::try_from(len).unwrap_or(u64::MAX), u64::from(at_most));
            if len > at_most {
                Err(Bad::TooLarge { part, len, at_most })
            } else {
                Ok(())
            }
        };
        within(Part::Definition, len, self.takes.definition.get().min(self.takes.unfinished.get()))?;
        let held = self.records_len.saturating_sub(before.map_or(0, <[u8]>::len));
        within(Part::Definition, held.saturating_add(len), self.takes.definitions.get())?;
        if before.is_some() {
            within(Part::Definition, self.replaced_len.saturating_add(len), REPLACED_MAPS_MAX.get())?;
        }
        let (count, count_max) = (
            self.records.len().saturating_add(usize::from(before.is_none())),
            u32::try_from(DEFINITIONS_MAX).unwrap_or(u32::MAX),
        );
        within(Part::Definition, count, count_max)?;
        if matches!(definition, DescribeOwned::Track(_)) {
            let tracks_max = match self.direction {
                Direction::Output => self.takes.tracks.get(),
                // the attach named them all, and takes no more than this
                Direction::Inputs => u32::try_from(TRACKS_MAX).unwrap_or(u32::MAX),
            };
            within(Part::Tracks, self.lanes.len().saturating_add(1), tracks_max)?;
        }
        Ok(())
    }

    /// Holds `record`, after the epoch clock that waits for it.
    fn hold(&mut self, record: &[u8]) -> Result<(), WriteError> {
        self.definitions.take_items(self.unlinked.as_deref().into_iter().chain([record])).map_err(refused)?;
        self.unlinked = None;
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

    /// The number that the item `first_item` of the source gets here.
    pub fn begin_track(&mut self, track: TrackNum, first_item: ItemNum) -> Result<ItemNum, WriteError> {
        let direction = self.direction;
        self.change(track, |lane, _| match direction {
            _ if lane.has_ended() => Err(lane.misuse(Misuse::Ended)),
            Direction::Inputs => lane.begin(first_item),
            Direction::Output => Ok(lane.next_item()),
        })
    }

    pub fn push(&mut self, track: TrackNum, item: EventRef<'_>) -> Result<(), WriteError> {
        let limits = self.limits;
        self.write(track, |lane| lane.push(item, limits))
    }

    pub fn push_flagged<T: FeedSample>(&mut self, track: TrackNum, values: &[T], flags: u32) -> Result<(), WriteError> {
        let limits = self.limits;
        self.write(track, |lane| lane.push_flagged(values, flags, limits))
    }

    pub fn start_samples(&mut self, track: TrackNum, grid: SeriesGrid) -> Result<(), WriteError> {
        self.change(track, |lane, cutter| {
            if lane.has_ended() {
                return Err(lane.misuse(Misuse::Ended));
            }
            lane.start_samples(grid, cutter)
        })
    }

    pub fn push_levels(&mut self, batch: &LevelsBatch) -> Result<(), WriteError> {
        self.change(batch.track, |lane, cutter| {
            if lane.has_ended() {
                return Err(lane.misuse(Misuse::Ended));
            }
            lane.push_levels(batch, cutter)
        })
    }

    pub fn gap(&mut self, gap: Gap) -> Result<(), WriteError> {
        // whatever the other side takes, its numbers have to work out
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
        if let Some(clock) = &self.unlinked {
            // refused: it names no clock before it
            self.definitions.take_items([&**clock]).map_err(refused)?;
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
        let go_on: BTreeMap<TrackNum, Next> = begin.go_on.iter().map(|n| (n.track, *n)).collect();
        let wanted: BTreeMap<TrackNum, Vec<u32>> = begin.wanted.iter().map(|w| (w.track, w.signals.clone())).collect();
        let undefined: BTreeMap<TrackNum, Next> =
            go_on.iter().filter(|(t, _)| !self.lanes.contains_key(t)).map(|(t, n)| (*t, *n)).collect();
        // an input may begin at any item, an output counts from 0
        if self.direction == Direction::Output
            && let Some((track, next)) = undefined.iter().find(|(_, next)| next.item > ItemNum::ZERO || next.known_to.is_some())
        {
            return Err(WriteError::Ahead { track: *track, asked: next.item });
        }
        // all of them before any changes
        self.lanes.iter().try_for_each(|(track, lane)| lane.can_go_on(go_on.get(track).copied()))?;
        for (track, signals) in &wanted {
            if let Some(lane) = self.lanes.get(track) {
                lane.form.check_wanted(signals).map_err(WriteError::Wanted)?;
            }
        }
        self.asked = undefined;
        let limits = CutLimits::of(&begin.limits);
        let smaller = limits.block_max < self.limits.block_max || limits.unpacked_max < self.limits.unpacked_max;
        self.cutter = Cutter::new(limits);
        self.defined = 0;
        self.replaced.clear();
        self.row.clear();
        let tracks: Vec<TrackNum> = self.lanes.keys().copied().collect();
        for track in tracks {
            self.change(track, |lane, cutter| {
                lane.queued = false;
                lane.go_on(go_on.get(&track).copied(), wanted.get(&track).cloned(), cutter, smaller)
            })?;
        }
        // last: after an error the next link has all of them cut anew
        self.limits = limits;
        self.wanted = wanted;
        self.takes = begin.limits;
        Ok(())
    }

    fn poll_next(&mut self, _: &mut Context<'_>, _: Duration) -> Poll<Result<Option<Supply>, WriteError>> {
        if let Some(record) = self.records.get(self.defined) {
            self.defined += 1;
            return Poll::Ready(Ok(Some(Supply::Define(Arc::clone(record)))));
        }
        if let Some(map) = self.replaced.pop_front() {
            return Poll::Ready(Ok(Some(Supply::Define(map))));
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

    fn taken(&mut self, next: Next) {
        self.counted(next.track, |lane, _| lane.taken(next));
    }
}

/// Where `definition` is held, for one held by its number. A definition that no feed carries is refused.
fn slot(definition: &DescribeOwned) -> Result<Option<Slot>, WriteError> {
    Ok(match definition {
        DescribeOwned::Track(t) => Some(Slot::Track { number: t.number }),
        DescribeOwned::Clock(c) => Some(Slot::Clock { number: c.number }),
        DescribeOwned::Map(m) => Some(Slot::Map { from: m.from, to: m.to }),
        DescribeOwned::Bundle { .. } | DescribeOwned::Schema(_) => None,
        DescribeOwned::Producer(_) | DescribeOwned::Layout(_) => return Err(refused(DescribeError::WriterOwned)),
        DescribeOwned::Item(_) => return Err(WriteError::Form(FormError::NotATrack)),
        DescribeOwned::Unknown(_) => return Err(refused(DescribeError::Unknown)),
    })
}

fn refused(e: DescribeError) -> WriteError {
    WriteError::Definition(Box::new(e))
}
