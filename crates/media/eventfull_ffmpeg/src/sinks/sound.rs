//! Sound sinks: raw samples, and an encoder's packets, to the caller or into a file.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use eventfull_sound::SoundShape;
use eventfull_time::Tick;
use ffmpeg_next::format::Sample;
use ffmpeg_next::format::sample::Type as Layout;
use ffmpeg_next::software::resampling;
use ffmpeg_next::{ChannelLayout, Packet, Rational, codec, encoder, frame};

use super::out::to_out;
use super::out::{EncodedFile, EncodedPacket, EncodedStream, PacketOut, Setup};
use super::place::{Placed, Placer};
use super::{Emit, Encoded, dictionary, encoder_named};
use crate::error::{FfmpegError, ff, io};
use crate::params::StreamParams;
use crate::pump::{DecodedSound, FrameSink, PacketKind, Pumped};
use crate::sound::resample;

/// Samples of silence written at once, per channel.
const SILENCE_CHUNK: u64 = 16 * 1024;

/// An encoder's frame where it gives no size of its own, samples per channel.
const FRAME_DEFAULT: usize = 4096;

/// How raw samples are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RawFormat {
    /// 32-bit floats, little-endian, -1 to 1.
    #[default]
    F32,
    /// 16-bit integers, little-endian.
    S16,
}

impl RawFormat {
    /// Bytes of a sample of one channel.
    pub fn bytes(self) -> usize {
        match self {
            Self::F32 => 4,
            Self::S16 => 2,
        }
    }
}

/// Where a [`RawSound`]'s samples go, each numbered from tick 0: sample `k` at `k / rate` of the media clock. They
/// come in order, each call's first sample the one after the call before.
pub trait SampleOut {
    /// Take `count` samples of silence per channel, from sample `first` on.
    fn silence(&mut self, first: u64, count: u64) -> Result<(), FfmpegError>;

    /// Take samples from sample `first` on: 32-bit floats from -1 to 1, the channels of each sample interleaved.
    fn samples(&mut self, first: u64, samples: &[f32]) -> Result<(), FfmpegError>;

    /// The sound ended: write what is left and close.
    fn finish(&mut self) -> Result<(), FfmpegError> {
        Ok(())
    }
}

/// Raw sound into a file: the channels of each sample interleaved, samples after samples, from the first given.
pub struct RawSoundFile {
    path: PathBuf,
    file: BufWriter<File>,
    format: RawFormat,
    channels: usize,
    bytes: Vec<u8>,
}

impl RawSoundFile {
    /// A file made at `path`, of `channels` channels in `format`.
    pub fn create(path: &Path, channels: u16, format: RawFormat) -> Result<Self, FfmpegError> {
        let file = BufWriter::new(File::create(path).map_err(io(path))?);
        Ok(Self {
            path: path.to_owned(),
            file,
            format,
            channels: usize::from(channels),
            bytes: Vec::new(),
        })
    }
}

impl SampleOut for RawSoundFile {
    fn silence(&mut self, _first: u64, count: u64) -> Result<(), FfmpegError> {
        let width = self.channels * self.format.bytes();
        let mut left = count;
        while left > 0 {
            let n = left.min(SILENCE_CHUNK);
            self.bytes.clear();
            self.bytes.resize(usize::try_from(n).expect("a chunk fits usize") * width, 0);
            self.file.write_all(&self.bytes).map_err(io(&self.path))?;
            left -= n;
        }
        Ok(())
    }

    fn samples(&mut self, _first: u64, samples: &[f32]) -> Result<(), FfmpegError> {
        self.bytes.clear();
        match self.format {
            RawFormat::F32 => self.bytes.extend(samples.iter().flat_map(|v| v.to_le_bytes())),
            RawFormat::S16 => self.bytes.extend(samples.iter().flat_map(|v| to_s16(*v).to_le_bytes())),
        }
        self.file.write_all(&self.bytes).map_err(io(&self.path))
    }

    fn finish(&mut self) -> Result<(), FfmpegError> {
        self.file.flush().map_err(io(&self.path))
    }
}

