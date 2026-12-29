//! A file opened for reading: its streams, its media clock, the probe and the seek both readers share.

use std::num::{NonZeroU16, NonZeroU32};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use eventfull_picture::{FrameRate, HwDecode, VideoInfo};
use eventfull_sound::AudioInfo;
use eventfull_time::{Tick, Ticks};
use ffmpeg_next::{Packet, Rational, codec, decoder, format, frame, media};

use crate::MediaSource;
use crate::error::{FfmpegError, PacketsError, ff};
use crate::held::add_side_data;
use crate::packet_source::{HeldPacket, Next, PacketSource};
use crate::params::StreamParams;
use crate::pump::PacketKind;

/// Nanoseconds in a second: the media clock's ticks.
pub(crate) const NS_PER_S: i128 = 1_000_000_000;

/// The step back from a seek's target when the first frame after the seek starts after it: then doubled until a
/// frame starts at or before the target. A container's index may point past the target, as MPEG-TS's often does.
const SEEK_BACK: Ticks = Ticks(1_000_000_000);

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
        let ns = i128::from(ts) * i128::from(tb.numerator()) * NS_PER_S / i128::from(tb.denominator().max(1)) - self.start;
        i64::try_from(ns).unwrap_or(if ns < 0 { i64::MIN } else { i64::MAX })
    }
}

/// How long a read that follows a growing [`PacketSource`] waits for it at a time before it looks at its cancel
/// flag again.
pub(crate) const WAIT_SLICE: Duration = Duration::from_millis(100);

/// What a read does where a packet source has no packet yet but is still being written.
#[derive(Clone, Copy)]
pub(crate) enum Follow<'a> {
    /// Take it as the end, as of a file still being written.
    No,
    /// Wait for it, until the flag is set.
    Until(&'a AtomicBool),
}

/// Where the packets come from, with their media clock and the best video and audio stream.
pub(crate) struct Input {
    demux: Demux,
    pub(crate) video: Option<usize>,
    pub(crate) audio: Option<usize>,
    pub(crate) clock: Clock,
    /// What it is, for errors: the file's path, or the packet source's name.
    pub(crate) name: String,
    /// Whether what was read can be read again: not from a byte stream.
    reads_again: bool,
}

/// FFmpeg's demuxer over a file or a byte stream, or a caller's packets.
enum Demux {
    Container(format::context::Input),
    Packets(Packets),
}

/// A packet source and its streams' parameters as last given.
struct Packets {
    source: Box<dyn PacketSource>,
    /// By stream index.
    streams: Vec<Option<Known>>,
}

/// A packet source's stream.
#[derive(Clone)]
struct Known {
    plain: StreamParams,
    params: codec::Parameters,
    /// Changes of its parameters since the source opened that a decoder opened on the old ones cannot take.
    generation: u32,
}

/// Codecs whose decoders take their whole setup from the setup bytes and the packets, never the stream's bit rate: a
/// change of the bit rate alone, a demuxer's estimate that each take of a live stream makes anew, keeps their decoder.
const BIT_RATE_UNREAD: [&str; 6] = ["h264", "hevc", "av1", "vp9", "aac", "opus"];

/// Whether a decoder opened on `old` decodes on with `new`: the same, or apart only in a bit rate its codec's decoder
/// does not read.
fn decodes_on(old: &StreamParams, new: &StreamParams) -> bool {
    old == new || (BIT_RATE_UNREAD.contains(&new.codec.as_str()) && *old == StreamParams { bit_rate: old.bit_rate, ..new.clone() })
}

impl Packets {
    /// Take `plain` as stream `plain.index`'s parameters from here on.
    fn apply(&mut self, plain: StreamParams) -> Result<(), FfmpegError> {
        let index = plain.index;
        let params = plain.to_parameters()?;
        if self.streams.len() <= index {
            if index >= STREAMS_MAX {
                return Err(PacketsError::UnknownStream { stream: index }.into());
            }
            self.streams.resize_with(index + 1, || None);
        }
        let slot = self.streams.get_mut(index).expect("resized to hold the index");
        let generation = match slot.as_ref() {
            None => 0,
            Some(k) if decodes_on(&k.plain, &plain) => k.generation,
            Some(k) => k.generation.wrapping_add(1),
        };
        *slot = Some(Known { plain, params, generation });
        Ok(())
    }

