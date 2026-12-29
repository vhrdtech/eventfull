//! The video frames of a span: every frame, or the frame on screen at each slot of a rate.

use std::collections::BTreeSet;
use std::ops::Bound::{Excluded, Included};
use std::sync::Arc;

use eventfull_picture::{FrameRate, FrameShape, Matrix, Picture, PictureError, PixelFormat, Plane, Range, Step, VideoFrame, YuvColour};
use eventfull_time::{Tick, TickSpan};
use ffmpeg_next::codec::discard::Discard;
use ffmpeg_next::format::Pixel;
use ffmpeg_next::util::color;
use ffmpeg_next::{Packet, frame};

use super::VideoReader;
use crate::error::{FfmpegError, ff};
use crate::filter::Convert;
use crate::hw;
use crate::skip::{Received, SkippedPacket, refused, span_of};
use crate::source::{Follow, frame_end, seek_target};

/// One plane of a borrowed frame.
#[derive(Debug, Clone, Copy)]
pub struct PlaneRef<'a> {
    /// Its rows, each `stride` bytes apart.
    pub data: &'a [u8],
    /// Bytes from the start of one row to the next.
    pub stride: usize,
    /// Bytes of a row that hold samples.
    pub row_bytes: usize,
    /// Rows.
    pub rows: usize,
}

impl<'a> PlaneRef<'a> {
    /// Row `y`'s sample bytes.
    pub fn row(&self, y: usize) -> Option<&'a [u8]> {
        self.data.get(y.checked_mul(self.stride)?..)?.get(..self.row_bytes)
    }
}

/// A frame read from a span, borrowed from the decoder until the next one is read.
#[derive(Debug, Clone)]
pub struct Frame<'a> {
    /// Where the frame starts on the media clock: its presentation time.
    pub start: Tick,
    /// The tick it is read for: the slot of a rate, else its start or the span's start, whichever is later.
    pub at: Tick,
    /// Whether it is a keyframe.
    pub keyframe: bool,
    /// Width, pixels.
    pub width: u32,
    /// Height, pixels.
    pub height: u32,
    /// How its samples lie in its planes.
    pub format: PixelFormat,
    /// Its YUV colour; for gray and RGB frames, the colour of the frame they were converted from.
    pub colour: YuvColour,
    planes: Vec<PlaneRef<'a>>,
}

impl<'a> Frame<'a> {
    /// Its planes, in the order of its format.
    pub fn planes(&self) -> &[PlaneRef<'a>] {
        &self.planes
    }

    /// Plane `i`.
    pub fn plane(&self, i: usize) -> Option<&PlaneRef<'a>> {
        self.planes.get(i)
    }

    /// The frame copied into a picture, its rows packed.
    pub fn to_picture(&self) -> Result<Picture, PictureError> {
        let planes = self
            .planes
            .iter()
            .map(|p| {
                let mut data = Vec::with_capacity(p.row_bytes * p.rows);
                for y in 0..p.rows {
                    data.extend_from_slice(p.row(y).unwrap_or_default());
                }
                Plane { data, stride: u32::try_from(p.row_bytes).unwrap_or(u32::MAX) }
            })
            .collect();
        Picture::new(self.width, self.height, self.format, self.colour, planes)
    }
}

/// A decoded frame in memory, with its start and end on the media clock.
struct Held {
    frame: frame::Video,
    t: i64,
    end: i64,
}

/// Why the next decoded frame did not come.
enum Pulled {
    /// The decoder failed: where it is a device that gave no frame yet, the fallback takes over.
    Decode(FfmpegError),
    /// The file could not be read.
    Read(FfmpegError),
}

impl Pulled {
    fn into_error(self) -> FfmpegError {
        match self {
            Self::Decode(e) | Self::Read(e) => e,
        }
    }
}

/// Send `packet` to the reader's decoder; one it refuses is skipped.
fn send(r: &mut VideoReader, packet: &Packet) -> Result<(), Pulled> {
    let span = span_of(packet, r.tb, r.input.clock, Some(r.rate));
    match r.sent.send(&mut r.decoder, packet, span) {
        Ok(None) => Ok(()),
        Ok(Some(skipped)) => skip(r, &skipped),
        Err(e) => Err(Pulled::Decode(ff("decode the video")(e))),
    }
}

