//! The pump: one read of a file, its packets to packet sinks and its decoded frames and sound to frame sinks.

mod cadence;
mod from;
mod packets;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_picture::{FrameRate, HwDecode, PixelFormat, VideoInfo};
use eventfull_time::{Tick, TickSpan, Ticks};
use ffmpeg_next::format::Pixel;
use ffmpeg_next::{ChannelLayout, Packet, Rational, codec, decoder, frame};

use crate::error::{FfmpegError, device_refuses, ff};
use crate::held::share;
use crate::nodes::{RenderNode, Route};
use crate::params::{Ratio, StreamParams};
use crate::skip::{Received, Sent, SkippedPacket, SkippedPackets, refused, span_of};
use crate::source::{Clock, Follow, Input, NS_PER_S, frame_end, frame_rate, open_audio, seek_target};
use crate::video::frames::{passed, planes, set_matrix};
use crate::video::{Device, Fallback, VideoOptions, open_video, plan};
use crate::{MediaSource, PlaneRef, SourceInfo, hw};

pub(crate) use self::cadence::Cadence;
pub use self::from::SpanEnd;
pub use self::packets::FrameType;
use self::packets::Streams;

/// Video packets a pump keeps from the file's start, to decode them again at the next place where the device fails
/// within them: a device that fails later is not given up.
const REPLAY_PACKETS_MAX: usize = 64;

/// Sound a range's read starts at least this long before the range, ns: the audio decoder's priming.
const PREROLL: Ticks = Ticks(200_000_000);

/// Sound frames a range's read holds until its first video frame shows the seek landed at or before the range;
/// past it the read gives up stepping back and goes on from where it is.
const HELD_SOUND_MAX: usize = 1024;

/// What a pump decodes: the video where `video` says where, the sound where `sound`. Packets of every stream reach
/// the packet sinks either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct PumpOptions {
    /// Decode the best video stream, on these devices; `None` decodes no video.
    pub video: Option<VideoOptions>,
    /// Decode the best audio stream.
    pub sound: bool,
}

/// Which stream a packet belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PacketKind {
    /// The best video stream.
    Video,
    /// The best audio stream.
    Sound,
    /// Another stream, by its index in the file.
    Other(usize),
}

/// A packet read from the file, whole, as a packet sink gets it: its bytes as the container holds them, its
/// timestamps, what kind of frame it holds and its stream's parameters.
pub struct SourcePacket<'a> {
    pub(crate) packet: &'a Packet,
    pub(crate) kind: PacketKind,
    pub(crate) start: Option<Tick>,
    pub(crate) clock: Clock,
    pub(crate) frame_type: FrameType,
    pub(crate) params: &'a StreamParams,
}

impl SourcePacket<'_> {
    /// Its stream.
    pub fn kind(&self) -> PacketKind {
        self.kind
    }

    /// The index of its stream in the file.
    pub fn stream(&self) -> usize {
        self.packet.stream()
    }

    /// Its stream's parameters, as they are for this packet.
    pub fn params(&self) -> &StreamParams {
        self.params
    }

    /// Nanoseconds of the file's timestamps (pts × time base) at tick 0 of the media clock: what a
    /// [`PacketSource`](crate::PacketSource) of these packets gives as its origin, so its ticks are the file's.
    // spirit-level: allow(C0033) exact_units stores no i128, and pts × time base in nanoseconds needs 128 bits
    pub fn origin_ns(&self) -> i128 {
        self.clock.start
    }

    /// Its presentation time on the media clock, where the file gives one.
    pub fn start(&self) -> Option<Tick> {
        self.start
    }

    /// Its decode time on the media clock, where the file gives one.
    pub fn decode_at(&self) -> Option<Tick> {
        let tb = Rational::from(self.params.time_base);
        self.packet.dts().map(|d| Tick(self.clock.at(d, tb)))
    }

    /// Its presentation timestamp in the stream's time base, as the file has it.
    pub fn pts(&self) -> Option<i64> {
        self.packet.pts()
    }

    /// Its decode timestamp in the stream's time base, as the file has it.
    pub fn dts(&self) -> Option<i64> {
        self.packet.dts()
    }

    /// How long it lasts in the stream's time base; 0 where the file does not say.
    pub fn duration(&self) -> i64 {
        self.packet.duration()
    }

    /// The time base of its timestamps and duration.
    pub fn time_base(&self) -> Ratio {
        self.params.time_base
    }

    /// Whether the container marks it as a keyframe: a decoder can start from it, or from a recovery point there.
    pub fn keyframe(&self) -> bool {
        self.packet.is_key()
    }

    /// What kind of frame it holds.
    pub fn frame_type(&self) -> FrameType {
        self.frame_type
    }

    /// Its side data, each with FFmpeg's `AVPacketSideDataType` number of its kind: new extradata, a parameter
    /// change, a skip of samples.
    pub fn side_data(&self) -> impl Iterator<Item = (u32, &[u8])> {
        self.packet
            .side_data()
            .map(|d| (ffmpeg_next::ffi::AVPacketSideDataType::from(d.kind()) as u32, d.data()))
    }

    /// Its bytes, compressed.
    pub fn data(&self) -> &[u8] {
        self.packet.data().unwrap_or_default()
    }
}

