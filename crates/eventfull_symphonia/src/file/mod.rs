//! A sound file: its audio track probed and decoded by symphonia, read by span or block by block.

mod details;
mod riff;
mod span;

use core::num::{NonZeroU16, NonZeroU32};

use eventfull_sound::{AudioInfo, SoundRead, SoundShape};
use eventfull_time::{Tick, TickSpan, Ticks};
use symphonia::core::audio::sample::SampleFormat;
use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::{AudioCodecParameters, AudioDecoder, AudioDecoderOptions};
use symphonia::core::errors::{Error as DecodeError, SeekErrorKind};
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo, Track, TrackType};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::Timestamp;

pub use self::details::{FileDetails, TAG_BYTES_MAX, TAGS_MAX};
pub use self::span::FileSpan;
use crate::SymphoniaError;

/// How a file stores its samples.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Encoding {
    /// Integers of 8 bits or fewer.
    Int8,
    /// Integers of 9 to 16 bits.
    Int16,
    /// Integers of 17 to 24 bits.
    Int24,
    /// Integers of 25 to 32 bits.
    Int32,
    /// 32-bit floats.
    Float32,
    /// 64-bit floats.
    Float64,
}

impl Encoding {
    /// The encoding of a track's parameters: a float codec's, else the sample format where it says one, else the
    /// bits per sample.
    fn of(params: &AudioCodecParameters) -> Option<Self> {
        use symphonia::core::codecs::audio::well_known as id;
        match params.codec {
            id::CODEC_ID_PCM_F32LE | id::CODEC_ID_PCM_F32LE_PLANAR | id::CODEC_ID_PCM_F32BE | id::CODEC_ID_PCM_F32BE_PLANAR => {
                return Some(Self::Float32);
            }
            id::CODEC_ID_PCM_F64LE | id::CODEC_ID_PCM_F64LE_PLANAR | id::CODEC_ID_PCM_F64BE | id::CODEC_ID_PCM_F64BE_PLANAR => {
                return Some(Self::Float64);
            }
            _ => {}
        }
        let by_format = params.sample_format.map(|f| match f {
            SampleFormat::U8 | SampleFormat::S8 => Self::Int8,
            SampleFormat::U16 | SampleFormat::S16 => Self::Int16,
            SampleFormat::U24 | SampleFormat::S24 => Self::Int24,
            SampleFormat::U32 | SampleFormat::S32 => Self::Int32,
            SampleFormat::F32 => Self::Float32,
            SampleFormat::F64 => Self::Float64,
        });
        let by_bits = params.bits_per_sample.map(|bits| match bits {
            0..=8 => Self::Int8,
            9..=16 => Self::Int16,
            17..=24 => Self::Int24,
            _ => Self::Int32,
        });
        by_format.or(by_bits)
    }
}

/// A type [SoundFile::next_block] reads samples as: `i16` and `i32` at full scale, `f32` from -1 to 1.
///
/// A wider encoding read as a narrower type keeps its high bits: 24-bit read as `i16` drops the low 8. Read
/// [Encoding::Int8] and [Encoding::Int16] as `i16`, the other integers as `i32` and floats as `f32` to keep every
/// bit but those of a 64-bit float.
pub trait FileSample: Copy + Default + Send + Sync + 'static + sealed::Sealed {}

impl FileSample for i16 {}
impl FileSample for i32 {}
impl FileSample for f32 {}

mod sealed {
    use symphonia::core::audio::GenericAudioBufferRef;

    /// Copies a decoded buffer, interleaved, into a vector of this type.
    pub trait Sealed: Sized {
        /// Replace `out` with the samples of `buf`, interleaved.
        fn copy(buf: &GenericAudioBufferRef<'_>, out: &mut Vec<Self>);
    }

    impl Sealed for i16 {
        fn copy(buf: &GenericAudioBufferRef<'_>, out: &mut Vec<Self>) {
            buf.copy_to_vec_interleaved(out);
        }
    }

    impl Sealed for i32 {
        fn copy(buf: &GenericAudioBufferRef<'_>, out: &mut Vec<Self>) {
            buf.copy_to_vec_interleaved(out);
        }
    }

    impl Sealed for f32 {
        fn copy(buf: &GenericAudioBufferRef<'_>, out: &mut Vec<Self>) {
            buf.copy_to_vec_interleaved(out);
        }
    }
}

/// A sound file open for reading: WAV (PCM integers and floats) or FLAC.
///
/// Tick 0 is the file's first sample, a tick a nanosecond. As a [SoundRead] it reads at its own rate and channels
/// only; wrap it in a [Reshape](crate::Reshape) to read it at any shape. [next_block](Self::next_block) reads its
/// samples as stored, for a caller that keeps them.
pub struct SoundFile {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track: u32,
    info: AudioInfo,
    encoding: Encoding,
    details: FileDetails,
    /// Seconds a timestamp unit of the track: a fraction, numerator and denominator.
    time_base: (u64, u64),
}

impl core::fmt::Debug for SoundFile {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SoundFile")
            .field("info", &self.info)
            .field("encoding", &self.encoding)
            .finish_non_exhaustive()
    }
}

