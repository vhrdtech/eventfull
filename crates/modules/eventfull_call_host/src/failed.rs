//! What came of a call that was made.

use std::fmt;

use eventfull_call_api::{ANSWER_TEXT_MAX, CallDoneOwned, CallFaultOwned};
use eventfull_module_api::one_line;
use eventfull_module_host::{Ended, StartError};
use wire_weaver::call::CallError;

/// Why a call has no good answer. Its text is one the app can show as it is.
#[derive(Debug)]
#[non_exhaustive]
pub enum CallFailed {
    /// Another call of this module runs. Nothing was started.
    Busy,
    /// The module was not started: it is not allowed, lacks what it can't work without, or does not run. The call was not sent.
    NotStarted(Box<StartError>),
    /// The person cancelled.
    Cancelled {
        /// Whether the call was sent before.
        sent: bool,
    },
    /// The module says that it did not do it, cleaned.
    Refused(CallFaultOwned),
    /// The module ended, or was ended for what it did, before it answered.
    Lost(Box<Ended>),
    /// The answer is none of the contract.
    Unreadable {
        /// What is wrong with it, cleaned.
        why: String,
    },
}

impl CallFailed {
    /// Whether nothing was done, as far as the app knows. For what the module answered that is its own word.
    ///
    /// `false`: a part may be done, or all of it. The app never makes the call again by itself.
    pub const fn is_untouched(&self) -> bool {
        match self {
            Self::Busy | Self::NotStarted(_) | Self::Refused(CallFaultOwned::NoCall | CallFaultOwned::Unfit { .. }) => true,
            Self::Cancelled { sent } => !*sent,
            Self::Refused(CallFaultOwned::Failed { .. } | CallFaultOwned::Newer(_)) | Self::Lost(_) | Self::Unreadable { .. } => false,
        }
    }
}

impl fmt::Display for CallFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Busy => f.write_str("the module already works on another call: wait for its end or cancel it"),
            Self::NotStarted(cause) => write!(f, "nothing was done: {cause}"),
            Self::Cancelled { sent: false } => f.write_str("cancelled before the call was sent: nothing was done"),
            Self::Cancelled { sent: true } => f.write_str("cancelled: a part may be done"),
            Self::Refused(fault) => fault.fmt(f),
            Self::Lost(ended) => write!(f, "{ended}: nobody knows how far the call got, and it is not sent again"),
            Self::Unreadable { why } => {
                write!(
                    f,
                    "the answer of the module can't be read ({why}): nobody knows how far the call got, and it is not sent again"
                )
            }
        }
    }
}

// the text of each cause is in this one's already
impl std::error::Error for CallFailed {}

/// The answer of a module, cleaned for a person. An error of the link is one that can't be read.
///
/// [Caller::call](crate::Caller::call) does it for every answer.
///
/// # Errors
///
/// [Refused](CallFailed::Refused) and [Unreadable](CallFailed::Unreadable).
pub fn taken(answer: Result<CallDoneOwned, CallError<CallFaultOwned>>) -> Result<CallDoneOwned, CallFailed> {
    match answer {
        Ok(done) => Ok(done.cleaned()),
        Err(CallError::Api(fault)) => Err(CallFailed::Refused(fault.cleaned())),
        // the text of an error may hold words of the module
        Err(link) => Err(CallFailed::Unreadable { why: one_line(link.to_string(), ANSWER_TEXT_MAX) }),
    }
}
