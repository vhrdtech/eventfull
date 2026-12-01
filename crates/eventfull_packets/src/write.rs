//! Writing packets onto a packet track: [PacketWriter] for one stream, [PacketTape] for a pump's streams, and
//! [EncodedTape] for an encoder's.

use std::collections::{BTreeMap, VecDeque};

use eventfull_core::{FrameType, Key, PACKET_PADDING, PacketOwned, RunId, SideDataOwned, StreamSetupOwned};
use eventfull_ffmpeg as ff;
use eventfull_store::EventsWriter;
use eventfull_time::{Tick, TickSpan};
use shrink_wrap::prelude::*;

use crate::defs::{FLAG_IDR, FLAG_KEYFRAME, FLAG_SETUP};
use crate::error::PacketTrackError;
use crate::params::{frame_type, to_tape};
use crate::recover::Recovered;

const _: () = assert!(PACKET_PADDING == ff::PACKET_PADDING, "the tape pads packets as FFmpeg reads them");

/// A packet to write, from a demuxer ([`PacketIn::source`]) or an encoder ([`PacketIn::encoded`]).
#[derive(Debug, Clone)]
pub struct PacketIn<'a> {
    /// Its stream's parameters as they are for this packet.
    pub params: &'a ff::StreamParams,
    /// Nanoseconds of the stream's timestamps at tick 0 of the media clock.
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
        let tick = |ts: Option<i64>| ts.map(|t| span_ns(t, tb).map(Tick).ok_or(PacketTrackError::Range)).transpose();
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

/// Nanoseconds of `ts` units of time base `tb`; None past an i64 or for a time base that is not positive.
pub(crate) fn span_ns(ts: i64, tb: ff::Ratio) -> Option<i64> {
    if tb.num <= 0 || tb.den <= 0 {
        return None;
    }
    let ns = i128::from(ts) * i128::from(tb.num) * 1_000_000_000 / i128::from(tb.den);
    i64::try_from(ns).ok()
}

/// What [PacketWriter::push] did with a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pushed {
    /// Written as item number `.0` of the track.
    Item(u64),
    /// Dropped: the track holds it already, sealed before a resume.
    Sealed,
}

/// A keyframe written whose key waits for the keyframe's chunk to be sealed.
#[derive(Debug, Clone, Copy)]
struct PendingKey {
    item: u64,
    at: Tick,
    frame_type: FrameType,
}

/// One stream's packets onto a packet track of a run, and its keyframes onto the run's keys track.
///
/// Packets come in decode order. Each is an item ([eventfull_core::Packet]) whose start is its decode tick; the first
/// packet a writer puts and every packet whose stream's setup changed carry the setup, and every packet names the one
/// that carries the setup in force. A keyframe's key is pushed once the packet's chunk is sealed into the track's
/// stream file, so a stop leaves no key of a packet the file lost, short of the file losing what it had written.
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
    pending: VecDeque<PendingKey>,
    /// A gap ends at the next packet written
    gap: bool,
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
            pending: VecDeque::new(),
            gap: false,
            padded: Vec::new(),
        }
    }

    /// A writer that goes on with a reopened run's tracks after [Recovered::repair]: its keys of sealed keyframes the
    /// keys track lacks are pushed now, and [Self::push] drops packets decoded at or before the last sealed one.
    pub fn resume(run: RunId, packets: EventsWriter, keys: Option<EventsWriter>, recovered: &Recovered) -> Result<Self, PacketTrackError> {
        let mut w = Self::new(run, packets, keys);
        w.next = recovered.items;
        w.group = recovered.group;
        w.last = recovered.last_tick;
        w.sealed_until = recovered.last_tick;
        if let Some(keys) = w.keys.as_mut() {
            for k in &recovered.missing_keys {
                push_key(keys, run, &PendingKey { item: k.item, at: k.at, frame_type: k.frame_type })?;
            }
        }
        Ok(w)
    }

    /// Items written: the next item's number.
    pub fn items(&self) -> u64 {
        self.next
    }

    /// Packets sealed into the stream file: what a stop of the writer keeps.
    pub fn sealed_items(&self) -> u64 {
        self.packets.live().snapshot().sealed_items()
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
        let unit = span_ns(1, tb).ok_or(PacketTrackError::Range)?.max(1);
        let lost = |s: &TickSpan| s.end().0 - s.start().0 > unit;
        self.packets.seal()?;
        let Some(end) = self.packets.live().snapshot().sealed.end() else {
            return Ok(());
        };
        let Some(span) = TickSpan::new(Tick(end), at).filter(lost) else {
            return Ok(());
        };
        self.packets.gap_over(span)?;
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
        let carried = self.setup.as_ref() != Some(&setup);
        if carried {
            self.setup_item = item;
        }
        let ty = frame_type(p.frame_type);
        if ty == FrameType::Idr {
            self.group = Some(item);
        }
        let video = matches!(p.params.kind, ff::PacketKind::Video);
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
        let end = span_ns(p.duration, p.params.time_base)
            .and_then(|d| at.0.checked_add(d.max(0)))
            .ok_or(PacketTrackError::Range)?;
        let flags =
            (u32::from(p.keyframe) * FLAG_KEYFRAME) | (u32::from(ty == FrameType::Idr) * FLAG_IDR) | (u32::from(carried) * FLAG_SETUP);
        self.packets.push(at, Tick(end), flags, &payload)?;
        if carried {
            self.setup = Some(setup);
        }
        self.next += 1;
        self.last = Some(at);
        if p.keyframe && self.keys.is_some() {
            self.pending.push_back(PendingKey { item, at: p.frame.unwrap_or(at), frame_type: ty });
        }
        self.push_sealed_keys()?;
        Ok(Pushed::Item(item))
    }

    /// Push the keys whose keyframes are sealed.
    fn push_sealed_keys(&mut self) -> Result<(), PacketTrackError> {
        let Some(keys) = self.keys.as_mut() else { return Ok(()) };
        if self.pending.is_empty() {
            return Ok(());
        }
        let sealed = self.packets.live().snapshot().sealed_items();
        while let Some(k) = self.pending.front().filter(|k| k.item < sealed) {
            push_key(keys, self.run, k)?;
            self.pending.pop_front();
        }
        Ok(())
    }

    /// Seal the packets written, then push and seal their keys: a live writer's flush, and the end of a writer.
    pub fn seal(&mut self) -> Result<(), PacketTrackError> {
        self.packets.seal()?;
        self.push_sealed_keys()?;
        if let Some(keys) = self.keys.as_mut() {
            keys.seal()?;
        }
        Ok(())
    }
}

fn push_key(keys: &mut EventsWriter, run: RunId, k: &PendingKey) -> Result<(), PacketTrackError> {
    let key = Key { run, item: k.item, frame_type: k.frame_type };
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
            w.seal()?;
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
        self.writer.seal()?;
        Ok(())
    }
}