    fn known(&self, index: usize) -> Option<&Known> {
        self.streams.get(index).and_then(Option::as_ref)
    }
}

/// What [`Input::next`] read.
pub(crate) enum Read {
    /// A packet, into the packet given.
    Packet,
    /// A change of a stream's parameters, taken: they apply to its packets from here on.
    Params(Box<StreamParams>),
    /// The end, or no packet yet where the read does not wait.
    End,
}

/// The streams' parameters as a packet source gave them up to a point, to go back to ([`Input::mark`]).
pub(crate) struct Mark(Option<Vec<Option<Known>>>);

/// The most streams a packet source's parameters may name: a container holds a handful.
pub(crate) const STREAMS_MAX: usize = 1024;

impl Input {
    /// Open the file at `path`.
    pub(crate) fn open(path: &Path) -> Result<Self, FfmpegError> {
        Self::open_source(MediaSource::File(path.to_owned()))
    }

    /// Open `source`: a file, a byte stream read until FFmpeg knows its streams, or a caller's packets.
    pub(crate) fn open_source(source: MediaSource) -> Result<Self, FfmpegError> {
        init()?;
        let reads_again = !matches!(source, MediaSource::Stream(_));
        let (input, name) = match source {
            MediaSource::File(path) => (format::input(&path), path.display().to_string()),
            MediaSource::Stream(read) => (
                format::context::StreamIo::from_read(read).and_then(|io| format::input_from_stream(io, None, None)),
                "a byte stream".to_owned(),
            ),
            MediaSource::Packets(source) => return Self::open_packets(source),
        };
        let input = input.map_err(ff("open the file"))?;
        let video = input.streams().best(media::Type::Video).map(|s| s.index());
        let audio = input.streams().best(media::Type::Audio).map(|s| s.index());
        let clock = Clock { start: start(&input, video, audio) };
        Ok(Self {
            demux: Demux::Container(input),
            video,
            audio,
            clock,
            name,
            reads_again,
        })
    }

    /// Open a caller's packets: their first video and sound stream are the ones decoded.
    fn open_packets(source: Box<dyn PacketSource>) -> Result<Self, FfmpegError> {
        let plain = source.streams().to_vec();
        let clock = Clock { start: source.origin_ns() };
        let name = source.name();
        let mut packets = Packets { source, streams: Vec::new() };
        for p in plain {
            packets.apply(p)?;
        }
        let first = |kind: PacketKind| packets.streams.iter().flatten().find(|k| k.plain.kind == kind).map(|k| k.plain.index);
        let (video, audio) = (first(PacketKind::Video), first(PacketKind::Sound));
        Ok(Self {
            demux: Demux::Packets(packets),
            video,
            audio,
            clock,
            name,
            reads_again: true,
        })
    }

    /// Whether what was read can be read again, by a seek back.
    pub(crate) fn reads_again(&self) -> bool {
        self.reads_again
    }

    /// How many streams it has: one more than the highest index.
    pub(crate) fn stream_count(&self) -> usize {
        match &self.demux {
            Demux::Container(input) => input.streams().count(),
            Demux::Packets(p) => p.streams.len(),
        }
    }

    /// Stream `index`'s codec parameters as they are now.
    pub(crate) fn parameters(&self, index: usize) -> Option<codec::Parameters> {
        match &self.demux {
            Demux::Container(input) => input.stream(index).map(|s| s.parameters()),
            Demux::Packets(p) => p.known(index).map(|k| k.params.clone()),
        }
    }

    /// The stream `index`'s time base.
    pub(crate) fn time_base(&self, index: usize) -> Rational {
        match &self.demux {
            Demux::Container(input) => input.stream(index).map_or(Rational::new(1, 1), |s| s.time_base()),
            Demux::Packets(p) => p.known(index).map_or(Rational::new(1, 1), |k| k.plain.time_base.into()),
        }
    }

