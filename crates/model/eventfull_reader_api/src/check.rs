//! The readers of a module nobody vouches for.

use eventfull_module_api::Shape;
use eventfull_table_api::EntriesError;
use eventfull_table_api::entry::{self, Entry, EntryPart, ensure};
use shrink_wrap::prelude::*;

use crate::{CONTRACT, EXTENSION_MAX, EXTENSIONS_MAX, HEAD_BYTES_MAX, ReaderInfo, Readers, SIGNATURE_BYTES_MAX, SIGNATURES_MAX, Signature};

impl<'i> Readers<'i> {
    /// The readers a module's checked shape names, checked too. Every settings group they name is in the shape.
    ///
    /// # Errors
    ///
    /// The module serves no readers, or the first thing that is wrong with them.
    pub fn of(shape: &Shape<'i>) -> Result<Self, EntriesError> {
        let readers = Self::read(entry::about(shape, &CONTRACT)?)?;
        for (at, reader) in readers.readers.iter().enumerate() {
            reader?.entry().check_groups(at, shape)?;
        }
        Ok(readers)
    }

    /// The readers in `bytes`, checked: every entry decodes, counts and lengths are within the limits, names have their
    /// forms, and texts are safe to show.
    ///
    /// # Errors
    ///
    /// The first thing that is wrong with them.
    pub fn read(bytes: &'i [u8]) -> Result<Self, EntriesError> {
        entry::check_size(bytes, 1)?;
        let readers = Readers::from_ww_bytes(bytes)?;
        entry::check_size(bytes, readers.readers.len())?;
        for (at, reader) in readers.readers.iter().enumerate() {
            let reader = reader?;
            reader.check(at)?;
            for earlier in readers.readers.iter().take(at) {
                if earlier?.id == reader.id {
                    return Err(EntriesError::Twice { at });
                }
            }
        }
        Ok(readers)
    }
}

impl<'i> ReaderInfo<'i> {
    const fn entry(&self) -> Entry<'_, 'i> {
        Entry {
            id: self.id,
            label: self.label,
            about: self.about,
            settings: &self.settings,
        }
    }

    fn check(&self, at: usize) -> Result<(), EntriesError> {
        self.entry().check(at)?;
        ensure(self.extensions.len() <= EXTENSIONS_MAX, at, EntryPart::Extensions)?;
        for extension in self.extensions.iter() {
            ensure(is_extension(extension?), at, EntryPart::Extensions)?;
        }
        ensure(self.signatures.len() <= SIGNATURES_MAX, at, EntryPart::Signatures)?;
        for signature in self.signatures.iter() {
            ensure(signature?.is_right(), at, EntryPart::Signatures)?;
        }
        Ok(())
    }

    /// Whether a file that starts with `head` has one of the signatures.
    pub fn knows(&self, head: &[u8]) -> bool {
        self.signatures.iter().any(|signature| signature.is_ok_and(|signature| signature.is_in(head)))
    }
}

impl Signature<'_> {
    fn is_right(&self) -> bool {
        let len = self.bytes.len();
        (1..=SIGNATURE_BYTES_MAX).contains(&len) && (self.at as usize).saturating_add(len) <= HEAD_BYTES_MAX
    }

    fn is_in(&self, head: &[u8]) -> bool {
        let there = head.get(self.at as usize..).unwrap_or_default();
        there.len() >= self.bytes.len() && self.bytes.iter().zip(there).all(|(byte, there)| byte.as_ref() == Ok(there))
    }
}

/// Whether `extension` has the form of a file extension: lower-case letters and digits, also several joined by single
/// dots, as in `tar.gz`.
fn is_extension(extension: &str) -> bool {
    let is_part = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit());
    extension.len() <= EXTENSION_MAX && extension.split('.').all(is_part)
}
