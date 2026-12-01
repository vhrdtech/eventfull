//! A file opened for reading: its streams, its media clock, the probe and the seek both readers share.

use std::num::{NonZeroU16, NonZeroU32};
use std::path::Path;

use eventfull_picture::{FrameRate, HwDecode, VideoInfo};
use eventfull_sound::AudioInfo;
use eventfull_time::Ticks;
use ffmpeg_next::{Packet, Rational, codec, decoder, format, frame, media};

use crate::MediaSource;
use crate::error::{FfmpegError, ff};

/// Nanoseconds in a second: the media clock's ticks.
pub(crate) const NANOS: i128 = 1_000_000_000;

/// The step back from a seek's target when the first frame after the seek starts after it: then doubled until a
/// frame starts at or before the target. A container's index may point past the target, as MPEG-TS's often does.
const SEEK_BACK_NS: i64 = 1_000_000_000;

/// The largest number of times a step back doubles: 2^40 s reaches before any file's start.
const SEEK_DOUBLINGS_MAX: u32 = 40;

/// Start FFmpeg, its own log to errors only: its decoders and filters tell their settings at every open.
pub(crate) fn init() -> Result<(), FfmpegError> {
    ffmpeg_next::init().map_err(ff("start"))?;
    ffmpeg_next::log::set_level(ffmpeg_next::log::Level::Error);
    Ok(())
}

/// The media clock as a stream's timestamps give it: nanoseconds from the file's start.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Clock {
    /// The file's start, in nanoseconds of the container's clock.
    pub(crate) start: i128,
}

impl Clock {
    /// Nanoseconds from the file's start at timestamp `ts` of time base `tb`, saturated to the clock's ticks.
    pub(crate) fn at(self, ts: i64, tb: Rational) -> i64 {
        let ns = i128::from(ts) * i128::from(tb.numerator()) * NANOS / i128::from(tb.denominator().max(1)) - self.start;
        i64::try_from(ns).unwrap_or(if ns < 0 { i64::MIN } else { i64::MAX })
    }
}

/// A file's container open, with its best video and audio stream and its media clock.
pub(crate) struct Input {
    pub(crate) input: format::context::Input,
    pub(crate) video: Option<usize>,
    pub(crate) audio: Option<usize>,
    pub(crate) clock: Clock,
}

impl Input {
    /// Open the file at `path`.
    pub(crate) fn open(path: &Path) -> Result<Self, FfmpegError> {
        Self::open_source(MediaSource::File(path.to_owned()))
    }

    /// Open `source`: a file, or a byte stream read until FFmpeg knows its streams.
    pub(crate) fn open_source(source: MediaSource) -> Result<Self, FfmpegError> {
        init()?;
        let input = match source {
            MediaSource::File(path) => format::input(&path),
            MediaSource::Stream(read) => {
                format::context::StreamIo::from_read(read).and_then(|io| format::input_from_stream(io, None, None))
            }
        }
        .map_err(ff("open the file"))?;
        let video = input.streams().best(media::Type::Video).map(|s| s.index());
        let audio = input.streams().best(media::Type::Audio).map(|s| s.index());
        let clock = Clock { start: start(&input, video, audio) };
        Ok(Self { input, video, audio, clock })
    }

    /// The stream `index`'s time base.
    pub(crate) fn time_base(&self, index: usize) -> Rational {
        self.input.stream(index).map_or(Rational::new(1, 1), |s| s.time_base())
    }

    /// How long the file is, as its container says.
    pub(crate) fn length(&self) -> Option<Ticks> {
        let duration = self.input.duration();
        (duration != ffmpeg_next::ffi::AV_NOPTS_VALUE && duration >= 0).then(|| Ticks(duration.saturating_mul(1_000)))
    }

    /// Seek so that reading starts at or before `t` ns of the media clock, at the keyframe before it where the
    /// container has an index. A tick at or before the start goes back to the file's first byte in a container whose
    /// timestamps may jump (MPEG-TS, MPEG-PS): it has no index, and a seek to its start by time lands after its first
    /// IDR picture.
    pub(crate) fn seek(&mut self, t: i64) -> Result<(), FfmpegError> {
        if t <= 0 && rewind(&mut self.input) {
            return Ok(());
        }
        let ns = i128::from(t) + self.clock.start;
        let us = i64::try_from(ns.div_euclid(1_000)).map_err(|_past| FfmpegError::Range { at: t })?;
        // ffmpeg-next passes a `..us` range as FFmpeg's inclusive upper bound
        let sought = if t <= 0 {
            self.input.seek(us, ..)
        } else {
            self.input.seek(us, ..us)
        };
        sought.map_err(ff("seek the file"))
    }
}

/// Go back to the first byte of `input` where its container's timestamps may jump and it seeks by bytes, as ffplay
/// does for such a container (not Ogg, whose pages a byte seek must find); false where it is another container, or
/// its source cannot seek (a pipe).
#[expect(
    unsafe_code,
    reason = "ffmpeg-next reads no flags of a container format, and has no interface to seek by bytes"
)]
fn rewind(input: &mut format::context::Input) -> bool {
    use ffmpeg_next::ffi::{AVFMT_NO_BYTE_SEEK, AVFMT_TS_DISCONT, AVSEEK_FLAG_BYTE, av_seek_frame};
    if input.format().name() == "ogg" {
        return false;
    }
    // SAFETY: the context is valid and borrowed mutably for the call; its input format is FFmpeg's static record,
    // only read. FFmpeg seeks its own I/O and flushes its demuxer's state, or refuses and leaves both as they were.
    unsafe {
        let context = input.as_mut_ptr();
        let flags = (*(*context).iformat).flags;
        if flags & AVFMT_TS_DISCONT == 0 || flags & AVFMT_NO_BYTE_SEEK != 0 {
            return false;
        }
        av_seek_frame(context, -1, 0, AVSEEK_FLAG_BYTE) >= 0
    }
}

