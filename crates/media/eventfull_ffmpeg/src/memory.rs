//! Packets held in memory: a pump's packets kept as they come, read back as a [`PacketSource`] while they grow.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::Duration;

use eventfull_time::{Tick, Ticks};

use crate::error::FfmpegError;
use crate::held::{PACKET_PADDING, PacketBytes};
use crate::packet_source::{HeldPacket, Next, PacketSource, SourceError};
use crate::params::StreamParams;
use crate::pump::{FrameType, PacketKind, PacketSink, SourcePacket};

/// Packets in memory, each stream's parameters with them: a [`PacketSink`] keeps them ([`writer`](Self::writer)) and
/// any number of [`MemorySource`]s read them back ([`source`](Self::source)), also while they are written.
///
/// Each packet is copied once, as it is kept, into a buffer of its own with FFmpeg's padding; a reader hands that
/// buffer to the decoder by reference. A source seeks through the kept keyframes, as a tape's index does. Cloning it
/// gives another handle to the same packets.
#[derive(Debug, Clone, Default)]
pub struct MemoryPackets {
    shared: Arc<Shared>,
}

#[derive(Debug, Default)]
struct Shared {
    kept: Mutex<Kept>,
    /// Signalled when a packet is kept or the packets end.
    grew: Condvar,
}

/// What a [`MemoryPackets`] holds.
#[derive(Debug, Default)]
struct Kept {
    /// Each stream's first parameters, by index.
    streams: Vec<StreamParams>,
    /// Nanoseconds of the timestamps at tick 0, as the first packet's demuxer had it.
    // spirit-level: allow(C0033) exact_units stores no i128, and pts × time base in nanoseconds needs 128 bits
    origin_ns: Option<i128>,
    items: Vec<Item>,
    /// Where the latest packet ends on the media clock.
    end: Option<Tick>,
    ended: bool,
}

/// A packet, or a stream's new parameters before the packets they apply to.
#[derive(Debug, Clone)]
enum Item {
    Packet(Arc<Stored>),
    Params(Box<StreamParams>),
}

/// A packet kept.
#[derive(Debug)]
struct Stored {
    stream: usize,
    kind: PacketKind,
    /// Its bytes and FFmpeg's padding.
    padded: Arc<[u8]>,
    pts: Option<i64>,
    dts: Option<i64>,
    duration: i64,
    keyframe: bool,
    frame_type: FrameType,
    start: Option<Tick>,
    side_data: Vec<(u32, Vec<u8>)>,
}

/// The bytes of a kept packet, shared with the decoder.
struct SharedBytes(Arc<[u8]>);

impl core::ops::Deref for SharedBytes {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl MemoryPackets {
    /// No packets yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// A sink that keeps every packet a pump gives it, with its stream's parameters.
    pub fn writer(&self) -> MemoryWriter {
        MemoryWriter { packets: self.clone() }
    }

    /// No more packets come: a reader that reaches the last one ends instead of waiting.
    pub fn end(&self) {
        self.lock().ended = true;
        self.shared.grew.notify_all();
    }

    /// A reader of the packets from the first, with the streams known now.
    pub fn source(&self) -> MemorySource {
        let streams = self.lock().streams.clone();
        MemorySource {
            packets: self.clone(),
            given: streams.iter().map(|p| Some(p.clone())).collect(),
            streams,
            at: 0,
            queued: VecDeque::new(),
        }
    }

    /// Packets kept so far.
    pub fn len(&self) -> usize {
        self.lock().items.iter().filter(|i| matches!(i, Item::Packet(_))).count()
    }

    /// Whether no packet is kept yet.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The streams known so far, each by its first parameters.
    pub fn streams(&self) -> Vec<StreamParams> {
        self.lock().streams.clone()
    }

    fn lock(&self) -> MutexGuard<'_, Kept> {
        self.shared.kept.lock().expect("a writer or reader of the packets panicked")
    }
}

/// The [`PacketSink`] of a [`MemoryPackets`]: keeps each packet, and each change of a stream's parameters.
#[derive(Debug)]
pub struct MemoryWriter {
    packets: MemoryPackets,
}

impl PacketSink for MemoryWriter {
    fn stream(&mut self, params: &StreamParams) -> Result<(), FfmpegError> {
        let mut kept = self.packets.lock();
        if kept.streams.iter().any(|p| p.index == params.index) {
            kept.items.push(Item::Params(Box::new(params.clone())));
        } else {
            kept.streams.push(params.clone());
        }
        Ok(())
    }

    fn packet(&mut self, packet: &SourcePacket<'_>) -> Result<(), FfmpegError> {
        let data = packet.data();
        let mut padded = Vec::with_capacity(data.len() + PACKET_PADDING);
        padded.extend_from_slice(data);
        padded.resize(data.len() + PACKET_PADDING, 0);
        let stored = Stored {
            stream: packet.stream(),
            kind: packet.kind(),
            padded: Arc::from(padded),
            pts: packet.pts(),
            dts: packet.dts(),
            duration: packet.duration(),
            keyframe: packet.keyframe(),
            frame_type: packet.frame_type(),
            start: packet.start(),
            side_data: packet.side_data().map(|(k, d)| (k, d.to_vec())).collect(),
        };
        let end = packet.start().map(|s| {
            let tb = packet.time_base();
            let ns = i128::from(packet.duration()) * i128::from(tb.num) * 1_000_000_000 / i128::from(tb.den.max(1));
            Tick(s.0.saturating_add(i64::try_from(ns).unwrap_or(0)))
        });
        let mut kept = self.packets.lock();
        kept.origin_ns.get_or_insert(packet.origin_ns());
        kept.end = kept.end.max(end);
        kept.items.push(Item::Packet(Arc::new(stored)));
        drop(kept);
        self.packets.shared.grew.notify_all();
        Ok(())
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        Ok(())
    }
}

