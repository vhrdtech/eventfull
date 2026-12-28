//! [TapePackets]: a run's packet tracks as FFmpeg's [`PacketSource`](ff::PacketSource), each packet a slice of
//! its mapped stream file.

use std::collections::VecDeque;
use std::ops::Range;
use std::sync::Arc;
use std::time::Duration;

use eventfull_core::{RunId, StreamKind, TrackId};
use eventfull_ffmpeg as ff;
use eventfull_store::{Change, Store, Subscription};
use eventfull_time::{Tick, TickSpan, Ticks};
use ww_tape_fs::mapped::MappedBytes;

use crate::error::PacketTrackError;
use crate::key_tape::SeekKeys;
use crate::keys::KeyAt;
use crate::params::{from_tape, side_data};
use crate::read::{PacketItem, TrackFile};

/// A packet track of a run to read, and its keys track where it has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrackIds {
    pub packets: TrackId,
    pub keys: Option<TrackId>,
}

/// One packet track as a [TapePackets] reads it.
struct Lane {
    file: TrackFile,
    keys: Option<TrackId>,
    /// Its keys, those read that a seek needed; None until one first does, or after a project call, which may have cut some
    index: Option<SeekKeys>,
    /// Its stream's index, as its packets name it
    stream: usize,
    kind: StreamKind,
    /// The next item to give
    next: u64,
    /// Its stream's parameters as last given
    given: ff::StreamParams,
    /// The stretches the track recorded nothing over, as the store last said: in order, apart
    gaps: Vec<TickSpan>,
}

impl Lane {
    /// Where a read from `at` may start: the end of the last gap starting at or before it; None before every gap.
    fn floor(&self, at: Tick) -> Option<Tick> {
        let n = self.gaps.partition_point(|g| g.start() <= at);
        n.checked_sub(1).and_then(|i| self.gaps.get(i)).map(|g| g.end())
    }
}

/// A packet's bytes: a slice of the mapped item that holds it, padding included.
struct Slice {
    bytes: MappedBytes,
    range: Range<usize>,
}

impl core::ops::Deref for Slice {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.bytes.get(self.range.clone()).expect("a range checked when the slice was made")
    }
}

/// A run's packet tracks in decode order across them: what a demuxer of the source would give, read from the tape
/// with no copy of a packet's bytes.
///
/// Each packet goes to the decoder as a [`PacketBytes`](ff::PacketBytes) over the slice of the mapping that holds
/// it, with the mapping's hold. A seek starts a video track at the IDR picture at or before the tick, through its
/// keys track, and every other track at its packet at or before it. A track's gap ([PacketWriter::gap](crate::PacketWriter::gap))
/// bounds it: a seek into a gap starts the track after it, and a seek after one never starts it before. While the run
/// is written, a track at its last sealed packet is [Pending](ff::Next::Pending), and the others wait for it so the
/// order holds.
pub struct TapePackets {
    store: Arc<Store>,
    run: RunId,
    lanes: Vec<Lane>,
    streams: Vec<ff::StreamParams>,
    // spirit-level: allow(C0033) exact_units stores no i128, and pts × time base in nanoseconds needs 128 bits
    origin_ns: i128,
    /// Parameters to give before the next packet
    queued: VecDeque<ff::StreamParams>,
    /// Changes were taken whose bytes were away: the next look reads every track
    unread: bool,
    subscription: Subscription,
}

impl core::fmt::Debug for TapePackets {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("TapePackets")
            .field("run", &self.run)
            .field("streams", &self.streams.len())
            .finish_non_exhaustive()
    }
}

