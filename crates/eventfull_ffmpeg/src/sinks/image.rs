//! Still pictures: frames as JPEG files named by their time.

use std::path::{Path, PathBuf};

use eventfull_time::Tick;
use ffmpeg_next::format::Pixel;
use ffmpeg_next::{Dictionary, Packet, Rational, codec, encoder};

use crate::error::{FfmpegError, ff, io};
use crate::filter::Convert;
use crate::pump::{DecodedVideo, FrameSink, Pumped};

/// The JPEG quantizer's range: 2 is the best, 31 the smallest.
const QUALITY: core::ops::RangeInclusive<u8> = 2..=31;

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

/// Frames as JPEG files at full size, each named by its start in ms of the media clock: `2000.jpg`.
///
/// Of frames in the same ms only the first is written.
pub struct ImageWriter {
    dir: PathBuf,
    options: ImageOptions,
    /// The conversion and the encoder, made for one size.
    jpeg: Option<((u32, u32), Convert, encoder::Video)>,
    times: Vec<Tick>,
    packet: Packet,
}

impl ImageWriter {
    /// Pictures into the directory `dir`, made where missing.
    pub fn create(dir: &Path, options: ImageOptions) -> Result<Self, FfmpegError> {
        crate::source::init()?;
        if !QUALITY.contains(&options.quality) {
            return Err(FfmpegError::BadOption { what: "quality" });
        }
        encoder::find(codec::Id::MJPEG).ok_or_else(|| FfmpegError::NoEncoder { name: "mjpeg".to_owned() })?;
        std::fs::create_dir_all(dir).map_err(io(dir))?;
        Ok(Self {
            dir: dir.to_owned(),
            options,
            jpeg: None,
            times: Vec::new(),
            packet: Packet::empty(),
        })
    }

    /// The starts of the frames written, in order.
    pub fn times(&self) -> &[Tick] {
        &self.times
    }

    /// The file of a frame starting at `t`.
    pub fn path_of(dir: &Path, t: Tick) -> PathBuf {
        dir.join(format!("{}.jpg", t.0.div_euclid(1_000_000)))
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
        enc.set_time_base(Rational::new(1, 1000));
        let mut options = Dictionary::new();
        let q = self.options.quality.to_string();
        options.set("qmin", &q);
        options.set("qmax", &q);
        enc.open_with(options).map_err(ff("open the JPEG encoder"))
    }
}

impl FrameSink for ImageWriter {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        let ms = frame.start().0.div_euclid(1_000_000);
        let picked = match self.options.pick {
            Pick::Keyframes => frame.keyframe(),
            Pick::Every => true,
        };
        if !picked || self.times.last().is_some_and(|l| l.0.div_euclid(1_000_000) >= ms) {
            return Ok(());
        }
        let size = (frame.width(), frame.height());
        if self.jpeg.as_ref().is_none_or(|(s, _, _)| *s != size) {
            self.jpeg = Some((size, Convert::new(Pixel::YUVJ420P, None, true), self.encoder(size)?));
        }
        let (_, convert, enc) = self.jpeg.as_mut().expect("made above when missing");
        let out = convert.run(frame.frame)?;
        out.set_pts(Some(ms));
        enc.send_frame(out).map_err(ff("encode a picture"))?;
        enc.receive_packet(&mut self.packet).map_err(ff("encode a picture"))?;
        let path = Self::path_of(&self.dir, frame.start());
        std::fs::write(&path, self.packet.data().unwrap_or_default()).map_err(io(&path))?;
        self.times.push(frame.start());
        Ok(())
    }

    fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
        Ok(())
    }
}