/// Tell the reader's caller of a packet the decoder refused; an error where a fallback may take over instead.
fn skip(r: &mut VideoReader, skipped: &SkippedPacket) -> Result<(), Pulled> {
    if r.may_fall_back() {
        return Err(Pulled::Decode(refused(skipped.kind, skipped.cause)));
    }
    r.skipped(skipped);
    Ok(())
}

/// The frames of a span, read on from a seek; [`next_frame`](Self::next_frame) gives each.
pub struct Frames<'r> {
    reader: &'r mut VideoReader,
    span: TickSpan,
    step: Step,
    /// The conversion of the frames, where they are not passed through as the decoder gives them.
    convert: Convert,
    /// The format frames are converted to.
    out: PixelFormat,
    /// Whether the frames are scaled, rather than the source's planes.
    scaled: bool,
    /// The frame the seek read first.
    pending: Option<Held>,
    /// The frame on screen.
    cur: Option<Held>,
    /// The next frame after it, read ahead.
    ahead: Option<Held>,
    /// The start of the frame `convert.out` holds.
    converted: Option<i64>,
    /// Frames delivered, or slots passed.
    count: u64,
    /// The decoder has been told the file ended.
    drained: bool,
    /// The seek went back to the file's first packet.
    from_start: bool,
    /// Whether the decoder is told the file ended after the first packet: a keyframe decoded alone.
    alone: bool,
    /// The tick a frame-exact read is after. A frame that starts before a packet already read, itself at or before
    /// the tick, is not on screen there; where no frame refers to it, the decoder skips it.
    target: Option<i64>,
    /// Where the packets read since the seek start.
    seen: BTreeSet<i64>,
    /// The decoder has no frames left.
    ended: bool,
    /// A packet on parameters newer than the decoder's, sent once the old decoder gave what it held.
    deferred: Option<Packet>,
    scratch: frame::Video,
    packet: Packet,
}

impl<'r> Frames<'r> {
    pub(super) fn new(reader: &'r mut VideoReader, span: TickSpan, shape: FrameShape, step: Step) -> Result<Self, FfmpegError> {
        Self::open(reader, span, shape, step, false)
    }

    /// The keyframe on screen at `t`, decoded alone: the decoder is drained after the packet the seek lands on.
    pub(super) fn keyframe(reader: &'r mut VideoReader, t: Tick, shape: FrameShape) -> Result<Self, FfmpegError> {
        Self::open(reader, TickSpan::instant(t), shape, Step::Every, true)
    }

    fn open(reader: &'r mut VideoReader, span: TickSpan, shape: FrameShape, step: Step, alone: bool) -> Result<Self, FfmpegError> {
        reader.leave()?;
        let (convert, out) = convert_to(shape);
        let mut frames = Self {
            reader,
            span,
            step,
            convert,
            out,
            scaled: matches!(shape, FrameShape::Scaled { .. }),
            pending: None,
            cur: None,
            ahead: None,
            converted: None,
            count: 0,
            drained: false,
            from_start: false,
            alone,
            target: (span.is_instant() && step == Step::Every).then_some(span.start().0),
            seen: BTreeSet::new(),
            ended: false,
            deferred: None,
            scratch: frame::Video::empty(),
            packet: Packet::empty(),
        };
        frames.seek()?;
        Ok(frames)
    }

