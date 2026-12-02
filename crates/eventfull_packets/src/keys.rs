//! A packet track's keyframe index: its keys track read, and a frame id resolved to its item through it.

use eventfull_core::{FrameType, Key, RunId, TrackId};
use eventfull_ffmpeg::REORDER_FRAMES_MAX;
use eventfull_store::{EventItem, Store};
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::*;

use crate::error::PacketTrackError;
use crate::read::TrackFile;

/// A key of the index: where its keyframe shows, and which packet it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyAt {
    /// The keyframe's presentation tick, its decode tick where it has none.
    pub at: Tick,
    pub key: Key,
}

/// A run's keys: the items of its keys track, of the run and of its backfill run, less those a cut removed, in order
/// of their keyframes' presentation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Keys {
    list: Vec<KeyAt>,
    /// Items the run's keys track holds, cut or not
    pub(crate) recorded: u64,
    /// Items its backfill run's keys track holds; None without one
    pub(crate) recorded_late: Option<u64>,
    /// The start and the ordinal of the run's last item read, cut or not: a read on takes the items after it
    last: Option<(i64, u64)>,
}

impl Keys {
    /// The keys of run `run` in its keys track `keys`, read from `store`.
    pub fn read(store: &Store, run: RunId, keys: TrackId) -> Result<Self, PacketTrackError> {
        let (items, late) = Self::items(store, run, keys, None)?;
        let mut read = Self {
            list: Vec::with_capacity(items.len() + late.as_ref().map_or(0, Vec::len)),
            recorded: items.len() as u64,
            recorded_late: late.as_ref().map(|l| l.len() as u64),
            last: None,
        };
        read.take(store, (run, keys), &items, false)?;
        if let Some(late) = &late {
            read.take(store, (run, keys), late, true)?;
        }
        read.list.sort_by_key(|k| (k.at, k.key.item));
        Ok(read)
    }

    /// Read the keys the run's keys track `keys` holds past those read: the items added since alone, so a reader that
    /// follows a written run reads each key once; whether any came. A run with a backfill run is read again whole. A
    /// cut made since the last read is seen by [Self::read] only.
    pub fn read_on(&mut self, store: &Store, run: RunId, keys: TrackId) -> Result<bool, PacketTrackError> {
        if self.recorded_late.is_some() {
            let before = (self.recorded, self.recorded_late);
            *self = Self::read(store, run, keys)?;
            return Ok((self.recorded, self.recorded_late) != before);
        }
        let from = self.last.and_then(|(start, _)| TickSpan::new(Tick(start), Tick(i64::MAX)));
        let (items, late) = Self::items(store, run, keys, from)?;
        if late.is_some() {
            *self = Self::read(store, run, keys)?;
            return Ok(true);
        }
        let after = self.last.map(|(_, ordinal)| ordinal);
        let new: Vec<EventItem> = items.into_iter().filter(|i| after.is_none_or(|a| i.ordinal > a)).collect();
        if new.is_empty() {
            return Ok(false);
        }
        self.recorded += new.len() as u64;
        let sorted_to = self.list.len();
        self.take(store, (run, keys), &new, false)?;
        let tail_sorted = self
            .list
            .get(sorted_to.saturating_sub(1)..)
            .is_none_or(|t| t.is_sorted_by_key(|k| (k.at, k.key.item)));
        if !tail_sorted {
            self.list.sort_by_key(|k| (k.at, k.key.item));
        }
        Ok(true)
    }

    /// Add `items` of the run (of its backfill run where `in_backfill`) to the list, less those a cut removed, unsorted.
    fn take(
        &mut self,
        store: &Store,
        (run, keys): (RunId, TrackId),
        items: &[EventItem],
        in_backfill: bool,
    ) -> Result<(), PacketTrackError> {
        let state = store.project().state();
        for i in items {
            if !in_backfill && self.last.is_none_or(|(_, ordinal)| i.ordinal > ordinal) {
                self.last = Some((i.start, i.ordinal));
            }
            let at = Tick(i.start);
            let cut = if in_backfill {
                state.removed_late(run, keys, at, i.ordinal)
            } else {
                state.removed(run, keys, at, i.ordinal)
            };
            if cut.is_some() {
                continue;
            }
            let key = Key::from_ww_bytes(&i.payload).map_err(PacketTrackError::Decode)?;
            self.list.push(KeyAt { at, key });
        }
        Ok(())
    }

    /// The items over `range` (all of them for None) of the run's keys track and of its backfill run's, where it has
    /// one.
    fn items(
        store: &Store,
        run: RunId,
        keys: TrackId,
        range: Option<TickSpan>,
    ) -> Result<(Vec<EventItem>, Option<Vec<EventItem>>), PacketTrackError> {
        let snap = store.snapshot()?;
        if let Some(r) = snap.runs.get(&run) {
            let read = |r: &eventfull_store::RunSnapshot| -> Result<Vec<EventItem>, PacketTrackError> {
                match r.tracks.get(&keys) {
                    Some(t) => Ok(t.items(range, store.cache())?.items),
                    None => Ok(Vec::new()),
                }
            };
            let late = r.backfill.as_deref().map(read).transpose()?;
            return Ok((read(r)?, late));
        }
        let held = store.read_relations(run)?;
        let read = |r: &eventfull_store::RunReader| -> Result<Vec<EventItem>, PacketTrackError> {
            if !r.events.tracks().any(|(id, _)| id == keys) {
                return Ok(Vec::new());
            }
            Ok(r.chain_of(keys).items(keys, range)?.items)
        };
        let late = held.backfill().map(read).transpose()?;
        Ok((read(held.run())?, late))
    }

    /// Every key, in order.
    pub fn all(&self) -> &[KeyAt] {
        &self.list
    }

    /// The last IDR picture that shows at or before `at`.
    pub fn idr_at_or_before(&self, at: Tick) -> Option<&KeyAt> {
        let n = self.list.partition_point(|k| k.at <= at);
        self.list.get(..n)?.iter().rev().find(|k| k.key.frame_type == FrameType::Idr)
    }

    /// The first IDR picture that shows after `at`.
    pub fn idr_after(&self, at: Tick) -> Option<&KeyAt> {
        let n = self.list.partition_point(|k| k.at <= at);
        self.list.get(n..)?.iter().find(|k| k.key.frame_type == FrameType::Idr)
    }
}

/// The item of `file` that holds the frame shown at `frame` (the frame id with the track's stream); None where the
/// track holds no such frame among its sealed items.
///
/// The keys give the IDR picture at or before it; the frame is among the packets decoded from there to the next IDR
/// picture and the frames a decoder holds back past it.
pub fn find_frame(file: &mut TrackFile, keys: &Keys, frame: Tick) -> Result<Option<u64>, PacketTrackError> {
    let from = keys.idr_at_or_before(frame).map_or(file.first_item(), |k| k.key.item);
    let until = keys.idr_after(frame).map_or(u64::MAX, |k| k.key.item.saturating_add(REORDER_FRAMES_MAX as u64));
    let mut item = from;
    while item < until {
        let Some(p) = file.item(item)? else { break };
        if p.packet()?.frame == Some(frame) {
            return Ok(Some(item));
        }
        item += 1;
    }
    Ok(None)
}
