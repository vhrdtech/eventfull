//! Video sinks: an encoder into a file, and raw frames into a file.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use eventfull_picture::{FrameShape, PixelFormat, Step};
use eventfull_time::Tick;
use ffmpeg_next::format::Pixel;
use ffmpeg_next::{Rational, codec, encoder, frame};

use super::{Lane, Muxed, dictionary, encoder_named};
use crate::error::{FfmpegError, ff, io};
use crate::pump::{Cadence, DecodedVideo, FrameSink, Pumped};
use crate::video::frames::planes;

/// The size a video encoder writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum EncodeSize {
    /// The source's size, made even.
    #[default]
    Source,
    /// This width, made even; the height keeps the source's aspect, made even.
    Width(NonZeroU32),
    /// This size, made even.
    Exact {
        /// Width, pixels.
        width: NonZeroU32,
        /// Height, pixels.
        height: NonZeroU32,
    },
}

impl EncodeSize {
    /// The size for a source of `width` by `height`: each side even, at least 2.
    fn of(self, width: u32, height: u32) -> (u32, u32) {
        let even = |v: u32| (v & !1).max(2);
        match self {
            Self::Source => (even(width), even(height)),
            Self::Width(w) => {
                let h = u64::from(height) * u64::from(w.get()) / u64::from(width.max(1));
                (even(w.get()), even(u32::try_from(h).unwrap_or(u32::MAX)))
            }
            Self::Exact { width, height } => (even(width.get()), even(height.get())),
        }
    }
}

/// How a video encoder writes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VideoEncoderOptions {
    /// The encoder by its FFmpeg name: `libx264`, `h264_nvenc`, `h264_mf`.
    pub encoder: String,
    /// The encoder's own options: `("crf", "23")`, `("preset", "veryfast")`.
    pub options: Vec<(String, String)>,
    /// The size of its frames.
    pub size: EncodeSize,
    /// Every frame at its own time, or the frame on screen at each slot of a rate from tick 0.
    pub step: Step,
    /// A keyframe at least every this many frames; the encoder's default where `None`.
    pub gop: Option<NonZeroU32>,
}

/// A video encoder: the frames into a file whose extension names the container, in I420.
///
/// The encoder opens at the first frame, which gives the source's size; a video without frames writes no file.
pub struct VideoEncoder {
    path: PathBuf,
    options: VideoEncoderOptions,
    open: Option<(Muxed, VideoPart)>,
    finished: bool,
}

impl VideoEncoder {
    /// An encoder into `path`; the encoder is checked now.
    pub fn create(path: &Path, options: VideoEncoderOptions) -> Result<Self, FfmpegError> {
        crate::source::init()?;
        VideoPart::check(&options)?;
        Ok(Self { path: path.to_owned(), options, open: None, finished: false })
    }

    /// Frames written: slots at a rate, frames at every frame.
    pub fn frames(&self) -> u64 {
        self.open.as_ref().map_or(0, |(_, v)| v.frames())
    }
}

impl FrameSink for VideoEncoder {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        if self.open.is_none() {
            let (mut muxed, global) = Muxed::create(&self.path)?;
            let part = VideoPart::open(&self.options, frame, &mut muxed, global)?;
            muxed.header()?;
            self.open = Some((muxed, part));
        }
        let (muxed, part) = self.open.as_mut().expect("opened above when missing");
        part.video(frame, muxed)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        if std::mem::replace(&mut self.finished, true) {
            return Ok(());
        }
        let Some((muxed, part)) = self.open.as_mut() else {
            return Ok(());
        };
        part.finish(pumped.video_end, muxed)?;
        muxed.trailer()
    }
}

/// A video encoder writing one stream of a file: a [`VideoEncoder`]'s, or a [`Mux`](super::Mux)'s.
pub(super) struct VideoPart {
    encoder: encoder::Video,
    cadence: Cadence,
    lane: Lane,
    every: bool,
}

impl VideoPart {
    /// Check that this FFmpeg build has the encoder and that the options fit it.
    pub(super) fn check(options: &VideoEncoderOptions) -> Result<(), FfmpegError> {
        encoder_named(&options.encoder)?;
        if let Step::Rate(rate) = options.step {
            i32::try_from(rate.num.get()).map_err(|_too_large| FfmpegError::BadOption { what: "step" })?;
            i32::try_from(rate.den.get()).map_err(|_too_large| FfmpegError::BadOption { what: "step" })?;
        }
        Ok(())
    }

