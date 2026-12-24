//! What can go wrong recording a stream or reading a recording.

use core::fmt;

use eventfull_audio_in::Format;
use eventfull_core::RunId;
use eventfull_store::StoreError;
use eventfull_time::ClockError;

/// Why a stream could not be recorded or a recording not read.
#[derive(Debug)]
#[non_exhaustive]
pub enum RecordError {
    /// The store refused or failed.
    Store(StoreError),
    /// The device clock's rate or resolution was refused.
    Clock(ClockError),
    /// A source, a block's mark or an event does not encode.
    Encode(shrink_wrap::Error),
    /// A source, a block's mark or an event of a recording does not decode.
    Decode(shrink_wrap::Error),
    /// No track holds samples of this format as the device delivers them.
    Format {
        /// The format.
        format: Format,
    },
    /// Every channel of the stream is left out.
    NoChannel {
        /// The stream's format.
        format: Format,
    },
    /// A stream of another endpoint does not go on a take's tracks: it delivers another format.
    OtherFormat {
        /// The format of the take.
        had: Format,
        /// The stream's format.
        has: Format,
    },
    /// A block's samples are not its frames in the stream's format.
    BlockLength {
        /// Frames the block says it holds.
        frames: u32,
        /// Bytes it holds.
        bytes: usize, // spirit-level: allow(C0033) a length of a byte slice
    },
    /// A frame is past the last tick a clock counts to.
    TooFar {
        /// The frame.
        frame: u64,
    },
    /// The run is not a recording of this crate.
    NotARecording {
        /// The run.
        run: RunId,
        /// What it lacks.
        lacks: &'static str,
    },
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(_) => write!(f, "the store refused or failed"),
            Self::Clock(_) => write!(f, "the device clock was refused"),
            Self::Encode(e) => write!(f, "an item does not encode: {e:?}"),
            Self::Decode(e) => write!(f, "an item of the recording does not decode: {e:?}"),
            Self::Format { format } => write!(f, "no track holds samples of {format} as delivered"),
            Self::NoChannel { format } => write!(f, "every channel of {format} is left out: record at least one"),
            Self::OtherFormat { had, has } => {
                write!(f, "the take's tracks hold {had}, another endpoint's {has} does not go on them")
            }
            Self::BlockLength { frames, bytes } => {
                write!(f, "a block of {frames} frames holds {bytes} bytes, not its frames in the stream's format")
            }
            Self::TooFar { frame } => write!(f, "frame {frame} is past the last tick of the device clock"),
            Self::NotARecording { run, lacks } => write!(f, "run {run:?} is not an audio recording: it has no {lacks}"),
        }
    }
}

impl std::error::Error for RecordError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Store(e) => Some(e),
            Self::Clock(e) => Some(e),
            _ => None,
        }
    }
}

impl From<StoreError> for RecordError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}

impl From<ClockError> for RecordError {
    fn from(e: ClockError) -> Self {
        Self::Clock(e)
    }
}