    /// The frames as pictures, each its own copy: what [`VideoRead`](eventfull_picture::VideoRead) gives.
    pub fn pictures(self) -> FrameIter<'r> {
        FrameIter { frames: self, last: None }
    }

    /// Seek so the first frame read starts at or before the span's start, or is the file's first.
    fn seek(&mut self) -> Result<(), FfmpegError> {
        let start = self.span.start().0;
        self.pending = None;
        let mut tries = 0;
        loop {
            let target = seek_target(start, 0, tries);
            self.reader.input.seek(target)?;
            self.reader.decoder.flush();
            self.reader.sent.begin(&self.reader.decoder);
            self.from_start = target <= 0;
            self.seen.clear();
            self.drained = false;
            self.ended = false;
            self.deferred = None;
            let first = match self.decode_next() {
                Err(Pulled::Decode(e)) if self.reader.fall_back(&e)? => {
                    tries = 0;
                    continue;
                }
                first => self.given(first)?,
            };
            // a try that lands past the last keyframe decodes nothing: inside the file, the frame on screen lies back
            let short = match &first {
                Some(f) => f.t > start,
                None => self.reader.input.length().is_none_or(|l| start < l.0),
            };
            if short && target > 0 {
                tries += 1;
                continue;
            }
            self.pending = first;
            return Ok(());
        }
    }

    /// The next decoded frame, in memory; where the device fails before its first frame, the read starts again on
    /// the fallback.
    fn pull(&mut self) -> Result<Option<Held>, FfmpegError> {
        if let Some(held) = self.pending.take() {
            return Ok(Some(held));
        }
        match self.decode_next() {
            Err(Pulled::Decode(e)) if self.reader.fall_back(&e)? => {
                // nothing was given yet: the frames held came from the device given up
                (self.cur, self.ahead, self.converted) = (None, None, None);
                self.seek()?;
                Ok(self.pending.take())
            }
            next => self.given(next),
        }
    }

    /// What the decoder gave, its failure noted where no other place takes over at once.
    fn given(&mut self, pulled: Result<Option<Held>, Pulled>) -> Result<Option<Held>, FfmpegError> {
        if let Err(Pulled::Decode(error)) = &pulled {
            self.reader.failed(error);
        }
        pulled.map_err(Pulled::into_error)
    }

    /// The next frame the decoder gives, in memory. A packet on changed parameters ends the old decoder's stream
    /// first; once it gave every frame, the decoder opens again on the new ones.
    fn decode_next(&mut self) -> Result<Option<Held>, Pulled> {
        let r = &mut *self.reader;
        loop {
            let received = if self.ended {
                Received::Empty
            } else {
                r.sent.receive(&mut r.decoder, &mut self.scratch)
            };
            if let Received::Skipped(skipped) = received {
                skip(r, &skipped)?;
                continue;
            }
            if matches!(received, Received::Frame) {
                r.decoded(self.scratch.format()).map_err(Pulled::Decode)?;
                let mut frame = frame::Video::empty();
                match r.device {
                    Some(device) if self.scratch.format() == device.pixel => {
                        hw::download(&self.scratch, &mut frame).map_err(Pulled::Decode)?;
                    }
                    _ => std::mem::swap(&mut frame, &mut self.scratch),
                }
                let Some(ts) = frame.timestamp().or_else(|| frame.pts()) else {
                    continue;
                };
                let t = r.input.clock.at(ts, r.tb);
                let Some(end) = r.set.end_of(t, frame_end(&frame, ts, r.tb, r.input.clock, r.rate)) else {
                    continue;
                };
                return Ok(Some(Held { frame, t, end }));
            }
            if let Some(packet) = self.deferred.take() {
                r.reopen().map_err(Pulled::Decode)?;
                send(r, &packet)?;
                if self.alone {
                    r.sent.end(&mut r.decoder).map_err(|e| Pulled::Decode(ff("decode the video")(e)))?;
                    self.drained = true;
                }
                continue;
            }
            if self.drained {
                self.ended = true;
                if self.from_start && !self.alone {
                    r.sent.undecoded().map_err(Pulled::Read)?;
                }
                return Ok(None);
            }
            match r.input.read(&mut self.packet, Follow::No) {
                Ok(true) if self.packet.stream() == r.index && r.input.generation(r.index) != r.generation => {
                    r.sent.end(&mut r.decoder).map_err(|e| Pulled::Decode(ff("decode the video")(e)))?;
                    self.deferred = Some(std::mem::replace(&mut self.packet, Packet::empty()));
                }
                Ok(true) if self.packet.stream() == r.index => {
                    let start = self.packet.pts().map(|ts| r.input.clock.at(ts, r.tb));
                    let hidden = start.zip(self.target).is_some_and(|(start, target)| {
                        start < target && self.seen.range((Excluded(start), Included(target))).next().is_some()
                    });
                    let skip = hidden || r.set.references_only();
                    r.decoder.skip_frame(if skip { Discard::NonReference } else { Discard::Default });
                    self.seen.extend(start);
                    send(r, &self.packet)?;
                    if self.alone {
                        r.sent.end(&mut r.decoder).map_err(|e| Pulled::Decode(ff("decode the video")(e)))?;
                        self.drained = true;
                    }
                }
                Ok(true) => {}
                Ok(false) => {
                    r.sent.end(&mut r.decoder).map_err(|e| Pulled::Decode(ff("decode the video")(e)))?;
                    self.drained = true;
                }
                Err(e) => return Err(Pulled::Read(e)),
            }
        }
    }

    /// The next frame, `None` past the span or the file's end.
    pub fn next_frame(&mut self) -> Result<Option<Frame<'_>>, FfmpegError> {
        let at = match self.step {
            Step::Every => self.advance_every()?,
            Step::Rate(rate) => self.advance_rate(rate)?,
        };
        self.current(at)
    }

    /// The frame on screen at `t`, reading on from the frame on screen: `t` is at or after the last one asked. `None`
    /// before the first frame or past the last.
    pub(super) fn on_to(&mut self, t: Tick) -> Result<Option<Frame<'_>>, FfmpegError> {
        self.target = Some(t.0);
        let at = self.advance_to(t.0)?.then_some(t.0);
        self.current(at)
    }

    /// The frame on screen, read for `at`; none without `at`.
    fn current(&mut self, at: Option<i64>) -> Result<Option<Frame<'_>>, FfmpegError> {
        let (Some(at), Some(held)) = (at, self.cur.as_mut()) else {
            return Ok(None);
        };
        self.reader.proven = true;
        let matrix = set_matrix(&mut held.frame);
        let full_source = matches!(held.frame.color_range(), color::Range::JPEG)
            || matches!(held.frame.format(), Pixel::YUVJ420P | Pixel::YUVJ422P | Pixel::YUVJ444P);
        let source_range = if full_source { Range::Full } else { Range::Limited };
        let passed = if self.scaled { None } else { passed(held.frame.format()) };
        let (start, keyframe) = (held.t, held.frame.is_key());
        let (frame, format, range) = if let Some(format) = passed {
            (&held.frame, format, source_range)
        } else {
            if self.converted != Some(start) {
                self.convert.run(&held.frame)?;
                self.converted = Some(start);
            }
            // YUV comes out in the video range; gray and RGB keep the colour they were converted from
            let range = if self.out.is_yuv() { Range::Limited } else { source_range };
            (self.convert.out(), self.out, range)
        };
        Ok(Some(Frame {
            start: Tick(start),
            at: Tick(at),
            keyframe,
            width: frame.width(),
            height: frame.height(),
            format,
            colour: YuvColour { matrix, range },
            planes: planes(frame, format),
        }))
    }

    /// Move to the next frame of [`Step::Every`]: the tick it is read for.
    fn advance_every(&mut self) -> Result<Option<i64>, FfmpegError> {
        let (start, end) = (self.span.start().0, self.span.end().0);
        if self.count == 0 {
            while let Some(held) = self.pull()? {
                if held.t <= start {
                    self.cur = Some(held);
                } else {
                    self.ahead = Some(held);
                    break;
                }
            }
            if self.cur.is_some() {
                self.count += 1;
                return Ok(Some(start));
            }
        }
        let next = match self.ahead.take() {
            Some(held) => Some(held),
            None => self.pull()?,
        };
        match next {
            Some(held) if held.t < end => {
                let at = held.t.max(start);
                self.cur = Some(held);
                self.count += 1;
                Ok(Some(at))
            }
            _ => Ok(None),
        }
    }

    /// Move to the next slot of [`Step::Rate`] that has a frame on screen: the slot's tick.
    fn advance_rate(&mut self, rate: FrameRate) -> Result<Option<i64>, FfmpegError> {
        let (start, end) = (self.span.start(), self.span.end().0);
        loop {
            let Some(Tick(slot)) = rate.slot(start, self.count) else {
                return Ok(None);
            };
            if slot >= end && !(self.count == 0 && start.0 == end) {
                return Ok(None);
            }
            let on = self.advance_to(slot)?;
            self.count += 1;
            match &self.cur {
                Some(_) if on => return Ok(Some(slot)),
                Some(_) => return Ok(None),
                None if self.ahead.is_none() => return Ok(None),
                None => {}
            }
        }
    }

    /// Read on until the frame on screen is the last that starts at or before `slot`: whether it is still on screen
    /// there, a frame after it read or `slot` before its end.
    fn advance_to(&mut self, slot: i64) -> Result<bool, FfmpegError> {
        loop {
            if self.ahead.is_none() && !self.ended {
                self.ahead = self.pull()?;
            }
            match &self.ahead {
                Some(a) if a.t <= slot => self.cur = self.ahead.take(),
                _ => break,
            }
        }
        Ok(self.cur.as_ref().is_some_and(|cur| self.ahead.is_some() || slot < cur.end))
    }
}

