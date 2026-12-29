//! Why a run ends early.

use core::error::Error;
use core::fmt;

use eventfull_table_api::{JobErrorOwned, sentence};
use wire_weaver::call::{self, CallError};

/// Whatever stops the app's own side, of its own type.
pub type OwnError = Box<dyn Error + Send + Sync>;

/// Why a step or a reader ended without its result.
#[derive(Debug)]
#[non_exhaustive]
pub enum RunError {
    /// It was asked to stop.
    Stopped,
    /// The request is not one the module takes: a fault of the app.
    Request(String),
    /// The module refuses, or found a fault in the data.
    Module(JobErrorOwned),
    /// The module was not reached, or did not answer.
    Call(call::Error),
    /// The module answered against the contract: how.
    Answer(String),
    /// The result has more bytes than the app takes.
    TooMuch {
        /// The most it takes.
        max: u64,
    },
    /// The feed of a recording was not attached, or broke.
    Feed(OwnError),
    /// Recordings are asked for without a [FeedLink](crate::FeedLink), over which they would come.
    NoFeedLink,
    /// The app does not take a recording: a sentence for the person. No fault of the module.
    Refused {
        /// The sentence, as the sink gave it.
        reason: String,
    },
    /// The rows or bytes for the module were not read.
    Source(OwnError),
    /// The result was not taken.
    Sink(OwnError),
}

impl RunError {
    /// How the module broke the contract.
    pub(crate) fn answer(breach: impl fmt::Display) -> Self {
        Self::Answer(breach.to_string())
    }

    /// How the app would break it.
    pub(crate) fn request(breach: impl fmt::Display) -> Self {
        Self::Request(breach.to_string())
    }

    /// Whether the module is at fault: it broke the contract or did not answer. A person should hear of it another way than
    /// of a table it cannot use.
    pub const fn is_fault_of_module(&self) -> bool {
        matches!(self, Self::Call(_) | Self::Answer(_) | Self::TooMuch { .. } | Self::Feed(_))
    }
}

impl From<CallError<JobErrorOwned>> for RunError {
    /// The texts are made fit to be shown.
    fn from(error: CallError<JobErrorOwned>) -> Self {
        match error.into_api() {
            Ok(error) => Self::Module(error.with_sentences()),
            Err(error) => Self::Call(error),
        }
    }
}

/// The text of `error` and of what caused it.
fn with_causes(error: &(dyn Error + 'static)) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(error) = cause {
        text = format!("{text}: {error}");
        cause = error.source();
    }
    text
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stopped => write!(f, "it was stopped"),
            Self::Request(how) => write!(f, "the app asks for what the module does not take: {how}"),
            Self::Module(e) => write!(f, "{e}"),
            // the reason may be the module's own text
            Self::Call(e) => write!(f, "the module failed: {}", sentence(&e.to_string())),
            Self::Answer(how) => write!(f, "the module is faulty: {how}"),
            Self::TooMuch { max } => write!(f, "the result has more than {max} bytes, the most that is taken"),
            Self::Feed(e) => write!(f, "the feed of a recording failed: {}", sentence(&with_causes(e.as_ref()))),
            Self::NoFeedLink => write!(f, "recordings are asked for without a feed"),
            Self::Refused { reason } => f.write_str(reason),
            Self::Source(e) => write!(f, "the data was not read: {e}"),
            Self::Sink(e) => write!(f, "the result was not taken: {e}"),
        }
    }
}

impl Error for RunError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Module(e) => Some(e),
            Self::Call(e) => Some(e),
            Self::Source(e) | Self::Sink(e) | Self::Feed(e) => Some(e.as_ref()),
            Self::Stopped | Self::Request(_) | Self::Answer(_) | Self::TooMuch { .. } | Self::NoFeedLink | Self::Refused { .. } => None,
        }
    }
}
