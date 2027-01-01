//! [PacketReader]: a run's packet tracks in decode order, each packet read where it lies.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;

use eventfull_core::{RunId, StreamKind, StreamParamsOwned, TrackId};
use eventfull_store::{Change, Store, Subscription};
use eventfull_time::{Tick, TickSpan, Ticks};

use crate::defs::TrackIds;
use crate::error::PacketTrackError;
use crate::key_tape::SeekKeys;
use crate::keys::KeyAt;
use crate::params::own_params;
use crate::read::{PacketItem, TrackFile};

/// One packet track as a [PacketReader] reads it.
struct Lane {
    file: TrackFile,
    keys: Option<TrackId>,
    /// Its keys, those read that a seek needed; None until one first does, or after a project call, which may have cut some
    index: Option<SeekKeys>,
    /// Its stream's index, as its packets name it
    stream: u32,
    kind: StreamKind,
    /// The next item to give
    next: u64,
    /// Its stream's parameters as last given
    given: StreamParamsOwned,
    /// The stretches the track recorded nothing over, as the store last said: in order, apart
    gaps: Vec<TickSpan>,
}

impl Lane {
    /// Where a read from `at` may start: the end of the last gap starting at or before it; None before every gap.
    fn floor(&self, at: Tick) -> Option<Tick> {
        let n = self.gaps.partition_point(|g| g.start() <= at);
        n.checked_sub(1).and_then(|i| self.gaps.get(i)).map(|g| g.end())
    }

    /// Where a lane in memory starts a read from `at`: its last packet decoded and shown at or before `at` that a read may
    /// start at ([Self::starts]), no earlier than its gaps let it; else the first one after. None while it holds none.
    fn start_held(&mut self, at: Tick) -> Result<Option<u64>, PacketTrackError> {
        let floor = self.floor(at).unwrap_or(Tick(i64::MIN));
        let first = self.file.first_item();
        let lowest = match self.file.at_or_before(floor.0.saturating_sub(1))? {
            Some(before) => before + 1,
            None => first,
        };
        let from = self.file.at_or_before(at.0)?.unwrap_or(first);
        for n in (lowest..=from).rev() {
            if self.starts(n, at)? {
                return Ok(Some(n));
            }
        }
        self.start_from(lowest)
    }

    /// The first packet held from item `item` on that a read may start at.
    fn start_from(&mut self, item: u64) -> Result<Option<u64>, PacketTrackError> {
        for n in item.max(self.file.first_item())..self.file.items() {
            if self.starts(n, Tick(i64::MAX))? {
                return Ok(Some(n));
            }
        }
        Ok(None)
    }

    /// Whether a read may start at item `item` to show what is at `at`: its setup is held, and a video's is a keyframe shown
    /// by then.
    fn starts(&mut self, item: u64, at: Tick) -> Result<bool, PacketTrackError> {
        let first = self.file.first_item();
        let Some(p) = self.file.item(item)? else { return Ok(false) };
        let packet = p.packet()?;
        let shows = self.kind != StreamKind::Video || (packet.keyframe && packet.frame.is_none_or(|f| f <= at));
        Ok(shows && packet.setup_item >= first)
    }
}

/// What a [PacketReader] gives next.
pub enum NextPacket {
    /// A packet.
    Packet(ReadPacket),
    /// A stream's parameters changed: they apply to its packets from here on.
    Params(StreamParamsOwned),
    /// No packet now; the run is still being written and more may come.
    Pending,
    /// Every track ended.
    End,
}

/// A packet of a [PacketReader] and the stream it is of.
pub struct ReadPacket {
    /// Its stream: the `index` of one of the reader's [streams](PacketReader::streams).
    pub stream: u32,
    /// The packet where it lies.
    pub item: PacketItem,
}

/// A run's packet tracks in decode order across them: what a demuxer of the source would give, read from the tape
/// with no copy of a packet's bytes.
///
/// A seek starts a video track at the IDR picture at or before the tick, through its
/// keys track, and every other track at its packet at or before it. A track's gap ([PacketWriter::gap](crate::PacketWriter::gap))
/// bounds it: a seek into a gap starts the track after it, and a seek after one never starts it before. While the run
/// is written, a track at its last sealed packet is [Pending](NextPacket::Pending), and the others wait for it so the
/// order holds.
///
/// In a store in memory a read starts at a packet whose setup is still held: a writer that repeats it
/// ([PacketWriter::repeat_setup](crate::PacketWriter::repeat_setup)) gives one at each keyframe. A track whose next packet the
/// store dropped goes on with the first such packet it holds.
pub struct PacketReader {
    store: Arc<Store>,
    run: RunId,
    lanes: Vec<Lane>,
    streams: Vec<StreamParamsOwned>,
    // spirit-level: allow(C0033) exact_units stores no i128, and pts × time base in nanoseconds needs 128 bits
    origin_ns: i128,
    /// Parameters to give before the next packet
    queued: VecDeque<StreamParamsOwned>,
    /// Changes were taken whose bytes were away: the next look reads every track
    unread: bool,
    subscription: Subscription,
}