/// The frames of a span as pictures: [`VideoRead::Frames`](eventfull_picture::VideoRead::Frames).
///
/// A frame repeated over slots of a rate is one picture: the same `Arc`, so the GPU uploads it once.
pub struct FrameIter<'r> {
    frames: Frames<'r>,
    /// The last frame's start and its picture.
    last: Option<(Tick, Arc<Picture>)>,
}

impl FrameIter<'_> {
    fn next_picture(&mut self) -> Result<Option<VideoFrame>, FfmpegError> {
        let frame = self.frames.next_frame()?;
        frame.map(|f| picture_of(&mut self.last, &f)).transpose()
    }

    /// The frame on screen at `t`, read on from the last one given: [`Frames::on_to`].
    pub(super) fn on_to(&mut self, t: Tick) -> Result<Option<VideoFrame>, FfmpegError> {
        let frame = self.frames.on_to(t)?;
        frame.map(|f| picture_of(&mut self.last, &f)).transpose()
    }
}

/// `frame` as a picture: the last one's `Arc` where it is the same frame, and kept as the last.
fn picture_of(last: &mut Option<(Tick, Arc<Picture>)>, frame: &Frame<'_>) -> Result<VideoFrame, FfmpegError> {
    let picture = match last {
        Some((start, picture)) if *start == frame.start => Arc::clone(picture),
        _ => Arc::new(frame.to_picture()?),
    };
    let (start, at, keyframe) = (frame.start, frame.at, frame.keyframe);
    *last = Some((start, Arc::clone(&picture)));
    Ok(VideoFrame { start, at, keyframe, picture })
}

