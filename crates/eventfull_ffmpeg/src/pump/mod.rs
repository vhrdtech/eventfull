//! The pump: one read of a file, its packets to packet sinks and its decoded frames and sound to frame sinks.

mod cadence;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use eventfull_picture::{FrameRate, HwDecode, PixelFormat, VideoInfo};
use eventfull_time::Tick;
use ffmpeg_next::{Packet, Rational, codec, decoder, frame};

use crate::error::{FfmpegError, ff};
use crate::source::{Clock, Input, frame_end, frame_rate, open_audio};
use crate::video::frames::{passed, planes, set_matrix};
use crate::video::{Device, Fallback, VideoOptions, open_video};
use crate::{PlaneRef, SourceInfo, hw};

pub(crate) use self::cadence::Cadence;

/// Video packets a pump keeps from the file's start, to decode them again on the fallback where the device fails
/// within them: a device that fails later is not given up.
const REPLAY_PACKETS_MAX: usize = 64;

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

/// A packet read from the file, as a packet sink gets it.
pub struct SourcePacket<'a> {
    pub(crate) packet: &'a Packet,
    kind: PacketKind,
    start: Option<Tick>,
}

impl SourcePacket<'_> {
    /// Its stream.
    pub fn kind(&self) -> PacketKind {
        self.kind
    }

    /// Its presentation time on the media clock, where the file gives one.
    pub fn start(&self) -> Option<Tick> {
        self.start
    }

    /// Whether a decoder can start from it.
    pub fn keyframe(&self) -> bool {
        self.packet.is_key()
    }

    /// Its bytes, compressed.
    pub fn data(&self) -> &[u8] {
        self.packet.data().unwrap_or_default()
    }

    /// The index of its stream in the file.
    pub(crate) fn stream(&self) -> usize {
        self.packet.stream()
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

impl DecodedSound<'_> {
    /// Where its first sample is on the media clock.
    pub fn start(&self) -> Tick {
        Tick(self.start)
    }

    /// Where it ends: after its last sample.
    pub fn end(&self) -> Tick {
        let ns = i128::from(self.samples() as u64) * crate::source::NANOS / i128::from(self.rate().max(1));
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
    /// The device given up for the fallback within its first packets; `None` where none was.
    pub fallback: Option<Fallback>,
}

/// Where a pump's packets go: each packet read, in the file's order.
pub trait PacketSink {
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
    device: Option<Device>,
    decode: HwDecode,
    /// The stream's codec parameters, for the fallback's decoder.
    params: codec::Parameters,
    options: VideoOptions,
    /// The packets sent to the device from the start; `None` past [`REPLAY_PACKETS_MAX`], after a fallback, or where
    /// there is none.
    replay: Option<Vec<Packet>>,
    fallback: Option<Fallback>,
}

/// The audio decoder of a pump.
struct SoundDecoding {
    index: usize,
    tb: Rational,
    decoder: decoder::Audio,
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
}

impl Pump {
    /// Open the file at `path` for one read, its decoders as `options` say.
    pub fn open(path: &Path, options: PumpOptions) -> Result<Self, FfmpegError> {
        let input = Input::open(path)?;
        let video = match (options.video, input.video.and_then(|i| input.input.stream(i))) {
            (Some(opts), Some(stream)) => {
                let params = stream.parameters();
                let (decoder, device, decode) = open_video(&params, opts)?;
                let rate = stream.avg_frame_rate();
                let falls_back = decode != HwDecode::Software && decode != opts.fallback;
                Some(VideoDecoding {
                    index: stream.index(),
                    tb: stream.time_base(),
                    rate,
                    frame_rate: frame_rate(rate),
                    decoder,
                    device,
                    decode,
                    params,
                    options: opts,
                    replay: falls_back.then(Vec::new),
                    fallback: None,
                })
            }
            _ => None,
        };
        let (sound, audio_info) = match input.audio.filter(|_| options.sound) {
            Some(index) => match open_audio(&input, index)? {
                Some((decoder, info)) => (Some(SoundDecoding { index, tb: input.time_base(index), decoder }), Some(info)),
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
                decode: v.decode,
            }),
            audio: audio_info,
            length: input.length(),
        };
        Ok(Self { input, video, sound, info })
    }

    /// The streams it decodes: video and audio only where it decodes them.
    pub fn info(&self) -> &SourceInfo {
        &self.info
    }

    /// The file's container, for a remux of its streams.
    pub(crate) fn input(&self) -> &Input {
        &self.input
    }

    /// Read the file to its end: each packet to every packet sink, each decoded frame to every frame sink, then
    /// finish every sink. `cancel` stops the read between two packets with [`FfmpegError::Cancelled`].
    ///
    /// A video frame that does not start after the one before it is dropped.
    pub fn run(
        mut self,
        packets: &mut [&mut dyn PacketSink],
        frames: &mut [&mut dyn FrameSink],
        cancel: &AtomicBool,
    ) -> Result<Pumped, FfmpegError> {
        let mut state = State {
            decoded: frame::Video::empty(),
            copied: frame::Video::empty(),
            audio: frame::Audio::empty(),
            last: None,
            video_end: None,
            sound_end: None,
            video_frames: 0,
            on_device: 0,
        };
        let clock = self.input.clock;
        let mut packet = Packet::empty();
        loop {
            if cancel.load(Ordering::Relaxed) {
                return Err(FfmpegError::Cancelled);
            }
            match packet.read(&mut self.input.input) {
                Ok(()) => {}
                Err(ffmpeg_next::Error::Eof) => break,
                Err(e) => return Err(ff("read the file")(e)),
            }
            let stream = packet.stream();
            if let Some(v) = self.video.as_mut().filter(|v| v.index == stream) {
                decode_video(v, Some(&packet), clock, &mut state, frames)?;
            } else if let Some(s) = self.sound.as_mut().filter(|s| s.index == stream) {
                s.decoder.send_packet(&packet).map_err(ff("decode the audio"))?;
                drain_sound(s, clock, &mut state, frames)?;
            }
            let kind = match stream {
                i if Some(i) == self.input.video => PacketKind::Video,
                i if Some(i) == self.input.audio => PacketKind::Sound,
                i => PacketKind::Other(i),
            };
            let start = packet.pts().map(|p| Tick(clock.at(p, self.input.time_base(stream))));
            let source = SourcePacket { packet: &packet, kind, start };
            for sink in packets.iter_mut() {
                sink.packet(&source)?;
            }
        }
        if let Some(v) = self.video.as_mut() {
            decode_video(v, None, clock, &mut state, frames)?;
        }
        if let Some(s) = self.sound.as_mut() {
            s.decoder.send_eof().map_err(ff("decode the audio"))?;
            drain_sound(s, clock, &mut state, frames)?;
        }
        let pumped = Pumped {
            video_end: state.video_end.map(Tick),
            sound_end: state.sound_end.map(Tick),
            video_frames: state.video_frames,
            decoded_on: self.video.as_ref().map(|v| if state.on_device > 0 { v.decode } else { HwDecode::Software }),
            fallback: self.video.as_ref().and_then(|v| v.fallback),
        };
        for sink in packets.iter_mut() {
            sink.finish()?;
        }
        for sink in frames.iter_mut() {
            sink.finish(&pumped)?;
        }
        Ok(pumped)
    }
}

