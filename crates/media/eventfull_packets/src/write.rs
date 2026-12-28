//! Writing packets onto a packet track: [PacketWriter] for one stream, [PacketTape] for a pump's streams, and
//! [EncodedTape] for an encoder's.

use std::collections::{BTreeMap, VecDeque};

use eventfull_core::{FrameType, Key, PACKET_PADDING, PacketOwned, RunId, SideDataOwned, StreamSetupOwned};
use eventfull_ffmpeg as ff;
use eventfull_store::EventsWriter;
use eventfull_time::{Tick, TickSpan, Ticks};
use shrink_wrap::prelude::*;

use crate::defs::{FLAG_IDR, FLAG_KEYFRAME, FLAG_SETUP};
use crate::error::PacketTrackError;
use crate::params::{frame_type, to_tape};
use crate::place::{FrameIn, Placed, Placement, Probe, Verdict, frame_duration};
use crate::recover::Recovered;

const _: () = assert!(PACKET_PADDING == ff::PACKET_PADDING, "the tape pads packets as FFmpeg reads them");

/// A packet to write, from a demuxer ([`PacketIn::source`]) or an encoder ([`PacketIn::encoded`]).
#[derive(Debug, Clone)]
pub struct PacketIn<'a> {
    /// Its stream's parameters as they are for this packet.
    pub params: &'a ff::StreamParams,
    /// Nanoseconds of the stream's timestamps at tick 0 of the media clock.
    // spirit-level: allow(C0033) exact_units stores no i128, and pts × time base in nanoseconds needs 128 bits
    pub origin_ns: i128,
    /// Its presentation timestamp in the stream's time base.
    pub pts: Option<i64>,
    /// Its decode timestamp in the stream's time base.
    pub dts: Option<i64>,
    /// How long it lasts in the stream's time base; 0 where unknown.
    pub duration: i64,
    /// Its decode time on the media clock.
    pub decode_at: Option<Tick>,
    /// Its presentation time on the media clock: the frame's id.
    pub frame: Option<Tick>,
    /// Whether the container marks it as a keyframe.
    pub keyframe: bool,
    pub frame_type: ff::FrameType,
    /// Its side data, by FFmpeg's `AVPacketSideDataType` number.
    pub side_data: Vec<(u32, &'a [u8])>,
    /// Its bytes.
    pub data: &'a [u8],
}

impl<'a> PacketIn<'a> {
    /// A packet as a pump's demuxer gave it.
    pub fn source(p: &'a ff::SourcePacket<'a>) -> Self {
        Self {
            params: p.params(),
            origin_ns: p.origin_ns(),
            pts: p.pts(),
            dts: p.dts(),
            duration: p.duration(),
            decode_at: p.decode_at(),
            frame: p.start(),
            keyframe: p.keyframe(),
            frame_type: p.frame_type(),
            side_data: p.side_data().collect(),
            data: p.data(),
        }
    }

    /// A packet an encoder of the stream of `params` gave. An encoder's timestamps count the media clock in its time
    /// base, so its origin is 0 and its frame's id is its pts on the media clock, as a decoder of the track gives the
    /// frame's start; its frame's start where it has no pts. A keyframe is an IDR picture: an encoder's groups are
    /// closed.
    pub fn encoded(p: &'a ff::EncodedPacket<'a>, params: &'a ff::StreamParams) -> Result<Self, PacketTrackError> {
        let tb = p.time_base();
        let tick = |ts: Option<i64>| ts.map(|t| ticks_of(t, tb).map(|d| Tick(d.0)).ok_or(PacketTrackError::Range)).transpose();
        let frame = tick(p.pts())?.unwrap_or(p.start());
        Ok(Self {
            params,
            origin_ns: 0,
            pts: p.pts(),
            dts: p.dts(),
            duration: p.duration(),
            decode_at: Some(tick(p.dts())?.unwrap_or(frame)),
            frame: Some(frame),
            keyframe: p.keyframe(),
            frame_type: if p.keyframe() { ff::FrameType::Idr } else { ff::FrameType::Unknown },
            side_data: Vec::new(),
            data: p.data(),
        })
    }
}

/// The media clock's ticks (ns) of `ts` units of time base `tb`; None past an i64 or for a time base that is not positive.
pub(crate) fn ticks_of(ts: i64, tb: ff::Ratio) -> Option<Ticks> {
    if tb.num <= 0 || tb.den <= 0 {
        return None;
    }
    let ns = i128::from(ts) * i128::from(tb.num) * 1_000_000_000 / i128::from(tb.den);
    i64::try_from(ns).ok().map(Ticks)
}

