//! A packet track's keyframe index: its keys track read, and a frame id resolved to its item through it.

use eventfull_core::{FrameType, Key, RunId, TrackId};
use eventfull_ffmpeg::REORDER_FRAMES_MAX;
use eventfull_store::{EventItem, Store};
use eventfull_time::Tick;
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
}

impl Keys {
    /// The keys of run `run` in its keys track `keys`, read from `store`.
    pub fn read(store: &Store, run: RunId, keys: TrackId) -> Result<Self, PacketTrackError> {
        let (items, late) = Self::items(store, run, keys)?;
        let state = store.project().state();
        let mut list = Vec::with_capacity(items.len() + late.as_ref().map_or(0, Vec::len));
        let mut take = |items: &[EventItem], in_backfill: bool| -> Result<(), PacketTrackError> {
            for i in items {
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
                list.push(KeyAt { at, key });
            }
            Ok(())
        };
        take(&items, false)?;
        if let Some(late) = &late {
            take(late, true)?;
        }
        list.sort_by_key(|k| (k.at, k.key.item));
        Ok(Self {
            list,
            recorded: items.len() as u64,
            recorded_late: late.map(|l| l.len() as u64),
        })
    }

    /// The items of the run's keys track and of its backfill run's, where it has one.
    fn items(store: &Store, run: RunId, keys: TrackId) -> Result<(Vec<EventItem>, Option<Vec<EventItem>>), PacketTrackError> {
        let snap = store.snapshot()?;
        if let Some(r) = snap.runs.get(&run) {
            let read = |r: &eventfull_store::RunSnapshot| -> Result<Vec<EventItem>, PacketTrackError> {
                match r.tracks.get(&keys) {
                    Some(t) => Ok(t.items(None, store.cache())?.items),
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
            Ok(r.chain_of(keys).items(keys, None)?.items)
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
