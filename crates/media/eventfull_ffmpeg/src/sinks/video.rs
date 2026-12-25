//! Video sinks: an encoder's packets, and raw frames, to the caller or into a file.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::num::NonZeroU32;
use std::path::{Path, PathBuf};

use eventfull_picture::{FrameShape, PixelFormat, Step};
use eventfull_time::{Tick, Ticks};
use ffmpeg_next::format::Pixel;
use ffmpeg_next::{Packet, Rational, codec, encoder, frame};

use super::out::to_out;
use super::out::{EncodedFile, EncodedPacket, EncodedStream, PacketOut, Setup};
use super::{Encoded, dictionary, encoder_named};
use crate::PlaneRef;
use crate::error::{FfmpegError, ff, io};
use crate::params::StreamParams;
use crate::pump::{Cadence, DecodedVideo, FrameSink, PacketKind, Pumped};
use crate::source::NS_PER_S;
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
    /// The encoder by its FFmpeg name: `libx264`, `libsvtav1`, `h264_nvenc`.
    pub encoder: String,
    /// The encoder's own options: `("crf", "23")`, `("preset", "veryfast")`, `("threads", "1")`.
    pub options: Vec<(String, String)>,
    /// The size of its frames.
    pub size: EncodeSize,
    /// Every frame at its own time, or the frame on screen at each slot of a rate from tick 0.
    pub step: Step,
    /// A keyframe at least every this many frames; the encoder's default where `None`.
    pub gop: Option<NonZeroU32>,
    /// A fresh encoder at every multiple of this length on the media clock, from tick 0: each stretch is encoded
    /// alone, so its packets are the same whatever was encoded before it, with a deterministic encoder (x264 on one
    /// thread). `None` keeps one encoder throughout. In a span of a read from a keyframe it encodes the stretches
    /// that start in the span, each whole.
    pub restart: Option<Ticks>,
}

/// A video encoder: the frames, in I420, encoded into packets that go to an out.
///
/// The encoder opens at the first frame, which gives the source's size; a video without frames opens none. A
/// restart keeps that size.
pub struct VideoEncoder<O = EncodedFile> {
    options: VideoEncoderOptions,
    open: Option<VideoPart>,
    /// The span of a read from a keyframe, for the encoder once it opens.
    span: Option<(Tick, Tick)>,
    out: O,
    finished: bool,
}

impl VideoEncoder {
    /// An encoder into the file at `path`, whose extension names the container; the encoder is checked now.
    pub fn create(path: &Path, options: VideoEncoderOptions) -> Result<Self, FfmpegError> {
        Self::new(options, EncodedFile::new(path))
    }
}

impl<O: PacketOut> VideoEncoder<O> {
    /// An encoder whose packets go to `out`; the encoder is checked now.
    pub fn new(options: VideoEncoderOptions, out: O) -> Result<Self, FfmpegError> {
        crate::source::init()?;
        VideoPart::check(&options)?;
        Ok(Self { options, open: None, span: None, out, finished: false })
    }

    /// Frames encoded: slots at a rate, frames at every frame.
    pub fn frames(&self) -> u64 {
        self.open.as_ref().map_or(0, VideoPart::frames)
    }

    /// The out.
    pub fn out(&self) -> &O {
        &self.out
    }

    /// The out, the encoder dropped.
    pub fn into_out(self) -> O {
        self.out
    }
}

impl<O: PacketOut> FrameSink for VideoEncoder<O> {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        let Self { options, open, out, span, .. } = self;
        if open.is_none() {
            let setup = out.setup()?;
            let mut part = VideoPart::open(options, frame, setup, &mut |e| to_out(out, e))?;
            if let Some((from, end)) = *span {
                part.span(from, end);
            }
            *open = Some(part);
        }
        let part = open.as_mut().expect("opened above when missing");
        part.video(frame, &mut |e| to_out(out, e))
    }

    fn span(&mut self, from: Tick, end: Tick) -> Result<Tick, FfmpegError> {
        self.span = Some((from, end));
        if let Some(part) = self.open.as_mut() {
            part.span(from, end);
        }
        Ok(stretches(self.options.restart, from, end).1)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        if std::mem::replace(&mut self.finished, true) {
            return Ok(());
        }
        let Self { open, out, .. } = self;
        if let Some(part) = open.as_mut() {
            part.finish(pumped.video_end, &mut |e| to_out(out, e))?;
        }
        out.finish()
    }
}