/// A reader of a [`MemoryPackets`]: a [`PacketSource`] over the packets kept, waiting for more until they end.
#[derive(Debug)]
pub struct MemorySource {
    packets: MemoryPackets,
    /// The streams as they were known when the reader was made.
    streams: Vec<StreamParams>,
    /// Each stream's parameters as last given, by index.
    given: Vec<Option<StreamParams>>,
    /// The next item.
    at: usize,
    /// Parameters to give before the next packet: after a seek, those that differ from the ones given.
    queued: VecDeque<StreamParams>,
}

impl MemorySource {
    /// Where a read from `at` starts: the video's IDR picture at or before it, and early enough for every other
    /// stream to start at or before it; the first item where there is none.
    fn start_for(items: &[Item], at: Tick) -> usize {
        let packets = || items.iter().enumerate().filter_map(|(i, item)| Some((i, item.packet()?)));
        let video = packets().any(|(_, p)| p.kind == PacketKind::Video);
        let mut start = if video {
            packets()
                .filter(|(_, p)| p.kind == PacketKind::Video && p.frame_type == FrameType::Idr && p.start.is_some_and(|s| s <= at))
                .map(|(i, _)| i)
                .next_back()
                .unwrap_or(0)
        } else {
            items.len()
        };
        let sound = packets()
            .filter(|(_, p)| p.kind == PacketKind::Sound && p.start.is_some_and(|s| s <= at))
            .map(|(i, _)| i)
            .next_back();
        if let Some(sound) = sound {
            start = start.min(sound);
        }
        if start == items.len() { 0 } else { start }
    }

    /// Each stream's parameters as they are before item `at`.
    fn params_before(&self, items: &[Item], at: usize) -> Vec<StreamParams> {
        let mut params = self.streams.clone();
        for item in items.iter().take(at) {
            if let Item::Params(p) = item {
                match params.iter_mut().find(|q| q.index == p.index) {
                    Some(q) => q.clone_from(p),
                    None => params.push((**p).clone()),
                }
            }
        }
        params
    }

    /// Note `params` as given.
    fn give(&mut self, params: &StreamParams) {
        if self.given.len() <= params.index {
            self.given.resize(params.index + 1, None);
        }
        if let Some(slot) = self.given.get_mut(params.index) {
            *slot = Some(params.clone());
        }
    }
}

impl Item {
    fn packet(&self) -> Option<&Stored> {
        match self {
            Self::Packet(p) => Some(p),
            Self::Params(_) => None,
        }
    }
}

impl PacketSource for MemorySource {
    fn streams(&self) -> &[StreamParams] {
        &self.streams
    }

    fn origin_ns(&self) -> i128 {
        self.packets.lock().origin_ns.unwrap_or(0)
    }

    fn length(&self) -> Option<Ticks> {
        self.packets.lock().end.map(|e| Ticks(e.0.max(0)))
    }

    fn seek(&mut self, at: Tick) -> Result<(), SourceError> {
        let (start, params) = {
            let kept = self.packets.lock();
            let start = Self::start_for(&kept.items, at);
            (start, self.params_before(&kept.items, start))
        };
        self.queued = params.into_iter().filter(|p| self.given.get(p.index).and_then(Option::as_ref) != Some(p)).collect();
        self.at = start;
        Ok(())
    }

    fn next(&mut self) -> Result<Next, SourceError> {
        if let Some(params) = self.queued.pop_front() {
            self.give(&params);
            return Ok(Next::Params(params));
        }
        let item = loop {
            let (item, ended) = {
                let kept = self.packets.lock();
                (kept.items.get(self.at).cloned(), kept.ended)
            };
            let Some(item) = item else {
                return Ok(if ended { Next::End } else { Next::Pending });
            };
            self.at += 1;
            match item {
                // parameters the reader has already, as after a seek past them
                Item::Params(params) if self.given.get(params.index).and_then(Option::as_ref) == Some(&*params) => {}
                item => break item,
            }
        };
        match item {
            Item::Params(params) => {
                self.give(&params);
                Ok(Next::Params(*params))
            }
            Item::Packet(p) => Ok(Next::Packet(HeldPacket {
                stream: p.stream,
                bytes: PacketBytes::new(SharedBytes(Arc::clone(&p.padded)))?,
                pts: p.pts,
                dts: p.dts,
                duration: p.duration,
                keyframe: p.keyframe,
                side_data: p.side_data.clone(),
            })),
        }
    }

    fn wait(&mut self, max: Duration) -> Result<(), SourceError> {
        let kept = self.packets.lock();
        if kept.ended || kept.items.len() > self.at {
            return Ok(());
        }
        let at = self.at;
        let _waited = self
            .packets
            .shared
            .grew
            .wait_timeout_while(kept, max, |k| !k.ended && k.items.len() <= at)
            .expect("a writer or reader of the packets panicked");
        Ok(())
    }

    fn name(&self) -> String {
        "packets in memory".to_owned()
    }
}