/// Raw sound resampled to a shape, to an out: sample `k` at `k / rate` of the media clock.
///
/// Its samples start at tick 0, or at a span's start in a read from a keyframe, silent where the file has no sound.
pub struct RawSound<O = RawSoundFile> {
    placer: Placer,
    out: O,
}

impl RawSound {
    /// Raw sound of `shape` in `format` into a file at `path`.
    pub fn create(path: &Path, shape: SoundShape, format: RawFormat) -> Result<Self, FfmpegError> {
        crate::source::init()?;
        Ok(Self::new(shape, RawSoundFile::create(path, shape.channels.get(), format)?))
    }
}

impl<O: SampleOut> RawSound<O> {
    /// Raw sound of `shape` to `out`.
    pub fn new(shape: SoundShape, out: O) -> Self {
        Self { placer: Placer::new(shape), out }
    }

    /// The number of the sample given out next, counted from tick 0.
    pub fn samples(&self) -> u64 {
        self.placer.written()
    }

    /// The out.
    pub fn out(&self) -> &O {
        &self.out
    }

    /// The out, the resampler dropped.
    pub fn into_out(self) -> O {
        self.out
    }
}

/// Placed sound into `out`.
fn to_samples(out: &mut impl SampleOut, placed: Placed<'_>) -> Result<(), FfmpegError> {
    match placed {
        Placed::Silence { first, count } => out.silence(first, count),
        Placed::Samples { first, values } => out.samples(first, values),
    }
}

/// A sample as a 16-bit integer, as FFmpeg's converter makes it: scaled by 2^15, rounded, clipped.
pub fn to_s16(v: f32) -> i16 {
    (v * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16
}

impl<O: SampleOut> FrameSink for RawSound<O> {
    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        let Self { placer, out } = self;
        placer.sound(sound, &mut |p| to_samples(out, p))
    }

    fn span(&mut self, from: Tick, end: Tick) -> Result<Tick, FfmpegError> {
        self.placer.span(from, end);
        Ok(end)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        let Self { placer, out } = self;
        if pumped.until.is_none() {
            placer.flush(&mut |p| to_samples(out, p))?;
        }
        out.finish()
    }
}

/// How a sound encoder writes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SoundEncoderOptions {
    /// The encoder by its FFmpeg name: `flac`, `libopus`, `aac`.
    pub encoder: String,
    /// The encoder's own options: `("compression_level", "8")`.
    pub options: Vec<(String, String)>,
    /// The rate and channels written.
    pub shape: SoundShape,
}

/// A sound encoder: the sound resampled to a shape, from tick 0, encoded into packets that go to an out.
///
/// Its samples are the encoder's first sample format: 16-bit integers for FLAC.
pub struct SoundEncoder<O = EncodedFile> {
    part: SoundPart,
    out: O,
    finished: bool,
}

impl SoundEncoder {
    /// An encoder into the file at `path`, whose extension names the container; the file's header is written now.
    pub fn create(path: &Path, options: &SoundEncoderOptions) -> Result<Self, FfmpegError> {
        Self::new(options, EncodedFile::new(path))
    }
}

impl<O: PacketOut> SoundEncoder<O> {
    /// An encoder whose packets go to `out`; its parameters go out now.
    pub fn new(options: &SoundEncoderOptions, mut out: O) -> Result<Self, FfmpegError> {
        crate::source::init()?;
        let setup = out.setup()?;
        let part = SoundPart::create(options, setup, &mut |e| to_out(&mut out, e))?;
        Ok(Self { part, out, finished: false })
    }