/// An encoder of one stream with what it needs to start again: a [`VideoEncoder`]'s, or a [`Mux`](super::Mux)'s.
struct Encoding {
    options: VideoEncoderOptions,
    setup: Setup,
    size: (u32, u32),
    rate: Option<Rational>,
    encoder: encoder::Video,
    codec: codec::Parameters,
    params: StreamParams,
    tb: Rational,
    /// A packet's length in `tb` where the encoder gives none; 0 leaves it. Without it a container's edit list
    /// ends at the last frame's start, and the last frame is lost.
    length: i64,
    every: bool,
    /// The start on the media clock of each frame sent and not yet out, by its pts.
    ticks: Vec<(i64, Tick)>,
    /// Where the next restart is due, ns of the media clock.
    restart_at: Option<i64>,
    /// Frames sent to this encoder.
    sent: u64,
}

impl Encoding {
    /// A new encoder for the options, its time base and frame rate.
    fn encoder(o: &VideoEncoderOptions, size: (u32, u32), setup: Setup, rate: Option<Rational>) -> Result<encoder::Video, FfmpegError> {
        let codec = encoder_named(&o.encoder)?;
        let mut enc = codec::context::Context::new_with_codec(codec)
            .encoder()
            .video()
            .map_err(ff("make the video encoder"))?;
        enc.set_width(size.0);
        enc.set_height(size.1);
        enc.set_format(Pixel::YUV420P);
        enc.set_time_base(time_base(o.step, rate));
        enc.set_frame_rate(rate);
        if let Some(gop) = o.gop {
            enc.set_gop(gop.get());
        }
        if setup == Setup::Apart {
            enc.set_flags(codec::Flags::GLOBAL_HEADER);
        }
        enc.open_with(dictionary(&o.options)).map_err(ff("open the video encoder"))
    }

    /// Send `out`, slot or frame `i` at `at`, to the encoder, restarting it first where a restart is due.
    fn encode(&mut self, out: &mut frame::Video, i: u64, at: Tick, emit: &mut super::Emit<'_>) -> Result<(), FfmpegError> {
        if let Some(period) = self.options.restart.map(|p| p.0) {
            if self.restart_at.is_some_and(|r| at.0 >= r) && self.sent > 0 {
                self.restart(emit)?;
            }
            if self.restart_at.is_none_or(|r| at.0 >= r) {
                self.restart_at = Some(at.0.div_euclid(period).saturating_add(1).saturating_mul(period));
            }
        }
        let pts = if self.every {
            at.0.div_euclid(1_000)
        } else {
            i64::try_from(i).unwrap_or(i64::MAX)
        };
        out.set_pts(Some(pts));
        out.set_kind(ffmpeg_next::picture::Type::None);
        self.encoder.send_frame(out).map_err(ff("encode the video"))?;
        self.ticks.push((pts, at));
        self.sent += 1;
        self.drain(emit)
    }

    /// Flush the encoder and open a fresh one; its parameters go out where they differ.
    fn restart(&mut self, emit: &mut super::Emit<'_>) -> Result<(), FfmpegError> {
        self.flush(emit)?;
        self.encoder = Self::encoder(&self.options, self.size, self.setup, self.rate)?;
        self.sent = 0;
        let codec = codec::Parameters::from(&self.encoder);
        let params = StreamParams::read(&codec, 0, PacketKind::Video, self.tb, Rational::new(0, 1));
        if params != self.params {
            emit(Encoded::Stream(EncodedStream { codec: &codec, params: &params }))?;
        }
        (self.codec, self.params) = (codec, params);
        Ok(())
    }

    /// Send the encoder its end and give out what it holds.
    fn flush(&mut self, emit: &mut super::Emit<'_>) -> Result<(), FfmpegError> {
        self.encoder.send_eof().map_err(ff("encode the video"))?;
        self.drain(emit)
    }

    /// Give out every packet the encoder has ready, each with its frame's start.
    fn drain(&mut self, emit: &mut super::Emit<'_>) -> Result<(), FfmpegError> {
        let mut packet = Packet::empty();
        while self.encoder.receive_packet(&mut packet).is_ok() {
            if packet.duration() == 0 {
                packet.set_duration(self.length);
            }
            let pts = packet.pts();
            let start = match self.ticks.iter().position(|(p, _)| Some(*p) == pts) {
                Some(k) => self.ticks.swap_remove(k).1,
                None => Tick(pts.map_or(0, |p| ticks_of(p, self.tb))),
            };
            emit(Encoded::Packet(EncodedPacket { packet: &packet, time_base: self.tb, start }))?;
        }
        Ok(())
    }
}

/// The time base of an encoder at `step`: a slot of the rate, else µs.
fn time_base(step: Step, rate: Option<Rational>) -> Rational {
    match (step, rate) {
        (Step::Rate(_), Some(r)) => Rational::new(r.denominator(), r.numerator()),
        _ => Rational::new(1, 1_000_000),
    }
}