impl core::fmt::Debug for PacketReader {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PacketReader")
            .field("run", &self.run)
            .field("streams", &self.streams.len())
            .finish_non_exhaustive()
    }
}

impl PacketReader {
    /// The packet tracks `tracks` of run `run` of `store`, from their first packets. Each track must hold a sealed
    /// packet, the first of which carries its stream's setup; one in memory a packet a read may start at.
    pub fn open(store: Arc<Store>, run: RunId, tracks: &[TrackIds]) -> Result<Self, PacketTrackError> {
        let subscription = store.subscribe();
        let mut lanes = Vec::with_capacity(tracks.len());
        let mut origin_ns = None;
        for ids in tracks {
            let mut file = TrackFile::open(&store, run, ids.packets)?;
            let no_setup = || PacketTrackError::Track { run, track: ids.packets, not: "holding a packet with its setup" };
            let first = Self::first_setup(&mut file, &store)?.ok_or_else(no_setup)?;
            let item = file.item(first)?.ok_or_else(no_setup)?;
            let setup = item.packet()?.setup.ok_or_else(no_setup)?;
            origin_ns.get_or_insert(i128::from(setup.origin_ns));
            let given = own_params(&setup.params)?;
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

    /// The first item of `file` with its stream's setup: its first item, in memory the first held that carries one.
    fn first_setup(file: &mut TrackFile, store: &Store) -> Result<Option<u64>, PacketTrackError> {
        if !file.is_in_memory() {
            return Ok(Some(file.first_item()));
        }
        with_drops(file, store, |file| {
            for n in file.first_item()..file.items() {
                if file.item(n)?.map(|p| p.packet().map(|p| p.setup.is_some())).transpose()? == Some(true) {
                    return Ok(Some(n));
                }
            }
            Ok(None)
        })
    }

    /// The stretches each track recorded nothing over, by stream index, as the store said at the last refresh.
    pub fn gaps(&self) -> Vec<(u32, TickSpan)> {
        self.lanes.iter().flat_map(|l| l.gaps.iter().map(|g| (l.stream, *g))).collect()
    }

    /// Where lane `i` starts a read from `at`: as [Self::start_before_gaps] gives it, but not before the end of the
    /// lane's gap at or before `at`: from there, its first IDR picture (by its keys) for video, else its first packet.
    fn start_for(&mut self, i: usize, at: Tick) -> Result<u64, PacketTrackError> {
        let lane = self.lanes.get_mut(i).expect("a lane of the source");
        if lane.file.is_in_memory() {
            let (run, track) = lane.file.place();
            let none = PacketTrackError::Track { run, track, not: "holding a packet a read may start at" };
            return lane.start_held(at)?.ok_or(none);
        }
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
    fn params_at(&mut self, i: usize, item: u64) -> Result<StreamParamsOwned, PacketTrackError> {
        let lane = self.lanes.get_mut(i).expect("a lane of the source");
        let (run, track) = lane.file.place();
        let missing = || PacketTrackError::Track { run, track, not: "holding the setup its packets name" };
        let p = lane.file.item(item)?.ok_or_else(missing)?;
        let setup_item = p.packet()?.setup_item;
        let s = lane.file.item(setup_item)?.ok_or_else(missing)?;
        let setup = s.packet()?.setup.ok_or_else(missing)?;
        own_params(&setup.params)
    }

    /// The lane whose next packet decodes first; None when one that has not ended has no packet yet. Ended where every
    /// lane ended.
    fn first_lane(&mut self) -> Result<Head, PacketTrackError> {
        let mut best: Option<(i64, usize)> = None;
        let mut ended = true;
        for (i, lane) in self.lanes.iter_mut().enumerate() {
            if lane.next < lane.file.first_item() {
                // the store dropped it: on from the first a read may start at, or once one comes
                lane.next = lane.start_from(lane.next)?.unwrap_or_else(|| lane.file.items());
            }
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

    /// What `f` gives, done again from what the store holds now where it dropped what was read, at most [DROPS_MAX] times.
    fn over_drops<T>(&mut self, mut f: impl FnMut(&mut Self) -> Result<T, PacketTrackError>) -> Result<T, PacketTrackError> {
        let mut tries = DROPS_MAX;
        loop {
            match f(self) {
                Err(e) if e.is_dropped() && tries > 0 => {}
                done => return done,
            }
            tries -= 1;
            for lane in &mut self.lanes {
                lane.file.refresh(&self.store)?;
            }
        }
    }

    /// The streams' parameters as they were at the start, one per track in the order they were given.
    pub fn streams(&self) -> &[StreamParamsOwned] {
        &self.streams
    }

    /// Nanoseconds of the streams' timestamps (pts × time base) at tick 0 of the media clock.
    // spirit-level: allow(C0033) exact_units stores no i128, and pts × time base in nanoseconds needs 128 bits
    pub fn origin_ns(&self) -> i128 {
        self.origin_ns
    }

    /// The run it reads.
    pub fn run(&self) -> RunId {
        self.run
    }

    /// How long the run is on the media clock, as far as it is sealed now.
    pub fn length(&self) -> Option<Ticks> {
        self.lanes.iter().filter_map(|l| l.file.latest_end()).max().map(|e| Ticks(e.max(0)))
    }

    /// Go to `at`: the next packets are those a decode from at or before `at` needs, in decode order. Where a stream's
    /// parameters there differ from those given last, [Self::next] gives them again before its first packet.
    pub fn seek(&mut self, at: Tick) -> Result<(), PacketTrackError> {
        self.refresh()?;
        self.over_drops(|reader| reader.go_to(at))
    }

    /// The next packet in decode order, a change of a stream's parameters before the packets it applies to, or whether
    /// more may come.
    #[expect(
        clippy::should_implement_trait,
        reason = "a pending reader goes on later, which an iterator does not"
    )]
    pub fn next(&mut self) -> Result<NextPacket, PacketTrackError> {
        self.over_drops(Self::give)
    }

    /// Wait until more packets may have come, at most `max`: after [NextPacket::Pending]. A run that no writer holds
    /// returns at once.
    pub fn wait(&mut self, max: Duration) -> Result<(), PacketTrackError> {
        if self.refresh()? || self.lanes.iter().all(|l| !l.file.is_written()) {
            return Ok(());
        }
        let mut changes = self.subscription.wait(max);
        if self.store.is_read_only() {
            if let Err(e) = self.store.refresh() {
                // what was taken is not told twice
                self.unread = true;
                return Err(e.into());
            }
            changes.extend(self.subscription.take());
        }
        self.apply(&changes)?;
        Ok(())
    }

    /// Puts every lane at its start for a read from `at`.
    fn go_to(&mut self, at: Tick) -> Result<(), PacketTrackError> {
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

    /// The next packet, or what comes in its place ([Self::next]).
    fn give(&mut self) -> Result<NextPacket, PacketTrackError> {
        if let Some(params) = self.queued.pop_front() {
            // given now, not when queued: a seek drops what is queued
            if let Some(lane) = self.lanes.iter_mut().find(|l| l.stream == params.index) {
                lane.given = params.clone();
            }
            return Ok(NextPacket::Params(params));
        }
        let i = match self.first_lane()? {
            Head::Lane(i) => i,
            // chunks sealed since the last look, so a read that goes on never ends short of them
            Head::Pending if self.refresh()? => return self.give(),
            Head::Pending => return Ok(NextPacket::Pending),
            Head::End => return Ok(NextPacket::End),
        };
        let lane = self.lanes.get_mut(i).expect("a lane of the source");
        let p = lane.file.item(lane.next)?.expect("the head lane holds its next packet");
        lane.file.bring_ahead();
        let packet = p.packet()?;
        if let Some(setup) = packet.setup.as_ref().filter(|_| packet.setup_item == p.item) {
            let params = own_params(&setup.params)?;
            if params != lane.given {
                lane.given = params.clone();
                return Ok(NextPacket::Params(params));
            }
        }
        lane.next += 1;
        Ok(NextPacket::Packet(ReadPacket { stream: lane.stream, item: p }))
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

    /// Read the store again as `changes` ask: the tracks where a change concerns them or a run; the keys anew after a run's
    /// change or one of the project that touched a track read, which may be a cut, else only those added since are listed.
    /// Whether a track grew. After an error the next look reads every track: the changes are not told twice.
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
                Change::Run { .. } => whole = true,
                Change::Project { tracks, .. } => {
                    whole |= self.lanes.iter().any(|l| tracks.has(l.file.place().1) || l.keys.is_some_and(|k| tracks.has(k)));
                }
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

/// What `read` gives of `file`, read again from what the store holds now where it dropped what was read: at most
/// [DROPS_MAX] times.
fn with_drops<T>(
    file: &mut TrackFile,
    store: &Store,
    mut read: impl FnMut(&mut TrackFile) -> Result<T, PacketTrackError>,
) -> Result<T, PacketTrackError> {
    let mut tries = DROPS_MAX;
    loop {
        match read(file) {
            Err(e) if e.is_dropped() && tries > 0 => file.refresh(store)?,
            done => return done,
        };
        tries -= 1;
    }
}

/// Times a read goes on from what the store holds after it dropped what was read. A drop takes whole pieces from the front,
/// so a read overtaken this often is one the store drops faster than it is read.
const DROPS_MAX: u32 = 8;

enum Head {
    Lane(usize),
    Pending,
    End,
}
