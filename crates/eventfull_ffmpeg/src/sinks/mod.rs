//! The pump's sinks: a remux, encoders, still pictures, raw video and raw sound.

mod edit;
mod filtered;
mod image;
mod mux;
mod remux;
mod sound;
mod threaded;
mod video;

use std::path::Path;

use ffmpeg_next::{Codec, Dictionary, Packet, Rational, encoder, format};

use crate::error::{FfmpegError, ff};

pub use self::edit::SoundEdit;
pub use self::filtered::Filtered;
pub use self::image::{ImageOptions, ImageWriter, Pick};
pub use self::mux::{Mux, MuxOptions};
pub use self::remux::Remux;
pub use self::sound::{RawFormat, RawSound, SoundEncoder, SoundEncoderOptions};
pub use self::threaded::Threaded;
pub use self::video::{EncodeSize, RawVideo, VideoEncoder, VideoEncoderOptions};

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

    /// Write every packet `receive` gives to `lane`, from the encoder's time base to the stream's.
    fn drain(&mut self, lane: Lane, mut receive: impl FnMut(&mut Packet) -> bool) -> Result<(), FfmpegError> {
        let otb = self.output.stream(lane.index).map_or(lane.tb, |s| s.time_base());
        let mut packet = Packet::empty();
        while receive(&mut packet) {
            if packet.duration() == 0 {
                packet.set_duration(lane.length);
            }
            packet.set_stream(lane.index);
            packet.rescale_ts(lane.tb, otb);
            packet.write_interleaved(&mut self.output).map_err(ff("write the file"))?;
        }
        Ok(())
    }

    fn header(&mut self) -> Result<(), FfmpegError> {
        self.output.write_header().map(drop).map_err(ff("write the file's header"))
    }

    fn trailer(&mut self) -> Result<(), FfmpegError> {
        self.output.write_trailer().map_err(ff("finish the file"))
    }
}
