//! What a module answers: what it would not keep, the bytes of the files, why it refuses.

use core::fmt;

use crate::Fact;
#[cfg(feature = "std")]
use crate::FactOwned;
use shrink_wrap::prelude::*;

/// What an export would make.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Verdict<'i> {
    /// What the files would not keep exactly. At most [LOSSES_MAX](crate::LOSSES_MAX).
    pub losses: RefVec<'i, Loss<'i>>,
    /// Every file the export makes, the one the person names first. At most [FILES_MAX](crate::FILES_MAX).
    pub files: RefVec<'i, FilePlan<'i>>,
    /// What the files will be, for the person to see before the export: how long a sound is, the shape and type of an
    /// array, the size. At most [FACTS_MAX](crate::FACTS_MAX).
    pub about: RefVec<'i, Fact<'i>>,
}

/// A file of an export. The host makes its path: the person's name, then `suffix`, a dot and `extension`.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct FilePlan<'i> {
    /// What follows the person's name: nothing for the first file, and for another only where its extension differs from
    /// those of all others. See [is_suffix](crate::is_suffix).
    pub suffix: &'i str,
    /// The extension without the dot. See [is_extension](crate::is_extension).
    pub extension: &'i str,
}

/// One thing a file does not keep exactly.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Loss<'i> {
    /// Where.
    pub place: Place,
    /// What kind of loss it is.
    pub kind: LossKind,
    /// A sentence for the person. At most [SENTENCE_MAX](crate::SENTENCE_MAX).
    pub text: &'i str,
}

/// A place in a request.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum Place {
    /// The whole export.
    Export,
    /// A track.
    Track(u16),
    /// A column, channel, bus or signal of a track.
    Part {
        /// The track.
        track: u16,
        /// The part's place in the track's shape.
        part: u16,
    },
}

/// What kind of loss it is.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash), ww_repr = unib32)]
pub enum LossKind {
    /// Values are rounded.
    Rounded,
    /// Numbers are written as text.
    AsText,
    /// Something is cut off.
    Cut,
    /// A name is changed.
    Renamed,
    /// A gap is filled with values nobody recorded.
    Filled,
    /// The format has no place for it.
    NotHeld,
    /// The file is exact, but many programs read it rounded.
    ReadRounded,
}

/// A running export of a module.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, Copy, PartialEq, Eq, Hash))]
pub struct JobId(pub u32);

/// What a call gives back: bytes for the files, and what the host does next.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Step<'i> {
    /// The bytes, written in this order. Together at most [STEP_BYTES_MAX](crate::STEP_BYTES_MAX).
    pub pieces: RefVec<'i, Piece<'i>>,
    /// What the host does next.
    pub next: Next<'i>,
}

/// Bytes for a file.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Piece<'i> {
    /// The file, as its place in the verdict.
    pub file: u16,
    /// Where they go: at most the length of the file so far. A file has no holes.
    pub at: u64,
    /// The bytes.
    pub bytes: RefVec<'i, u8>,
}

/// What the host does after a step.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq), ww_repr = unib32)]
pub enum Next<'i> {
    /// It sends the next block, or calls `finish`.
    Block,
    /// More bytes wait: it calls `take`.
    Take {
        /// How much of the end is done, where known.
        done_permille: Option<u16>,
    },
    /// The files are whole and the job is gone.
    Done {
        /// The losses that only the data could show, such as how many cells were cut.
        losses: RefVec<'i, Loss<'i>>,
    },
}

/// Why a module refuses, or stops. Any of them ends the job.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq), ww_repr = unib32)]
pub enum ExportError<'i> {
    /// The module has no format of this id.
    NoFormat,
    /// No export of this number runs.
    NoJob,
    /// It writes as many exports as it can.
    Busy {
        /// How many that is.
        jobs_max: u16,
    },
    /// The format does not take this.
    Unfit {
        /// What it does not take.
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
    /// A limit of the format was met while writing.
    TooLarge {
        /// Which, in a sentence.
        reason: &'i str,
    },
    /// A block is not what the request said: a fault of the host.
    BadBlock {
        /// What is wrong with it.
        reason: &'i str,
    },
    /// Anything else.
    Failed {
        /// What happened, in a sentence.
        reason: &'i str,
    },
}

ww_api::api_error!(ExportError<'i>);
#[cfg(feature = "std")]
ww_api::api_error!(ExportErrorOwned);

macro_rules! display_error {
    ($name:ident, $ty:ty) => {
        impl fmt::Display for $ty {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                match self {
                    $name::NoFormat => f.write_str("the module has no such format"),
                    $name::NoJob => f.write_str("the module has no such export running"),
                    $name::Busy { jobs_max } => write!(f, "the module already writes {jobs_max} exports, the most it can"),
                    $name::Unfit { reason, .. } | $name::TooLarge { reason } | $name::BadBlock { reason } | $name::Failed { reason } => {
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

display_error!(ExportError, ExportError<'_>);
#[cfg(feature = "std")]
display_error!(ExportErrorOwned, ExportErrorOwned);