/// A decoded video frame in memory, as a frame sink gets it.
///
/// Its timestamp is its start in ns of the media clock; a conversion keeps it.
pub struct DecodedVideo<'a> {
    pub(crate) frame: &'a frame::Video,
    start: i64,
    end: i64,
    frame_rate: Option<FrameRate>,
}

impl<'a> DecodedVideo<'a> {
    pub(crate) fn new(frame: &'a frame::Video, start: i64, end: i64, frame_rate: Option<FrameRate>) -> Self {
        Self { frame, start, end, frame_rate }
    }

    /// Where it starts on the media clock.
    pub fn start(&self) -> Tick {
        Tick(self.start)
    }

    /// Where it ends: by its own length, else by the stream's rate.
    pub fn end(&self) -> Tick {
        Tick(self.end)
    }

    /// Whether it is a keyframe.
    pub fn keyframe(&self) -> bool {
        self.frame.is_key()
    }

    /// Width, pixels.
    pub fn width(&self) -> u32 {
        self.frame.width()
    }

    /// Height, pixels.
    pub fn height(&self) -> u32 {
        self.frame.height()
    }

    /// The stream's average frame rate, where it gives one.
    pub fn frame_rate(&self) -> Option<FrameRate> {
        self.frame_rate
    }

    /// Its pixel format, where it is one a picture holds without conversion: I420 or NV12.
    pub fn format(&self) -> Option<PixelFormat> {
        passed(self.frame.format())
    }

    /// Its planes, where [`format`](Self::format) names its format; else none.
    pub fn planes(&self) -> Vec<PlaneRef<'a>> {
        self.format().map(|f| planes(self.frame, f)).unwrap_or_default()
    }
}

/// Decoded sound, as a frame sink gets it: one frame of the decoder, in its own format.
pub struct DecodedSound<'a> {
    pub(crate) frame: &'a frame::Audio,
    start: i64,
}

impl<'a> DecodedSound<'a> {
    pub(crate) fn new(frame: &'a frame::Audio, start: i64) -> Self {
        Self { frame, start }
    }

    /// Where its first sample is on the media clock.
    pub fn start(&self) -> Tick {
        Tick(self.start)
    }

    /// Where it ends: after its last sample.
    pub fn end(&self) -> Tick {
        let ns = i128::from(self.samples() as u64) * crate::source::NS_PER_S / i128::from(self.rate().max(1));
        Tick(self.start.saturating_add(i64::try_from(ns).unwrap_or(i64::MAX)))
    }

    /// Samples per channel.
    pub fn samples(&self) -> usize {
        self.frame.samples()
    }

    /// Samples per second.
    pub fn rate(&self) -> u32 {
        self.frame.rate()
    }

    /// Channels.
    pub fn channels(&self) -> u16 {
        self.frame.channels()
    }
}

/// What a pump read, as its sinks get it at the end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pumped {
    /// Where the last video frame ends; `None` without decoded video.
    pub video_end: Option<Tick>,
    /// Where the last sound ends; `None` without decoded sound.
    pub sound_end: Option<Tick>,
    /// Video frames given to the sinks.
    pub video_frames: u64,
    /// Where the video was decoded: the device when it decoded the frames, else the CPU; `None` without video.
    pub decoded_on: Option<HwDecode>,
    /// The graphics chip that decoded the frames; `None` on the CPU, and where FFmpeg chose the device by itself.
    pub node: Option<RenderNode>,
    /// The device given up for the fallback within its first packets; `None` where none was.
    pub fallback: Option<Fallback>,
    /// The threads of the decoder that decoded the video, as FFmpeg counts them once open; `None` without video.
    pub decode_threads: Option<u16>,
    /// Where a read from a keyframe stopped: its span's end. `None` where the read reached the file's end.
    pub until: Option<Tick>,
    /// The packets the decoders refused as invalid data and the read went on past, told to the sinks or not.
    pub skipped: SkippedPackets,
}

/// Where a pump's packets go: each packet read, in the file's order, each stream's parameters before its first
/// packet and again before the first packet after they change.
pub trait PacketSink {
    /// Take a stream's parameters: new, or changed from those given before.
    fn stream(&mut self, _params: &StreamParams) -> Result<(), FfmpegError> {
        Ok(())
    }

    /// Take a packet.
    fn packet(&mut self, packet: &SourcePacket<'_>) -> Result<(), FfmpegError>;

    /// The file is read: write what is left and close.
    fn finish(&mut self) -> Result<(), FfmpegError>;
}

/// Where a pump's decoded frames and sound go: video frames in presentation order, each starting after the one before.
pub trait FrameSink {
    /// Take a decoded video frame.
    fn video(&mut self, _frame: &DecodedVideo<'_>) -> Result<(), FfmpegError> {
        Ok(())
    }

