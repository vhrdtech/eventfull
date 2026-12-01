//! Still pictures: frames as JPEG, each one MJPEG packet, to the caller or into files named by their time.

use std::path::{Path, PathBuf};

use eventfull_time::Tick;
use ffmpeg_next::format::Pixel;
use ffmpeg_next::{Dictionary, Packet, Rational, codec, encoder};

use super::out::{EncodedPacket, EncodedStream, PacketOut};
use crate::error::{FfmpegError, ff, io};
use crate::filter::Convert;
use crate::params::StreamParams;
use crate::pump::{DecodedVideo, FrameSink, PacketKind, Pumped};

/// The JPEG quantizer's range: 2 is the best, 31 the smallest.
const QUALITY: core::ops::RangeInclusive<u8> = 2..=31;

/// The time base of the pictures' packets: ms.
const TIME_BASE: (i32, i32) = (1, 1000);

/// Which frames become pictures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Pick {
    /// The source's keyframes.
    #[default]
    Keyframes,
    /// Every frame.
    Every,
}

/// How an image writer writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ImageOptions {
    /// Which frames.
    pub pick: Pick,
    /// The JPEG quantizer, 2 (best) to 31.
    pub quality: u8,
}

/// The JPEG encoder of one picture size, with its stream's parameters.
struct Jpeg {
    size: (u32, u32),
    convert: Convert,
    encoder: encoder::Video,
}

/// Frames as JPEG pictures at full size, each one MJPEG packet to an out, with the stream's parameters before the
/// first and again where the picture size changes.
///
/// Of frames in the same ms only the first is encoded.
pub struct ImageWriter<O = JpegFiles> {
    options: ImageOptions,
    /// The span of a read from a keyframe, ns of the media clock: frames starting in it are written.
    window: (i64, i64),
    jpeg: Option<Jpeg>,
    times: Vec<Tick>,
    packet: Packet,
    out: O,
}

impl ImageWriter {
    /// Pictures as files in the directory `dir`, made where missing.
    pub fn create(dir: &Path, options: ImageOptions) -> Result<Self, FfmpegError> {
        let files = JpegFiles::create(dir)?;
        Self::new(options, files)
    }
}

impl<O: PacketOut> ImageWriter<O> {
    /// Pictures to `out`.
    pub fn new(options: ImageOptions, out: O) -> Result<Self, FfmpegError> {
        crate::source::init()?;
        if !QUALITY.contains(&options.quality) {
            return Err(FfmpegError::BadOption { what: "quality" });
        }
        encoder::find(codec::Id::MJPEG).ok_or_else(|| FfmpegError::NoEncoder { name: "mjpeg".to_owned() })?;
        Ok(Self {
            options,
            window: (i64::MIN, i64::MAX),
            jpeg: None,
            times: Vec::new(),
            packet: Packet::empty(),
            out,
        })
    }

    /// The starts of the frames encoded, in order.
    pub fn times(&self) -> &[Tick] {
        &self.times
    }

    /// The out.
    pub fn out(&self) -> &O {
        &self.out
    }

    /// The out, the encoder dropped.
    pub fn into_out(self) -> O {
        self.out
    }

    /// A JPEG encoder of frames of `size` at the quality asked for.
    fn encoder(&self, size: (u32, u32)) -> Result<encoder::Video, FfmpegError> {
        let codec = encoder::find(codec::Id::MJPEG).ok_or_else(|| FfmpegError::NoEncoder { name: "mjpeg".to_owned() })?;
        let mut enc = codec::context::Context::new_with_codec(codec)
            .encoder()
            .video()
            .map_err(ff("make the JPEG encoder"))?;
        enc.set_width(size.0);
        enc.set_height(size.1);
        enc.set_format(Pixel::YUVJ420P);
        enc.set_time_base(Rational::new(TIME_BASE.0, TIME_BASE.1));
        let mut options = Dictionary::new();
        let q = self.options.quality.to_string();
        options.set("qmin", &q);
        options.set("qmax", &q);
        enc.open_with(options).map_err(ff("open the JPEG encoder"))
    }
}

impl<O: PacketOut> FrameSink for ImageWriter<O> {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        let ms = frame.start().0.div_euclid(1_000_000);
        let picked = match self.options.pick {
            Pick::Keyframes => frame.keyframe(),
            Pick::Every => true,
        };
        let inside = (self.window.0..self.window.1).contains(&frame.start().0);
        if !picked || !inside || self.times.last().is_some_and(|l| l.0.div_euclid(1_000_000) >= ms) {
            return Ok(());
        }
        let size = (frame.width(), frame.height());
        if self.jpeg.as_ref().is_none_or(|j| j.size != size) {
            let encoder = self.encoder(size)?;
            let tb = Rational::new(TIME_BASE.0, TIME_BASE.1);
            let codec = codec::Parameters::from(&encoder);
            let params = StreamParams::read(&codec, 0, PacketKind::Video, tb, Rational::new(0, 1));
            self.out.stream(&EncodedStream { codec: &codec, params: &params })?;
            self.jpeg = Some(Jpeg {
                size,
                convert: Convert::new(Pixel::YUVJ420P, None, true),
                encoder,
            });
        }
        let jpeg = self.jpeg.as_mut().expect("made above when missing");
        let out = jpeg.convert.run(frame.frame)?;
        out.set_pts(Some(ms));
        jpeg.encoder.send_frame(out).map_err(ff("encode a picture"))?;
        jpeg.encoder.receive_packet(&mut self.packet).map_err(ff("encode a picture"))?;
        let tb = Rational::new(TIME_BASE.0, TIME_BASE.1);
        self.out.packet(&EncodedPacket { packet: &self.packet, time_base: tb, start: frame.start() })?;
        self.times.push(frame.start());
        Ok(())
    }

    fn span(&mut self, from: Tick, end: Tick) -> Result<Tick, FfmpegError> {
        self.window = (from.0, end.0);
        Ok(end)
    }

    fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
        self.out.finish()
    }
}

/// JPEG pictures as files in a directory, each named by its start in ms of the media clock: `2000.jpg`.
pub struct JpegFiles {
    dir: PathBuf,
}

impl JpegFiles {
    /// Pictures into the directory `dir`, made where missing.
    pub fn create(dir: &Path) -> Result<Self, FfmpegError> {
        std::fs::create_dir_all(dir).map_err(io(dir))?;
        Ok(Self { dir: dir.to_owned() })
    }

    /// The file of a picture starting at `t`.
    pub fn path_of(dir: &Path, t: Tick) -> PathBuf {
        dir.join(format!("{}.jpg", t.0.div_euclid(1_000_000)))
    }
}

impl PacketOut for JpegFiles {
    fn stream(&mut self, _stream: &EncodedStream<'_>) -> Result<(), FfmpegError> {
        Ok(())
    }

    fn packet(&mut self, packet: &EncodedPacket<'_>) -> Result<(), FfmpegError> {
        let path = Self::path_of(&self.dir, packet.start());
        std::fs::write(&path, packet.data()).map_err(io(&path))
    }
}