impl SoundFile {
    /// Open the sound file at `path`; its extension helps tell the format.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn open_path(path: &std::path::Path) -> Result<Self, SymphoniaError> {
        let file = std::fs::File::open(path).map_err(SymphoniaError::Open)?;
        Self::open(Box::new(file), path.extension().and_then(|e| e.to_str()))
    }

    /// Open the sound in `source`, its format told from its first bytes and the file name's `extension`.
    pub fn open(mut source: Box<dyn MediaSource>, extension: Option<&str>) -> Result<Self, SymphoniaError> {
        let read = if source.is_seekable() {
            riff::tags(source.as_mut()).map_err(SymphoniaError::Open)?
        } else {
            Vec::new()
        };
        let mut hint = Hint::new();
        if let Some(ext) = extension {
            hint.with_extension(ext);
        }
        let stream = MediaSourceStream::new(source, Default::default());
        let mut format = symphonia::default::get_probe().probe(&hint, stream, FormatOptions::default(), MetadataOptions::default())?;
        let track = audio_track(format.as_ref()).ok_or(SymphoniaError::NoAudio)?;
        let Some(CodecParameters::Audio(params)) = &track.codec_params else {
            return Err(SymphoniaError::NoAudio);
        };
        let rate = params.sample_rate.and_then(NonZeroU32::new).ok_or(SymphoniaError::Missing("sample rate"))?;
        let count = params.channels.as_ref().map(|c| c.count()).ok_or(SymphoniaError::Missing("channels"))?;
        let channels = u16::try_from(count).ok().and_then(NonZeroU16::new).ok_or(if count == 0 {
            SymphoniaError::Missing("channels")
        } else {
            SymphoniaError::Channels(count)
        })?;
        let encoding = Encoding::of(params).ok_or(SymphoniaError::Missing("sample format"))?;
        let shape = SoundShape { rate, channels };
        let length = track
            .num_frames
            .and_then(|n| i64::try_from(n).ok())
            .and_then(|n| shape.tick_of(Tick(0), n))
            .map(|t| Ticks(t.0));
        let time_base = track
            .time_base
            .map_or((1, u64::from(rate.get())), |tb| (u64::from(tb.numer.get()), u64::from(tb.denom.get())));
        let decoder = symphonia::default::get_codecs().make_audio_decoder(params, &AudioDecoderOptions::default())?;
        let params = params.clone();
        let track = track.id;
        let details = FileDetails::of(format.as_mut(), (u64::from(track), decoder.codec_info().short_name), &params, read);
        Ok(Self {
            format,
            decoder,
            track,
            info: AudioInfo { rate, channels, length },
            encoding,
            details,
            time_base,
        })
    }

    /// The audio track's rate, channels and length.
    pub fn info(&self) -> &AudioInfo {
        &self.info
    }

    /// How the file stores its samples.
    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    /// What the file says of itself beyond its sound: container, codec, bits a sample and tags.
    pub fn details(&self) -> &FileDetails {
        &self.details
    }

    /// Go back to the file's first sample: the next block read starts there.
    pub fn rewind(&mut self) -> Result<(), SymphoniaError> {
        self.seek_to(0).map(|_| ())
    }

    /// Replace `out` with the next block of samples as `T`, the channels of each interleaved: the index of its first
    /// sample in the file, `None` past the last block.
    pub fn next_block<T: FileSample>(&mut self, out: &mut Vec<T>) -> Result<Option<u64>, SymphoniaError> {
        loop {
            let Some(packet) = self.format.next_packet()? else {
                out.clear();
                return Ok(None);
            };
            if packet.track_id != self.track {
                continue;
            }
            let buf = self.decoder.decode(&packet)?;
            T::copy(&buf, out);
            return Ok(Some(self.index_of(packet.pts)));
        }
    }

    /// Seek so the next block holds sample `index`, or starts at it: `false` where the file ends before it.
    fn seek_to(&mut self, index: u64) -> Result<bool, SymphoniaError> {
        let ts = self.ts_of(index);
        let to = SeekTo::Timestamp { ts, track_id: self.track };
        let found = match self.format.seek(SeekMode::Accurate, to) {
            Ok(_) => true,
            Err(DecodeError::SeekError(SeekErrorKind::OutOfRange)) => false,
            Err(e) => return Err(e.into()),
        };
        self.decoder.reset();
        Ok(found)
    }

    /// The sample index of timestamp `ts`, rounded down; 0 for a timestamp before the file's start.
    fn index_of(&self, ts: Timestamp) -> u64 {
        let (numer, denom) = self.time_base;
        let ts = u128::try_from(ts.get()).unwrap_or(0);
        let index = ts * u128::from(numer) * u128::from(self.info.rate.get()) / u128::from(denom);
        u64::try_from(index).unwrap_or(u64::MAX)
    }

    /// The timestamp of sample `index`, rounded down.
    fn ts_of(&self, index: u64) -> Timestamp {
        let (numer, denom) = self.time_base;
        let ts = u128::from(index) * u128::from(denom) / (u128::from(numer) * u128::from(self.info.rate.get()));
        Timestamp::new(i64::try_from(ts).unwrap_or(i64::MAX))
    }
}

/// The track a reader plays: the format's default audio track, else its first track with audio parameters.
fn audio_track(format: &dyn FormatReader) -> Option<&Track> {
    let is_audio = |t: &&Track| matches!(t.codec_params, Some(CodecParameters::Audio(_)));
    format
        .default_track(TrackType::Audio)
        .filter(is_audio)
        .or_else(|| format.tracks().iter().find(is_audio))
}

impl SoundRead for SoundFile {
    type Error = SymphoniaError;
    type Stream<'r> = FileSpan<'r>;

    fn info(&self) -> &AudioInfo {
        &self.info
    }

    /// The sound of `span` at the file's own shape; any other shape is refused with [SymphoniaError::Shape].
    fn sound(&mut self, span: TickSpan, shape: SoundShape) -> Result<FileSpan<'_>, SymphoniaError> {
        if shape != self.info.shape() {
            return Err(SymphoniaError::Shape);
        }
        FileSpan::new(self, span)
    }
}
