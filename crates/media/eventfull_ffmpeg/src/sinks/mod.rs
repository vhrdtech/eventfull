//! The pump's sinks: a remux, encoders, still pictures, raw video and raw sound; a file from a caller's packets.

mod edit;
mod filtered;
mod image;
mod mux;
mod out;
mod packet_mux;
mod place;
mod remux;
mod sound;
mod threaded;
mod video;

use std::path::Path;

use ffmpeg_next::{Codec, Dictionary, Packet, Rational, encoder, format};

use crate::error::{FfmpegError, ff};

pub use self::edit::SoundEdit;
pub use self::filtered::Filtered;
pub use self::image::{ImageOptions, ImageWriter, JpegFiles, Pick};
pub use self::mux::{Mux, MuxOptions};
pub use self::out::{EncodedFile, EncodedPacket, EncodedStream, PacketOut, Setup};
pub use self::packet_mux::{Copied, CopyOptions, CopyStart, CopyStreams, PacketMux};
pub use self::remux::Remux;
pub use self::sound::{RawFormat, RawSound, RawSoundFile, SampleOut, SoundEncoder, SoundEncoderOptions, to_s16};
pub use self::threaded::Threaded;
pub use self::video::{EncodeSize, FrameOut, RawFrame, RawVideo, RawVideoFile, VideoEncoder, VideoEncoderOptions};

/// What an encoder gives out: its stream's parameters, or a packet.
pub(crate) enum Encoded<'a> {
    Stream(EncodedStream<'a>),
    Packet(EncodedPacket<'a>),
}

/// Where an encoder of a sink gives out what it encoded.
pub(crate) type Emit<'e> = dyn FnMut(Encoded<'_>) -> Result<(), FfmpegError> + 'e;

/// An encoder of this FFmpeg build by its name: `libx264`, `h264_nvenc`, `flac`.
fn encoder_named(name: &str) -> Result<Codec, FfmpegError> {
    encoder::find_by_name(name).ok_or_else(|| FfmpegError::NoEncoder { name: name.to_owned() })
}

/// An encoder's options as FFmpeg takes them.
fn dictionary(options: &[(String, String)]) -> Dictionary<'static> {
    let mut dict = Dictionary::new();
    for (key, value) in options {
        dict.set(key, value);
    }
    dict
}

/// A file of encoded streams, its container named by the path's extension.
struct Muxed {
    output: format::context::Output,
}

/// One encoded stream of a [`Muxed`] file.
#[derive(Debug, Clone, Copy)]
struct Lane {
    /// The stream's index in the file.
    index: usize,
    /// The encoder's time base.
    tb: Rational,
    /// A packet's length in `tb` where the encoder gives none; 0 leaves it. Without it the container's edit list
    /// ends at the last frame's start, and the last frame is lost.
    length: i64,
}

impl Muxed {
    /// Create the file at `path`: whether its container wants the codec's headers apart (`GLOBAL_HEADER`).
    fn create(path: &Path) -> Result<(Self, bool), FfmpegError> {
        crate::source::init()?;
        let output = format::output(path).map_err(ff("create the file"))?;
        let global = output.format().flags().contains(format::Flags::GLOBAL_HEADER);
        Ok((Self { output }, global))
    }

    /// Write `packet` to `lane`, from the encoder's time base to the stream's.
    fn write(&mut self, lane: Lane, packet: &mut Packet) -> Result<(), FfmpegError> {
        let otb = self.output.stream(lane.index).map_or(lane.tb, |s| s.time_base());
        if packet.duration() == 0 {
            packet.set_duration(lane.length);
        }
        packet.set_stream(lane.index);
        packet.rescale_ts(lane.tb, otb);
        packet.write_interleaved(&mut self.output).map_err(ff("write the file"))
    }

    fn header(&mut self) -> Result<(), FfmpegError> {
        self.output.write_header().map(drop).map_err(ff("write the file's header"))
    }

    fn trailer(&mut self) -> Result<(), FfmpegError> {
        self.output.write_trailer().map_err(ff("finish the file"))
    }
}