    /// The number of the sample placed next, counted from tick 0.
    pub fn samples(&self) -> u64 {
        self.part.samples()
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

impl<O: PacketOut> FrameSink for SoundEncoder<O> {
    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        let Self { part, out, .. } = self;
        part.sound(sound, Some(&mut |e| to_out(out, e)))
    }

    fn span(&mut self, from: Tick, end: Tick) -> Result<Tick, FfmpegError> {
        self.part.span(from, end);
        Ok(end)
    }

    fn finish(&mut self, pumped: &Pumped) -> Result<(), FfmpegError> {
        if std::mem::replace(&mut self.finished, true) {
            return Ok(());
        }
        let Self { part, out, .. } = self;
        part.finish(pumped, &mut |e| to_out(out, e))?;
        out.finish()
    }
}

/// A sound encoder writing one stream: a [`SoundEncoder`]'s, or a [`Mux`](super::Mux)'s.
pub(super) struct SoundPart {
    placer: Placer,
    frames: SoundFrames,
}

/// The encoder of a [`SoundPart`], with the samples placed and not encoded yet.
struct SoundFrames {
    encoder: encoder::Audio,
    /// From the placer's floats to the encoder's format, at the same rate.
    convert: resampling::Context,
    converted: frame::Audio,
    frame_size: usize,
    channels: usize,
    rate: u32,
    /// Samples not encoded yet, interleaved.
    pending: Vec<f32>,
    /// The number of the first sample pending, on the grid from tick 0.
    pts: i64,
    tb: Rational,
}

impl SoundPart {
    /// Open the encoder, its setup where `setup` says; its parameters go out.
    pub(super) fn create(options: &SoundEncoderOptions, setup: Setup, emit: &mut Emit<'_>) -> Result<Self, FfmpegError> {
        let codec = encoder_named(&options.encoder)?;
        let rate = i32::try_from(options.shape.rate.get()).map_err(|_too_large| FfmpegError::BadOption { what: "shape" })?;
        let layout = ChannelLayout::default(i32::from(options.shape.channels.get()));
        let format = codec
            .audio()
            .ok()
            .and_then(|a| a.formats())
            .and_then(|mut f| f.next())
            .unwrap_or(Sample::F32(Layout::Packed));
        let tb = Rational::new(1, rate);
        let mut enc = codec::context::Context::new_with_codec(codec)
            .encoder()
            .audio()
            .map_err(ff("make the sound encoder"))?;
        enc.set_rate(rate);
        enc.set_format(format);
        enc.set_channel_layout(layout);
        enc.set_time_base(tb);
        if setup == Setup::Apart {
            enc.set_flags(codec::Flags::GLOBAL_HEADER);
        }
        let encoder = enc.open_with(dictionary(&options.options)).map_err(ff("open the sound encoder"))?;
        let parameters = codec::Parameters::from(&encoder);
        let params = StreamParams::read(&parameters, 0, PacketKind::Sound, tb, Rational::new(0, 1));
        emit(Encoded::Stream(EncodedStream { codec: &parameters, params: &params }))?;
        let (r, f) = (options.shape.rate.get(), Sample::F32(Layout::Packed));
        let convert = resampling::Context::get(f, layout, r, format, layout, r).map_err(ff("make the sound conversion"))?;
        let frame_size = match encoder.frame_size() {
            0 => FRAME_DEFAULT,
            n => n as usize,
        };
        let frames = SoundFrames {
            encoder,
            convert,
            converted: frame::Audio::empty(),
            frame_size,
            channels: usize::from(options.shape.channels.get()),
            rate: r,
            pending: Vec::new(),
            pts: 0,
            tb,
        };
        Ok(Self { placer: Placer::new(options.shape), frames })
    }

    /// The number of the sample placed next, counted from tick 0: written, or held until the packets can go out.
    pub(super) fn samples(&self) -> u64 {
        self.placer.written()
    }

    /// Samples per channel held, not encoded yet.
    pub(super) fn held(&self) -> u64 {
        (self.frames.pending.len() / self.frames.channels) as u64
    }

    /// The rate it writes.
    pub(super) fn rate(&self) -> u32 {
        self.frames.rate
    }

    /// Write only the samples from `from` to `end`.
    pub(super) fn span(&mut self, from: Tick, end: Tick) {
        self.placer.span(from, end);
    }

    /// Take `sound`; with `emit`, encode the whole frames pending, else hold them until the packets can go out.
    pub(super) fn sound(&mut self, sound: &DecodedSound<'_>, mut emit: Option<&mut Emit<'_>>) -> Result<(), FfmpegError> {
        let Self { placer, frames } = self;
        placer.sound(sound, &mut |p| frames.take(p, emit.as_deref_mut()))
    }

