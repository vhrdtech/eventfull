//! A packet track and its keys track made to agree after a stop: they are two files, and each keeps what it had
//! sealed.
//!
//! The keys of packets the stream file lost are cut ([Recovered::repair]); the keys of sealed keyframes the keys
//! track lost are pushed again when the writer resumes ([PacketWriter::resume](crate::PacketWriter::resume)). The
//! frame index's placement is replayed from the last key a read may start at, which gives the lost keys their
//! ordinals and the resumed writer the placement the stopped one had.

use eventfull_core::{CallOwned, CutOwned, EntryRef, FrameType, Frontier, PacketOwned, Reach, RunId, StreamSetupOwned, Stretch};
use eventfull_store::Store;
use eventfull_time::Tick;
use shrink_wrap::prelude::*;

use crate::defs::PacketTrackDefs;
use crate::error::PacketTrackError;
use crate::keys::{KeyAt, Keys};
use crate::read::TrackFile;
use crate::replay::Replay;
use crate::write::Placing;

/// A keyframe sealed in the packet track whose key the keys track lacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingKey {
    pub item: u64,
    /// Where it shows: its key's start.
    pub at: Tick,
    pub frame_type: FrameType,
}

/// What a stopped run's packet track holds, and what its keys track holds that does not agree with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovered {
    /// The run.
    pub run: RunId,
    /// Packets sealed: the next item's number.
    pub items: u64,
    /// The decode tick of the last packet sealed.
    pub last_tick: Option<Tick>,
    /// The item number of the IDR picture the last packet's group starts at.
    pub group: Option<u64>,
    /// The stream's setup in force at the last packet sealed, and the item that carries it: a resumed writer carries
    /// it again only where it changes.
    pub setup: Option<(u64, StreamSetupOwned)>,
    /// Keys of packets the stream file does not hold, which [Self::repair] cuts.
    pub stale_keys: Vec<KeyAt>,
    /// Keys of sealed keyframes the keys track lacks, which a resumed writer pushes.
    pub missing_keys: Vec<MissingKey>,
    /// The keys track, and the items it and its backfill run's hold
    keys: Option<(eventfull_core::TrackId, u64, Option<u64>)>,
    /// The frame index's placement after the sealed packets, and the missing keys with their probes
    pub(crate) placing: Placing,
}

impl Recovered {
    /// Read run `run`'s tracks `defs` in `store`: a run with no writer, as a recovery or a close left it.
    pub fn read(store: &Store, run: RunId, defs: &PacketTrackDefs) -> Result<Self, PacketTrackError> {
        let mut file = TrackFile::open(store, run, defs.packets_id())?;
        if file.is_written() {
            return Err(PacketTrackError::Track { run, track: defs.packets_id(), not: "of a run without a writer" });
        }
        let items = file.items();
        let (last_tick, group, setup_item) = match items.checked_sub(1).map(|n| file.item(n)).transpose()?.flatten() {
            Some(last) => {
                let packet = last.packet()?;
                (Some(Tick(last.start)), packet.group, Some(packet.setup_item))
            }
            None => (None, None, None),
        };
        let setup = match setup_item.map(|n| file.item(n).map(|i| (n, i))).transpose()? {
            Some((n, Some(carrier))) => {
                let packet = PacketOwned::from_ww_bytes_owned(&carrier.bytes).map_err(PacketTrackError::Decode)?;
                packet.setup.map(|s| (n, s))
            }
            _ => None,
        };
        let mut r = Self {
            run,
            items,
            last_tick,
            group,
            setup,
            stale_keys: Vec::new(),
            missing_keys: Vec::new(),
            keys: None,
            placing: Placing::default(),
        };
        let Some(keys_id) = defs.keys_id() else { return Ok(r) };
        let keys = Keys::read(store, run, keys_id)?;
        r.keys = Some((keys_id, keys.recorded, keys.recorded_late));
        let (stale, kept): (Vec<KeyAt>, Vec<KeyAt>) = keys.all().iter().partition(|k| k.key.item >= items);
        r.stale_keys = stale;
        let from = kept.iter().map(|k| k.key.item + 1).max().unwrap_or_else(|| file.first_item());
        // the last key a read may start at: from it, a replay places what the stopped writer's placement did
        let anchor = kept
            .iter()
            .filter(|k| k.key.run == run && k.key.item >= file.first_item())
            .filter_map(|k| Some((k.key.item, k.at, k.key.ordinal?)))
            .max_by_key(|(item, ..)| *item);
        let mut replay = Replay::from(anchor.map_or_else(|| file.first_item(), |(item, ..)| item));
        if let Some((_, at, ordinal)) = anchor {
            r.placing.placement.anchor(at.0, ordinal);
        }
        let mut placed = Vec::new();
        while replay.next < items {
            let Some(p) = replay.step(&mut file)? else { break };
            let missing = p.item >= from && p.keyframe;
            let at = p.frame.map_or(Tick(p.decode), |f| Tick(f.start));
            if missing {
                r.missing_keys.push(MissingKey { item: p.item, at, frame_type: p.frame_type });
            }
            r.placing.packet(p.item, p.decode, p.frame, missing.then_some((at, p.frame_type)), &mut placed);
            // the replay places as the stopped writer did only from the anchor's frame on
            if let Some(k) = r.placing.pending.back_mut().filter(|k| k.item == p.item)
                && anchor.is_some_and(|(_, a, _)| at <= a)
            {
                k.refuse();
            }
        }
        Ok(r)
    }

    /// Cut the stale keys from the keys track: one cut per stretch of them in order of their starts that no kept
    /// key lies in, its frontier the items recorded now, so keys pushed later stay. None when there was none.
    pub fn repair(&self, store: &Store) -> Result<Option<EntryRef>, PacketTrackError> {
        let Some((track, recorded, recorded_late)) = self.keys else {
            return Ok(None);
        };
        if self.stale_keys.is_empty() {
            return Ok(None);
        }
        let keys = Keys::read(store, self.run, track)?;
        let mut last = None;
        let mut stretch: Option<(Tick, Tick)> = None;
        let frontier = Some(Frontier { next: recorded, backfill: recorded_late });
        let mut cut = |(start, end): (Tick, Tick)| -> Result<(), PacketTrackError> {
            let reach = Reach { start, end: Some(end) };
            let call = CutOwned {
                run: self.run,
                stretches: vec![Stretch { track, reach, frontier }],
                why: Some("keys of packets a stop lost".to_owned()),
            };
            last = Some(store.call(CallOwned::Cut(call))?);
            Ok(())
        };
        for k in keys.all() {
            let stale = k.key.item >= self.items;
            match (stretch, stale) {
                (Some((start, _)), true) => stretch = Some((start, k.at)),
                (None, true) => stretch = Some((k.at, k.at)),
                (Some(s), false) => {
                    cut(s)?;
                    stretch = None;
                }
                (None, false) => {}
            }
        }
        if let Some(s) = stretch {
            cut(s)?;
        }
        Ok(last)
    }
}
