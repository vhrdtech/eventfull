//! A running work of a module, and why it refuses or stops one.

use core::fmt;

use shrink_wrap::prelude::*;

use crate::Place;

/// A running work of a module.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct JobId(pub u32);

/// Why a module refuses a work, or stops it. Any of them ends the job.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum JobError<'i> {
    /// The module has no step or reader of this id.
    NoEntry,
    /// No job of this number runs.
    NoJob,
    /// It runs as many jobs as it can.
    Busy {
        /// How many that is.
        jobs_max: u16,
    },
    /// It can't work on this: a table the step has no use for, a file that is damaged or of another format.
    Unfit {
        /// What it can't use.
        place: Place,
        /// Why, in a sentence that names a way out where there is one.
        reason: &'i str,
    },
    /// A setting cannot be used.
    Setting {
        /// The id of its group.
        group: &'i str,
        /// The name of the field.
        field: &'i str,
        /// Why, in a sentence.
        reason: &'i str,
    },
    /// More than the module can hold or this contract can carry.
    TooLarge {
        /// What, in a sentence.
        reason: &'i str,
    },
    /// A call that was not due, or cells that are not what the request said: a fault of the host.
    BadCall {
        /// What is wrong with it.
        reason: &'i str,
    },
    /// Anything else.
    Failed {
        /// What happened, in a sentence.
        reason: &'i str,
    },
}

ww_api::api_error!(JobError<'i>);
#[cfg(feature = "std")]
ww_api::api_error!(JobErrorOwned);

macro_rules! display_error {
    ($name:ident, $ty:ty) => {
        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self {
                    $name::NoEntry => f.write_str("the module has nothing of this id"),
                    $name::NoJob => f.write_str("the module has no such job running"),
                    $name::Busy { jobs_max } => write!(f, "the module already runs {jobs_max} jobs, the most it can"),
                    $name::Unfit { reason, .. } | $name::TooLarge { reason } | $name::BadCall { reason } | $name::Failed { reason } => {
                        f.write_str(reason)
                    }
                    $name::Setting { group, field, reason } => write!(f, "{reason} (setting {field} of {group})"),
                    $name::Unknown(n) => write!(f, "the module refuses for a reason this version does not know ({n})"),
                }
            }
        }

        impl core::error::Error for $ty {}
    };
}

display_error!(JobError, JobError<'_>);
#[cfg(feature = "std")]
display_error!(JobErrorOwned, JobErrorOwned);

#[cfg(feature = "std")]
impl JobErrorOwned {
    /// The error with every text as [`sentence`](crate::sentence) gives it. A kit sends no other, and a host shows no other.
    #[must_use]
    pub fn with_sentences(self) -> Self {
        use crate::sentence;
        match self {
            Self::Unfit { place, reason } => Self::Unfit { place, reason: sentence(&reason) },
            Self::Setting { group, field, reason } => Self::Setting {
                group: sentence(&group),
                field: sentence(&field),
                reason: sentence(&reason),
            },
            Self::TooLarge { reason } => Self::TooLarge { reason: sentence(&reason) },
            Self::BadCall { reason } => Self::BadCall { reason: sentence(&reason) },
            Self::Failed { reason } => Self::Failed { reason: sentence(&reason) },
            Self::NoEntry | Self::NoJob | Self::Busy { .. } | Self::Unknown(_) => self,
        }
    }
}

#[cfg(feature = "std")]
impl From<crate::Breach> for JobErrorOwned {
    /// What a module answers a host that broke the contract.
    fn from(breach: crate::Breach) -> Self {
        Self::BadCall { reason: format!("The app broke the contract: {breach}.") }
    }
}
