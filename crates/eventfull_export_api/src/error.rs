//! Why the formats of a module are refused.

use core::fmt;

/// A part of a [`FormatInfo`](crate::FormatInfo), as an error names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum FormatPart {
    /// Its id.
    Id,
    /// Its name.
    Label,
    /// Its sentence about itself.
    About,
    /// Its file extensions.
    Extensions,
    /// Its media type.
    MediaType,
    /// The kinds of tracks it takes.
    Takes,
    /// The settings groups it names.
    Settings,
}

impl fmt::Display for FormatPart {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Id => "id",
            Self::Label => "label",
            Self::About => "description",
            Self::Extensions => "file extensions",
            Self::MediaType => "media type",
            Self::Takes => "kinds of tracks",
            Self::Settings => "settings groups",
        })
    }
}

/// Why the formats of a module are refused. No variant holds text of the module, which nobody has checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FormatsError {
    /// The shape does not serve this contract, on this wire line.
    NotServed,
    /// The bytes are no formats of this wire version.
    Malformed(shrink_wrap::Error),
    /// There is no format, or more than [FORMATS_MAX](crate::FORMATS_MAX).
    Number {
        /// How many there are.
        len: usize,
    },
    /// A part of a format is missing, too long, or not in its form.
    Format {
        /// The format's place in the list.
        at: usize,
        /// Which part.
        part: FormatPart,
    },
    /// Two formats have the same id.
    Twice {
        /// The place of the second.
        at: usize,
    },
}

impl fmt::Display for FormatsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotServed => f.write_str("the module does not serve this version of the export contract"),
            Self::Malformed(_) => f.write_str("the bytes are not the formats of a module"),
            Self::Number { len } => write!(f, "the module names {len} formats, 1 to {} are allowed", crate::FORMATS_MAX),
            Self::Format { at, part } => write!(f, "the {part} of format {} cannot be used", at + 1),
            Self::Twice { at } => write!(f, "format {} has the id of an earlier one", at + 1),
        }
    }
}

impl core::error::Error for FormatsError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            // shrink_wrap's error is an `Error` only with std
            #[cfg(feature = "std")]
            Self::Malformed(cause) => Some(cause),
            _ => None,
        }
    }
}

impl From<shrink_wrap::Error> for FormatsError {
    fn from(cause: shrink_wrap::Error) -> Self {
        Self::Malformed(cause)
    }
}