    /// The stream `index`'s average frame rate; 0/1 where it gives none.
    pub(crate) fn frame_rate(&self, index: usize) -> Rational {
        match &self.demux {
            Demux::Container(input) => input.stream(index).map_or(Rational::new(0, 1), |s| s.avg_frame_rate()),
            Demux::Packets(p) => p.known(index).and_then(|k| k.plain.video()?.frame_rate).map_or(Rational::new(0, 1), Rational::from),
        }
    }

    /// How many times stream `index`'s parameters changed since it opened in a way a decoder opened on the old ones
    /// cannot take: a decoder opened on another generation reopens. A
    /// container's decoders take a change in the stream itself, so its streams stay at 0.
    pub(crate) fn generation(&self, index: usize) -> u32 {
        match &self.demux {
            Demux::Container(_) => 0,
            Demux::Packets(p) => p.known(index).map_or(0, |k| k.generation),
        }
    }

    /// How long it is, as the container or the packet source says.
    pub(crate) fn length(&self) -> Option<Ticks> {
        match &self.demux {
            Demux::Container(input) => {
                let duration = input.duration();
                (duration != ffmpeg_next::ffi::AV_NOPTS_VALUE && duration >= 0).then(|| Ticks(duration.saturating_mul(1_000)))
            }
            Demux::Packets(p) => p.source.length(),
        }
    }

    /// Seek so that reading starts at or before `t` ns of the media clock, at the keyframe before it where the
    /// container has an index, or as the packet source's own index finds it. A tick at or before the start goes back
    /// to the file's first byte in a container whose timestamps may jump (MPEG-TS, MPEG-PS): it has no index, and a
    /// seek to its start by time lands after its first IDR picture.
    pub(crate) fn seek(&mut self, t: i64) -> Result<(), FfmpegError> {
        let _seek = logweaver_marks::span!("ffmpeg.seek", tick: i64 = t);
        let input = match &mut self.demux {
            Demux::Container(input) => input,
            Demux::Packets(p) => return p.source.seek(Tick(t)).map_err(|e| PacketsError::Source(e).into()),
        };
        if t <= 0 && rewind(input) {
            return Ok(());
        }
        let ns = i128::from(t) + self.clock.start;
        let us = i64::try_from(ns.div_euclid(1_000)).map_err(|_past| FfmpegError::Range { at: t })?;
        // ffmpeg-next passes a `..us` range as FFmpeg's inclusive upper bound
        let sought = if t <= 0 { input.seek(us, ..) } else { input.seek(us, ..us) };
        sought.map_err(ff("seek the file"))
    }

    /// Read the next packet into `packet`, letting go of the packet it held first: false at the end.
    ///
    /// A packet source's packet holds its bytes where they lie. Where the source has none yet but grows, `follow`
    /// says whether that is the current end or a wait. A change of a stream's parameters on the way is taken.
    pub(crate) fn read(&mut self, packet: &mut Packet, follow: Follow<'_>) -> Result<bool, FfmpegError> {
        loop {
            match self.next(packet, follow)? {
                Read::Packet => return Ok(true),
                Read::Params(_) => {}
                Read::End => return Ok(false),
            }
        }
    }

