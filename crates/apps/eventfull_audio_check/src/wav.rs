//! WAVE_FORMAT_EXTENSIBLE files: written as blocks arrive, read back for checks.

use std::fmt;
use std::io::{self, Seek, SeekFrom, Write};

use eventfull_audio_in::Container;
use eventfull_audio_in::{Format, FormatError, SampleKind};

/// Bytes before the samples: the RIFF header, the 40-byte format chunk and the data chunk's header.
const HEADER_BYTES: u64 = 68;

/// Where the RIFF size field is.
const RIFF_SIZE_AT: u64 = 4;

/// Where the data chunk's size field is.
const DATA_SIZE_AT: u64 = 64;

/// Most sample bytes a file holds: the RIFF size field, a `u32`, counts everything after its first 8 bytes.
pub const DATA_BYTES_MAX: u64 = u32::MAX as u64 - (HEADER_BYTES - 8) - 1;

/// `WAVE_FORMAT_EXTENSIBLE`.
const TAG_EXTENSIBLE: u16 = 0xFFFE;

/// The tail every `KSDATAFORMAT_SUBTYPE_*` GUID shares after its first two bytes.
const SUBTYPE_TAIL: [u8; 14] = [0x00, 0x00, 0x00, 0x00, 0x10, 0x00, 0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71];

/// Chunks walked in a file read back before its data chunk.
const CHUNKS_MAX: usize = 64;

/// Why a file could not be written or read.
#[derive(Debug)]
pub enum WavError {
    /// The file system refused.
    Io(io::Error),
    /// More samples than a WAV file holds.
    TooLong {
        /// Sample bytes the file would hold.
        bytes: u64,
    },
    /// A format whose frame or data rate does not fit the WAV header's fields.
    TooWide {
        /// The format.
        format: Format,
    },
    /// The format cannot describe a stream.
    Format(FormatError),
    /// The bytes are not a WAV file this crate reads.
    NotWave {
        /// What is wrong.
        why: &'static str,
    },
}

impl fmt::Display for WavError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(_) => write!(f, "the WAV file could not be written or read"),
            Self::TooLong { bytes } => write!(f, "{bytes} sample bytes; a WAV file holds at most {DATA_BYTES_MAX}"),
            Self::TooWide { format } => write!(f, "{format} does not fit a WAV header"),
            Self::Format(_) => write!(f, "the WAV file's format cannot describe a stream"),
            Self::NotWave { why } => write!(f, "not a WAV file this tool reads: {why}"),
        }
    }
}

impl std::error::Error for WavError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            Self::Format(e) => Some(e),
            Self::TooLong { .. } | Self::TooWide { .. } | Self::NotWave { .. } => None,
        }
    }
}

impl From<io::Error> for WavError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

/// The header of a file of `data` sample bytes at `format`.
fn header(format: &Format, data: u32) -> Result<[u8; HEADER_BYTES as usize], WavError> {
    format.check().map_err(WavError::Format)?;
    let too_wide = || WavError::TooWide { format: *format };
    let block_align = u16::try_from(format.frame_bytes()).ok().ok_or_else(too_wide)?;
    let per_second = format.rate.get().checked_mul(u32::from(block_align)).ok_or_else(too_wide)?;
    let pad = data % 2;
    let riff = u32::try_from(HEADER_BYTES - 8).expect("the header is 68 bytes") + data + pad;
    let subtype = match format.kind {
        SampleKind::Float => 3u16,
        SampleKind::Int | SampleKind::Unknown(_) => 1,
    };
    let mut h = Vec::with_capacity(HEADER_BYTES as usize);
    h.extend_from_slice(b"RIFF");
    h.extend_from_slice(&riff.to_le_bytes());
    h.extend_from_slice(b"WAVEfmt ");
    h.extend_from_slice(&40u32.to_le_bytes());
    h.extend_from_slice(&TAG_EXTENSIBLE.to_le_bytes());
    h.extend_from_slice(&format.channels.get().to_le_bytes());
    h.extend_from_slice(&format.rate.get().to_le_bytes());
    h.extend_from_slice(&per_second.to_le_bytes());
    h.extend_from_slice(&block_align.to_le_bytes());
    h.extend_from_slice(&u16::from(format.container.get()).to_le_bytes());
    h.extend_from_slice(&22u16.to_le_bytes());
    h.extend_from_slice(&u16::from(format.valid.get()).to_le_bytes());
    h.extend_from_slice(&format.mask.bits.to_le_bytes());
    h.extend_from_slice(&subtype.to_le_bytes());
    h.extend_from_slice(&SUBTYPE_TAIL);
    h.extend_from_slice(b"data");
    h.extend_from_slice(&data.to_le_bytes());
    Ok(h.try_into().expect("the fields add up to 68 bytes"))
}