    /// Take decoded sound.
    fn sound(&mut self, _sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        Ok(())
    }

    /// Take the span of a read from a keyframe ([`Pump::run_from`]): write only what falls in `from..end`. It comes
    /// before the first frame, and again with the same `from` where the end moves.
    ///
    /// Answers where it needs video until: `end`, or later for a stretch it writes whole, as a restarting encoder
    /// does. Video comes from the frame on screen at `from` until a frame starts at the latest such tick; sound
    /// comes from a preroll before `from` and past `end`, for a resampler to start and end on the same samples as in
    /// a read of the whole file.
    fn span(&mut self, _from: Tick, end: Tick) -> Result<Tick, FfmpegError> {
        Ok(end)
    }

    /// Take word of a packet the decoder refused as invalid data: no frame or sound comes of it, and the read goes on.
    ///
    /// It comes when the decoder says so, among the frames around the packet. A read over ranges gives the packet's
    /// part of the range on the output clock, and none of a packet outside it; where such a read steps back to find
    /// its start, a packet read again is told again. A read from a keyframe tells of the packets before and past its
    /// span that it decodes, too. A sink that passes frames on to another passes this on as well.
    fn skipped(&mut self, _packet: &SkippedPacket) -> Result<(), FfmpegError> {
        Ok(())
    }

    /// The file is read: write what is left and close.
    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError>;
}

/// The video decoder of a pump.
struct VideoDecoding {
    index: usize,
    tb: Rational,
    rate: Rational,
    frame_rate: Option<FrameRate>,
    decoder: decoder::Video,
    sent: Sent,
    device: Option<Device>,
    /// Where the decoder is, and the places after it.
    route: Route,
    /// Whether the device decoded the last frame of this decoder; `None` before the first one.
    by_device: Option<bool>,
    /// The stream's codec parameters, for the fallback's decoder.
    params: codec::Parameters,
    options: VideoOptions,
    /// The packets sent to the device from the start; `None` past [`REPLAY_PACKETS_MAX`], or where there is no other
    /// place.
    replay: Option<Vec<Packet>>,
    fallback: Option<Fallback>,
    /// The generation of the stream's parameters it opened on ([`Input::generation`]).
    generation: u32,
}

/// The audio decoder of a pump.
struct SoundDecoding {
    index: usize,
    tb: Rational,
    decoder: decoder::Audio,
    sent: Sent,
    /// The generation of the stream's parameters it opened on ([`Input::generation`]).
    generation: u32,
}

/// One read of a file: every packet to the packet sinks, the frames decoded from them to the frame sinks.
///
/// One decode feeds every sink, so a file read once gives a remux, encodes and raw files together. The frames are
/// in memory whatever device decoded them. Ticks count the file's media clock, as its readers count them.
pub struct Pump {
    input: Input,
    video: Option<VideoDecoding>,
    sound: Option<SoundDecoding>,
    info: SourceInfo,
    streams: Streams,
}

/// The frames the decoders fill and what the pump has seen.
struct State {
    decoded: frame::Video,
    copied: frame::Video,
    audio: frame::Audio,
    /// The start of the last video frame given on.
    last: Option<i64>,
    video_end: Option<i64>,
    sound_end: Option<i64>,
    video_frames: u64,
    /// Video frames the device decoded.
    on_device: u64,
    skipped: SkippedPackets,
    /// The range being read, for a read over ranges.
    window: Option<Window>,
    /// The span being read, for a read from a keyframe.
    span: Option<from::Reading>,
}

impl State {
    fn new() -> Self {
        Self {
            decoded: frame::Video::empty(),
            copied: frame::Video::empty(),
            audio: frame::Audio::empty(),
            last: None,
            video_end: None,
            sound_end: None,
            video_frames: 0,
            on_device: 0,
            skipped: SkippedPackets::default(),
            window: None,
            span: None,
        }
    }

