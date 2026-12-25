//! What a module says about its readers.

use shrink_wrap::prelude::*;

/// The readers of a module, as its shape carries them. [Readers::of] reads and checks them.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Readers<'i> {
    /// One per file format, 1 to [ENTRIES_MAX](eventfull_table_api::ENTRIES_MAX).
    pub readers: RefVec<'i, ReaderInfo<'i>>,
}

/// A reader of one file format.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct ReaderInfo<'i> {
    /// Its id, unique in the module: `labspec-ngs`.
    pub id: &'i str,
    /// Its name in a window.
    pub label: &'i str,
    /// Whose files it reads and what it leaves out, as a sentence or two.
    pub about: &'i str,
    /// The usual extensions of such files, lower case, without the dot. None at all where they have none.
    pub extensions: RefVec<'i, &'i str>,
    /// The bytes such files have at a known place, any of them. A host asks a reader first whose bytes are there. None at
    /// all for a format without any, such as text.
    pub signatures: RefVec<'i, Signature<'i>>,
    /// The ids of the settings groups it reads. The shape describes them.
    pub settings: RefVec<'i, &'i str>,
}

/// Bytes a file format has at a known place.
#[derive_shrink_wrap(borrowed, owned(feature = "std"), derive(Debug, Clone, PartialEq, Eq))]
pub struct Signature<'i> {
    /// Where they start.
    pub at: u32,
    /// The bytes. They end within the first [HEAD_BYTES_MAX](crate::HEAD_BYTES_MAX) of the file.
    pub bytes: RefVec<'i, u8>,
}