    /// Encode the whole frames held.
    pub(super) fn flush_held(&mut self, emit: &mut Emit<'_>) -> Result<(), FfmpegError> {
        self.frames.encode(false, emit)
    }

    /// The sound ended: encode the rest and what the encoder holds. The resampler's tail is placed where the read
    /// reached the file's end.
    pub(super) fn finish(&mut self, pumped: &Pumped, emit: &mut Emit<'_>) -> Result<(), FfmpegError> {
        let Self { placer, frames } = self;
        if pumped.until.is_none() {
            placer.flush(&mut |p| frames.take(p, Some(&mut *emit)))?;
        }
        frames.encode(true, emit)?;
        frames.encoder.send_eof().map_err(ff("encode the sound"))?;
        frames.drain(emit)
    }
}

impl SoundFrames {
    /// Take placed sound; with `emit`, encode the whole frames pending as they fill, else hold them.
    fn take(&mut self, placed: Placed<'_>, mut emit: Option<&mut Emit<'_>>) -> Result<(), FfmpegError> {
        let first = match &placed {
            Placed::Silence { first, .. } | Placed::Samples { first, .. } => *first,
        };
        if self.pending.is_empty() {
            self.pts = i64::try_from(first).map_err(|_far| FfmpegError::BadOption { what: "sound" })?;
        }
        match placed {
            Placed::Samples { values, .. } => self.pending.extend_from_slice(values),
            Placed::Silence { count, .. } => {
                let mut left = count;
                while left > 0 {
                    let n = match emit {
                        Some(_) => left.min(SILENCE_CHUNK),
                        None => left,
                    };
                    let n_values = usize::try_from(n)
                        .ok()
                        .and_then(|n| n.checked_mul(self.channels))
                        .ok_or(FfmpegError::BadOption { what: "sound" })?;
                    self.pending.resize(self.pending.len() + n_values, 0.0);
                    if let Some(emit) = emit.as_deref_mut() {
                        self.encode(false, emit)?;
                    }
                    left -= n;
                }
            }
        }
        match emit {
            Some(emit) => self.encode(false, emit),
            None => Ok(()),
        }
    }

    /// Encode the whole frames pending, and the rest too at the `end`.
    fn encode(&mut self, end: bool, emit: &mut Emit<'_>) -> Result<(), FfmpegError> {
        let channels = self.channels;
        let layout = ChannelLayout::default(i32::try_from(channels).unwrap_or(i32::MAX));
        let rate = self.rate;
        let mut from = 0;
        while self.pending.len() - from >= self.frame_size * channels || (end && from < self.pending.len()) {
            let n = self.frame_size.min((self.pending.len() - from) / channels);
            let mut f = frame::Audio::new(Sample::F32(Layout::Packed), n, layout);
            f.set_rate(rate);
            let values = self.pending.get(from..from + n * channels).expect("checked: enough pending");
            for (dst, v) in f.data_mut(0).as_chunks_mut::<4>().0.iter_mut().zip(values) {
                *dst = v.to_ne_bytes();
            }
            resample::run(&mut self.convert, Some(&f), &mut self.converted)?;
            self.converted.set_rate(rate);
            self.converted.set_pts(Some(self.pts));
            self.encoder.send_frame(&self.converted).map_err(ff("encode the sound"))?;
            self.drain(emit)?;
            self.pts += i64::try_from(n).unwrap_or(i64::MAX);
            from += n * channels;
        }
        self.pending.drain(..from);
        Ok(())
    }

    /// Give out every packet the encoder has ready, each starting at its first sample.
    fn drain(&mut self, emit: &mut Emit<'_>) -> Result<(), FfmpegError> {
        let rate = i128::from(self.rate);
        let mut packet = Packet::empty();
        while self.encoder.receive_packet(&mut packet).is_ok() {
            let ns = i128::from(packet.pts().unwrap_or(0)) * crate::source::NS_PER_S / rate;
            let start = Tick(i64::try_from(ns).unwrap_or(i64::MAX));
            emit(Encoded::Packet(EncodedPacket { packet: &packet, time_base: self.tb, start }))?;
        }
        Ok(())
    }
}