/// Reads the next packet of `input` into `packet`, letting go of the packet it held first.
///
/// FFmpeg's `av_read_frame` takes a blank packet: it overwrites a packet that still holds a payload and never frees
/// it. A reader that reuses one packet across reads leaks the payload of every packet read, the file's size in all.
pub(crate) fn read_packet(input: &mut format::context::Input, packet: &mut Packet) -> Result<(), ffmpeg_next::Error> {
    *packet = Packet::empty();
    packet.read(input)
}

/// Where to seek for a read from `t` ns on the given try: `first_back` before it, then [`SEEK_BACK_NS`] doubled
/// each further try.
pub(crate) fn seek_target(t: i64, first_back: i64, tries: u32) -> i64 {
    let back = match tries {
        0 => first_back,
        n => SEEK_BACK_NS.max(first_back).saturating_mul(1_i64 << (n - 1).min(SEEK_DOUBLINGS_MAX)),
    };
    t.saturating_sub(back)
}

/// Where a frame starting at timestamp `ts` ends, in ns of the media clock: by its own duration, else by the
/// stream's average `rate`, else a thirtieth of a second.
pub(crate) fn frame_end(frame: &frame::Video, ts: i64, tb: Rational, clock: Clock, rate: Rational) -> i64 {
    let t = clock.at(ts, tb);
    let duration = match frame.duration() {
        d if d > 0 => clock.at(ts.saturating_add(d), tb) - t,
        _ => match (rate.numerator(), rate.denominator()) {
            (n, d) if n > 0 && d > 0 => i64::try_from(i128::from(d) * NANOS / i128::from(n)).unwrap_or(i64::MAX),
            _ => (NANOS / 30) as i64,
        },
    };
    t.saturating_add(duration)
}

/// The file's start in nanoseconds of the container's clock: the earliest start of its video and audio stream, 0
/// where neither gives one. Both readers of a file count from it, so their ticks agree.
fn start(input: &format::context::Input, video: Option<usize>, audio: Option<usize>) -> i128 {
    input
        .streams()
        .filter(|s| Some(s.index()) == video || Some(s.index()) == audio)
        .filter(|s| s.start_time() != ffmpeg_next::ffi::AV_NOPTS_VALUE)
        .map(|s| {
            let tb = s.time_base();
            i128::from(s.start_time()) * i128::from(tb.numerator()) * NANOS / i128::from(tb.denominator().max(1))
        })
        .min()
        .unwrap_or(0)
}

/// The frame rate a stream's average rate gives, where it has one.
pub(crate) fn frame_rate(rate: Rational) -> Option<FrameRate> {
    let num = NonZeroU32::new(u32::try_from(rate.numerator()).ok()?)?;
    let den = NonZeroU32::new(u32::try_from(rate.denominator()).ok()?)?;
    Some(FrameRate { num, den })
}

/// The audio decoder of stream `index` and the stream's info; `None` where it gives no rate or no channels.
pub(crate) fn open_audio(input: &Input, index: usize) -> Result<Option<(decoder::Audio, AudioInfo)>, FfmpegError> {
    let Some(stream) = input.input.stream(index) else {
        return Ok(None);
    };
    let decoder = codec::context::Context::from_parameters(stream.parameters())
        .and_then(|c| c.decoder().audio())
        .map_err(ff("open the audio decoder"))?;
    let (Some(rate), Some(channels)) = (NonZeroU32::new(decoder.rate()), NonZeroU16::new(decoder.channels())) else {
        return Ok(None);
    };
    let info = AudioInfo { rate, channels, length: input.length() };
    Ok(Some((decoder, info)))
}

/// A file's streams as the readers see them, without decoding a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SourceInfo {
    /// The best video stream. Its `decode` is [`HwDecode::Software`]: the probe opens no device.
    pub video: Option<VideoInfo>,
    /// The best audio stream.
    pub audio: Option<AudioInfo>,
    /// How long the file is, as its container says.
    pub length: Option<Ticks>,
}

/// A file's streams and length, read from its container and its decoders' parameters; no frame is decoded.
pub fn probe(path: &Path) -> Result<SourceInfo, FfmpegError> {
    let input = Input::open(path)?;
    let video = match input.video.and_then(|i| input.input.stream(i)) {
        Some(stream) => {
            let decoder = codec::context::Context::from_parameters(stream.parameters())
                .and_then(|c| c.decoder().video())
                .map_err(ff("open the video decoder"))?;
            Some(VideoInfo {
                width: decoder.width(),
                height: decoder.height(),
                frame_rate: frame_rate(stream.avg_frame_rate()),
                length: input.length(),
                decode: HwDecode::Software,
            })
        }
        None => None,
    };
    let audio = match input.audio {
        Some(index) => open_audio(&input, index)?.map(|(_, info)| info),
        None => None,
    };
    Ok(SourceInfo { video, audio, length: input.length() })
}