    fn pumped(&self, video: Option<&VideoDecoding>) -> Pumped {
        Pumped {
            video_end: self.video_end.map(Tick),
            sound_end: self.sound_end.map(Tick),
            video_frames: self.video_frames,
            decoded_on: video.map(|v| {
                if self.on_device > 0 {
                    v.route.at().device
                } else {
                    HwDecode::Software
                }
            }),
            node: video.filter(|_| self.on_device > 0).and_then(|v| v.route.at().node),
            fallback: video.and_then(|v| v.fallback),
            decode_threads: video.map(|v| u16::try_from(v.decoder.threading().count).unwrap_or(u16::MAX)),
            until: None,
            skipped: self.skipped,
        }
    }
}

/// One range of a read over ranges: what it keeps and where it goes on the output clock.
struct Window {
    /// The range's start on the media clock.
    start: i64,
    /// The range's end on the media clock.
    end: i64,
    /// Where the range starts on the output clock.
    offset: i64,
    /// Where the read was sought to.
    target: i64,
    /// The first frame of the stream that decides the seek was at or before the range's start.
    checked: bool,
    /// The seek landed after the range's start: seek further back.
    retry: bool,
    /// No video is decoded: the first sound frame decides the seek.
    sound_decides: bool,
    /// The video reached the range's end.
    video_done: bool,
    /// The sound reached the range's end.
    sound_done: bool,
    /// Sound decoded before the check, with each frame's start.
    held: Vec<(frame::Audio, i64)>,
}

impl Window {
    /// Where `t` of the media clock is on the output clock.
    fn out(&self, t: i64) -> i64 {
        t - self.start + self.offset
    }
}

impl Pump {
    /// Open the file at `path` for one read, its decoders as `options` say.
    pub fn open(path: &Path, options: PumpOptions) -> Result<Self, FfmpegError> {
        Self::open_source(MediaSource::File(path.to_owned()), options)
    }

    /// Open `source`, a file, a byte stream or a caller's packets, for one read, its decoders as `options` say. A
    /// byte stream is read here until FFmpeg knows its streams.
    ///
    /// A read of a packet source that is still being written waits for its packets until it ends or the read is
    /// cancelled; where a stream's parameters change, its decoder gives what it holds and opens again on the new ones.
    pub fn open_source(source: MediaSource, options: PumpOptions) -> Result<Self, FfmpegError> {
        let input = Input::open_source(source)?;
        let video = match (options.video, input.video.and_then(|i| Some((i, input.parameters(i)?)))) {
            (Some(opts), Some((index, params))) => {
                let mut route = plan(&params, opts);
                let (decoder, device) = open_video(&params, &mut route, opts)?;
                let rate = input.frame_rate(index);
                let falls_back = device.is_some() && route.has_next();
                Some(VideoDecoding {
                    index,
                    tb: input.time_base(index),
                    rate,
                    frame_rate: frame_rate(rate),
                    sent: Sent::new(index, PacketKind::Video, &decoder),
                    decoder,
                    device,
                    route,
                    by_device: None,
                    params,
                    options: opts,
                    replay: falls_back.then(Vec::new),
                    fallback: None,
                    generation: input.generation(index),
                })
            }
            _ => None,
        };
        let (sound, audio_info) = match input.audio.filter(|_| options.sound) {
            Some(index) => match open_audio(&input, index)? {
                Some((decoder, info)) => {
                    let sound = SoundDecoding {
                        index,
                        tb: input.time_base(index),
                        sent: Sent::new(index, PacketKind::Sound, &decoder),
                        decoder,
                        generation: input.generation(index),
                    };
                    (Some(sound), Some(info))
                }
                None => (None, None),
            },
            None => (None, None),
        };
        let info = SourceInfo {
            video: video.as_ref().map(|v| VideoInfo {
                width: v.decoder.width(),
                height: v.decoder.height(),
                frame_rate: v.frame_rate,
                length: input.length(),
                decode: v.route.at().device,
            }),
            audio: audio_info,
            length: input.length(),
        };
        let streams = Streams::new(&input);
        Ok(Self { input, video, sound, info, streams })
    }

    /// The parameters of each stream of the file, as it opened.
    pub fn streams(&self) -> impl Iterator<Item = &StreamParams> {
        self.streams.params()
    }

    /// The streams it decodes: video and audio only where it decodes them.
    pub fn info(&self) -> &SourceInfo {
        &self.info
    }

    /// Read the file to its end: each packet to every packet sink, each decoded frame to every frame sink, then
    /// finish every sink. `cancel` stops the read between two packets with [`FfmpegError::Cancelled`].
    ///
    /// A video frame that does not start after the one before it is dropped. A packet a decoder refuses as invalid
    /// data is skipped and told to every frame sink ([`FrameSink::skipped`]); a stream of which nothing decodes ends
    /// the read with the decoder's error.
    pub fn run(
        mut self,
        packets: &mut [&mut dyn PacketSink],
        frames: &mut [&mut dyn FrameSink],
        cancel: &AtomicBool,
    ) -> Result<Pumped, FfmpegError> {
        let mut state = State::new();
        let mut packet = Packet::empty();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(FfmpegError::Cancelled);
            }
            if !self.input.read(&mut packet, Follow::Until(cancel))? {
                break;
            }
            self.decode(&packet, &mut state, frames)?;
            if !packets.is_empty() {
                self.streams.give(&self.input, &packet, packets)?;
            }
        }
        self.decode_end(&mut state, frames)?;
        self.undecoded()?;
        let pumped = state.pumped(self.video.as_ref());
        for sink in packets.iter_mut() {
            sink.finish()?;
        }
        for sink in frames.iter_mut() {
            sink.finish(&pumped)?;
        }
        Ok(pumped)
    }
}