/// Send `packet` to the video decoder, `None` for the file's end, and give on what it decodes.
///
/// Where the device fails within its first packets, the fallback takes over and decodes them again; the frames it
/// gives again, at or before the last one given, are dropped.
fn decode_video(
    v: &mut VideoDecoding,
    packet: Option<&Packet>,
    clock: Clock,
    state: &mut State,
    sinks: &mut [&mut dyn FrameSink],
) -> Result<(), FfmpegError> {
    if let (Some(replay), Some(p)) = (v.replay.as_mut(), packet) {
        if replay.len() < REPLAY_PACKETS_MAX {
            replay.push(p.clone());
        } else {
            v.replay = None;
        }
    }
    let Err(error) = feed_video(v, packet, clock, state, sinks) else {
        return Ok(());
    };
    let (FfmpegError::Ffmpeg { step, source }, Some(replay)) = (&error, v.replay.take()) else {
        return Err(error);
    };
    let (decoder, device, decode) = open_video(&v.params, VideoOptions::only(v.options.fallback))?;
    v.fallback = Some(Fallback { from: v.decode, to: decode, step, cause: *source });
    (v.decoder, v.device, v.decode) = (decoder, device, decode);
    for p in &replay {
        feed_video(v, Some(p), clock, state, sinks)?;
    }
    if packet.is_none() {
        feed_video(v, None, clock, state, sinks)?;
    }
    Ok(())
}

/// Send `packet` to the video decoder, `None` for the file's end, then give on every frame it has ready.
fn feed_video(
    v: &mut VideoDecoding,
    packet: Option<&Packet>,
    clock: Clock,
    state: &mut State,
    sinks: &mut [&mut dyn FrameSink],
) -> Result<(), FfmpegError> {
    match packet {
        Some(p) => v.decoder.send_packet(p),
        None => v.decoder.send_eof(),
    }
    .map_err(ff("decode the video"))?;
    drain_video(v, clock, state, sinks)
}

/// Give every frame the video decoder has ready to the sinks, copied to memory where the device decoded it.
fn drain_video(v: &mut VideoDecoding, clock: Clock, state: &mut State, sinks: &mut [&mut dyn FrameSink]) -> Result<(), FfmpegError> {
    while v.decoder.receive_frame(&mut state.decoded).is_ok() {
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

/// Give every frame the audio decoder has ready to the sinks.
fn drain_sound(s: &mut SoundDecoding, clock: Clock, state: &mut State, sinks: &mut [&mut dyn FrameSink]) -> Result<(), FfmpegError> {
    while s.decoder.receive_frame(&mut state.audio).is_ok() {
        let Some(ts) = state.audio.timestamp().or_else(|| state.audio.pts()) else {
            continue;
        };
        let sound = DecodedSound { frame: &state.audio, start: clock.at(ts, s.tb) };
        state.sound_end = Some(state.sound_end.map_or(sound.end().0, |e| e.max(sound.end().0)));
        for sink in sinks.iter_mut() {
            sink.sound(&sound)?;
        }
    }
    Ok(())
}