impl TapePackets {
    /// The packet tracks `tracks` of run `run` of `store`, from their first packets. Each track must hold a sealed
    /// packet, the first of which carries its stream's setup.
    pub fn open(store: Arc<Store>, run: RunId, tracks: &[TrackIds]) -> Result<Self, PacketTrackError> {
        let subscription = store.subscribe();
        let mut lanes = Vec::with_capacity(tracks.len());
        let mut origin_ns = None;
        for ids in tracks {
            let mut file = TrackFile::open(&store, run, ids.packets)?;
            let first = file.first_item();
            let no_setup = || PacketTrackError::Track { run, track: ids.packets, not: "holding a packet with its setup" };
            let item = file.item(first)?.ok_or_else(no_setup)?;
            let setup = item.packet()?.setup.ok_or_else(no_setup)?;
            origin_ns.get_or_insert(i128::from(setup.origin_ns));
            let given = from_tape(&setup.params)?;
            lanes.push(Lane {
                file,
                keys: ids.keys,
                index: None,
                stream: given.index,
                kind: setup.params.kind,
                next: first,
                given,
                gaps: store.gaps(run, ids.packets),
            });
        }
        let streams = lanes.iter().map(|l| l.given.clone()).collect();
        Ok(Self {
            store,
            run,
            lanes,
            streams,
            origin_ns: origin_ns.unwrap_or(0),
            queued: VecDeque::new(),
            unread: false,
            subscription,
        })
    }

    /// The stretches each track recorded nothing over, by stream index, as the store said at the last refresh.
    pub fn gaps(&self) -> Vec<(usize, TickSpan)> {
        self.lanes.iter().flat_map(|l| l.gaps.iter().map(|g| (l.stream, *g))).collect()
    }

    /// Where lane `i` starts a read from `at`: as [Self::start_before_gaps] gives it, but not before the end of the
    /// lane's gap at or before `at`: from there, its first IDR picture (by its keys) for video, else its first packet.
    fn start_for(&mut self, i: usize, at: Tick) -> Result<u64, PacketTrackError> {
        let lane = self.lanes.get(i).expect("a lane of the source");
        let Some(floor) = lane.floor(at) else {
            return self.start_before_gaps(i, at);
        };
        let n = self.start_before_gaps(i, at.max(floor))?;
        let lane = self.lanes.get_mut(i).expect("a lane of the source");
        if lane.file.item(n)?.is_some_and(|p| p.start >= floor.0) {
            return Ok(n);
        }
        let after = lane.file.at_or_before(floor.0.saturating_sub(1))?.map_or_else(|| lane.file.first_item(), |n| n + 1);
        if lane.kind != StreamKind::Video {
            return Ok(after);
        }
        let keyed = self.keyed(i, |keys, store| keys.idr_after(store, Tick(floor.0.saturating_sub(1))))?;
        Ok(keyed.filter(|k| *k >= after).unwrap_or(after))
    }

    /// Where lane `i` starts a read from `at`, its gaps aside: its IDR picture at or before it (its first packet where
    /// none), else its packet at or before it.
    fn start_before_gaps(&mut self, i: usize, at: Tick) -> Result<u64, PacketTrackError> {
        let lane = self.lanes.get_mut(i).expect("a lane of the source");
        let first = lane.file.first_item();
        if lane.kind != StreamKind::Video {
            return Ok(lane.file.at_or_before(at.0)?.unwrap_or(first));
        }
        let keyed = self.keyed(i, |keys, store| keys.idr_at_or_before(store, at))?;
        let lane = self.lanes.get_mut(i).expect("a lane of the source");
        // past the keys, which follow the packets by a chunk: the group of the packets decoded up to `at`
        let mut item = lane.file.at_or_before(at.0)?;
        while let Some(n) = item.filter(|n| keyed.is_none_or(|k| *n > k)) {
            let Some(p) = lane.file.item(n)? else { break };
            let packet = p.packet()?;
            match packet.group {
                Some(g) if g == n && packet.frame.is_none_or(|f| f <= at) => return Ok(n),
                Some(g) if g < n => item = Some(g),
                _ => item = n.checked_sub(1),
            }
        }
        Ok(keyed.unwrap_or(first))
    }

