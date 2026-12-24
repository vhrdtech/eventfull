//! Why a sound file could not be read.

use core::fmt;

/// Why a sound file could not be opened or read.
#[derive(Debug)]
#[non_exhaustive]
pub enum SymphoniaError {
    /// The file could not be opened.
    Open(std::io::Error),
    /// symphonia could not probe, seek in or decode the file.
    Decode(symphonia::core::errors::Error),
    /// The file holds no audio track symphonia can decode.
    NoAudio,
    /// The audio track does not say a property a reader needs.
    Missing(&'static str),
    /// The file holds more channels than a sound buffer can carry.
    Channels(usize),
    /// A shape other than the file's own was asked for; [Reshape](crate::Reshape) reads a file at any shape.
    Shape,
}

impl fmt::Display for SymphoniaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Open(_) => write!(f, "could not open the sound file"),
            Self::Decode(_) => write!(f, "could not read the sound file"),
            Self::NoAudio => write!(f, "the file holds no audio track that can be decoded"),
            Self::Missing(what) => write!(f, "the audio track does not say its {what}"),
            Self::Channels(n) => write!(f, "the audio track has {n} channels, more than a sound buffer carries"),
            Self::Shape => write!(f, "a sound file reads only at its own rate and channels"),
        }
    }
}

impl core::error::Error for SymphoniaError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            Self::Open(e) => Some(e),
            Self::Decode(e) => Some(e),
            Self::NoAudio | Self::Missing(_) | Self::Channels(_) | Self::Shape => None,
        }
    }
}

impl From<symphonia::core::errors::Error> for SymphoniaError {
    fn from(e: symphonia::core::errors::Error) -> Self {
        Self::Decode(e)
    }
}