/// Ns of the media clock at `ts` of time base `tb`.
fn ticks_of(ts: i64, tb: Rational) -> i64 {
    let ns = i128::from(ts) * i128::from(tb.numerator()) * NS_PER_S / i128::from(tb.denominator().max(1));
    i64::try_from(ns).unwrap_or(if ns < 0 { i64::MIN } else { i64::MAX })
}

/// The frames a span of a read from a keyframe encodes: from `from` to `end`, or with a `restart` the stretches
/// that start there, from the first multiple of it at or after `from` to the first at or after `end`.
pub(super) fn stretches(restart: Option<Ticks>, from: Tick, end: Tick) -> (Tick, Tick) {
    let up = |t: i64, period: i64| t.div_euclid(period).saturating_add(i64::from(t.rem_euclid(period) != 0)).saturating_mul(period);
    match restart.map(|r| r.0).filter(|p| *p > 0) {
        Some(period) => (Tick(up(from.0, period)), Tick(up(end.0, period))),
        None => (from, end),
    }
}

/// A video encoder writing one stream: a [`VideoEncoder`]'s, or a [`Mux`](super::Mux)'s.
pub(super) struct VideoPart {
    encoding: Encoding,
    cadence: Cadence,
}

impl VideoPart {
    /// Check that this FFmpeg build has the encoder and that the options fit it.
    pub(super) fn check(options: &VideoEncoderOptions) -> Result<(), FfmpegError> {
        encoder_named(&options.encoder)?;
        if let Step::Rate(rate) = options.step {
            i32::try_from(rate.num.get()).map_err(|_too_large| FfmpegError::BadOption { what: "step" })?;
            i32::try_from(rate.den.get()).map_err(|_too_large| FfmpegError::BadOption { what: "step" })?;
        }
        if options.restart.is_some_and(|r| r.0 <= 0) {
            return Err(FfmpegError::BadOption { what: "restart" });
        }
        Ok(())
    }

    /// Open the encoder for frames like `frame`, its setup where `setup` says; its parameters go out.
    pub(super) fn open(
        o: &VideoEncoderOptions,
        frame: &DecodedVideo<'_>,
        setup: Setup,
        emit: &mut super::Emit<'_>,
    ) -> Result<Self, FfmpegError> {
        let size = o.size.of(frame.width(), frame.height());
        let rate = match o.step {
            Step::Rate(r) => Some(Rational::new(r.num.get().cast_signed(), r.den.get().cast_signed())),
            Step::Every => frame.frame_rate().map(|r| Rational::new(r.num.get().cast_signed(), r.den.get().cast_signed())),
        };
        let encoder = Encoding::encoder(o, size, setup, rate)?;
        let tb = time_base(o.step, rate);
        // a slot of the rate, or a frame of the source's rate in µs
        let length = match (o.step, rate) {
            (Step::Rate(_), _) => 1,
            (Step::Every, Some(r)) => i64::from(r.denominator()) * 1_000_000 / i64::from(r.numerator().max(1)),
            (Step::Every, None) => 0,
        };
        let codec = codec::Parameters::from(&encoder);
        let params = StreamParams::read(&codec, 0, PacketKind::Video, tb, Rational::new(0, 1));
        emit(Encoded::Stream(EncodedStream { codec: &codec, params: &params }))?;
        let w = NonZeroU32::new(size.0).expect("at least 2");
        let h = NonZeroU32::new(size.1).expect("at least 2");
        let shape = FrameShape::Scaled { width: w, height: h, format: PixelFormat::I420 };
        let encoding = Encoding {
            options: o.clone(),
            setup,
            size,
            rate,
            encoder,
            codec,
            params,
            tb,
            length,
            every: o.step == Step::Every,
            ticks: Vec::new(),
            restart_at: None,
            sent: 0,
        };
        Ok(Self { encoding, cadence: Cadence::new(shape, o.step) })
    }

    /// Frames encoded: slots at a rate, frames at every frame.
    pub(super) fn frames(&self) -> u64 {
        self.cadence.count()
    }

    /// Encode only the frames of the span from `from` to `end`: see [`stretches`].
    pub(super) fn span(&mut self, from: Tick, end: Tick) {
        let (from, end) = stretches(self.encoding.options.restart, from, end);
        self.cadence.span(from, end);
    }

    /// Take `frame`, encoding what is due.
    pub(super) fn video(&mut self, frame: &DecodedVideo<'_>, emit: &mut super::Emit<'_>) -> Result<(), FfmpegError> {
        let Self { encoding, cadence } = self;
        cadence.frame(frame, |out, i, at| encoding.encode(out, i, at, emit))
    }