    /// Lane `i`'s parameters in force at item `item`.
    fn params_at(&mut self, i: usize, item: u64) -> Result<ff::StreamParams, PacketTrackError> {
        let lane = self.lanes.get_mut(i).expect("a lane of the source");
        let (run, track) = lane.file.place();
        let missing = || PacketTrackError::Track { run, track, not: "holding the setup its packets name" };
        let p = lane.file.item(item)?.ok_or_else(missing)?;
        let setup_item = p.packet()?.setup_item;
        let s = lane.file.item(setup_item)?.ok_or_else(missing)?;
        let setup = s.packet()?.setup.ok_or_else(missing)?;
        from_tape(&setup.params)
    }

    /// The lane whose next packet decodes first; None when one that has not ended has no packet yet. Ended where every
    /// lane ended.
    fn first_lane(&mut self) -> Result<Head, PacketTrackError> {
        let mut best: Option<(i64, usize)> = None;
        let mut ended = true;
        for (i, lane) in self.lanes.iter_mut().enumerate() {
            match lane.file.item(lane.next)? {
                Some(p) => {
                    ended = false;
                    if best.is_none_or(|(t, _)| p.start < t) {
                        best = Some((p.start, i));
                    }
                }
                None if lane.file.is_written() => return Ok(Head::Pending),
                None => {}
            }
        }
        Ok(match best {
            Some((_, i)) => Head::Lane(i),
            None if ended => Head::End,
            None => Head::Pending,
        })
    }

    /// The item of the key `find` gives of lane `i`'s keys, listed where a change since the last look asks for it; None
    /// for a lane without a keys track. Keys that do not read are listed anew by the next seek.
    fn keyed(
        &mut self,
        i: usize,
        find: impl FnOnce(&mut SeekKeys, &Store) -> Result<Option<KeyAt>, PacketTrackError>,
    ) -> Result<Option<u64>, PacketTrackError> {
        let (store, run) = (&self.store, self.run);
        let lane = self.lanes.get_mut(i).expect("a lane of the source");
        let Some(track) = lane.keys else { return Ok(None) };
        let mut index = match lane.index.take() {
            Some(index) => index,
            None => SeekKeys::open(store, run, track)?,
        };
        let found = find(&mut index, store);
        if found.as_ref().err().is_none_or(PacketTrackError::is_away) {
            lane.index = Some(index);
        }
        Ok(found?.map(|k| k.key.item))
    }

    /// Look at the store again where it changed for these tracks since the last look: the tracks' sealed chunks and
    /// gaps, and the keys added since. Whether a track grew. A store that saw no such change is not read: a seek of a
    /// closed run costs no look at the store.
    fn refresh(&mut self) -> Result<bool, PacketTrackError> {
        if self.store.is_read_only() {
            self.store.refresh()?;
        }
        let changes = self.subscription.take();
        self.apply(&changes)
    }

    /// Read the store again as `changes` ask: the tracks where a change concerns them, a run or the project; the keys
    /// anew after a run's or the project's change, which may be a cut, else only those added since are listed. Whether a track
    /// grew. After an error the next look reads every track: the changes are not told twice.
    fn apply(&mut self, changes: &[Change]) -> Result<bool, PacketTrackError> {
        let (mut touched, mut keys_grew, mut whole) = (false, false, self.unread);
        for change in changes {
            match change {
                Change::Track { track, .. } => {
                    for lane in &self.lanes {
                        let keys = lane.keys == Some(*track);
                        touched |= keys || lane.file.place().1 == *track;
                        keys_grew |= keys;
                    }
                }
                Change::Run { .. } | Change::Project { .. } => whole = true,
                Change::Covered { .. } => {}
            }
        }
        if !touched && !whole {
            return Ok(false);
        }
        self.unread = true;
        let mut grew = false;
        for lane in &mut self.lanes {
            grew |= lane.file.refresh(&self.store)?;
            let (run, track) = lane.file.place();
            lane.gaps = self.store.gaps(run, track);
            match (&mut lane.index, lane.keys) {
                (Some(_), Some(_)) if whole => lane.index = None,
                (Some(index), Some(_)) if keys_grew => index.read_on(&self.store)?,
                _ => {}
            }
        }
        self.unread = false;
        Ok(grew)
    }
}

