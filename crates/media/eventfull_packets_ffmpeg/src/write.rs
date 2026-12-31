//! Writing FFmpeg's packets onto packet tracks: [PacketTape] for a pump's streams, and [EncodedTape] for an encoder's.

use std::collections::BTreeMap;

use eventfull_core::PACKET_PADDING;
use eventfull_ffmpeg as ff;
use eventfull_packets::{PacketTrackError, PacketWriter, REORDER_FRAMES_MAX, ToPacket, ticks_of};
use eventfull_time::Tick;

use super::params::{frame_type, ratio, to_tape};

const _: () = assert!(PACKET_PADDING == ff::PACKET_PADDING, "the tape pads packets as FFmpeg reads them");
const _: () = assert!(REORDER_FRAMES_MAX == ff::REORDER_FRAMES_MAX, "a scan and the tape hold back as many frames");

/// A packet to write, from a demuxer ([`PacketIn::source`]) or an encoder ([`PacketIn::encoded`]): what
/// [`PacketWriter::push`] takes, in FFmpeg's plain data.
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
        let tick = |ts: Option<i64>| ts.map(|t| ticks_of(t, ratio(tb)).map(|d| Tick(d.0)).ok_or(PacketTrackError::Range)).transpose();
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

impl ToPacket for PacketIn<'_> {
    fn with_packet<R>(
        &self,
        f: impl FnOnce(&eventfull_packets::PacketIn<'_>) -> Result<R, PacketTrackError>,
    ) -> Result<R, PacketTrackError> {
        f(&eventfull_packets::PacketIn {
            params: &to_tape(self.params)?,
            origin_ns: self.origin_ns,
            pts: self.pts,
            dts: self.dts,
            duration: self.duration,
            decode_at: self.decode_at,
            frame: self.frame,
            keyframe: self.keyframe,
            frame_type: frame_type(self.frame_type),
            side_data: self.side_data.clone(),
            data: self.data,
        })
    }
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
