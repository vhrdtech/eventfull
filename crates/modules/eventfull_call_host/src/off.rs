//! Why a call is not made.

use std::fmt;

use eventfull_call_api::{CalledFault, CallsError};
use eventfull_module_api::ShapeError;
use eventfull_table_api::Breach;

/// Why a menu entry can't be called now. Nothing was started. Each is a sentence for the person.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum CallOff {
    /// The module has no menu entry of this id.
    NoEntry,
    /// The entry does something else than call its module.
    NoCall,
    /// The entry is not for what was clicked.
    Unfit,
    /// A part of the selection has no time on the project's reference clock.
    NoMap,
    /// The person must agree each time.
    NotAgreed,
    /// What the module says about itself breaks a rule. One read from its file does not.
    Shape(ShapeError),
    /// What the module says about its calls breaks a rule.
    Calls(CallsError),
    /// What was clicked, or the settings, can't be sent.
    Called(CalledFault),
    /// The settings given are not those the call reads.
    Settings(Breach),
}

impl fmt::Display for CallOff {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoEntry => f.write_str("the module has no such menu entry"),
            Self::NoCall => f.write_str("this menu entry does not call its module"),
            Self::Unfit => f.write_str("this menu entry is not for what was clicked"),
            Self::NoMap => f.write_str("the clock of this lane has no known relation to the clock of the project for all that is selected"),
            Self::NotAgreed => f.write_str("the module does this only after a yes, each time"),
            Self::Shape(cause) => write!(f, "what the module says about itself can't be used: {cause}"),
            Self::Calls(cause) => write!(f, "what the module says about its calls can't be used: {cause}"),
            Self::Called(cause) => cause.fmt(f),
            Self::Settings(cause) => write!(f, "the settings are not those of this call: {cause}"),
        }
    }
}

// the text of each cause is in this one's already
impl std::error::Error for CallOff {}

impl From<ShapeError> for CallOff {
    fn from(cause: ShapeError) -> Self {
        Self::Shape(cause)
    }
}

impl From<shrink_wrap::Error> for CallOff {
    fn from(cause: shrink_wrap::Error) -> Self {
        Self::Shape(ShapeError::Malformed(cause))
    }
}

impl From<CallsError> for CallOff {
    fn from(cause: CallsError) -> Self {
        Self::Calls(cause)
    }
}

impl From<CalledFault> for CallOff {
    fn from(cause: CalledFault) -> Self {
        Self::Called(cause)
    }
}