enum Head {
    Lane(usize),
    Pending,
    End,
}

/// The packet `p` of lane `stream` as a decoder takes it.
fn held(stream: usize, p: PacketItem) -> Result<ff::HeldPacket, PacketTrackError> {
    let packet = p.packet()?;
    let padded = packet.padded.as_slice();
    let at = (padded.as_ptr() as usize)
        .checked_sub(p.bytes.as_ptr() as usize)
        .expect("the packet's bytes lie in its item");
    let range = at..at + padded.len();
    let (pts, dts, duration, keyframe) = (packet.pts, packet.dts, packet.duration, packet.keyframe);
    let side_data = side_data(&packet.side_data)?;
    let bytes = ff::PacketBytes::new(Slice { bytes: p.bytes, range })?;
    Ok(ff::HeldPacket { stream, bytes, pts, dts, duration, keyframe, side_data })
}

impl ff::PacketSource for TapePackets {
    fn streams(&self) -> &[ff::StreamParams] {
        &self.streams
    }

    fn origin_ns(&self) -> i128 {
        self.origin_ns
    }

    fn length(&self) -> Option<Ticks> {
        self.lanes.iter().filter_map(|l| l.file.latest_end()).max().map(|e| Ticks(e.max(0)))
    }

    fn seek(&mut self, at: Tick) -> Result<(), ff::SourceError> {
        self.refresh()?;
        for lane in &mut self.lanes {
            lane.file.drop_ahead();
        }
        // every lane's place first: a seek called back or failed leaves the source where it was
        let mut starts = Vec::with_capacity(self.lanes.len());
        for i in 0..self.lanes.len() {
            let start = self.start_for(i, at)?;
            starts.push((start, self.params_at(i, start)?));
        }
        self.queued.clear();
        for (lane, (start, params)) in self.lanes.iter_mut().zip(starts) {
            lane.next = start;
            if params != lane.given {
                self.queued.push_back(params);
            }
        }
        Ok(())
    }

    fn next(&mut self) -> Result<ff::Next, ff::SourceError> {
        if let Some(params) = self.queued.pop_front() {
            // given now, not when queued: a seek drops what is queued
            if let Some(lane) = self.lanes.iter_mut().find(|l| l.stream == params.index) {
                lane.given = params.clone();
            }
            return Ok(ff::Next::Params(params));
        }
        let i = match self.first_lane()? {
            Head::Lane(i) => i,
            Head::Pending => return Ok(ff::Next::Pending),
            Head::End => return Ok(ff::Next::End),
        };
        let lane = self.lanes.get_mut(i).expect("a lane of the source");
        let p = lane.file.item(lane.next)?.expect("the head lane holds its next packet");
        lane.file.bring_ahead();
        let packet = p.packet()?;
        if let Some(setup) = packet.setup.as_ref().filter(|_| packet.setup_item == p.item) {
            let params = from_tape(&setup.params)?;
            if params != lane.given {
                lane.given = params.clone();
                return Ok(ff::Next::Params(params));
            }
        }
        lane.next += 1;
        Ok(ff::Next::Packet(held(lane.stream, p)?))
    }

    fn wait(&mut self, max: Duration) -> Result<(), ff::SourceError> {
        if self.refresh()? || self.lanes.iter().all(|l| !l.file.is_written()) {
            return Ok(());
        }
        let mut changes = self.subscription.wait(max);
        if self.store.is_read_only() {
            if let Err(e) = self.store.refresh() {
                // what was taken is not told twice
                self.unread = true;
                return Err(PacketTrackError::from(e).into());
            }
            changes.extend(self.subscription.take());
        }
        self.apply(&changes)?;
        Ok(())
    }

    fn name(&self) -> String {
        format!("the packet tracks of run {:?}", self.run)
    }
}