impl Pump {
    /// Read `ranges` of the file in their order, each from the frame on screen at its start to its end, and give the
    /// frame sinks what they hold on an output clock: the ranges back to back from tick 0. Then finish every sink.
    ///
    /// Each range seeks to the keyframe before its start (and further back where the container's index points past
    /// it) and decodes on. The first video frame given is the one on screen at the range's start, given from it;
    /// a frame across the range's end is given to the end. Sound is cut to the sample: from the sample nearest the
    /// start, given at the range's start on the output clock, to the sample nearest the end; each sound's start
    /// on the range's grid of samples. [`Pumped`] counts the output clock. `cancel` stops the
    /// read between two packets with [`FfmpegError::Cancelled`].
    pub fn run_ranges(
        mut self,
        ranges: &[TickSpan],
        frames: &mut [&mut dyn FrameSink],
        cancel: &AtomicBool,
    ) -> Result<Pumped, FfmpegError> {
        let mut state = State::new();
        let mut offset = 0_i64;
        for span in ranges {
            let (start, end) = (span.start().0, span.end().0);
            for tries in 0.. {
                let target = seek_target(start, PREROLL.0, tries);
                self.input.seek(target)?;
                if let Some(v) = self.video.as_mut() {
                    v.decoder.flush();
                    v.sent.restart(&v.decoder);
                    if let Some(replay) = v.replay.as_mut() {
                        replay.clear();
                    }
                }
                if let Some(s) = self.sound.as_mut() {
                    s.decoder.flush();
                    s.sent.restart(&s.decoder);
                }
                state.last = None;
                state.window = Some(Window {
                    start,
                    end,
                    offset,
                    target,
                    checked: false,
                    retry: false,
                    sound_decides: self.video.is_none(),
                    video_done: self.video.is_none(),
                    sound_done: self.sound.is_none(),
                    held: Vec::new(),
                });
                if !self.read_window(&mut state, frames, cancel)? {
                    break;
                }
            }
            offset = offset.saturating_add(end - start);
        }
        state.window = None;
        let pumped = state.pumped(self.video.as_ref());
        for sink in frames.iter_mut() {
            sink.finish(&pumped)?;
        }
        Ok(pumped)
    }

    /// Read the range of `state`'s window: true where the seek landed after its start and must step back.
    fn read_window(&mut self, state: &mut State, frames: &mut [&mut dyn FrameSink], cancel: &AtomicBool) -> Result<bool, FfmpegError> {
        let mut packet = Packet::empty();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(FfmpegError::Cancelled);
            }
            if !self.input.read(&mut packet, Follow::Until(cancel))? {
                self.decode_end(state, frames)?;
                if state.window.as_ref().is_some_and(|w| w.target <= 0) {
                    self.undecoded()?;
                }
                break;
            }
            self.decode(&packet, state, frames)?;
            let w = state.window.as_ref().expect("a read over ranges has its window");
            if w.retry {
                return Ok(true);
            }
            if w.video_done && w.sound_done {
                break;
            }
        }
        let w = state.window.as_mut().expect("a read over ranges has its window");
        if w.retry {
            return Ok(true);
        }
        if !w.checked {
            w.checked = true;
            give_held(state, frames)?;
        }
        Ok(false)
    }
}

impl Pump {
    /// Send `packet` to its stream's decoder, where the pump decodes that stream, and give on what it decodes; a
    /// decoder whose stream's parameters changed gives what it holds and opens again first.
    fn decode(&mut self, packet: &Packet, state: &mut State, frames: &mut [&mut dyn FrameSink]) -> Result<(), FfmpegError> {
        let clock = self.input.clock;
        let stream = packet.stream();
        let generation = self.input.generation(stream);
        if let Some(v) = self.video.as_mut().filter(|v| v.index == stream) {
            if v.generation != generation {
                decode_video(v, None, clock, state, frames)?;
                reopen_video(v, &self.input)?;
            }
            decode_video(v, Some(packet), clock, state, frames)?;
        } else if let Some(s) = self.sound.as_mut().filter(|s| s.index == stream) {
            if s.generation != generation {
                s.sent.end(&mut s.decoder).map_err(ff("decode the audio"))?;
                drain_sound(s, clock, state, frames)?;
                reopen_sound(s, &self.input)?;
            }
            let span = span_of(packet, s.tb, clock, None);
            if let Some(skipped) = s.sent.send(&mut s.decoder, packet, span).map_err(ff("decode the audio"))? {
                give_skipped(state, &skipped, frames)?;
            }
            drain_sound(s, clock, state, frames)?;
        }
        Ok(())
    }

    /// The file ended: give on what the decoders still hold.
    fn decode_end(&mut self, state: &mut State, frames: &mut [&mut dyn FrameSink]) -> Result<(), FfmpegError> {
        let clock = self.input.clock;
        if let Some(v) = self.video.as_mut() {
            decode_video(v, None, clock, state, frames)?;
        }
        if let Some(s) = self.sound.as_mut() {
            s.sent.end(&mut s.decoder).map_err(ff("decode the audio"))?;
            drain_sound(s, clock, state, frames)?;
        }
        Ok(())
    }