    /// Open the encoder for frames like `frame` and add its stream to `muxed`, whose header is not written yet.
    pub(super) fn open(o: &VideoEncoderOptions, frame: &DecodedVideo<'_>, muxed: &mut Muxed, global: bool) -> Result<Self, FfmpegError> {
        let codec = encoder_named(&o.encoder)?;
        let (width, height) = o.size.of(frame.width(), frame.height());
        let (tb, rate) = match o.step {
            Step::Rate(r) => {
                let (num, den) = (r.num.get().cast_signed(), r.den.get().cast_signed());
                (Rational::new(den, num), Some(Rational::new(num, den)))
            }
            Step::Every => (
                Rational::new(1, 1_000_000),
                frame.frame_rate().map(|r| Rational::new(r.num.get().cast_signed(), r.den.get().cast_signed())),
            ),
        };
        let mut enc = codec::context::Context::new_with_codec(codec)
            .encoder()
            .video()
            .map_err(ff("make the video encoder"))?;
        enc.set_width(width);
        enc.set_height(height);
        enc.set_format(Pixel::YUV420P);
        enc.set_time_base(tb);
        enc.set_frame_rate(rate);
        if let Some(gop) = o.gop {
            enc.set_gop(gop.get());
        }
        if global {
            enc.set_flags(codec::Flags::GLOBAL_HEADER);
        }
        let encoder = enc.open_with(dictionary(&o.options)).map_err(ff("open the video encoder"))?;
        // a slot of the rate, or a frame of the source's rate in µs
        let length = match (o.step, rate) {
            (Step::Rate(_), _) => 1,
            (Step::Every, Some(r)) => i64::from(r.denominator()) * 1_000_000 / i64::from(r.numerator().max(1)),
            (Step::Every, None) => 0,
        };
        let mut stream = muxed.output.add_stream(codec).map_err(ff("add the video stream"))?;
        stream.set_parameters(&encoder);
        stream.set_time_base(tb);
        let lane = Lane { index: stream.index(), tb, length };
        let w = NonZeroU32::new(width).expect("at least 2");
        let h = NonZeroU32::new(height).expect("at least 2");
        let shape = FrameShape::Scaled { width: w, height: h, format: PixelFormat::I420 };
        Ok(Self {
            encoder,
            cadence: Cadence::new(shape, o.step),
            lane,
            every: o.step == Step::Every,
        })
    }

    /// Frames written: slots at a rate, frames at every frame.
    pub(super) fn frames(&self) -> u64 {
        self.cadence.count()
    }

    /// Take `frame`, writing what is due into `muxed`.
    pub(super) fn video(&mut self, frame: &DecodedVideo<'_>, muxed: &mut Muxed) -> Result<(), FfmpegError> {
        let Self { encoder, cadence, lane, every } = self;
        cadence.frame(frame, |out, i, at| encode(muxed, *lane, encoder, *every, out, i, at))
    }

    /// The video ended at `end`: write the slots due and what the encoder holds.
    pub(super) fn finish(&mut self, end: Option<Tick>, muxed: &mut Muxed) -> Result<(), FfmpegError> {
        let Self { encoder, cadence, lane, every } = self;
        cadence.finish(end, |out, i, at| encode(muxed, *lane, encoder, *every, out, i, at))?;
        encoder.send_eof().map_err(ff("encode the video"))?;
        muxed.drain(*lane, |p| encoder.receive_packet(p).is_ok())
    }
}

/// Encode `out`, slot or frame `i` at `at`, into `lane` of `muxed`.
fn encode(
    muxed: &mut Muxed,
    lane: Lane,
    encoder: &mut encoder::Video,
    every: bool,
    out: &mut frame::Video,
    i: u64,
    at: Tick,
) -> Result<(), FfmpegError> {
    let pts = if every {
        at.0.div_euclid(1_000)
    } else {
        i64::try_from(i).unwrap_or(i64::MAX)
    };
    out.set_pts(Some(pts));
    out.set_kind(ffmpeg_next::picture::Type::None);
    encoder.send_frame(out).map_err(ff("encode the video"))?;
    muxed.drain(lane, |p| encoder.receive_packet(p).is_ok())
}

/// Raw frames into a file: each frame's planes in order, rows packed, frames after frames.
///
/// A gray frame of 64 by 36 is 2304 bytes; frame `i` at a rate is the frame on screen at slot `i`.
pub struct RawVideo {
    path: PathBuf,
    file: BufWriter<File>,
    cadence: Cadence,
}

impl RawVideo {
    /// Raw frames of `shape` into `path`, every frame or at a rate as `step` says.
    pub fn create(path: &Path, shape: FrameShape, step: Step) -> Result<Self, FfmpegError> {
        crate::source::init()?;
        let file = BufWriter::new(File::create(path).map_err(io(path))?);
        Ok(Self { path: path.to_owned(), file, cadence: Cadence::new(shape, step) })
    }

    /// Frames written.
    pub fn frames(&self) -> u64 {
        self.cadence.count()
    }
}

/// Write the planes of `out`, laid out as `format`, rows packed.
fn write_planes(file: &mut BufWriter<File>, path: &Path, out: &frame::Video, format: PixelFormat) -> Result<(), FfmpegError> {
    for plane in planes(out, format) {
        for y in 0..plane.rows {
            file.write_all(plane.row(y).unwrap_or_default()).map_err(io(path))?;
        }
    }
    Ok(())
}

impl FrameSink for RawVideo {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        let format = self.cadence.format();
        let Self { path, file, cadence } = self;
        cadence.frame(frame, |out, _, _| write_planes(file, path, out, format))
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        let format = self.cadence.format();
        let Self { path, file, cadence } = self;
        cadence.finish(pumped.video_end, |out, _, _| write_planes(file, path, out, format))?;
        file.flush().map_err(io(path))
    }
}