/// What [PacketWriter::push] did with a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pushed {
    /// Written as item number `.0` of the track.
    Item(u64),
    /// Dropped: the track holds it already, sealed before a resume.
    Sealed,
}

/// A keyframe written whose key waits for the keyframe's chunk to be sealed and for its probe to tell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PendingKey {
    pub item: u64,
    pub at: Tick,
    pub frame_type: FrameType,
    /// What tells whether a read of the frame index may start here; None once told
    pub probe: Option<Probe>,
    /// Once told: the key's ordinal, and the item the telling read up to
    pub told: Option<(Option<u64>, u64)>,
}

impl PendingKey {
    /// The key of the keyframe of item `item` that shows at `at` (its frame, `frame`, where it has one); a keyframe
    /// without a frame is told at once.
    pub(crate) fn new(item: u64, at: Tick, frame_type: FrameType, frame: Option<FrameIn>) -> Self {
        let probe = frame.map(|f| Probe::new(f.start));
        let told = probe.is_none().then_some((None, item));
        Self { item, at, frame_type, probe, told }
    }

    /// The packet `item` (`decode`, `frame`) placed by `placement`, giving `placed`: the probe goes on with it.
    pub(crate) fn packet(&mut self, item: u64, decode: i64, frame: Option<FrameIn>, placement: &Placement, placed: &[Placed]) {
        let Some(probe) = self.probe.as_mut() else { return };
        let told = match probe.packet(decode, frame, placement, placed) {
            Verdict::Open => return,
            Verdict::Clean(ordinal) => Some(ordinal),
            Verdict::Unclean => None,
        };
        self.told = Some((told, item));
        self.probe = None;
    }

    /// Told now, without an ordinal, where not told yet: the track ends before its probe could tell.
    pub(crate) fn untold(&mut self) {
        if self.told.is_none() {
            self.refuse();
        }
    }

    /// Told: a read may not start here, whatever the probe told.
    pub(crate) fn refuse(&mut self) {
        self.told = Some((None, self.item));
        self.probe = None;
    }

    /// Whether the key may be pushed with `sealed` packets sealed: its keyframe and what told are.
    fn pushable(&self, sealed: u64) -> bool {
        self.told.is_some_and(|(_, upto)| upto < sealed) && self.item < sealed
    }
}

/// The frame index's placement of a track's packets as they are written, and the keys waiting for their probes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Placing {
    pub placement: Placement,
    pub pending: VecDeque<PendingKey>,
}

impl Placing {
    /// The packet `item` placed, the probes fed with it, and its key queued where it is a keyframe.
    pub(crate) fn packet(
        &mut self,
        item: u64,
        decode: i64,
        frame: Option<FrameIn>,
        key: Option<(Tick, FrameType)>,
        placed: &mut Vec<Placed>,
    ) {
        placed.clear();
        self.placement.packet(decode, frame, &mut |p| placed.push(p));
        if let Some((at, frame_type)) = key {
            self.pending.push_back(PendingKey::new(item, at, frame_type, frame));
        }
        for k in self.pending.iter_mut().filter(|k| k.told.is_none()) {
            k.packet(item, decode, frame, &self.placement, placed);
        }
    }
}

/// One stream's packets onto a packet track of a run, and its keyframes onto the run's keys track.
///
/// Packets come in decode order. Each is an item ([eventfull_core::Packet]) whose start is its decode tick; the first
/// packet of a run's track and every packet whose stream's setup changed carry the setup, and every packet names the
/// one that carries the setup in force. A resumed writer goes on with the setup the track holds. A keyframe's key is
/// pushed once the packet's chunk is sealed into the track's stream file, so a stop leaves no key of a packet the file
/// lost, short of the file losing what it had written.
pub struct PacketWriter {
    run: RunId,
    packets: EventsWriter,
    keys: Option<EventsWriter>,
    /// The next item's number
    next: u64,
    /// The setup in force, as last written
    setup: Option<StreamSetupOwned>,
    /// The item that carries it
    setup_item: u64,
    /// The item number of the latest IDR picture
    group: Option<u64>,
    /// The decode tick of the latest item
    last: Option<Tick>,
    /// Packets decoded at or before this tick are in the track already: a resumed writer drops them
    sealed_until: Option<Tick>,
    /// The frame index's placement and the keys waiting, where the track has keys
    placing: Placing,
    /// Frames the last packet placed, kept between pushes
    placed: Vec<Placed>,
    /// A gap ends at the next packet written
    gap: bool,
    /// Each packet a read may start at carries the setup
    repeats: bool,
    /// The packet's bytes and padding, kept between pushes
    padded: Vec<u8>,
}

