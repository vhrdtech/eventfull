//! An answer nobody vouches for, made safe to show.

use core::fmt;

use eventfull_module_api::one_line;

use crate::{ANSWER_TEXT_MAX, CallDoneOwned, CallFaultOwned};

impl CallDoneOwned {
    /// The answer as an app can show it: one line of at most [ANSWER_TEXT_MAX] bytes, without characters that mislead.
    #[must_use]
    pub fn cleaned(self) -> Self {
        Self { said: one_line(self.said, ANSWER_TEXT_MAX) }
    }
}

impl CallFaultOwned {
    /// The answer as an app can show it, as [CallDoneOwned::cleaned].
    #[must_use]
    pub fn cleaned(self) -> Self {
        match self {
            Self::Unfit { why } => Self::Unfit { why: one_line(why, ANSWER_TEXT_MAX) },
            Self::Failed { why } => Self::Failed { why: one_line(why, ANSWER_TEXT_MAX) },
            Self::NoCall | Self::Newer(_) => self,
        }
    }
}

/// For a person once it is [cleaned](CallFaultOwned::cleaned). The words after the colon are the module's.
impl fmt::Display for CallFaultOwned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (what, why) = match self {
            Self::NoCall => ("the module does not know this call", ""),
            Self::Unfit { why } => ("the module can't do this here", why.as_str()),
            Self::Failed { why } => ("the module failed", why.as_str()),
            Self::Newer(_) => ("the module failed, and its reason is newer than the app", ""),
        };
        f.write_str(what)?;
        if why.is_empty() { Ok(()) } else { write!(f, ": {why}") }
    }
}

impl core::error::Error for CallFaultOwned {}