    /// Read the next packet into `packet`, as [`read`](Self::read) does, or say the change of a stream's parameters
    /// that comes before it.
    pub(crate) fn next(&mut self, packet: &mut Packet, follow: Follow<'_>) -> Result<Read, FfmpegError> {
        let p = match &mut self.demux {
            Demux::Container(input) => {
                return match read_packet(input, packet) {
                    Ok(()) => Ok(Read::Packet),
                    Err(ffmpeg_next::Error::Eof) => Ok(Read::End),
                    Err(e) => Err(ff("read the file")(e)),
                };
            }
            Demux::Packets(p) => p,
        };
        loop {
            match p.source.next().map_err(PacketsError::Source)? {
                Next::Packet(held) => {
                    if p.known(held.stream).is_none() {
                        return Err(PacketsError::UnknownStream { stream: held.stream }.into());
                    }
                    *packet = to_packet(held)?;
                    return Ok(Read::Packet);
                }
                Next::Params(plain) => {
                    p.apply(plain.clone())?;
                    return Ok(Read::Params(Box::new(plain)));
                }
                Next::End => return Ok(Read::End),
                Next::Pending => match follow {
                    Follow::No => return Ok(Read::End),
                    Follow::Until(cancel) => {
                        if cancel.load(Ordering::Relaxed) {
                            return Err(FfmpegError::Cancelled);
                        }
                        p.source.wait(WAIT_SLICE).map_err(PacketsError::Source)?;
                    }
                },
            }
        }
    }

    /// The streams' parameters as taken so far: [`rewind`](Self::rewind) goes back to them.
    pub(crate) fn mark(&self) -> Mark {
        match &self.demux {
            Demux::Container(_) => Mark(None),
            Demux::Packets(p) => Mark(Some(p.streams.clone())),
        }
    }

    /// Go back to the streams' parameters at `mark`, for packets read since to decode on them: each change read
    /// since is taken again with [`take`](Self::take) where its packets come. The packets read on stay as they are.
    pub(crate) fn rewind(&mut self, mark: Mark) {
        if let (Demux::Packets(p), Mark(Some(streams))) = (&mut self.demux, mark) {
            p.streams = streams;
        }
    }

    /// Take `plain` as stream `plain.index`'s parameters from here on, as a read that gives it does.
    pub(crate) fn take(&mut self, plain: StreamParams) -> Result<(), FfmpegError> {
        match &mut self.demux {
            Demux::Container(_) => Ok(()),
            Demux::Packets(p) => p.apply(plain),
        }
    }
}

/// The FFmpeg packet of `held`: its bytes where they lie, its timestamps, flags and side data.
pub(crate) fn to_packet(held: HeldPacket) -> Result<Packet, FfmpegError> {
    let mut packet = held.bytes.into_packet();
    packet.set_stream(held.stream);
    packet.set_pts(held.pts);
    packet.set_dts(held.dts);
    packet.set_duration(held.duration);
    if held.keyframe {
        packet.set_flags(ffmpeg_next::packet::Flags::KEY);
    }
    for (kind, data) in &held.side_data {
        add_side_data(&mut packet, *kind, data)?;
    }
    Ok(packet)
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
fn read_packet(input: &mut format::context::Input, packet: &mut Packet) -> Result<(), ffmpeg_next::Error> {
    *packet = Packet::empty();
    packet.read(input)
}

/// Where to seek for a read from `t` ns on the given try: `first_back` before it, then [`SEEK_BACK`] doubled
/// each further try.
pub(crate) fn seek_target(t: i64, first_back: i64, tries: u32) -> i64 {
    let back = match tries {
        0 => first_back,
        n => SEEK_BACK.0.max(first_back).saturating_mul(1_i64 << (n - 1).min(SEEK_DOUBLINGS_MAX)),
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
            (n, d) if n > 0 && d > 0 => i64::try_from(i128::from(d) * NS_PER_S / i128::from(n)).unwrap_or(i64::MAX),
            _ => (NS_PER_S / 30) as i64,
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
            i128::from(s.start_time()) * i128::from(tb.numerator()) * NS_PER_S / i128::from(tb.denominator().max(1))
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
    let Some(params) = input.parameters(index) else {
        return Ok(None);
    };
    let decoder = codec::context::Context::from_parameters(params)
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
    let video = match input.video.and_then(|i| Some((i, input.parameters(i)?))) {
        Some((index, params)) => {
            let decoder = codec::context::Context::from_parameters(params)
                .and_then(|c| c.decoder().video())
                .map_err(ff("open the video decoder"))?;
            Some(VideoInfo {
                width: decoder.width(),
                height: decoder.height(),
                frame_rate: frame_rate(input.frame_rate(index)),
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