    /// The error of a read from the file's start to its end that decoded nothing of a stream whose packets the decoder
    /// refused.
    fn undecoded(&self) -> Result<(), FfmpegError> {
        self.video.as_ref().map_or(Ok(()), |v| v.sent.undecoded())?;
        self.sound.as_ref().map_or(Ok(()), |s| s.sent.undecoded())
    }
}

/// Send `packet` to the video decoder, `None` for the file's end, and give on what it decodes.
///
/// Where the device fails within its first packets or does not take the stream, the next place takes over and decodes
/// them again; the frames it gives again, at or before the last one given, are dropped.
fn decode_video(
    v: &mut VideoDecoding,
    packet: Option<&Packet>,
    clock: Clock,
    state: &mut State,
    sinks: &mut [&mut dyn FrameSink],
) -> Result<(), FfmpegError> {
    if let (Some(replay), Some(p)) = (v.replay.as_mut(), packet) {
        if replay.len() < REPLAY_PACKETS_MAX {
            replay.push(share(p)?);
        } else {
            v.replay = None;
        }
    }
    let Err(mut error) = feed_video(v, packet, clock, state, sinks) else {
        return Ok(());
    };
    let Some(replay) = v.replay.take() else {
        return Err(error);
    };
    // each place that is left decodes the packets again, until one of them takes them
    loop {
        let FfmpegError::Ffmpeg { step, source } = error else {
            return Err(error);
        };
        if !v.falls_back() {
            return Err(error);
        }
        // a refusal is noted where it is seen, and a stream's broken start is not the device's fault
        if v.by_device != Some(false) && source.0 != ffmpeg_next::Error::InvalidData {
            v.route.failed();
        }
        let from = v.route.at().device;
        (v.decoder, v.device) = open_video(&v.params, &mut v.route, v.options)?;
        v.by_device = None;
        let to = v.route.at().device;
        if from != to {
            v.fallback = Some(Fallback { from, to, step, cause: source });
        }
        v.sent.restart(&v.decoder);
        // the refusals of a place that has another after it go on being errors while it decodes them
        v.replay = v.falls_back().then(Vec::new);
        let end = packet.is_none().then_some(None);
        let fed = (replay.iter().map(Some).chain(end)).try_for_each(|p| feed_video(v, p, clock, state, sinks));
        match fed {
            Ok(()) => {
                v.replay = v.falls_back().then_some(replay);
                return Ok(());
            }
            Err(e) => error = e,
        }
    }
}

impl VideoDecoding {
    /// Whether another place decodes the stream where the device does not.
    fn falls_back(&self) -> bool {
        self.device.is_some() && self.route.has_next()
    }

    /// Note who decoded the frame in `state`; the error of a device that does not take the stream, where the packets
    /// are still held for the next place.
    fn decoded(&mut self, pixel: Pixel) -> Result<(), FfmpegError> {
        let by_device = self.device.is_some_and(|device| device.pixel == pixel);
        if self.device.is_none() || self.by_device == Some(by_device) {
            return Ok(());
        }
        self.by_device = Some(by_device);
        if by_device {
            self.route.decoded();
            return Ok(());
        }
        self.route.refused();
        if self.replay.is_some() { Err(device_refuses()) } else { Ok(()) }
    }
}

/// Open the video decoder again on its stream's parameters as they are now, on the same devices; the old decoder has
/// given every frame it held.
fn reopen_video(v: &mut VideoDecoding, input: &Input) -> Result<(), FfmpegError> {
    let params = input.parameters(v.index).ok_or_else(|| FfmpegError::NoVideo { input: input.name.clone() })?;
    let options = match v.fallback {
        Some(f) => VideoOptions { device: f.to, fallback: f.to, ..v.options },
        None => v.options,
    };
    v.route = plan(&params, options);
    (v.decoder, v.device) = open_video(&params, &mut v.route, options)?;
    v.by_device = None;
    v.sent.restart(&v.decoder);
    v.params = params;
    v.tb = input.time_base(v.index);
    v.rate = input.frame_rate(v.index);
    v.frame_rate = frame_rate(v.rate);
    v.replay = v.falls_back().then(Vec::new);
    v.generation = input.generation(v.index);
    Ok(())
}

/// Open the audio decoder again on its stream's parameters as they are now; the old one has given all it held.
fn reopen_sound(s: &mut SoundDecoding, input: &Input) -> Result<(), FfmpegError> {
    let (decoder, _) = open_audio(input, s.index)?.ok_or_else(|| FfmpegError::NoAudio { input: input.name.clone() })?;
    s.decoder = decoder;
    s.sent.restart(&s.decoder);
    s.tb = input.time_base(s.index);
    s.generation = input.generation(s.index);
    Ok(())
}