impl core::fmt::Debug for PacketWriter {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PacketWriter")
            .field("next", &self.next)
            .field("last", &self.last)
            .finish_non_exhaustive()
    }
}

impl PacketWriter {
    /// A writer of run `run`'s packet track `packets` (added with [crate::PACKETS]) and keys track `keys`,
    /// both empty.
    pub fn new(run: RunId, packets: EventsWriter, keys: Option<EventsWriter>) -> Self {
        Self {
            run,
            packets,
            keys,
            next: 0,
            setup: None,
            setup_item: 0,
            group: None,
            last: None,
            sealed_until: None,
            placing: Placing::default(),
            placed: Vec::new(),
            gap: false,
            repeats: false,
            padded: Vec::new(),
        }
    }

    /// A writer that goes on with a reopened run's tracks after [Recovered::repair]: its keys of sealed keyframes the
    /// keys track lacks are pushed as their probes tell, the frame index's placement goes on from the sealed packets,
    /// and [Self::push] drops packets decoded at or before the last sealed one.
    pub fn resume(run: RunId, packets: EventsWriter, keys: Option<EventsWriter>, recovered: &Recovered) -> Result<Self, PacketTrackError> {
        let mut w = Self::new(run, packets, keys);
        w.next = recovered.items;
        w.group = recovered.group;
        if let Some((item, setup)) = &recovered.setup {
            w.setup_item = *item;
            w.setup = Some(setup.clone());
        }
        w.last = recovered.last_tick;
        w.sealed_until = recovered.last_tick;
        w.placing = recovered.placing.clone();
        w.push_sealed_keys()?;
        Ok(w)
    }

    /// Write the stream's setup with every packet a read may start at, a video's keyframes and each packet of another
    /// stream, not only where it changes: for a run in memory whose oldest packets are dropped, the first one's setup with
    /// them.
    pub fn repeat_setup(mut self) -> Self {
        self.repeats = true;
        self
    }

    /// Items written: the next item's number.
    pub fn items(&self) -> u64 {
        self.next
    }

    /// Packets sealed into the stream file: what a stop of the writer keeps.
    pub fn sealed_items(&self) -> u64 {
        self.packets.live().snapshot().sealed_items()
    }

    /// The first packet still held: 0 but in memory, whose oldest are dropped.
    pub(crate) fn first_held(&self) -> u64 {
        self.packets.live().snapshot().dropped().map_or(0, |d| d.items.end)
    }

    /// Where the first packet still held starts; None while none is sealed.
    pub(crate) fn first_tick_held(&self) -> Option<Tick> {
        self.packets.live().snapshot().sealed.first_tick().map(Tick)
    }

    /// The stream was lost after the packets written: a capture stopped while the stream went on, a stream that
    /// dropped and came back. The next packet [Self::push] writes ends a gap that starts where the sealed packets end,
    /// on the packet track and on its keys track ([EventsWriter::gap](eventfull_store::EventsWriter::gap)): reads give
    /// it as a hole, a layer of the run does not own it, a [TapePackets](crate::TapePackets) seek into it lands after
    /// it. Packets a resumed writer drops as sealed leave it waiting; a writer that writes no packet after it says
    /// nothing, and neither does a next packet within one unit of its time base of the sealed end: no packet was lost.
    pub fn gap(&mut self) {
        self.gap = true;
    }

    /// Say the gap from the sealed packets' end to `at`, on both tracks: the packets sealed first, then their keys. A
    /// stretch no longer than one unit of time base `tb` says nothing: an item's end and the next item's tick round
    /// to nanoseconds apart, so a packet that goes on from the last one can start up to a nanosecond past its end.
    fn put_gap(&mut self, at: Tick, tb: ff::Ratio) -> Result<(), PacketTrackError> {
        let unit = ticks_of(1, tb).ok_or(PacketTrackError::Range)?.0.max(1);
        let lost = |s: &TickSpan| s.end().0 - s.start().0 > unit;
        self.packets.seal()?;
        let Some(end) = self.packets.live().snapshot().sealed.end() else {
            return Ok(());
        };
        let Some(span) = TickSpan::new(Tick(end), at).filter(lost) else {
            return Ok(());
        };
        self.packets.gap_over(span)?;
        // a key shows before the gap: one whose probe has not told goes now, with no ordinal
        for k in &mut self.placing.pending {
            k.untold();
        }
        self.push_sealed_keys()?;
        if let Some(keys) = self.keys.as_mut() {
            keys.seal()?;
            // a key shows at its frame's tick, which may lie past the packets' decode ticks
            let end = keys.live().snapshot().sealed.end().map_or(span.start(), Tick);
            if let Some(over) = TickSpan::new(end.max(span.start()), span.end()).filter(lost) {
                keys.gap_over(over)?;
            }
        }
        Ok(())
    }