    /// The video ended at `end`: encode the slots due and give out what the encoder holds.
    pub(super) fn finish(&mut self, end: Option<Tick>, emit: &mut super::Emit<'_>) -> Result<(), FfmpegError> {
        let Self { encoding, cadence } = self;
        cadence.finish(end, |out, i, at| encoding.encode(out, i, at, emit))?;
        encoding.flush(emit)
    }
}

/// A frame of a [`RawVideo`], converted to its shape, as its out gets it.
pub struct RawFrame<'a> {
    frame: &'a frame::Video,
    format: PixelFormat,
    index: u64,
    start: Tick,
}

impl RawFrame<'_> {
    /// Its number: the slot at a rate, counted from tick 0, else the frame's count from the first given.
    pub fn index(&self) -> u64 {
        self.index
    }

    /// Its start on the media clock: the slot's tick at a rate, else the frame's start.
    pub fn start(&self) -> Tick {
        self.start
    }

    /// Its pixel format.
    pub fn format(&self) -> PixelFormat {
        self.format
    }

    /// Width, pixels.
    pub fn width(&self) -> u32 {
        self.frame.width()
    }

    /// Height, pixels.
    pub fn height(&self) -> u32 {
        self.frame.height()
    }

    /// Its planes, borrowed.
    pub fn planes(&self) -> Vec<PlaneRef<'_>> {
        planes(self.frame, self.format)
    }

    /// Its rows plane after plane, each row's samples only: the frame packed, a gray 64 by 36 frame in 2304 bytes.
    pub fn rows(&self) -> impl Iterator<Item = &[u8]> {
        self.planes().into_iter().flat_map(|plane| (0..plane.rows).filter_map(move |y| plane.row(y)))
    }
}

/// Where a [`RawVideo`]'s frames go.
pub trait FrameOut {
    /// Take a frame.
    fn frame(&mut self, frame: &RawFrame<'_>) -> Result<(), FfmpegError>;

    /// The video ended: write what is left and close.
    fn finish(&mut self) -> Result<(), FfmpegError> {
        Ok(())
    }
}

/// Raw frames into a file: each frame's planes in order, rows packed, frames after frames.
pub struct RawVideoFile {
    path: PathBuf,
    file: BufWriter<File>,
}

impl RawVideoFile {
    /// A file made at `path`.
    pub fn create(path: &Path) -> Result<Self, FfmpegError> {
        let file = BufWriter::new(File::create(path).map_err(io(path))?);
        Ok(Self { path: path.to_owned(), file })
    }
}

impl FrameOut for RawVideoFile {
    fn frame(&mut self, frame: &RawFrame<'_>) -> Result<(), FfmpegError> {
        for row in frame.rows() {
            self.file.write_all(row).map_err(io(&self.path))?;
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        self.file.flush().map_err(io(&self.path))
    }
}

/// Raw frames of a shape, every frame or at a rate, to an out.
///
/// A gray frame of 64 by 36 is 2304 bytes; frame `i` at a rate is the frame on screen at slot `i`.
pub struct RawVideo<O = RawVideoFile> {
    out: O,
    cadence: Cadence,
}

impl RawVideo {
    /// Raw frames of `shape` into a file at `path`, every frame or at a rate as `step` says.
    pub fn create(path: &Path, shape: FrameShape, step: Step) -> Result<Self, FfmpegError> {
        crate::source::init()?;
        Ok(Self::new(shape, step, RawVideoFile::create(path)?))
    }
}

impl<O: FrameOut> RawVideo<O> {
    /// Raw frames of `shape` to `out`, every frame or at a rate as `step` says.
    pub fn new(shape: FrameShape, step: Step, out: O) -> Self {
        Self { out, cadence: Cadence::new(shape, step) }
    }

    /// Frames given out.
    pub fn frames(&self) -> u64 {
        self.cadence.count()
    }

    /// The out.
    pub fn out(&self) -> &O {
        &self.out
    }

    /// The out, the conversion dropped.
    pub fn into_out(self) -> O {
        self.out
    }
}

impl<O: FrameOut> FrameSink for RawVideo<O> {
    fn video(&mut self, frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        let format = self.cadence.format();
        let Self { out, cadence } = self;
        cadence.frame(frame, |f, index, start| out.frame(&RawFrame { frame: f, format, index, start }))
    }

    fn span(&mut self, from: Tick, end: Tick) -> Result<Tick, FfmpegError> {
        self.cadence.span(from, end);
        Ok(end)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        let format = self.cadence.format();
        let Self { out, cadence } = self;
        cadence.finish(pumped.video_end, |f, index, start| out.frame(&RawFrame { frame: f, format, index, start }))?;
        out.finish()
    }
}