/// Send `packet` to the video decoder, `None` for the file's end, then give on every frame it has ready.
///
/// A packet refused as invalid data is skipped, but for a device within its first packets: there the refusal may be
/// the device's, so it comes back as the error the fallback takes over at, and the fallback decides.
fn feed_video(
    v: &mut VideoDecoding,
    packet: Option<&Packet>,
    clock: Clock,
    state: &mut State,
    sinks: &mut [&mut dyn FrameSink],
) -> Result<(), FfmpegError> {
    match packet {
        Some(p) => {
            let span = span_of(p, v.tb, clock, Some(v.rate));
            if let Some(skipped) = v.sent.send(&mut v.decoder, p, span).map_err(ff("decode the video"))? {
                skip_video(v, &skipped, state, sinks)?;
            }
        }
        None => v.sent.end(&mut v.decoder).map_err(ff("decode the video"))?,
    }
    drain_video(v, clock, state, sinks)
}

/// Tell the sinks of a video packet the decoder refused; an error where a fallback may take over instead.
fn skip_video(v: &VideoDecoding, skipped: &SkippedPacket, state: &mut State, sinks: &mut [&mut dyn FrameSink]) -> Result<(), FfmpegError> {
    if v.replay.is_some() {
        return Err(refused(skipped.kind, skipped.cause));
    }
    give_skipped(state, skipped, sinks)
}

/// Count a packet a decoder refused and tell the sinks: in a read over ranges, its part of the range on the output clock,
/// and nothing of a packet outside it.
fn give_skipped(state: &mut State, skipped: &SkippedPacket, sinks: &mut [&mut dyn FrameSink]) -> Result<(), FfmpegError> {
    state.skipped.count(skipped.kind);
    let mut told = *skipped;
    if let (Some(w), Some(span)) = (state.window.as_ref(), skipped.span) {
        let (start, end) = (span.start().0, span.end().0);
        if start >= w.end || end < w.start || (end == w.start && start < end) {
            return Ok(());
        }
        told.span = TickSpan::new(Tick(w.out(start.max(w.start))), Tick(w.out(end.min(w.end))));
    }
    for sink in sinks.iter_mut() {
        sink.skipped(&told)?;
    }
    Ok(())
}

/// Give every frame the video decoder has ready to the sinks, copied to memory where the device decoded it.
fn drain_video(v: &mut VideoDecoding, clock: Clock, state: &mut State, sinks: &mut [&mut dyn FrameSink]) -> Result<(), FfmpegError> {
    loop {
        match v.sent.receive(&mut v.decoder, &mut state.decoded) {
            Received::Frame => {}
            Received::Skipped(skipped) => {
                skip_video(v, &skipped, state, sinks)?;
                continue;
            }
            Received::Empty => break,
        }
        v.decoded(state.decoded.format())?;
        let frame = match v.device {
            Some(device) if state.decoded.format() == device.pixel => {
                hw::download(&state.decoded, &mut state.copied)?;
                state.on_device += 1;
                &mut state.copied
            }
            _ => &mut state.decoded,
        };
        let Some(ts) = frame.timestamp().or_else(|| frame.pts()) else {
            continue;
        };
        let t = clock.at(ts, v.tb);
        if state.last.is_some_and(|last| t <= last) {
            continue;
        }
        let end = frame_end(frame, ts, v.tb, clock, v.rate).max(t.saturating_add(1));
        state.last = Some(t);
        if let Some(span) = state.span.as_mut() {
            span.video_at = Some(t);
            if end <= span.from {
                continue;
            }
            span.given = span.given.max(end);
        }
        let (t, end) = match state.window.as_mut() {
            None => (t, end),
            Some(w) => {
                if !w.checked {
                    if t > w.start && w.target > 0 {
                        w.retry = true;
                        return Ok(());
                    }
                    w.checked = true;
                    let held = std::mem::take(&mut w.held);
                    for (sound, start) in &held {
                        give_sound(state.window.as_mut().expect("in a window"), &mut state.sound_end, sound, *start, sinks)?;
                    }
                }
                let w = state.window.as_mut().expect("in a window");
                if end <= w.start {
                    continue;
                }
                if t >= w.end {
                    w.video_done = true;
                    continue;
                }
                (w.out(t.max(w.start)), w.out(end.min(w.end)))
            }
        };
        state.video_end = Some(end);
        state.video_frames += 1;
        set_matrix(frame);
        frame.set_pts(Some(t));
        let decoded = DecodedVideo::new(frame, t, end, v.frame_rate);
        for sink in sinks.iter_mut() {
            sink.video(&decoded)?;
        }
    }
    Ok(())
}