    /// Write `p` as the track's next item, or drop it where a resumed writer's track holds it already.
    pub fn push(&mut self, p: &PacketIn<'_>) -> Result<Pushed, PacketTrackError> {
        let at = p.decode_at.or(p.frame).or(self.last).ok_or(PacketTrackError::NoTick)?;
        if self.sealed_until.is_some_and(|s| at <= s) {
            return Ok(Pushed::Sealed);
        }
        self.sealed_until = None;
        if let Some(after) = self.last.filter(|l| at < *l) {
            return Err(PacketTrackError::DecodeOrder { at, after });
        }
        if self.gap {
            self.put_gap(at, p.params.time_base)?;
            self.gap = false;
        }
        let item = self.next;
        let setup = StreamSetupOwned {
            origin_ns: i64::try_from(p.origin_ns).map_err(PacketTrackError::Origin)?,
            params: to_tape(p.params)?,
        };
        let video = matches!(p.params.kind, ff::PacketKind::Video);
        let carried = self.setup.as_ref() != Some(&setup) || (self.repeats && (p.keyframe || !video));
        if carried {
            self.setup_item = item;
        }
        let ty = frame_type(p.frame_type);
        if ty == FrameType::Idr {
            self.group = Some(item);
        }
        self.padded.clear();
        self.padded.extend_from_slice(p.data);
        self.padded.resize(p.data.len() + PACKET_PADDING, 0);
        let packet = PacketOwned {
            pts: p.pts,
            dts: p.dts,
            duration: p.duration,
            frame: p.frame,
            frame_type: ty,
            keyframe: p.keyframe,
            group: if video { self.group } else { None },
            setup_item: self.setup_item,
            setup: carried.then(|| setup.clone()),
            side_data: p.side_data.iter().map(|(kind, d)| SideDataOwned { kind: *kind, bytes: d.to_vec() }).collect(),
            padded: core::mem::take(&mut self.padded),
        };
        let payload = packet.to_ww_bytes_owned().map_err(PacketTrackError::Encode);
        self.padded = packet.padded;
        let payload = payload?;
        let end = ticks_of(p.duration, p.params.time_base)
            .and_then(|d| at.0.checked_add(d.0.max(0)))
            .ok_or(PacketTrackError::Range)?;
        let flags =
            (u32::from(p.keyframe) * FLAG_KEYFRAME) | (u32::from(ty == FrameType::Idr) * FLAG_IDR) | (u32::from(carried) * FLAG_SETUP);
        self.packets.push(at, Tick(end), flags, &payload)?;
        if carried {
            self.setup = Some(setup);
        }
        self.next += 1;
        self.last = Some(at);
        if self.keys.is_some() {
            let tb = p.params.time_base;
            let frame = p.frame.map(|f| FrameIn {
                start: f.0,
                keyframe: p.keyframe,
                duration: frame_duration(p.duration, i64::from(tb.num), i64::from(tb.den)),
            });
            let key = p.keyframe.then(|| (p.frame.unwrap_or(at), ty));
            self.placing.packet(item, at.0, frame, key, &mut self.placed);
        }
        self.push_sealed_keys()?;
        Ok(Pushed::Item(item))
    }

    /// Push the keys, in order, whose keyframes and probes' reads are sealed.
    fn push_sealed_keys(&mut self) -> Result<(), PacketTrackError> {
        let Some(keys) = self.keys.as_mut() else { return Ok(()) };
        if self.placing.pending.is_empty() {
            return Ok(());
        }
        let sealed = self.packets.live().snapshot().sealed_items();
        while let Some(k) = self.placing.pending.front().filter(|k| k.pushable(sealed)) {
            push_key(keys, self.run, k)?;
            self.placing.pending.pop_front();
        }
        Ok(())
    }

    /// Seal the packets written, then push and seal the keys whose probes told: a live writer's flush. The end of a
    /// writer is [Self::finish].
    pub fn seal(&mut self) -> Result<(), PacketTrackError> {
        self.packets.seal()?;
        self.push_sealed_keys()?;
        if let Some(keys) = self.keys.as_mut() {
            keys.seal()?;
        }
        Ok(())
    }