/// A WAV file written as blocks arrive: the header first with sizes of 0, the sizes set by [WavWriter::finish].
pub struct WavWriter<W> {
    sink: W,
    data: u64,
}

impl<W: Write + Seek> WavWriter<W> {
    /// Writes the header of a file at `format` into `sink`.
    ///
    /// # Errors
    ///
    /// [WavError::Format] or [WavError::TooWide] for a format no WAV header describes; [WavError::Io].
    pub fn create(mut sink: W, format: &Format) -> Result<Self, WavError> {
        sink.write_all(&header(format, 0)?)?;
        Ok(Self { sink, data: 0 })
    }

    /// Appends `samples` as they are.
    ///
    /// # Errors
    ///
    /// [WavError::TooLong] past [DATA_BYTES_MAX], with nothing written; [WavError::Io].
    pub fn write(&mut self, samples: &[u8]) -> Result<(), WavError> {
        let bytes = self.data + samples.len() as u64;
        if bytes > DATA_BYTES_MAX {
            return Err(WavError::TooLong { bytes });
        }
        self.sink.write_all(samples)?;
        self.data = bytes;
        Ok(())
    }

    /// Sample bytes written so far.
    pub const fn data_bytes(&self) -> u64 {
        self.data
    }

    /// Pads the data to an even length, sets the sizes in the header and gives the sink back.
    ///
    /// # Errors
    ///
    /// [WavError::Io].
    ///
    /// # Panics
    ///
    /// Never: [WavWriter::write] keeps the data under [DATA_BYTES_MAX].
    pub fn finish(mut self) -> Result<W, WavError> {
        let data = u32::try_from(self.data).expect("write keeps the data under DATA_BYTES_MAX");
        if data % 2 == 1 {
            self.sink.write_all(&[0])?;
        }
        let riff = u32::try_from(HEADER_BYTES - 8).expect("the header is 68 bytes") + data + data % 2;
        self.sink.seek(SeekFrom::Start(RIFF_SIZE_AT))?;
        self.sink.write_all(&riff.to_le_bytes())?;
        self.sink.seek(SeekFrom::Start(DATA_SIZE_AT))?;
        self.sink.write_all(&data.to_le_bytes())?;
        self.sink.seek(SeekFrom::End(0))?;
        self.sink.flush()?;
        Ok(self.sink)
    }
}

/// A WAV file read back: its format and its sample bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wav<'a> {
    /// The format its header states.
    pub format: Format,
    /// Its sample bytes, as stored.
    pub data: &'a [u8],
}

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// Reads a PCM or float WAV file, plain or WAVE_FORMAT_EXTENSIBLE.
///
/// # Errors
///
/// [WavError::NotWave] naming what is wrong; [WavError::Format] for a format that cannot describe a stream.
pub fn parse(bytes: &[u8]) -> Result<Wav<'_>, WavError> {
    let not = |why| WavError::NotWave { why };
    if bytes.get(0..4) != Some(b"RIFF") || bytes.get(8..12) != Some(b"WAVE") {
        return Err(not("no RIFF WAVE header"));
    }
    let mut format = None;
    let mut at = 12usize;
    for _ in 0..CHUNKS_MAX {
        let id = bytes.get(at..at + 4).ok_or_else(|| not("no data chunk"))?;
        let size = u32_at(bytes, at + 4).ok_or_else(|| not("a chunk header cut short"))? as usize;
        let body = bytes.get(at + 8..).ok_or_else(|| not("a chunk cut short"))?;
        let body = body.get(..size).ok_or_else(|| not("a chunk longer than the file"))?;
        match id {
            b"fmt " => format = Some(fmt_chunk(body).ok_or_else(|| not("a format chunk this tool does not read"))?),
            b"data" => {
                let format = format.ok_or_else(|| not("the data chunk comes before the format chunk"))?;
                format.check().map_err(WavError::Format)?;
                return Ok(Wav { format, data: body });
            }
            _ => {}
        }
        at = at + 8 + size + size % 2;
    }
    Err(not("too many chunks before the data chunk"))
}

