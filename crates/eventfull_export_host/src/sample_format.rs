//! A format samples are written in as they were recorded, such as sound: no table, no options.

use core::error::Error;
use core::fmt;

use crate::{Block, ExportError, FormatInfo, Loss, Output, SampleHead};

/// A format samples at a rate are written in.
pub trait SampleFormat: Send + Sync {
    /// What it is. It uses no option: [Uses::NONE](crate::Uses::NONE).
    fn info(&self) -> &'static FormatInfo;

    /// Whether it takes samples under `head`. A format converts and rounds nothing: it refuses.
    ///
    /// # Errors
    ///
    /// [Unfit]: why it does not take them.
    fn fits(&self, head: &SampleHead) -> Result<(), Unfit>;

    /// What it will not hold of samples under `head`.
    fn losses(&self, head: &SampleHead) -> Vec<Loss>;

    /// Writes what stands before the samples to `out`. `head` fits.
    ///
    /// # Errors
    ///
    /// Whatever `out` refuses.
    fn begin<'a>(&self, head: &'a SampleHead, out: Box<dyn Output + 'a>) -> Result<Box<dyn SampleWriter + 'a>, ExportError>;
}

/// Samples being written.
pub trait SampleWriter {
    /// Writes the next block, its missing frames first. Its samples are of the head's type and fill whole frames:
    /// the job has checked it.
    ///
    /// # Errors
    ///
    /// Whatever the output refuses, and more samples than the format holds.
    fn block(&mut self, block: &Block) -> Result<(), ExportError>;

    /// Writes what ends the file, and what was left open at its start.
    ///
    /// # Errors
    ///
    /// Whatever the output refuses.
    fn finish(self: Box<Self>) -> Result<(), ExportError>;
}

/// Why a format does not take samples; its text is a sentence for a person and names a way out where there is one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfit {
    /// There is no channel.
    NoChannel,
    /// More channels than the format has.
    Channels { most: u16 },
    /// The format has no such sample type; `instead` names a format that does.
    Type { instead: &'static str },
    /// The rate is no whole number of frames a second.
    RateNotWhole,
    /// The rate is above the highest the format holds, in hertz.
    RateTooHigh { most: u32 },
}

impl fmt::Display for Unfit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoChannel => write!(f, "There is no channel to write."),
            Self::Channels { most } => write!(f, "The format holds at most {most} channels."),
            Self::Type { instead } => write!(f, "The format cannot hold samples of this type unchanged. {instead} can."),
            Self::RateNotWhole => write!(f, "The format holds only a whole number of samples a second."),
            Self::RateTooHigh { most } => write!(f, "The format holds at most {most} samples a second."),
        }
    }
}

impl Error for Unfit {}
