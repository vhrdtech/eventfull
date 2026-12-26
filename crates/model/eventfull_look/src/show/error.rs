//! Why an item cannot be shown.

use std::error::Error;
use std::fmt;

use crate::LookError;

/// Why a [Shower](super::Shower) cannot be made, or an item cannot be shown.
#[derive(Debug)]
#[non_exhaustive]
pub enum ShowError {
    /// The look cannot be used.
    Look(LookError),
    /// The bundle breaks a rule, or its generic types do not resolve.
    Bundle(Box<dyn Error + Send + Sync>),
    /// The bundle does not define the item type.
    Type(Box<dyn Error + Send + Sync>),
    /// The item type holds a type that the bundle names and does not define.
    Undefined(String),
    /// The bytes are no item of the type.
    Item(Box<dyn Error + Send + Sync>),
}

impl fmt::Display for ShowError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Look(_) => f.write_str("the look of the items cannot be used"),
            Self::Bundle(_) => f.write_str("the bundle breaks a rule, or its generic types do not resolve"),
            Self::Type(_) => f.write_str("the bundle does not define the type of the items"),
            Self::Undefined(name) => write!(f, "the bundle does not define {name:?}, which the items hold"),
            Self::Item(_) => f.write_str("the bytes are no item of the type"),
        }
    }
}

impl Error for ShowError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Look(cause) => Some(cause),
            Self::Bundle(cause) | Self::Type(cause) | Self::Item(cause) => Some(cause.as_ref()),
            Self::Undefined(_) => None,
        }
    }
}

impl From<LookError> for ShowError {
    fn from(cause: LookError) -> Self {
        Self::Look(cause)
    }
}
