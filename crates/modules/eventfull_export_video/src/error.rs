//! What can go wrong with a film.

use std::error::Error;
use std::fmt;

use shiguredo_mp4::demux::DemuxError;
use shiguredo_mp4::mux::MuxError;

/// Why a film is not written or not read.
#[derive(Debug)]
pub enum VideoError {
    /// A side is odd, too short or too long, or the frame has too many pixels.
    Size(u32, u32),
    /// The frame has not the bytes its size takes.
    Frame {
        /// The bytes it came with.
        got: usize,
        /// The bytes of a frame of the film.
        wanted: usize,
    },
    /// A frame is not later than the one before it.
    Order,
    /// The film has as many frames as one file takes.
    Full,
    /// The film was not set up for this sound, or it came too far ahead of the other one.
    Sound(&'static str),
    /// The file cannot be read or written.
    Io(std::io::Error),
    /// The picture was not coded.
    Code(rusty_h264::EncodeError),
    /// The picture was not decoded.
    Decode(rusty_h264::DecodeError),
    /// The sound was not coded.
    CodeSound(rusty_aac::Error),
    /// The file's index was not made.
    Index(MuxError),
    /// The file's index was not read.
    Read(DemuxError),
    /// The file is no film of this crate, or is damaged.
    Damaged(&'static str),
}

impl fmt::Display for VideoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Size(width, height) => {
                write!(
                    f,
                    "a film of {width} × {height} pixels cannot be made: both sides are even, with 3840 × 2160 pixels at most"
                )
            }
            Self::Frame { got, wanted } => write!(f, "the frame has {got} bytes and not {wanted}"),
            Self::Order => f.write_str("the frame is not later than the one before it"),
            Self::Full => f.write_str("the film is full: it has as many frames as one file takes"),
            Self::Sound(why) => write!(f, "the sound does not fit: {why}"),
            Self::Io(error) => write!(f, "the file cannot be read or written: {error}"),
            Self::Code(error) => write!(f, "the picture was not coded: {error:?}"),
            Self::Decode(error) => write!(f, "the picture was not decoded: {error:?}"),
            Self::CodeSound(error) => write!(f, "the sound was not coded: {error:?}"),
            Self::Index(error) => write!(f, "the file's index was not made: {error}"),
            Self::Read(error) => write!(f, "the file's index was not read: {error}"),
            Self::Damaged(why) => write!(f, "the file is damaged or no film: {why}"),
        }
    }
}

impl Error for VideoError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Index(error) => Some(error),
            Self::Read(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for VideoError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<MuxError> for VideoError {
    fn from(error: MuxError) -> Self {
        Self::Index(error)
    }
}

impl From<DemuxError> for VideoError {
    fn from(error: DemuxError) -> Self {
        Self::Read(error)
    }
}

impl From<shiguredo_mp4::Error> for VideoError {
    fn from(error: shiguredo_mp4::Error) -> Self {
        Self::Index(MuxError::EncodeError(error))
    }
}
