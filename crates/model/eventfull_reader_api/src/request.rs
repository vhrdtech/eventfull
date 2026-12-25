//! What a host tells a reader about a file.

use eventfull_module_api::GroupValue;
#[cfg(feature = "std")]
use eventfull_module_api::GroupValueOwned;
use shrink_wrap::prelude::*;

/// A file nobody knows yet.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct FileHead<'i> {
    /// The file.
    pub file: FileInfo<'i>,
    /// Its first bytes: all of it, or [HEAD_BYTES_MAX](crate::HEAD_BYTES_MAX) of them.
    pub head: RefVec<'i, u8>,
}

/// A file, as far as a module may know it: never where it is.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct FileInfo<'i> {
    /// Its name without a folder. At most [FILE_NAME_MAX](crate::FILE_NAME_MAX).
    pub name: &'i str,
    /// How many bytes it has.
    pub size: u64,
}

/// A file to read.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq))]
pub struct Request<'i> {
    /// The id of the reader.
    pub reader: &'i str,
    /// The file.
    pub file: FileInfo<'i>,
    /// The values of every settings group the reader names, each once.
    pub settings: RefVec<'i, GroupValue<'i>>,
}