fn fmt_chunk(b: &[u8]) -> Option<Format> {
    let tag = u16_at(b, 0)?;
    let channels = u16_at(b, 2)?;
    let rate = u32_at(b, 4)?;
    let container = Container::try_new(u8::try_from(u16_at(b, 14)?).ok()?).ok()?;
    let (subtype, valid, mask) = match tag {
        TAG_EXTENSIBLE => {
            if b.get(26..40)? != SUBTYPE_TAIL {
                return None;
            }
            (u16_at(b, 24)?, u8::try_from(u16_at(b, 18)?).ok()?, u32_at(b, 20)?)
        }
        _ => (tag, container.get(), 0),
    };
    match subtype {
        1 => Some(Format::int(rate, channels, container, valid).with_mask(mask)),
        3 => Some(Format::float(rate, channels, container).with_mask(mask)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn a_file_reads_back_as_written() {
        let format = Format::int(96_000, 2, Container::bounded(32), 24).with_mask(0x3);
        let samples: Vec<u8> = (0..64u8).collect();
        let mut w = WavWriter::create(Cursor::new(Vec::new()), &format).expect("header");
        let (first, second) = samples.split_at(40);
        w.write(first).expect("write");
        w.write(second).expect("write");
        let bytes = w.finish().expect("finish").into_inner();
        assert_eq!(bytes.len(), 68 + 64);
        assert_eq!(u32_at(&bytes, 4), Some(60 + 64));
        let wav = parse(&bytes).expect("reads back");
        assert_eq!(wav, Wav { format, data: &samples });
    }

    #[test]
    fn the_header_states_valid_bits_mask_and_kind() {
        let bytes = header(&Format::int(192_000, 2, Container::bounded(32), 24).with_mask(0x3), 0).expect("header");
        assert_eq!(u16_at(&bytes, 20), Some(TAG_EXTENSIBLE));
        assert_eq!(u32_at(&bytes, 28), Some(192_000 * 8));
        assert_eq!(u16_at(&bytes, 34), Some(32));
        assert_eq!(u16_at(&bytes, 38), Some(24));
        assert_eq!(u32_at(&bytes, 40), Some(0x3));
        assert_eq!(u16_at(&bytes, 44), Some(1));
        let float = header(&Format::float(48_000, 1, Container::bounded(32)), 0).expect("header");
        assert_eq!(u16_at(&float, 44), Some(3));
    }

    #[test]
    fn odd_data_is_padded_outside_its_size() {
        let format = Format::int(8_000, 1, Container::bounded(24), 24);
        let mut w = WavWriter::create(Cursor::new(Vec::new()), &format).expect("header");
        w.write(&[1, 2, 3]).expect("write");
        let bytes = w.finish().expect("finish").into_inner();
        assert_eq!(bytes.len(), 68 + 4);
        assert_eq!(parse(&bytes).expect("reads back").data, [1, 2, 3]);
    }

    #[test]
    fn broken_files_say_what_is_wrong() {
        assert!(matches!(parse(b"RIFX0000WAVE"), Err(WavError::NotWave { .. })));
        let mut bytes = header(&Format::int(48_000, 2, Container::bounded(16), 16), 8).expect("header").to_vec();
        assert!(matches!(parse(&bytes), Err(WavError::NotWave { why: "a chunk longer than the file" })));
        bytes.extend_from_slice(&[0; 8]);
        assert_eq!(parse(&bytes).expect("whole now").data, [0; 8]);
    }
}
