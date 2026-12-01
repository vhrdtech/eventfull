//! Sound sinks: raw samples, and an encoder's packets, to the caller or into a file.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};

use eventfull_sound::SoundShape;
use ffmpeg_next::format::Sample;
use ffmpeg_next::format::sample::Type as Layout;
use ffmpeg_next::software::resampling;
use ffmpeg_next::{ChannelLayout, Packet, Rational, codec, encoder, frame};

use super::out::to_out;
use super::out::{EncodedFile, EncodedPacket, EncodedStream, PacketOut, Setup};
use super::{Emit, Encoded, dictionary, encoder_named};
use crate::error::{FfmpegError, ff, io};
use crate::params::StreamParams;
use crate::pump::{DecodedSound, FrameSink, PacketKind, Pumped};
use crate::sound::resample;

/// Samples of silence written at once, per channel.
const SILENCE_CHUNK: u64 = 16 * 1024;

/// An encoder's frame where it gives no size of its own, samples per channel.
const FRAME_DEFAULT: usize = 4096;

/// Decoded sound resampled to a shape, sample `k` at `k / rate` of the media clock.
///
/// Silence fills where the sound starts later than the samples written by more than a fiftieth of a second: before
/// the sound's start and over a jump in its timestamps.
struct Placer {
    shape: SoundShape,
    resampler: Option<resampling::Context>,
    resampled: frame::Audio,
    /// Samples per channel given out.
    written: u64,
}

impl Placer {
    fn new(shape: SoundShape) -> Self {
        Self {
            shape,
            resampler: None,
            resampled: frame::Audio::empty(),
            written: 0,
        }
    }

    fn channels(&self) -> usize {
        usize::from(self.shape.channels.get())
    }

    /// The default layout of the shape's channels; built where used, as FFmpeg's layout holds a pointer and is not
    /// `Send`.
    fn layout(&self) -> ChannelLayout {
        ChannelLayout::default(i32::from(self.shape.channels.get()))
    }

    /// Take `sound`: the samples of silence due before it, per channel; its samples, interleaved, into `out`.
    fn sound(&mut self, sound: &DecodedSound<'_>, out: &mut Vec<f32>) -> Result<u64, FfmpegError> {
        let rate = self.shape.rate.get();
        let at = u64::try_from(i128::from(sound.start().0.max(0)) * i128::from(rate) / crate::source::NANOS).unwrap_or(u64::MAX);
        let silence = if at > self.written + u64::from(rate / 50) {
            at - self.written
        } else {
            0
        };
        self.written += silence;
        if self.resampler.is_none() {
            let frame = sound.frame;
            let layout = if frame.channel_layout().channels() > 0 {
                frame.channel_layout()
            } else {
                ChannelLayout::default(i32::from(frame.channels()))
            };
            let context = resampling::Context::get(frame.format(), layout, frame.rate(), Sample::F32(Layout::Packed), self.layout(), rate)
                .map_err(ff("make the audio resampler"))?;
            self.resampler = Some(context);
        }
        let resampler = self.resampler.as_mut().expect("made above when missing");
        resample::run(resampler, Some(sound.frame), &mut self.resampled)?;
        self.take(out);
        Ok(silence)
    }

    /// The resampler's last samples into `out`.
    fn flush(&mut self, out: &mut Vec<f32>) -> Result<(), FfmpegError> {
        if let Some(resampler) = self.resampler.as_mut() {
            resample::run(resampler, None, &mut self.resampled)?;
            self.take(out);
        }
        Ok(())
    }

    /// The resampled frame's samples into `out`.
    fn take(&mut self, out: &mut Vec<f32>) {
        let n = self.resampled.samples();
        let bytes = n * self.channels() * 4;
        let data = self.resampled.data(0).get(..bytes).expect("a packed frame holds its samples");
        out.extend(data.as_chunks::<4>().0.iter().map(|b| f32::from_ne_bytes(*b)));
        self.written += n as u64;
    }
}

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

/// Where a [`RawSound`]'s samples go, each numbered from tick 0: sample `k` at `k / rate` of the media clock.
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

/// Raw sound into a file: the channels of each sample interleaved, samples after samples, from tick 0.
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
pub struct RawSound<O = RawSoundFile> {
    placer: Placer,
    out: O,
    buf: Vec<f32>,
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
        Self { placer: Placer::new(shape), out, buf: Vec::new() }
    }

    /// Samples per channel given out.
    pub fn samples(&self) -> u64 {
        self.placer.written
    }

    /// The out.
    pub fn out(&self) -> &O {
        &self.out
    }

    /// The out, the resampler dropped.
    pub fn into_out(self) -> O {
        self.out
    }

    /// Give out `silence` samples of silence from sample `first`, then the samples in `buf`.
    fn give(&mut self, first: u64, silence: u64) -> Result<(), FfmpegError> {
        if silence > 0 {
            self.out.silence(first, silence)?;
        }
        if !self.buf.is_empty() {
            self.out.samples(first + silence, &self.buf)?;
            self.buf.clear();
        }
        Ok(())
    }
}