    /// Seal the packets written, then push and seal every key: the end of a writer. A key whose probe has not told
    /// has no ordinal: a read of the frame index starts at an earlier key.
    pub fn finish(&mut self) -> Result<(), PacketTrackError> {
        for k in &mut self.placing.pending {
            k.untold();
        }
        self.seal()
    }
}

fn push_key(keys: &mut EventsWriter, run: RunId, k: &PendingKey) -> Result<(), PacketTrackError> {
    let ordinal = k.told.and_then(|(ordinal, _)| ordinal);
    let key = Key { run, item: k.item, frame_type: k.frame_type, ordinal };
    let mut buf = [0u8; 64];
    let bytes = key.to_ww_bytes(&mut buf).map_err(PacketTrackError::Encode)?;
    keys.push(k.at, k.at, 0, bytes)?;
    Ok(())
}

/// A pump's packets onto packet tracks: each stream to the writer `open` gives for it, or nowhere.
///
/// `open` is asked once per stream, before its first packet, with the stream's parameters.
pub struct PacketTape<F> {
    open: F,
    writers: BTreeMap<usize, Option<PacketWriter>>,
}

impl<F> PacketTape<F>
where
    F: FnMut(&ff::StreamParams) -> Result<Option<PacketWriter>, PacketTrackError>,
{
    /// No stream yet; `open` gives each stream's writer.
    pub fn new(open: F) -> Self {
        Self { open, writers: BTreeMap::new() }
    }

    /// The writers, by stream index.
    pub fn writers(&mut self) -> impl Iterator<Item = (usize, &mut PacketWriter)> {
        self.writers.iter_mut().filter_map(|(i, w)| Some((*i, w.as_mut()?)))
    }

    /// Every writer's stream was lost after its packets written ([PacketWriter::gap]): each one's next packet ends a gap.
    pub fn gap(&mut self) {
        for (_, w) in self.writers() {
            w.gap();
        }
    }

    /// The writers, by stream index, for a caller that goes on with them.
    pub fn into_writers(self) -> BTreeMap<usize, PacketWriter> {
        self.writers.into_iter().filter_map(|(i, w)| Some((i, w?))).collect()
    }

    fn writer(&mut self, params: &ff::StreamParams) -> Result<Option<&mut PacketWriter>, PacketTrackError> {
        if !self.writers.contains_key(&params.index) {
            let w = (self.open)(params)?;
            self.writers.insert(params.index, w);
        }
        Ok(self.writers.get_mut(&params.index).and_then(Option::as_mut))
    }
}

impl<F> ff::PacketSink for PacketTape<F>
where
    F: FnMut(&ff::StreamParams) -> Result<Option<PacketWriter>, PacketTrackError>,
{
    fn stream(&mut self, params: &ff::StreamParams) -> Result<(), ff::FfmpegError> {
        self.writer(params)?;
        Ok(())
    }

    fn packet(&mut self, packet: &ff::SourcePacket<'_>) -> Result<(), ff::FfmpegError> {
        if let Some(w) = self.writer(packet.params())? {
            w.push(&PacketIn::source(packet))?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), ff::FfmpegError> {
        for (_, w) in self.writers() {
            w.finish()?;
        }
        Ok(())
    }
}

/// An encoder's packets onto a packet track: an encoder's [`PacketOut`](ff::PacketOut).
pub struct EncodedTape {
    writer: PacketWriter,
    params: Option<ff::StreamParams>,
}

impl EncodedTape {
    /// The encoder's packets to `writer`.
    pub fn new(writer: PacketWriter) -> Self {
        Self { writer, params: None }
    }

    /// The writer, for a caller that goes on with it.
    pub fn into_writer(self) -> PacketWriter {
        self.writer
    }
}

impl ff::PacketOut for EncodedTape {
    fn stream(&mut self, stream: &ff::EncodedStream<'_>) -> Result<(), ff::FfmpegError> {
        self.params = Some(stream.params().clone());
        Ok(())
    }

    fn packet(&mut self, packet: &ff::EncodedPacket<'_>) -> Result<(), ff::FfmpegError> {
        let params = self.params.as_ref().expect("an encoder gives its stream before its packets");
        self.writer.push(&PacketIn::encoded(packet, params)?)?;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), ff::FfmpegError> {
        self.writer.finish()?;
        Ok(())
    }
}
