//! Where encoders' packets go: to the caller, or into a file.

use std::path::{Path, PathBuf};

use eventfull_time::Tick;
use ffmpeg_next::{Packet, Rational, codec, encoder, format};

use super::{Encoded, Lane, Muxed};
use crate::error::{FfmpegError, ff};
use crate::params::{Ratio, StreamParams};

/// Where an encoder puts its codec's setup (H.264's SPS and PPS).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Setup {
    /// In the stream's parameters, `extradata`: MP4's way.
    #[default]
    Apart,
    /// In each keyframe: MPEG-TS's way.
    InKeyframes,
}

/// An encoded stream opening: its parameters, as an out gets them.
pub struct EncodedStream<'a> {
    pub(crate) codec: &'a codec::Parameters,
    pub(crate) params: &'a StreamParams,
}

impl EncodedStream<'_> {
    /// Its parameters as plain data.
    pub fn params(&self) -> &StreamParams {
        self.params
    }
}

/// A packet an encoder gave, as an out gets it.
pub struct EncodedPacket<'a> {
    pub(crate) packet: &'a Packet,
    pub(crate) time_base: Rational,
    pub(crate) start: Tick,
}

impl EncodedPacket<'_> {
    /// Where its frame starts on the media clock: the frame or slot the encoder took.
    pub fn start(&self) -> Tick {
        self.start
    }

    /// Its presentation timestamp in its stream's time base.
    pub fn pts(&self) -> Option<i64> {
        self.packet.pts()
    }

    /// Its decode timestamp in its stream's time base.
    pub fn dts(&self) -> Option<i64> {
        self.packet.dts()
    }

    /// How long it lasts in its stream's time base.
    pub fn duration(&self) -> i64 {
        self.packet.duration()
    }

    /// The time base of its timestamps and duration.
    pub fn time_base(&self) -> Ratio {
        self.time_base.into()
    }

    /// Whether a decoder can start from it.
    pub fn keyframe(&self) -> bool {
        self.packet.is_key()
    }

    /// Its bytes.
    pub fn data(&self) -> &[u8] {
        self.packet.data().unwrap_or_default()
    }
}

/// Where an encoder's stream goes: its parameters, then its packets in the encoder's order.
///
/// [`EncodedFile`] writes them into a file; a caller's out keeps them as it likes, as packets on a track.
pub trait PacketOut {
    /// An encoder is about to open: where its codec's setup goes.
    fn setup(&mut self) -> Result<Setup, FfmpegError> {
        Ok(Setup::Apart)
    }

    /// Take the stream's parameters: before its first packet, and again where an encoder restarted with others.
    fn stream(&mut self, stream: &EncodedStream<'_>) -> Result<(), FfmpegError>;

    /// Take a packet.
    fn packet(&mut self, packet: &EncodedPacket<'_>) -> Result<(), FfmpegError>;

    /// The stream ended: write what is left and close.
    fn finish(&mut self) -> Result<(), FfmpegError> {
        Ok(())
    }
}

/// Hand `encoded` to `out`.
pub(super) fn to_out(out: &mut impl PacketOut, encoded: Encoded<'_>) -> Result<(), FfmpegError> {
    match encoded {
        Encoded::Stream(s) => out.stream(&s),
        Encoded::Packet(p) => out.packet(&p),
    }
}

/// One encoded stream of a file: its lane and the parameters it opened with.
pub(super) struct FileStream {
    lane: Lane,
    params: StreamParams,
}

impl FileStream {
    /// Add `stream` to `muxed`, whose header is not written yet.
    pub(super) fn add(muxed: &mut Muxed, stream: &EncodedStream<'_>) -> Result<Self, FfmpegError> {
        let tb = Rational::from(stream.params.time_base);
        let mut out = muxed.output.add_stream(encoder::find(codec::Id::None)).map_err(ff("add a stream"))?;
        out.set_parameters(stream.codec.clone());
        out.set_time_base(tb);
        let lane = Lane { index: out.index(), tb, length: 0 };
        Ok(Self { lane, params: stream.params.clone() })
    }

    /// Take what an encoder gave: a packet, written as a copy the muxer takes, or its parameters again, refused
    /// where they changed, since a file's header holds one set.
    pub(super) fn take(&self, muxed: &mut Muxed, encoded: &Encoded<'_>) -> Result<(), FfmpegError> {
        match encoded {
            Encoded::Stream(s) if s.params == &self.params => Ok(()),
            Encoded::Stream(_) => Err(FfmpegError::BadOption { what: "restart" }),
            Encoded::Packet(p) => muxed.write(self.lane, &mut p.packet.clone()),
        }
    }
}

/// An encoder's one stream written into a file whose extension names the container.
///
/// The file is made when the encoder opens; a stream whose encoder never opens writes no file. A file holds one set
/// of parameters: a second, different one is refused.
pub struct EncodedFile {
    path: PathBuf,
    muxed: Option<Muxed>,
    /// Boxed: a stream's parameters are large, and a sink is moved around whole.
    stream: Option<Box<FileStream>>,
    finished: bool,
}

impl EncodedFile {
    /// A file at `path`, made when the encoder opens.
    pub fn new(path: &Path) -> Self {
        Self {
            path: path.to_owned(),
            muxed: None,
            stream: None,
            finished: false,
        }
    }

    /// The file, made where it is not yet.
    fn muxed(&mut self) -> Result<&mut Muxed, FfmpegError> {
        if self.muxed.is_none() {
            self.muxed = Some(Muxed::create(&self.path)?.0);
        }
        Ok(self.muxed.as_mut().expect("made above when missing"))
    }
}

impl PacketOut for EncodedFile {
    fn setup(&mut self) -> Result<Setup, FfmpegError> {
        let global = self.muxed()?.output.format().flags().contains(format::Flags::GLOBAL_HEADER);
        Ok(if global { Setup::Apart } else { Setup::InKeyframes })
    }

    fn stream(&mut self, stream: &EncodedStream<'_>) -> Result<(), FfmpegError> {
        if let Some(s) = self.stream.as_ref() {
            let muxed = self.muxed.as_mut().expect("a stream is added to a file");
            return s.take(muxed, &Encoded::Stream(EncodedStream { codec: stream.codec, params: stream.params }));
        }
        let muxed = self.muxed()?;
        let added = FileStream::add(muxed, stream)?;
        muxed.header()?;
        self.stream = Some(Box::new(added));
        Ok(())
    }

    fn packet(&mut self, packet: &EncodedPacket<'_>) -> Result<(), FfmpegError> {
        let (Some(muxed), Some(stream)) = (self.muxed.as_mut(), self.stream.as_ref()) else {
            return Err(FfmpegError::BadOption { what: "stream" });
        };
        let encoded = Encoded::Packet(EncodedPacket {
            packet: packet.packet,
            time_base: packet.time_base,
            start: packet.start,
        });
        stream.take(muxed, &encoded)
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        if std::mem::replace(&mut self.finished, true) {
            return Ok(());
        }
        match (self.muxed.as_mut(), self.stream.as_ref()) {
            (Some(muxed), Some(_)) => muxed.trailer(),
            _ => Ok(()),
        }
    }
}