impl Iterator for FrameIter<'_> {
    type Item = Result<VideoFrame, FfmpegError>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_picture().transpose()
    }
}

/// The conversion frames read in `shape` go through, and the format they come out in.
pub(crate) fn convert_to(shape: FrameShape) -> (Convert, PixelFormat) {
    match shape {
        FrameShape::Planes => (Convert::new(Pixel::YUV420P, None, false), PixelFormat::I420),
        FrameShape::Scaled { width, height, format } => {
            let (pixel, full) = match format {
                PixelFormat::Gray => (Pixel::GRAY8, true),
                PixelFormat::Rgb => (Pixel::RGB24, true),
                PixelFormat::Rgba => (Pixel::RGBA, true),
                PixelFormat::I420 => (Pixel::YUV420P, false),
                PixelFormat::Nv12 => (Pixel::NV12, false),
            };
            (Convert::new(pixel, Some((width.get(), height.get())), full), format)
        }
    }
}

/// The format a decoder's frame of `pixel` passes through as, where it needs no conversion.
pub(crate) fn passed(pixel: Pixel) -> Option<PixelFormat> {
    match pixel {
        Pixel::YUV420P | Pixel::YUVJ420P => Some(PixelFormat::I420),
        Pixel::NV12 => Some(PixelFormat::Nv12),
        _ => None,
    }
}

/// The planes of `frame` laid out as `format`; a plane FFmpeg gives shorter than its rows is cut to whole rows.
pub(crate) fn planes(frame: &frame::Video, format: PixelFormat) -> Vec<PlaneRef<'_>> {
    (0..format.planes())
        .map(|i| {
            let stride = frame.stride(i);
            let data = frame.data(i);
            let rows = (frame.plane_height(i) as usize).min(data.len().checked_div(stride).unwrap_or(0));
            PlaneRef {
                data: data.get(..stride * rows).unwrap_or_default(),
                stride,
                row_bytes: frame.plane_width(i) as usize * format.texel_bytes(i) as usize,
                rows,
            }
        })
        .collect()
}

/// Name the frame's YUV matrix in it, as [`matrix`] finds it, so a conversion uses it: the matrix.
pub(crate) fn set_matrix(frame: &mut frame::Video) -> Matrix {
    let matrix = matrix(frame);
    frame.set_color_space(match matrix {
        Matrix::Bt601 => color::Space::BT470BG,
        Matrix::Bt709 => color::Space::BT709,
        Matrix::Bt2020 => color::Space::BT2020NCL,
    });
    matrix
}

/// The frame's YUV matrix: as it says, else BT.709 at 720 rows and more and BT.601 below, as players assume.
fn matrix(frame: &frame::Video) -> Matrix {
    match frame.color_space() {
        color::Space::BT709 => Matrix::Bt709,
        color::Space::BT2020NCL | color::Space::BT2020CL => Matrix::Bt2020,
        color::Space::BT470BG | color::Space::SMPTE170M | color::Space::FCC | color::Space::SMPTE240M => Matrix::Bt601,
        _ if frame.height() >= 720 => Matrix::Bt709,
        _ => Matrix::Bt601,
    }
}