/// Give every frame the audio decoder has ready to the sinks; in a read over ranges, cut to the range.
fn drain_sound(s: &mut SoundDecoding, clock: Clock, state: &mut State, sinks: &mut [&mut dyn FrameSink]) -> Result<(), FfmpegError> {
    loop {
        match s.sent.receive(&mut s.decoder, &mut state.audio) {
            Received::Frame => {}
            Received::Skipped(skipped) => {
                give_skipped(state, &skipped, sinks)?;
                continue;
            }
            Received::Empty => break,
        }
        let Some(ts) = state.audio.timestamp().or_else(|| state.audio.pts()) else {
            continue;
        };
        let start = clock.at(ts, s.tb);
        if let Some(span) = state.span.as_mut() {
            span.sound_at = Some(start);
        }
        let Some(w) = state.window.as_mut() else {
            let sound = DecodedSound { frame: &state.audio, start };
            state.sound_end = Some(state.sound_end.map_or(sound.end().0, |e| e.max(sound.end().0)));
            if let Some(span) = state.span.as_mut() {
                span.given = span.given.max(sound.end().0);
            }
            for sink in sinks.iter_mut() {
                sink.sound(&sound)?;
            }
            continue;
        };
        if !w.checked {
            if w.sound_decides {
                if start > w.start - PREROLL.0 && w.target > 0 {
                    w.retry = true;
                    return Ok(());
                }
                w.checked = true;
            } else if w.held.len() < HELD_SOUND_MAX {
                w.held.push((state.audio.clone(), start));
                continue;
            } else {
                w.checked = true;
                give_held(state, sinks)?;
            }
        }
        let w = state.window.as_mut().expect("in a window");
        give_sound(w, &mut state.sound_end, &state.audio, start, sinks)?;
    }
    Ok(())
}

/// Give the sound a window held to the sinks.
fn give_held(state: &mut State, sinks: &mut [&mut dyn FrameSink]) -> Result<(), FfmpegError> {
    let Some(w) = state.window.as_mut() else {
        return Ok(());
    };
    let held = std::mem::take(&mut w.held);
    for (sound, start) in &held {
        give_sound(w, &mut state.sound_end, sound, *start, sinks)?;
    }
    Ok(())
}

/// Give the samples of `frame`, starting at `start` of the media clock, that fall in the window `w` to the sinks,
/// on the output clock.
fn give_sound(
    w: &mut Window,
    sound_end: &mut Option<i64>,
    frame: &frame::Audio,
    start: i64,
    sinks: &mut [&mut dyn FrameSink],
) -> Result<(), FfmpegError> {
    let rate = i128::from(frame.rate().max(1));
    let n = frame.samples();
    // the sample nearest `t`, counted from the frame's start: a frame's start is rounded to the ns
    let sample_at = |t: i64| -> usize {
        let k = (i128::from(t - start) * rate * 2 + NS_PER_S).div_euclid(2 * NS_PER_S).max(0);
        usize::try_from(k).unwrap_or(usize::MAX).min(n)
    };
    if start >= w.end {
        w.sound_done = true;
        return Ok(());
    }
    let (skip, keep) = (sample_at(w.start), sample_at(w.end));
    if skip >= keep {
        return Ok(());
    }
    // on the range's sample grid: a frame cut at the range's start begins the range on the output clock
    let k = if skip > 0 {
        0
    } else {
        (i128::from(start - w.start) * rate * 2 + NS_PER_S).div_euclid(2 * NS_PER_S)
    };
    let out = w.offset + i64::try_from(k * NS_PER_S / rate).unwrap_or(i64::MAX);
    let cut;
    let sound = if skip == 0 && keep == n {
        DecodedSound { frame, start: out }
    } else {
        cut = trim(frame, skip, keep);
        DecodedSound { frame: &cut, start: out }
    };
    let kept = i128::try_from(keep - skip).unwrap_or(i128::MAX);
    let end = w.offset + i64::try_from((k + kept) * NS_PER_S / rate).unwrap_or(i64::MAX);
    *sound_end = Some(sound_end.map_or(end, |e| e.max(end)));
    for sink in sinks.iter_mut() {
        sink.sound(&sound)?;
    }
    Ok(())
}

/// Samples `from..to` of `frame`, a copy.
pub(crate) fn trim(frame: &frame::Audio, from: usize, to: usize) -> frame::Audio {
    let layout = if frame.channel_layout().channels() > 0 {
        frame.channel_layout()
    } else {
        ChannelLayout::default(i32::from(frame.channels()))
    };
    let format = frame.format();
    let mut out = frame::Audio::new(format, to - from, layout);
    out.set_rate(frame.rate());
    let width = format.bytes();
    let (planes, per) = if format.is_planar() {
        (usize::from(frame.channels()), width)
    } else {
        (1, width * usize::from(frame.channels()))
    };
    for i in 0..planes {
        let src = frame.data(i).get(from * per..to * per).expect("a frame holds its samples");
        if let Some(dst) = out.data_mut(i).get_mut(..src.len()) {
            dst.copy_from_slice(src);
        }
    }
    out
}
