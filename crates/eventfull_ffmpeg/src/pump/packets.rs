//! Each stream's parameters while a pump reads, its packets' frame types, and the reports of a change to the
//! packet sinks.

use ffmpeg_next::{Packet, media};

use super::{PacketKind, PacketSink, SourcePacket};
use crate::error::FfmpegError;
use crate::nal::Nals;
use crate::params::{Fingerprint, StreamParams, fingerprint, set_picture};
use crate::parse::Parser;
use crate::source::Input;

/// What a packet holds, as the codec's parser and its headers tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FrameType {
    /// A picture a decode can start at and give every frame on from there: H.264's IDR, HEVC's IDR and BLA without
    /// skipped leading pictures, the keyframes of other codecs.
    Idr,
    /// A picture coded alone that is not an [`Idr`](Self::Idr): a recovery point, whose leading pictures may refer
    /// to frames before it, or an I-picture inside a group.
    I,
    /// A picture predicted from earlier ones.
    P,
    /// A picture predicted from earlier and later ones.
    B,
    /// A picture whose type the parser does not tell.
    Unknown,
    /// Sound.
    Sound,
    /// Neither a picture nor sound: timed metadata, subtitles.
    Other,
}

/// FFmpeg's picture types, as its parsers set them.
const PICTURE_I: i32 = 1;
const PICTURE_P: i32 = 2;
const PICTURE_B: i32 = 3;
// spirit-level: allow(C0033) S is FFmpeg's picture type S (an MPEG-4 sprite picture), not seconds
const PICTURE_S: i32 = 4;
const PICTURE_SI: i32 = 5;
const PICTURE_SP: i32 = 6;
const PICTURE_BI: i32 = 7;

/// One stream of a pump's file while it reads.
struct Stream {
    params: StreamParams,
    /// The container's parameters as last read.
    container: Fingerprint,
    /// The picture's size the parameters give.
    size: (i32, i32),
    parser: Option<Parser>,
    nals: Option<Nals>,
    /// The packet sinks have the parameters.
    reported: bool,
}

/// Every stream of a pump's file, as its packets show them.
pub(crate) struct Streams {
    streams: Vec<Option<Stream>>,
}

impl Streams {
    /// The streams of `input` as it opened.
    pub(crate) fn new(input: &Input) -> Self {
        let mut streams = Self { streams: Vec::new() };
        for index in 0..input.stream_count() {
            streams.read(input, index, None);
        }
        streams
    }

    /// The parameters of each stream known, by index.
    pub(crate) fn params(&self) -> impl Iterator<Item = &StreamParams> {
        self.streams.iter().flatten().map(|s| &s.params)
    }

    /// Whether `packet` holds a picture a decode can start at and give every frame on from there: an IDR where the
    /// codec has them, else a keyframe.
    pub(crate) fn starts_decode(&self, packet: &Packet) -> bool {
        match self.streams.get(packet.stream()).and_then(Option::as_ref).and_then(|s| s.nals) {
            Some(nals) => nals.idr(packet.data().unwrap_or_default()),
            None => packet.is_key(),
        }
    }

    /// Read stream `index`'s parameters anew, the picture's size and format as `parsed` gives them where it does.
    fn read(&mut self, input: &Input, index: usize, parsed: Option<(i32, i32, i32)>) {
        let Some(container) = input.parameters(index) else {
            return;
        };
        let mut params = container.clone();
        if let Some((width, height, format)) = parsed {
            set_picture(&mut params, width, height, format);
        }
        let kind = kind_of(input, index);
        let plain = StreamParams::read(&params, index, kind, input.time_base(index), input.frame_rate(index));
        let size = plain.video().map_or((0, 0), |v| (v.width.cast_signed(), v.height.cast_signed()));
        let nals = Nals::of(&plain.codec, &plain.extradata);
        let old = self.streams.get_mut(index).and_then(Option::take);
        let parser = match old {
            Some(old) if old.params.codec == plain.codec && old.params.extradata == plain.extradata => old.parser,
            _ => (params.medium() == media::Type::Video).then(|| Parser::new(&params)).flatten(),
        };
        let state = Stream {
            params: plain,
            container: fingerprint(&container),
            size,
            parser,
            nals,
            reported: false,
        };
        if self.streams.len() <= index {
            self.streams.resize_with(index + 1, || None);
        }
        if let Some(slot) = self.streams.get_mut(index) {
            *slot = Some(state);
        }
    }

    /// Give `packet` to every sink, its stream's parameters before it where they are new or changed.
    ///
    /// A change shows in the container's parameters, or in a picture size the codec's parser reads from the
    /// packet's headers, as an H.264 stream's new SPS gives it.
    pub(crate) fn give(&mut self, input: &Input, packet: &Packet, sinks: &mut [&mut dyn PacketSink]) -> Result<(), FfmpegError> {
        let index = packet.stream();
        let Some(container) = input.parameters(index) else {
            return Ok(());
        };
        let data = packet.data().unwrap_or_default();
        let known = self.streams.get_mut(index).and_then(Option::as_mut);
        let (changed, picture) = match known {
            None => (true, None),
            Some(s) => {
                let picture = s.parser.as_mut().and_then(|p| p.parse(data));
                let resized = picture.is_some_and(|p| (p.width > 0 && p.width != s.size.0) || (p.height > 0 && p.height != s.size.1));
                (!s.container.matches(&container) || resized, picture)
            }
        };
        if changed {
            self.read(input, index, picture.filter(|p| p.width > 0 && p.height > 0).map(|p| (p.width, p.height, p.format)));
        }
        let Some(stream) = self.streams.get_mut(index).and_then(Option::as_mut) else {
            return Ok(());
        };
        if !stream.reported {
            for sink in sinks.iter_mut() {
                sink.stream(&stream.params)?;
            }
            stream.reported = true;
        }
        let frame_type = match stream.params.video() {
            Some(_) => {
                let picture = picture.map_or(0, |p| p.picture);
                frame_type(stream.nals, picture, packet.is_key(), data)
            }
            None if stream.params.sound().is_some() => FrameType::Sound,
            None => FrameType::Other,
        };
        let source = SourcePacket {
            packet,
            kind: kind_of(input, index),
            start: packet.pts().map(|p| eventfull_time::Tick(input.clock.at(p, input.time_base(index)))),
            clock: input.clock,
            frame_type,
            params: &stream.params,
        };
        for sink in sinks.iter_mut() {
            sink.packet(&source)?;
        }
        Ok(())
    }
}

/// Which stream `index` of `input` is.
fn kind_of(input: &Input, index: usize) -> PacketKind {
    match index {
        i if Some(i) == input.video => PacketKind::Video,
        i if Some(i) == input.audio => PacketKind::Sound,
        i => PacketKind::Other(i),
    }
}

/// The type of a picture packet: an IDR by its units where the codec has them, else by its keyframe flag; else as
/// the parser read its `picture` type.
fn frame_type(nals: Option<Nals>, picture: i32, key: bool, data: &[u8]) -> FrameType {
    let idr = match nals {
        Some(nals) => nals.idr(data),
        None => key,
    };
    if idr {
        return FrameType::Idr;
    }
    match picture {
        PICTURE_I | PICTURE_SI => FrameType::I,
        PICTURE_P | PICTURE_SP | PICTURE_S => FrameType::P,
        PICTURE_B | PICTURE_BI => FrameType::B,
        _ if key => FrameType::I,
        _ => FrameType::Unknown,
    }
}