/// A sample as a 16-bit integer, as FFmpeg's converter makes it: scaled by 2^15, rounded, clipped.
pub fn to_s16(v: f32) -> i16 {
    (v * 32_768.0).round().clamp(-32_768.0, 32_767.0) as i16
}

impl<O: SampleOut> FrameSink for RawSound<O> {
    fn sound(&mut self, sound: &DecodedSound<'_>) -> Result<(), FfmpegError> {
        let first = self.placer.written;
        let silence = self.placer.sound(sound, &mut self.buf)?;
        self.give(first, silence)
    }

    fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
        let first = self.placer.written;
        self.placer.flush(&mut self.buf)?;
        self.give(first, 0)?;
        self.out.finish()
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

    /// Samples per channel placed.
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

    fn finish(&mut self, _pumped: &Pumped) -> Result<(), FfmpegError> {
        if std::mem::replace(&mut self.finished, true) {
            return Ok(());
        }
        let Self { part, out, .. } = self;
        part.finish(&mut |e| to_out(out, e))?;
        out.finish()
    }
}

/// A sound encoder writing one stream: a [`SoundEncoder`]'s, or a [`Mux`](super::Mux)'s.
pub(super) struct SoundPart {
    placer: Placer,
    encoder: encoder::Audio,
    /// From the placer's floats to the encoder's format, at the same rate.
    convert: resampling::Context,
    converted: frame::Audio,
    frame_size: usize,
    /// Samples not encoded yet, interleaved.
    pending: Vec<f32>,
    /// The next frame's first sample.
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
        Ok(Self {
            placer: Placer::new(options.shape),
            encoder,
            convert,
            converted: frame::Audio::empty(),
            frame_size,
            pending: Vec::new(),
            pts: 0,
            tb,
        })
    }

    /// Samples per channel placed: written, or held until the packets can go out.
    pub(super) fn samples(&self) -> u64 {
        self.placer.written
    }

    /// Samples per channel held, not encoded yet.
    pub(super) fn held(&self) -> u64 {
        (self.pending.len() / self.placer.channels()) as u64
    }

    /// The rate it writes.
    pub(super) fn rate(&self) -> u32 {
        self.placer.shape.rate.get()
    }

    /// Take `sound`; with `emit`, encode the whole frames pending, else hold them until the packets can go out.
    pub(super) fn sound(&mut self, sound: &DecodedSound<'_>, emit: Option<&mut Emit<'_>>) -> Result<(), FfmpegError> {
        let from = self.pending.len();
        let silence = self.placer.sound(sound, &mut self.pending)?;
        if let Some(emit) = emit {
            if silence > 0 {
                self.silence(from, silence, emit)?;
            }
            return self.encode(false, emit);
        }
        let after = self.pending.split_off(from);
        let n = usize::try_from(silence).map_err(|_too_long| FfmpegError::BadOption { what: "sound" })?;
        self.pending.resize(self.pending.len() + n * self.placer.channels(), 0.0);
        self.pending.extend(after);
        Ok(())
    }

    /// Encode the whole frames held.
    pub(super) fn flush_held(&mut self, emit: &mut Emit<'_>) -> Result<(), FfmpegError> {
        self.encode(false, emit)
    }

    /// The sound ended: encode the rest and what the encoder holds.
    pub(super) fn finish(&mut self, emit: &mut Emit<'_>) -> Result<(), FfmpegError> {
        self.placer.flush(&mut self.pending)?;
        self.encode(true, emit)?;
        self.encoder.send_eof().map_err(ff("encode the sound"))?;
        self.drain(emit)
    }

    /// Add `silence` samples of silence before what `pending` holds past `from`, encoding whole frames as they fill.
    fn silence(&mut self, from: usize, silence: u64, emit: &mut Emit<'_>) -> Result<(), FfmpegError> {
        let after = self.pending.split_off(from);
        let channels = self.placer.channels();
        let mut left = silence;
        while left > 0 {
            let n = left.min(SILENCE_CHUNK);
            self.pending
                .resize(self.pending.len() + usize::try_from(n).expect("a chunk fits usize") * channels, 0.0);
            self.encode(false, emit)?;
            left -= n;
        }
        self.pending.extend(after);
        Ok(())
    }

    /// Encode the whole frames pending, and the rest too at the `end`.
    fn encode(&mut self, end: bool, emit: &mut Emit<'_>) -> Result<(), FfmpegError> {
        let channels = self.placer.channels();
        let layout = self.placer.layout();
        let rate = self.placer.shape.rate.get();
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
        let rate = i128::from(self.placer.shape.rate.get());
        let mut packet = Packet::empty();
        while self.encoder.receive_packet(&mut packet).is_ok() {
            let ns = i128::from(packet.pts().unwrap_or(0)) * crate::source::NANOS / rate;
            let start = eventfull_time::Tick(i64::try_from(ns).unwrap_or(i64::MAX));
            emit(Encoded::Packet(EncodedPacket { packet: &packet, time_base: self.tb, start }))?;
        }
        Ok(())
    }
}
