//! Why there is no new picture.

use core::fmt;
use core::time::Duration;
use std::sync::Arc;

use eventfull_chart_api::Refused;
use eventfull_chart_draw::DrawError;
use eventfull_table_host::RunError;

/// Why a module gave no picture. Its text can be shown as it is; that of its
/// [source](std::error::Error::source) is for a log.
#[derive(Debug)]
#[non_exhaustive]
pub enum Failure {
    /// The run ended early: the module refuses, was not reached, or broke the order of the calls.
    Run(RunError),
    /// The drawing is not one an app takes.
    Refused(Refused),
    /// The drawing cannot be drawn. Honest numbers may lead here too: colours on a log scale where every value is 0.
    Draw(DrawError),
    /// It took longer than a picture may take.
    TooLong {
        /// The most it may take.
        max: Duration,
    },
    /// The module panicked inside the app.
    Panicked,
    /// The system gave no thread to draw on.
    Thread(Arc<std::io::Error>),
}

impl Failure {
    /// How the app would break the contract.
    pub(crate) fn request(breach: impl fmt::Display) -> Self {
        Self::Run(RunError::Request(breach.to_string()))
    }

    /// How the module broke it.
    pub(crate) fn answer(breach: impl fmt::Display) -> Self {
        Self::Run(RunError::Answer(breach.to_string()))
    }
}

impl From<Refused> for Failure {
    fn from(refused: Refused) -> Self {
        Self::Refused(refused)
    }
}

impl From<DrawError> for Failure {
    fn from(error: DrawError) -> Self {
        Self::Draw(error)
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Run(cause) => write!(f, "{cause}"),
            Self::Refused(refused) => write!(f, "the drawing is refused: {refused}"),
            Self::Draw(cause) => write!(f, "the drawing cannot be shown: {cause}"),
            Self::TooLong { max } => write!(f, "the picture was not there after {} s", max.as_secs_f32()),
            Self::Panicked => f.write_str("the module failed inside the app"),
            Self::Thread(cause) => write!(f, "nothing can be drawn now: {cause}"),
        }
    }
}

impl std::error::Error for Failure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Run(cause) => Some(cause),
            Self::Refused(cause) => Some(cause),
            Self::Draw(cause) => Some(cause),
            Self::Thread(cause) => Some(cause),
            Self::TooLong { .. } | Self::Panicked => None,
        }
    }
}
